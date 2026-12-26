// Standalone from ios-ext. Only the two platform adapters are replaced. No network, keys or device required.
// mkdir -p .build && swiftc -swift-version 6 Sources/JcodeBridge/PrivateFirefox{Wire,Client}.swift Tests/PrivateFirefoxWireTests.swift -o .build/firefox-tests && .build/firefox-tests
import Foundation

private func bytes(_ text: String) -> Data { Data(text.utf8) }

private enum Sample {
    static let pin = String(repeating: "ab", count: 32), ticket = String(repeating: "f0", count: 32)
    static let address = "100.64.1.2:4321"
    static func qr(_ address: String = address) -> String { "jpf1:\(address):\(pin):\(ticket)" }
    static let invitation = PrivateFirefoxInvitation(qr())!
    static let domain = bytes("Jcode Private Firefox v1") + Data([0])
    static let nonce = Data(0..<32), pair = bytes("P") + nonce, session = bytes("S") + nonce
    static let host = "pay.example.org"
    static let card = bytes("C") + nonce + Data([0, 0, 0, 1]) + bytes(host)
    static let assignment = bytes("B") + nonce + Data([0, 0, 0, 1]) + bytes("about:addons")
    static let publicKey = Data([4]) + Data(0..<64), signature = Data([48, 6, 2, 1, 1, 2, 1, 1])
    static let extra = Data(repeating: 0xf0, count: 32) + publicKey
    static let ack = bytes("K")

    // Solid gray 800x1040 baseline JPEG. Each 8x8 block is a zero DC and an EOB bit.
    static let jpeg: Data = {
        var image = Data([255, 216, 255, 219, 0, 67, 0]) + Data(repeating: 1, count: 64)
        image += Data([255, 192, 0, 11, 8, 4, 16, 3, 32, 1, 1, 17, 0])
        image += Data([255, 196, 0, 38, 0, 1]) + Data(repeating: 0, count: 16)
        image += Data([16, 1]) + Data(repeating: 0, count: 16)
        image += Data([255, 218, 0, 8, 1, 1, 0, 0, 63, 0]) + Data(repeating: 0, count: 3250)
        return image + Data([255, 217])
    }()

    static func frame(_ sequence: UInt8 = 1, status: UInt8 = 0, flags: UInt8 = 3, name: String = host) -> Data {
        Data([74, 0, 0, 0, sequence, status, flags, UInt8(name.utf8.count)]) + bytes(name) + jpeg
    }
}

@MainActor
final class PrivateFirefoxConnection {
    static var replies: [Data?] = []
    static var writes: [Data] = []
    static var waiting: (@Sendable (Result<Data, PrivateFirefoxError>) -> Void)?
    static var cancelled = 0

    init(_ endpoint: PrivateFirefoxEndpoint) throws { precondition(endpoint.address == Sample.address) }
    func cancel() { Self.cancelled += 1 }
    func exchange(_ request: Data?, _ operation: PrivateFirefoxOperation, limit: Int = PrivateFirefoxWire.maxPacket) async throws -> Data {
        try operation.check()
        if let request { Self.writes.append(request) }
        let reply = Self.replies.removeFirst()
        return try await operation.wait(until: .now() + .seconds(3)) { complete in
            guard let reply else { Self.waiting = complete; return }
            complete(reply.count <= limit ? .success(reply) : .failure(.disconnected))
        }
    }
}

@MainActor
enum PrivateFirefoxIdentity {
    static let wrapped = Data([123])
    static var record: (PrivateFirefoxEndpoint, Data)?
    static var locked = false
    static var pairing: PrivateFirefoxPairing {
        if locked { return .unavailable }
        return record.map { .paired($0.0.address) } ?? .absent
    }
    static var signed: [Data] = []
    static var hold = false, invalidated = false
    static var prompt: (@Sendable (Result<Void, PrivateFirefoxError>) -> Void)?
    static func forget() throws { record = nil }
    static func save(_ endpoint: PrivateFirefoxEndpoint, key: Data) throws {
        guard pairing == .absent else { throw PrivateFirefoxError.unavailable }
        record = (endpoint, key)
    }
    static func load() throws -> (PrivateFirefoxEndpoint, Data) {
        guard let record else { throw PrivateFirefoxError.invalidPairing }
        return record
    }

