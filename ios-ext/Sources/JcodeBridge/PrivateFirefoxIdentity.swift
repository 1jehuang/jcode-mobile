import CryptoKit
import Foundation
import LocalAuthentication
import Security

@MainActor
enum PrivateFirefoxIdentity {
    // One record, so replacing a pairing cannot mix another pin or key with it.
    private static let query: [CFString: Any] = [
        kSecClass: kSecClassGenericPassword,
        kSecAttrService: "sh.jcode.mobile.private-firefox.v1",
        kSecAttrAccount: "pairing",
        kSecAttrSynchronizable: false
    ]

    private static func lookup(includeKey: Bool) throws -> (address: String, data: Data?) {
        var request = query
        request[kSecReturnAttributes] = true
        if includeKey { request[kSecReturnData] = true }
        var item: CFTypeRef?
        let status = SecItemCopyMatching(request as CFDictionary, &item)
        if status == errSecItemNotFound { throw PrivateFirefoxError.invalidPairing }
        guard status == errSecSuccess, let attributes = item as? [CFString: Any],
              let address = attributes[kSecAttrLabel] as? String, PrivateFirefoxEndpoint.parse(address) != nil else {
            throw PrivateFirefoxError.unavailable
        }
        return (address, attributes[kSecValueData] as? Data)
    }

    static var pairing: PrivateFirefoxPairing {
        do { return .paired(try lookup(includeKey: false).address) }
        catch PrivateFirefoxError.invalidPairing { return .absent }
        catch { return .unavailable }
    }

    static func load() throws -> (PrivateFirefoxEndpoint, Data) {
        let item = try lookup(includeKey: true)
        guard let data = item.data, data.count > 32,
              let endpoint = PrivateFirefoxEndpoint(address: item.address, pin: Data(data.prefix(32))) else {
            throw PrivateFirefoxError.invalidPairing
        }
        return (endpoint, Data(data.dropFirst(32)))
    }

    static func save(_ endpoint: PrivateFirefoxEndpoint, key: Data) throws {
        // Only the Secure Enclave's opaque representation, never the QR ticket.
        let values: [CFString: Any] = [
            kSecAttrAccessible: kSecAttrAccessibleWhenUnlockedThisDeviceOnly,
            kSecAttrLabel: endpoint.address,
            kSecValueData: endpoint.pin + key
        ]
        let record = query.merging(values) { _, new in new }
        // Another writer may have paired while the biometric sheet was up.
        // Replacement always requires an explicit removal in Settings.
        guard SecItemAdd(record as CFDictionary, nil) == errSecSuccess else { throw PrivateFirefoxError.unavailable }
    }

    static func forget() throws {
        let status = SecItemDelete(query as CFDictionary)
        guard status == errSecSuccess || status == errSecItemNotFound else { throw PrivateFirefoxError.unavailable }
    }

    static func prove(_ challenge: PrivateFirefoxChallenge, key: Data?, _ operation: PrivateFirefoxOperation) async throws
        -> (packet: Data, key: Data) {
        try operation.check()
        guard SecureEnclave.isAvailable else { throw PrivateFirefoxError.unavailable }
        let request = try PrivateFirefoxSignature(challenge)
        defer { request.invalidate() }
        return try await operation.wait(until: .now() + .seconds(40), onCancel: request.invalidate) { complete in
            DispatchQueue.global(qos: .userInitiated).async {
                do { complete(.success(try request.sign(key))) }
                catch { complete(.failure(.authentication)) }
            }
        }
    }
}

// LAContext is configured before dispatch and used by just one signing worker.
// The only concurrent call allowed is invalidate(), to interrupt that worker.
private final class PrivateFirefoxSignature: @unchecked Sendable {
    private let context = LAContext()
    private let challenge: PrivateFirefoxChallenge

    init(_ challenge: PrivateFirefoxChallenge) throws {
        self.challenge = challenge
        context.localizedFallbackTitle = ""
        context.touchIDAuthenticationAllowableReuseDuration = 0
        switch challenge.purpose {
        case .pair: context.localizedReason = "Pair this device with Private Firefox."
        case .session: context.localizedReason = "Connect to Private Firefox."
        case .demo: context.localizedReason = "Approve a one-time $64.31 USD test order at shop.example. No real payment."
        case .assignIdentity: context.localizedReason = "Set Ctrl+Shift+8 for your vault’s last-used identity in Firefox Add-ons Manager."
        case .identity(let host): context.localizedReason = "Request your last-used identity on \(host). This can share personal details with the site before submission."
        case .assignCard: context.localizedReason = "Set Ctrl+Shift+7 for your vault’s last-used card in Firefox Add-ons Manager."
        case .card(let host): context.localizedReason = "Fill your last-used card on \(host). This does not submit payment."
        }
        guard context.canEvaluatePolicy(.deviceOwnerAuthenticationWithBiometrics, error: nil) else {
            throw PrivateFirefoxError.authentication
        }
    }

    func invalidate() { context.invalidate() }

    // Signing itself prompts via the one-use context. No userPresence or passcode
    // fallback, and changed biometric enrollment invalidates the key.
    func sign(_ key: Data?) throws -> (packet: Data, key: Data) {
        typealias SigningKey = SecureEnclave.P256.Signing.PrivateKey
        let signer: SigningKey
        switch challenge.purpose {
        case .pair:
            guard let access = SecAccessControlCreateWithFlags(nil, kSecAttrAccessibleWhenPasscodeSetThisDeviceOnly,
                                                              [.privateKeyUsage, .biometryCurrentSet], nil) else {
                throw PrivateFirefoxError.authentication
            }
            signer = try SigningKey(accessControl: access, authenticationContext: context)
        case .session, .card, .assignCard, .identity, .assignIdentity, .demo:
            guard let key else { throw PrivateFirefoxError.authentication }
            signer = try SigningKey(dataRepresentation: key, authenticationContext: context)
        }
        let proof = try challenge.proof(publicKey: signer.publicKey.x963Representation) {
            try signer.signature(for: $0).derRepresentation
        }
        return (proof, signer.dataRepresentation)
    }
}
