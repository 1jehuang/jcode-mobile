import CryptoKit
import Foundation
import Network
import Security

@MainActor
final class PrivateFirefoxConnection {
    private let stream: NWConnection

    init(_ endpoint: PrivateFirefoxEndpoint) throws {
        guard let ip = IPv4Address(endpoint.ip), let port = NWEndpoint.Port(rawValue: endpoint.port) else {
            throw PrivateFirefoxError.invalidPairing
        }
        let queue = DispatchQueue(label: "sh.jcode.mobile.private-firefox")
        let tls = NWProtocolTLS.Options()
        let options = tls.securityProtocolOptions
        sec_protocol_options_set_min_tls_protocol_version(options, .TLSv13)
        sec_protocol_options_set_max_tls_protocol_version(options, .TLSv13)
        sec_protocol_options_set_peer_authentication_required(options, true)
        // No PSK resumption or early data. Every connection must present the pinned leaf.
        sec_protocol_options_set_tls_tickets_enabled(options, false)
        sec_protocol_options_set_tls_resumption_enabled(options, false)
        sec_protocol_options_set_tls_false_start_enabled(options, false)
        sec_protocol_options_set_verify_block(options, { [pin = endpoint.pin] _, peer, complete in
            let trust = sec_trust_copy_ref(peer).takeRetainedValue()
            guard SecTrustSetNetworkFetchAllowed(trust, false) == errSecSuccess,
                  let chain = SecTrustCopyCertificateChain(trust) as? [SecCertificate], let leaf = chain.first else {
                complete(false)
                return
            }
            // This is the entire trust decision, never a fallback to system roots.
            complete(Data(SHA256.hash(data: SecCertificateCopyData(leaf) as Data)) == pin)
        }, queue)
        let parameters = NWParameters(tls: tls, tcp: NWProtocolTCP.Options())
        parameters.preferNoProxies = true
        parameters.allowFastOpen = false
        stream = NWConnection(host: .ipv4(ip), port: port, using: parameters)
        stream.start(queue: queue)
    }

    deinit { stream.forceCancel() }
    func cancel() { stream.forceCancel() }

    // A single deadline covers the write and all fragments of the reply. The
    // first exchange has no write and includes TCP and TLS establishment.
    func exchange(_ request: Data?, _ operation: PrivateFirefoxOperation,
                  limit: Int = PrivateFirefoxWire.maxPacket) async throws -> Data {
        let deadline = DispatchTime.now() + .seconds(12)
        if let request {
            let framed = try PrivateFirefoxWire.framed(request)
            let _: Void = try await operation.wait(until: deadline) { complete in
                stream.send(content: framed, completion: .contentProcessed { error in
                    complete(error == nil ? .success(()) : .failure(.disconnected))
                })
            }
        }
        let header = try await read(4, operation, until: deadline)
        let count = try PrivateFirefoxWire.length(header)
        guard count <= limit else { throw PrivateFirefoxError.disconnected }
        return try await read(count, operation, until: deadline)
    }

    private func read(_ count: Int, _ operation: PrivateFirefoxOperation, until deadline: DispatchTime) async throws -> Data {
        var result = Data(capacity: count)
        while result.count < count {
            let remaining = count - result.count
            let part: Data = try await operation.wait(until: deadline) { complete in
                stream.receive(minimumIncompleteLength: min(remaining, 16_384), maximumLength: remaining) { bytes, _, _, error in
                    guard error == nil, let bytes, !bytes.isEmpty, bytes.count <= remaining else {
                        complete(.failure(.disconnected))
                        return
                    }
                    complete(.success(bytes))
                }
            }
            result.append(part)
        }
        return result
    }
}