    static func prove(_ challenge: PrivateFirefoxChallenge, key: Data?, _ operation: PrivateFirefoxOperation) async throws
        -> (packet: Data, key: Data) {
        if case .pair = challenge.purpose { precondition(key == nil) } else { precondition(key == wrapped) }
        if hold {
            let _: Void = try await operation.wait(until: .now() + .seconds(3), onCancel: { invalidated = true }) { prompt = $0 }
        }
        let packet = try challenge.proof(publicKey: Sample.publicKey) {
            signed.append($0)
            return Sample.signature
        }
        return (packet, wrapped)
    }
}

@main @MainActor
struct PrivateFirefoxWireTests {
    typealias Stream = PrivateFirefoxConnection
    typealias Identity = PrivateFirefoxIdentity
    typealias Wire = PrivateFirefoxWire

    static func rejects<T>(_ work: @autoclosure () throws -> T, line: UInt = #line) {
        do { _ = try work(); preconditionFailure("Accepted invalid input", line: line) }
        catch { precondition(error is PrivateFirefoxError, line: line) }
    }

    static func fails<T>(_ expected: PrivateFirefoxError, line: UInt = #line, _ work: @MainActor () async throws -> T) async {
        do { _ = try await work(); preconditionFailure("Operation unexpectedly succeeded", line: line) }
        catch { precondition((error as? PrivateFirefoxError) == expected, line: line) }
    }

    static func until(_ condition: () -> Bool) async {
        let deadline = DispatchTime.now() + .seconds(2)
        while !condition() { precondition(DispatchTime.now() < deadline); await Task.yield() }
    }

    static func namesAndPairing() {
        let label = String(repeating: "a", count: 63), limit = label + "." + String(repeating: "b", count: 56)
        for name in ["a.bc", "12.a-b.example.org", limit] { precondition(privateFirefoxHost(name)) }
        for name in ["", ".", "localhost", "a.c", "a.01", "a.c9", "a.-bc", "a.c-o", "-a.co", "a-.co", "a..co",
                     ".a.co", "a.co.", "A.co", "xn--a.co", "a.xn--b.co", "a_co.co", "a.éé", "a.сo", "a。co", "a.co\0", "a.co\n",
                     "127.0.0.1", "[::1]", "https://a.co", "x@a.co", "a.co:443", "a.co/", "a.co?q", "a.co#x", label + "a.co", limit + "a"] {
            precondition(!privateFirefoxHost(name))
        }
        for address in ["10.0.0.1:1024", "172.16.0.1:65535", "172.31.255.254:1234", "192.168.199.234:65535",
                        "100.64.0.1:1024", "100.127.255.254:9000"] {
            precondition(privateFirefoxPairingAddress(Sample.qr(address)) == address)
        }
        for address in ["", "localhost:1234", "127.0.0.1:1234", "8.8.8.8:1234", "169.254.1.1:1234", "172.15.1.1:1234",
                        "172.32.1.1:1234", "100.63.1.1:1234", "100.128.1.1:1234", "192.169.1.1:1234", "[::1]:1234",
                        "10.1:1234", "10..1.1.1:1234", "10.256.0.1:1234", "010.0.0.1:1234", "+10.0.0.1:1234", "10.0.0.1.:1234",
                        "10.0.0.1:1023", "10.0.0.1:65536", "10.0.0.1:01234", "10.0.0.1:+1234", "10.0.0.1:1234 "] {
            precondition(privateFirefoxPairingAddress(Sample.qr(address)) == nil)
        }
        let qr = Sample.qr()
        for bad in ["", qr + ":", " " + qr, qr + "\n", qr + "\0", String(qr.dropLast()), qr + "0",
                    qr.replacingOccurrences(of: "jpf1:", with: "JPF1:"), qr.replacingOccurrences(of: "ab", with: "AB"),
                    qr.replacingOccurrences(of: "f0", with: "F0"), qr.replacingOccurrences(of: "f0", with: "gg")] {
            precondition(PrivateFirefoxInvitation(bad) == nil)
        }
        precondition(Sample.invitation.endpoint.pin == Data(repeating: 0xab, count: 32))
        precondition(PrivateFirefoxEndpoint(address: Sample.address, pin: Data(repeating: 0, count: 31)) == nil)
    }

