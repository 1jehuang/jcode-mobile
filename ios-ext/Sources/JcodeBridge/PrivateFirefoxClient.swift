import Foundation

// A locked or unreadable record is not permission to enroll another computer.
enum PrivateFirefoxPairing: Equatable {
    case absent, paired(String), unavailable
}

// One operation spans all callbacks for one user action. Completion, deadline
// and close race only on the main actor. Late callbacks can never resume a
// continuation twice or satisfy a subsequent read on the same stream.
@MainActor
final class PrivateFirefoxOperation {
    private var cancelled = false
    private var pending: (() -> Void)?
    private var generation = 0

    func cancel() {
        cancelled = true
        let abort = pending
        pending = nil
        abort?()
    }

    func check() throws {
        guard !cancelled, !Task.isCancelled else { throw PrivateFirefoxError.disconnected }
    }

    func wait<Value: Sendable>(until deadline: DispatchTime, onCancel: @escaping () -> Void = {},
                               start: (@escaping @Sendable (Result<Value, PrivateFirefoxError>) -> Void) -> Void) async throws -> Value {
        try check()
        guard pending == nil else { throw PrivateFirefoxError.busy }
        let value = try await withTaskCancellationHandler {
            try await withCheckedThrowingContinuation { (continuation: CheckedContinuation<Value, Error>) in
                guard !cancelled, !Task.isCancelled, DispatchTime.now() < deadline else {
                    continuation.resume(throwing: PrivateFirefoxError.disconnected)
                    return
                }
                generation += 1
                let id = generation
                let timer = Task { [weak self] in
                    let now = DispatchTime.now()
                    if now < deadline {
                        try? await Task.sleep(nanoseconds: deadline.uptimeNanoseconds - now.uptimeNanoseconds)
                    }
                    guard !Task.isCancelled, let self, self.generation == id, self.pending != nil else { return }
                    self.cancel()
                }
                pending = {
                    timer.cancel()
                    onCancel()
                    continuation.resume(throwing: PrivateFirefoxError.disconnected)
                }
                start { [weak self] result in
                    Task { @MainActor in
                        guard let self, self.generation == id, self.pending != nil else { return }
                        guard DispatchTime.now() < deadline else { self.cancel(); return }
                        self.pending = nil
                        timer.cancel()
                        continuation.resume(with: result)
                    }
                }
            }
        } onCancel: {
            Task { @MainActor in self.cancel() }
        }
        try check()
        return value
    }
}

@MainActor
final class PrivateFirefoxClient {
    private var connection: PrivateFirefoxConnection?
    private var key: Data?
    private var wire = PrivateFirefoxWire()
    private var operation: PrivateFirefoxOperation?
    private var closed = false

    init(legacy: Bool = false) { wire = PrivateFirefoxWire(legacy: legacy) }

    var pairing: PrivateFirefoxPairing { PrivateFirefoxIdentity.pairing }

    func forget() throws {
        close()
        try PrivateFirefoxIdentity.forget()
    }

    func close() {
        closed = true
        operation?.cancel()
        connection?.cancel()
        connection = nil
        key = nil
        wire = PrivateFirefoxWire()
    }

    func pair(qr: String) async throws {
        guard pairing == .absent else { throw PrivateFirefoxError.unavailable }
        guard let pairing = PrivateFirefoxInvitation(qr) else { throw PrivateFirefoxError.invalidPairing }
        try await open(pairing)
    }

    func connect() async throws { try await open(nil) }

    private func open(_ pairing: PrivateFirefoxInvitation?) async throws {
        guard connection == nil else { throw PrivateFirefoxError.busy }
        try await perform { op in
            let endpoint: PrivateFirefoxEndpoint
            let storedKey: Data?
            if let pairing {
                endpoint = pairing.endpoint
                storedKey = nil
            } else {
                (endpoint, storedKey) = try PrivateFirefoxIdentity.load()
            }
            try op.check()
            let stream = try PrivateFirefoxConnection(endpoint)
            connection = stream
            let hello = try await stream.exchange(nil, op, limit: 33)
            let challenge = try PrivateFirefoxChallenge(handshake: hello, pairing: pairing)
            let proof = try await PrivateFirefoxIdentity.prove(challenge, key: storedKey, op)
            try op.check()
            let ack = try await stream.exchange(proof.packet, op, limit: 1)
            try op.check()
            guard ack == Data([UInt8(ascii: "K")]) else { throw PrivateFirefoxError.authentication }
            if pairing != nil {
                try PrivateFirefoxIdentity.save(endpoint, key: proof.key)
                stream.cancel()
                connection = nil
            } else {
                key = proof.key
            }
        }
    }

    /// One terminal operation. No real store can reach this authorization,
    /// and a lost receipt never causes the proof or request to be replayed.
    func runDemo(_ item: PrivateFirefoxProduct) async throws -> PrivateFirefoxDemo {
        let result = try await perform { op in
            guard let connection, let key else { throw PrivateFirefoxError.disconnected }
            let packet = try await connection.exchange(wire.startup(item, demo: true), op, limit: 160)
            try op.check()
            if packet.first != UInt8(ascii: "Z") {
                return try PrivateFirefoxDemo(receipt: packet, authorized: false)
            }
            let challenge = try PrivateFirefoxChallenge(demo: packet)
            let proof = try await PrivateFirefoxIdentity.prove(challenge, key: key, op)
            try op.check()
            let receipt = try await connection.exchange(proof.packet, op, limit: 32)
            try op.check()
            return try PrivateFirefoxDemo(receipt: receipt, authorized: true)
        }
        close()
        return result
    }

    func send(_ command: PrivateFirefoxCommand) async throws -> PrivateFirefoxReply {
        if case .close = command { close(); throw PrivateFirefoxError.disconnected }
        return try await perform { op in
            guard let connection, let key else { throw PrivateFirefoxError.disconnected }
            let packet = try await connection.exchange(wire.request(command), op)
            try op.check()
            if command == .card || command == .identity, packet.first != UInt8(ascii: "J") {
                let challenge = try wire.shortcutChallenge(packet, for: command)
                let proof = try await PrivateFirefoxIdentity.prove(challenge, key: key, op)
                try op.check()
                let frame = try await connection.exchange(proof.packet, op)
                try op.check()
                return try wire.reply(frame, to: command, authorized: true)
            }
            return try wire.reply(packet, to: command)
        }
    }

    private func perform<T: Sendable>(_ work: (PrivateFirefoxOperation) async throws -> T) async throws -> T {
        guard !closed else { throw PrivateFirefoxError.disconnected }
        guard operation == nil else { throw PrivateFirefoxError.busy }
        let op = PrivateFirefoxOperation()
        operation = op
        defer { operation = nil }
        do {
            try op.check()
            let result = try await work(op)
            try op.check()
            return result
        } catch {
            // After an ambiguous write, timeout or denial never replay the command.
            close()
            throw error as? PrivateFirefoxError ?? .disconnected
        }
    }
}