    static func framingAndChallenges() throws {
        for length in [1, 256, 65537, Wire.maxPacket] {
            let packet = Data(repeating: 7, count: length), framed = try Wire.framed(packet)
            precondition(try! Wire.length(framed.prefix(4)) == length && framed.dropFirst(4) == packet)
        }
        precondition(try! Wire.framed(bytes("F")) == Data([0, 0, 0, 1, 70]))
        for header in [[], [1], [0, 1, 2], [0, 0, 0, 0], [0, 32, 0, 1], [255, 255, 255, 255], [0, 0, 0, 1, 1]] as [[UInt8]] {
            rejects(try Wire.length(Data(header)))
        }
        rejects(try Wire.framed(Data()))
        rejects(try Wire.framed(Data(repeating: 1, count: Wire.maxPacket + 1)))
        for bad in [Sample.session, Sample.pair.dropLast(), Sample.pair + Data([0]), Sample.card] {
            rejects(try PrivateFirefoxChallenge(handshake: bad, pairing: Sample.invitation))
        }
        rejects(try PrivateFirefoxChallenge(handshake: Sample.pair, pairing: nil))
        let pairing = try PrivateFirefoxChallenge(handshake: Sample.pair, pairing: Sample.invitation)
        for bad in [Data(), Data(repeating: 4, count: 64), Data(repeating: 3, count: 65)] {
            rejects(try pairing.proof(publicKey: bad) { _ in preconditionFailure() })
        }
    }

    static func frames() throws {
        var wire = Wire()
        precondition(try! wire.request(.navigate(Sample.host)) == bytes("H") + Data([0, 0, 0, 0]) + bytes(Sample.host))
        rejects(try wire.request(.navigate("https://example.org")))
        let commands: [PrivateFirefoxCommand] = [.tap(x: 0, y: 0), .scroll(x: 799, y: 1039, steps: -8), .text(" !~"),
                                                  .key(.selectAll), .vault, .card]
        for command in commands { rejects(try wire.request(command)) }
        rejects(try wire.shortcutChallenge(Sample.card, for: .card))
        let valid = Sample.frame()
        for length in 0..<(8 + Sample.host.utf8.count + 4) { rejects(try wire.reply(valid.prefix(length), to: .frame)) }
        for (index, byte) in [(7, UInt8.max), (8, 0xff), (8 + Sample.host.utf8.count, 0)] {
            var malformed = valid
            malformed[index] = byte
            rejects(try wire.reply(malformed, to: .frame))
        }
        for invalid in [Sample.frame(0), Sample.frame(2), Sample.frame(status: 4), Sample.frame(status: 3), Sample.frame(flags: 4),
                        Sample.frame(name: ""), Sample.frame(name: "a.Co"), Sample.frame(name: String(repeating: "a", count: 121)),
                        Sample.frame(name: "pay.example.org\n"), bytes("C") + valid.dropFirst(), valid.dropLast(), valid + Data([1])] {
            rejects(try wire.reply(invalid, to: .frame))
        }
        let frame = try wire.reply((bytes("pad") + valid).dropFirst(3), to: .frame)
        precondition(frame.card && frame.vault && frame.status == .ready && frame.jpeg == Sample.jpeg && frame.host == Sample.host)
        rejects(try wire.reply(valid, to: .frame))
        func packet(_ kind: String, _ fields: Data = Data()) -> Data { bytes(kind) + Data([0, 0, 0, 1]) + fields }
        let expected = [packet("T", Data([0, 0, 0, 0])), packet("W", Data([3, 31, 4, 15, 248])), packet("I", bytes(" !~")),
                        packet("K", Data([7])), packet("V"), packet("C")]
        rejects(try wire.request(.navigate(Sample.host)))
        for (command, packet) in zip(commands, expected) { precondition(try! wire.request(command) == packet) }
        precondition(try! wire.request(.text(String(repeating: "x", count: 128))).count == 133)
        for bad in [PrivateFirefoxCommand.close, .tap(x: -1, y: 0), .tap(x: 800, y: 0), .tap(x: 0, y: 1040),
                    .scroll(x: Int.max, y: 0, steps: 1), .scroll(x: 0, y: 0, steps: 0), .scroll(x: 0, y: 0, steps: Int.min),
                    .scroll(x: 0, y: 0, steps: 9), .text(""), .text("\n"), .text("\u{7f}"), .text("é"),
                    .text(String(repeating: "x", count: 129)), .navigate("https://example.org")] { rejects(try wire.request(bad)) }
        var replay = Sample.card
        replay[36] = 2
        for bad in [replay, Sample.card.dropLast(), Sample.card + Data([0]), Sample.card.dropLast() + bytes("G"), Sample.session] {
            rejects(try wire.shortcutChallenge(bad, for: .card))
        }
        rejects(try wire.reply(Sample.frame(2), to: .card, authorized: true))
        rejects(try wire.reply(Sample.frame(2), to: .vault))
        rejects(try wire.reply(Sample.frame(2, status: 3), to: .card))
        let stale = try wire.reply(Sample.frame(2, status: 1, flags: 0, name: ""), to: .card)
        precondition(stale.status == .stale && stale.host == nil && !stale.vault && !stale.card)
        rejects(try wire.request(.vault))
        rejects(try wire.request(.card))
        rejects(try wire.shortcutChallenge(replay, for: .card))
    }

    static func shortcutSetup() async throws {
        var wire = Wire()
        let manager = Sample.frame(flags: 4, name: "")
        for invalid in [Sample.frame(flags: 1, name: ""), Sample.frame(flags: 5, name: ""),
                        Sample.frame(flags: 4), Sample.frame(flags: 5), Sample.frame(flags: 6, name: ""),
                        Sample.frame(flags: 7, name: ""), Sample.frame(flags: 4, name: "about:addons")] {
            rejects(try wire.reply(invalid, to: .frame))
        }
        let setup = try wire.reply(manager, to: .frame)
        precondition(setup.host == nil && setup.assignCard && !setup.card && !setup.vault)
        rejects(try wire.request(.vault))
        let assignment = try wire.shortcutChallenge(Sample.assignment, for: .card)
        guard case .assignCard = assignment.purpose else { preconditionFailure() }
        for wrong in [Sample.card, bytes("C") + Sample.assignment.dropFirst(), Sample.assignment.dropLast(),
                      Sample.assignment + bytes("/"), bytes("B") + Sample.card.dropFirst()] {
            rejects(try wire.shortcutChallenge(wrong, for: .card))
        }
        var website = Wire()
        _ = try website.reply(Sample.frame(), to: .frame)
        rejects(try website.shortcutChallenge(Sample.assignment, for: .card))
        let client = PrivateFirefoxClient()
        Stream.replies = [Sample.session, Sample.ack, manager, Sample.assignment, Sample.frame(2, status: 3, flags: 0, name: "")]
        try await client.connect()
        _ = try await client.send(.frame)
        let sent = try await client.send(.card)
        precondition(sent.status == .sent && !sent.assignCard && !sent.card)
        precondition(Identity.signed.last == Sample.domain + Sample.assignment)
        precondition(Stream.writes.suffix(2) == [bytes("B") + Data([0,0,0,1]), bytes("B") + Sample.signature])
        await fails(.unavailable) { try await client.send(.card) }
    }

    static func lifecycle() async throws {
        let client = PrivateFirefoxClient()
        await fails(.invalidPairing) { try await client.pair(qr: "invalid") }
        precondition(client.pairing == .absent)
        Identity.locked = true
        precondition(client.pairing == .unavailable)
        await fails(.unavailable) { try await client.pair(qr: Sample.qr()) }
        Identity.locked = false
        precondition(Stream.writes.isEmpty && Identity.signed.isEmpty)
        Stream.replies = [Sample.session]
        await fails(.authentication) { try await PrivateFirefoxClient().pair(qr: Sample.qr()) }
        precondition(Identity.signed.isEmpty)
        Stream.replies = [Sample.pair, bytes("N")]
        await fails(.authentication) { try await PrivateFirefoxClient().pair(qr: Sample.qr()) }
        precondition(client.pairing == .absent)
        Stream.writes = []
        Identity.signed = []
        Stream.replies = [Sample.pair, Sample.ack, Sample.session, Sample.ack, Sample.frame(), Sample.card,
                          Sample.frame(2, status: 3), Sample.frame(3, status: 2), Sample.frame(4, status: 3)]
        try await client.pair(qr: Sample.qr())
        precondition(client.pairing == .paired(Sample.address))
        await fails(.unavailable) { try await PrivateFirefoxClient().pair(qr: Sample.qr()) }
        precondition(Stream.writes.count == 1 && Identity.signed.count == 1)
        try await client.connect()
        _ = try await client.send(.frame)
        let sent = try await client.send(.card), denied = try await client.send(.card), vault = try await client.send(.vault)
        precondition(sent.status == .sent && denied.status == .unavailable && vault.status == .sent)
        precondition(Identity.signed == [Sample.domain + Sample.pair + Sample.extra, Sample.domain + Sample.session, Sample.domain + Sample.card])
        precondition(Stream.writes == [bytes("P") + Sample.extra + Sample.signature, bytes("S") + Sample.signature, bytes("Q"),
                                      Data([67, 0, 0, 0, 1]), bytes("C") + Sample.signature, Data([67, 0, 0, 0, 2]), Data([86, 0, 0, 0, 3])])
        Stream.replies = [Sample.card]
        await fails(.disconnected) { try await client.send(.frame) }
        precondition(Identity.signed.count == 3)
        await fails(.disconnected) { try await client.connect() }
    }

    static func identities() async throws {
        let unsupported = PrivateFirefoxClient()
        Stream.replies = [Sample.session, Sample.ack, Data()]
        try await unsupported.connect()
        let writes = Stream.writes.count
        await fails(.disconnected) { try await unsupported.send(.frame) }
        await fails(.disconnected) { try await unsupported.send(.frame) }
        precondition(Stream.writes.dropFirst(writes) == [bytes("Q")])
        var legacy = Wire(legacy: true)
        precondition(try! legacy.request(.frame) == bytes("F"))
        precondition(try! legacy.request(.navigate(Sample.host)) == bytes("N") + Data([0,0,0,0]) + bytes(Sample.host))
        rejects(try legacy.reply(Sample.frame(flags: 8), to: .frame))
        for flags in UInt8.min...UInt8.max {
            for name in ["", Sample.host] {
                var wire = Wire()
                let frame = Sample.frame(flags: flags, name: name)
                let valid = name.isEmpty ? [0,4,16,20].contains(flags) : [0,1,2,3,8,9,10,11].contains(flags)
                precondition(((try? wire.reply(frame, to: .frame)) != nil) == valid)
                if valid {
                    precondition(try! wire.request(.frame) == bytes("F"))
                    precondition(((try? wire.request(.identity)) != nil) == (flags & 24 != 0))
                    precondition(((try? wire.request(.card)) != nil) == (flags & 6 != 0))
                }
            }
        }
        for setup in [false, true] {
            let key = bytes(setup ? "A" : "D")
            let card = setup ? Sample.assignment : Sample.card
            let challenge = key + card.dropFirst()
            let first = Sample.frame(flags: setup ? 20 : 11, name: setup ? "" : Sample.host)
            var wire = Wire()
            _ = try wire.reply(first, to: .frame)
            let verified = try wire.shortcutChallenge(challenge, for: .identity)
            switch verified.purpose {
            case .assignIdentity: precondition(setup)
            case .identity(let host): precondition(!setup && host == Sample.host)
            default: preconditionFailure()
            }
            rejects(try wire.shortcutChallenge(challenge, for: .card))
            rejects(try wire.shortcutChallenge(card, for: .identity))
            rejects(try wire.shortcutChallenge(challenge.dropLast(), for: .identity))
            rejects(try wire.reply(Sample.frame(2, status: 3), to: .identity))
            _ = try wire.reply(Sample.frame(2, status: 1, flags: setup ? 20 : 11, name: setup ? "" : Sample.host), to: .identity)
            rejects(try wire.shortcutChallenge(challenge, for: .identity))
            let interrupted = PrivateFirefoxClient()
            Stream.replies = [Sample.session, Sample.ack, first, challenge]
            try await interrupted.connect()
            _ = try await interrupted.send(.frame)
            Identity.hold = true
            let approval = Task { try await interrupted.send(.identity) }
            await until { Identity.prompt != nil }
            await fails(.busy) { try await interrupted.send(.card) }
            let pendingWrites = Stream.writes.count
            interrupted.close()
            Identity.prompt?(.success(()))
            await fails(.disconnected) { try await approval.value }
            precondition(Identity.invalidated && pendingWrites == Stream.writes.count)
            Identity.prompt = nil
            Identity.hold = false
            Identity.invalidated = false
            for response in [card, challenge] {
                let client = PrivateFirefoxClient()
                Stream.replies = [Sample.session, Sample.ack, first, response]
                try await client.connect()
                _ = try await client.send(.frame)
                let count = Identity.signed.count
                if response == card {
                    await fails(.authentication) { try await client.send(.identity) }
                    precondition(Identity.signed.count == count)
                } else {
                    Stream.replies.append(Sample.frame(2, status: 3))
                    let sent = try await client.send(.identity)
                    precondition(sent.status == .sent && Identity.signed.last == Sample.domain + challenge)
                    precondition(Stream.writes.suffix(2) == [key + Data([0,0,0,1]), key + Sample.signature])
                    await fails(.unavailable) { try await client.send(.identity) }
                }
            }
        }
    }

    static func refusedCards() async throws {
        let otherHost = Sample.card.dropLast() + bytes("x")
        for reply in [otherHost, Sample.frame(2), Sample.frame(2, status: 3), Sample.card] {
            let client = PrivateFirefoxClient()
            Stream.replies = [Sample.session, Sample.ack, Sample.frame(), reply]
            try await client.connect()
            _ = try await client.send(.frame)
            let signatures = Identity.signed.count, writes = Stream.writes.count
            Identity.hold = true
            let card = Task { try await client.send(.card) }
            if reply == Sample.card {
                await until { Identity.prompt != nil }
                Identity.prompt?(.failure(.authentication)) // Explicitly decline valid challenge.
            }
            await fails(reply.first == 67 ? .authentication : .disconnected) { try await card.value }
            await fails(.disconnected) { try await client.send(.frame) }
            precondition(Identity.signed.count == signatures && Stream.writes.count == writes + 1)
            precondition((Identity.prompt != nil) == (reply == Sample.card))
            Identity.prompt = nil
            Identity.hold = false
        }
    }

    static func cancellation() async throws {
        let op = PrivateFirefoxOperation()
        var old: (@Sendable (Result<Int, PrivateFirefoxError>) -> Void)?
        let first: Int = try await op.wait(until: .now() + .seconds(1)) { old = $0; $0(.success(1)) }
        let next: Int = try await op.wait(until: .now() + .seconds(1)) { old?(.success(9)); $0(.success(2)) }
        precondition(first == 1 && next == 2)
        var aborted = 0
        await fails(.disconnected) {
            let _: Void = try await op.wait(until: .now() + .milliseconds(20), onCancel: { aborted += 1 }) { _ in }
        }
        op.cancel()
        precondition(aborted == 1)

        let client = PrivateFirefoxClient()
        Stream.replies = [Sample.session, Sample.ack, Sample.frame(), Sample.card]
        try await client.connect()
        _ = try await client.send(.frame)
        Identity.hold = true
        let card = Task { try await client.send(.card) }
        await until { Identity.prompt != nil }
        await fails(.busy) { try await client.send(.frame) }
        let writes = Stream.writes.count, closed = Stream.cancelled
        client.close()
        precondition(Identity.invalidated && Stream.cancelled == closed + 1)
        Identity.prompt?(.success(()))
        await fails(.disconnected) { try await card.value }
        precondition(Stream.writes.count == writes)
        Identity.hold = false

        try client.forget()
        let pairing = PrivateFirefoxClient()
        Stream.replies = [Sample.pair, nil]
        let concurrent = Task { try await pairing.pair(qr: Sample.qr()) }
        await until { Stream.waiting != nil }
        let previous = Data([10])
        try Identity.save(Sample.invitation.endpoint, key: previous)
        Stream.waiting?(.success(Sample.ack))
        await fails(.unavailable) { try await concurrent.value }
        precondition(Identity.record?.1 == previous)
        try pairing.forget()
        Stream.waiting = nil
        let canceled = PrivateFirefoxClient()
        Stream.replies = [Sample.pair, nil]
        let pair = Task { try await canceled.pair(qr: Sample.qr()) }
        await until { Stream.waiting != nil }
        Stream.waiting?(.success(Sample.ack)) // Already queued, but not yet consumed.
        try canceled.forget()
        await fails(.disconnected) { try await pair.value }
        precondition(canceled.pairing == .absent)

        Stream.waiting = nil
        Stream.replies = [nil]
        let pending = Task { try await PrivateFirefoxClient().pair(qr: Sample.qr()) }
        await until { Stream.waiting != nil }
        pending.cancel()
        await fails(.disconnected) { try await pending.value }
        Stream.waiting?(.success(Sample.pair))
        await Task.yield()
        precondition(Identity.pairing == .absent && Stream.replies.isEmpty)
    }

    static func checkout() async throws {
        let demo = PrivateFirefoxProduct("item/v1/sandbox/flat-stone-34-white/1")!
        let real = PrivateFirefoxProduct("item/v1/homedepot/329867052/1")!
        let amount = "shop.example|flat-stone-34-white|1|5900|0|531|6431|USD|home-demo|test-wallet|once"
        let challenge = bytes("Z") + Sample.nonce + bytes(amount)
        let first = Data([76,0,0,0,0]) + bytes(demo.path)
        var wire = Wire()
        rejects(try wire.request(.listing(demo)))
        rejects(try wire.startup(real, demo: true))
        rejects(try Wire(legacy: true).startup(demo, demo: true))
        _ = try wire.reply(Sample.frame(), to: .listing(real))
        rejects(try wire.request(.listing(real)))
        rejects(try wire.startup(demo, demo: true))
        rejects(try wire.shortcutChallenge(challenge, for: .card))
        rejects(try PrivateFirefoxChallenge(handshake: challenge, pairing: nil))
        for index in [0] + Array(33..<challenge.count) {
            var changed = challenge
            changed[index] ^= 1
            rejects(try PrivateFirefoxChallenge(demo: changed))
        }
        rejects(try PrivateFirefoxChallenge(demo: challenge + bytes("!")))
        rejects(try PrivateFirefoxChallenge(demo: Sample.card))
        func connected(_ next: [Data?]) async throws -> PrivateFirefoxClient {
            let client = PrivateFirefoxClient()
            Stream.replies = [Sample.session, Sample.ack] + next
            try await client.connect()
            Identity.signed = []; Stream.writes = []
            return client
        }
        let approved = try await connected([challenge, bytes("demo:confirmed")])
        let outcome = try await approved.runDemo(demo)
        precondition(outcome == .confirmed && Identity.signed == [Sample.domain + challenge])
        precondition(Stream.writes == [first, bytes("Z") + Sample.signature])
        await fails(.disconnected) { try await approved.runDemo(demo) }
        for status in [PrivateFirefoxDemo.disabled, .alreadyConfirmed, .unknown] {
            let client = try await connected([bytes(status.rawValue)])
            let result = try await client.runDemo(demo)
            precondition(result == status && Identity.signed.isEmpty && Stream.writes == [first])
        }
        let unsolicited = try await connected([bytes("demo:confirmed")])
        await fails(.disconnected) { try await unsolicited.runDemo(demo) }
        precondition(Identity.signed.isEmpty)
        let tamper = try await connected([bytes("Z") + Sample.nonce + bytes(amount.replacingOccurrences(of: "white", with: "black"))])
        await fails(.authentication) { try await tamper.runDemo(demo) }
        precondition(Identity.signed.isEmpty && Stream.writes == [first])
        let stopped = try await connected([challenge])
        Identity.hold = true; Identity.prompt = nil
        let order = Task { try await stopped.runDemo(demo) }
        await until { Identity.prompt != nil }
        await fails(.busy) { try await stopped.runDemo(demo) }
        stopped.close(); Identity.prompt?(.success(()))
        await fails(.disconnected) { try await order.value }
        Identity.hold = false; Identity.prompt = nil
        precondition(Stream.writes == [first])
    }

    static func main() async throws {
        namesAndPairing()
        try framingAndChallenges()
        try frames()
        try await lifecycle()
        try await shortcutSetup()
        try await identities()
        try await refusedCards()
        try await checkout()
        try await cancellation()
        print("Private Firefox wire, checkout, challenge separation and cancellation tests passed")
    }
}
