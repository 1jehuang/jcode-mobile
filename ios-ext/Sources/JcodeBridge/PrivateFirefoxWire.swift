import Foundation
#if canImport(ImageIO)
import ImageIO
#endif

enum PrivateFirefoxError: Error {
    case invalidPairing, authentication, unavailable, disconnected, busy
}

enum PrivateFirefoxKey: UInt8, Sendable {
    case backspace = 1, enter, tab, escape, back, address, selectAll
}

enum PrivateFirefoxCommand: Equatable, Sendable {
    case listing(PrivateFirefoxProduct)
    case frame, tap(x: Int, y: Int), scroll(x: Int, y: Int, steps: Int)
    case text(String), key(PrivateFirefoxKey), navigate(String), vault, card, identity, close
}

/// Only public listing IDs, not checkout URLs, browser state or a purchase
/// amount. Each adapter names its real destination independently of chat.
struct PrivateFirefoxProduct: Equatable, Sendable {
    let path: String
    let item: String
    let quantity: Int
    let host: String
    var isDemo: Bool { host == "shop.example" }

    init?(_ path: String) {
        guard path.utf8.count <= 120, path.utf8.allSatisfy({ $0 < 128 }) else { return nil }
        let fields = path.split(separator: "/", omittingEmptySubsequences: false)
        guard fields.count == 5, fields[0] == "item", fields[1] == "v1",
              fields[4].utf8.count == 1, let count = fields[4].utf8.first, (49...57).contains(count) else { return nil }
        let id = fields[3].utf8
        let numeric = id.first != 48 && id.allSatisfy { (48...57).contains($0) }
        switch fields[2] {
        case "homedepot" where numeric && id.count == 9: host = "www.homedepot.com"
        case "amazon" where id.count == 10 && id.allSatisfy({ (48...57).contains($0) || (65...90).contains($0) }): host = "www.amazon.com"
        case "target" where numeric && id.count == 8: host = "www.target.com"
        case "walmart" where numeric && (5...15).contains(id.count): host = "www.walmart.com"
        case "sandbox" where fields[3] == "flat-stone-34-white" && count == 49: host = "shop.example"
        default: return nil
        }
        self.path = path
        item = String(fields[3])
        quantity = Int(count - 48)
    }
}

/// The demo never launches Firefox or accepts live payment information.
enum PrivateFirefoxDemo: String, Sendable {
    case disabled = "demo:disabled", confirmed = "demo:confirmed"
    case alreadyConfirmed = "demo:already-confirmed", unknown = "demo:unknown"

    static let terms = "shop.example|flat-stone-34-white|1|5900|0|531|6431|USD|home-demo|test-wallet|once"

    init(receipt: Data, authorized: Bool) throws {
        guard let raw = String(data: receipt, encoding: .ascii), let status = Self(rawValue: raw),
              authorized ? (status == .confirmed || status == .unknown || status == .alreadyConfirmed)
                         : (status == .disabled || status == .alreadyConfirmed || status == .unknown) else {
            throw PrivateFirefoxError.disconnected
        }
        self = status
    }
}

enum PrivateFirefoxStatus: UInt8, Sendable {
    case ready = 0, stale, unavailable, sent
}

struct PrivateFirefoxReply: Sendable {
    let jpeg: Data
    let host: String?
    let vault: Bool
    let card: Bool
    let status: PrivateFirefoxStatus
    let assignCard: Bool
    let identity: Bool
    let assignIdentity: Bool

    init(jpeg: Data, host: String?, vault: Bool, card: Bool, status: PrivateFirefoxStatus, assignCard: Bool = false,
         identity: Bool = false, assignIdentity: Bool = false) {
        self.jpeg = jpeg
        self.host = host
        self.vault = vault
        self.card = card
        self.status = status
        self.assignCard = assignCard
        self.identity = identity
        self.assignIdentity = assignIdentity
    }
}

// Validate bytes, not a URL parser's normalized interpretation of user input.
func privateFirefoxHost(_ name: String) -> Bool {
    guard name.utf8.count <= 120 else { return false }
    let labels = name.utf8.split(separator: 46, omittingEmptySubsequences: false)
    func letter(_ c: UInt8) -> Bool { (97...122).contains(c) }
    guard labels.count >= 2, let tld = labels.last, tld.count >= 2, tld.allSatisfy(letter) else { return false }
    return labels.allSatisfy { label in
        (1...63).contains(label.count) && label.first != 45 && label.last != 45 &&
        !label.starts(with: "xn--".utf8) && label.allSatisfy { letter($0) || (48...57).contains($0) || $0 == 45 }
    }
}

struct PrivateFirefoxEndpoint: Sendable {
    let ip: String
    let port: UInt16
    let pin: Data
    var address: String { "\(ip):\(port)" }

    // Enforce a single spelling, including when restoring Keychain metadata.
    static func parse(_ address: String) -> (String, UInt16)? {
        guard address.utf8.count <= 21, address.utf8.allSatisfy({ $0 < 128 }) else { return nil }
        let fields = address.split(separator: ":", omittingEmptySubsequences: false)
        guard fields.count == 2, let port = UInt16(fields[1]), port >= 1024, String(port) == fields[1] else { return nil }
        let bytes = fields[0].split(separator: ".").compactMap { UInt8($0) }
        guard bytes.count == 4, bytes.map(String.init).joined(separator: ".") == fields[0],
              bytes[0] == 10 || (bytes[0] == 172 && (16...31).contains(bytes[1])) ||
              (bytes[0] == 192 && bytes[1] == 168) || (bytes[0] == 100 && (64...127).contains(bytes[1])) else { return nil }
        return (String(fields[0]), port)
    }

    init?(address: String, pin: Data) {
        guard let (ip, port) = Self.parse(address), pin.count == 32 else { return nil }
        self.ip = ip
        self.port = port
        self.pin = pin
    }
}

struct PrivateFirefoxInvitation: Sendable {
    let endpoint: PrivateFirefoxEndpoint
    let ticket: Data

    init?(_ qr: String) {
        guard qr.utf8.count <= 156, qr.utf8.allSatisfy({ $0 < 128 }) else { return nil }
        let fields = qr.split(separator: ":", omittingEmptySubsequences: false)
        guard fields.count == 5, fields[0] == "jpf1", let pin = Self.hex(fields[3]), let ticket = Self.hex(fields[4]),
              let endpoint = PrivateFirefoxEndpoint(address: "\(fields[1]):\(fields[2])", pin: pin) else { return nil }
        self.endpoint = endpoint
        self.ticket = ticket
    }

    private static func hex(_ input: Substring) -> Data? {
        guard input.utf8.count == 64 else { return nil }
        var result = Data(capacity: 32)
        var high: UInt8 = 0
        for (i, c) in input.utf8.enumerated() {
            let nibble: UInt8
            switch c {
            case 48...57: nibble = c - 48
            case 97...102: nibble = c - 87
            default: return nil
            }
            if i.isMultiple(of: 2) { high = nibble << 4 } else { result.append(high | nibble) }
        }
        return result
    }
}

func privateFirefoxPairingAddress(_ qr: String) -> String? {
    PrivateFirefoxInvitation(qr)?.endpoint.address
}

// Only validated, purpose-bound challenges reach the biometric prompt.
struct PrivateFirefoxChallenge: Sendable {
    enum Purpose: Sendable { case pair(Data), session, card(String), assignCard, identity(String), assignIdentity, demo }
    let purpose: Purpose
    private let packet: Data

    init(handshake: Data, pairing: PrivateFirefoxInvitation?) throws {
        guard handshake.count == 33, handshake.first == (pairing == nil ? UInt8(ascii: "S") : UInt8(ascii: "P")) else {
            throw PrivateFirefoxError.authentication
        }
        purpose = pairing.map { .pair($0.ticket) } ?? .session
        packet = handshake
    }

    fileprivate init(shortcut: Data, purpose: Purpose) {
        self.purpose = purpose
        packet = shortcut
    }

    init(demo: Data) throws {
        guard demo.first == UInt8(ascii: "Z"), demo.dropFirst(33).elementsEqual(PrivateFirefoxDemo.terms.utf8) else {
            throw PrivateFirefoxError.authentication
        }
        purpose = .demo
        packet = demo
    }

    func proof(publicKey: Data, sign: (Data) throws -> Data) throws -> Data {
        var extra = Data()
        if case .pair(let ticket) = purpose {
            guard publicKey.count == 65, publicKey.first == 4 else { throw PrivateFirefoxError.authentication }
            extra = ticket + publicKey
        }
        let signature = try sign(Data("Jcode Private Firefox v1\0".utf8) + packet + extra)
        return packet.prefix(1) + extra + signature
    }
}

private extension Data {
    mutating func appendBE<T: FixedWidthInteger>(_ value: T) {
        Swift.withUnsafeBytes(of: value.bigEndian) { append(contentsOf: $0) }
    }

    var firstUInt32: UInt32 { prefix(4).reduce(0) { ($0 << 8) | UInt32($1) } }
}

struct PrivateFirefoxWire {
    static let maxPacket = 2_097_152
    private var sequence: UInt32 = 0
    private var host: String?
    private var vault = false
    private var card = false
    private var assignCard = false
    private var identity = false
    private var assignIdentity = false
    private let legacy: Bool

    init(legacy: Bool = false) { self.legacy = legacy }

    func startup(_ item: PrivateFirefoxProduct, demo: Bool) throws -> Data {
        guard !legacy, sequence == 0, item.isDemo == demo else { throw PrivateFirefoxError.unavailable }
        return Data([UInt8(ascii: "L"), 0, 0, 0, 0]) + Data(item.path.utf8)
    }

    static func length(_ header: Data) throws -> Int {
        let count = Int(header.firstUInt32)
        guard header.count == 4, (1...maxPacket).contains(count) else { throw PrivateFirefoxError.disconnected }
        return count
    }

    static func framed(_ packet: Data) throws -> Data {
        guard (1...maxPacket).contains(packet.count) else { throw PrivateFirefoxError.disconnected }
        var result = Data(capacity: 4 + packet.count)
        result.appendBE(UInt32(packet.count))
        result.append(packet)
        return result
    }

    func request(_ command: PrivateFirefoxCommand) throws -> Data {
        func input(_ kind: UInt8) throws -> Data {
            guard sequence != 0 else { throw PrivateFirefoxError.disconnected }
            var packet = Data([kind])
            packet.appendBE(sequence)
            return packet
        }
        func point(_ kind: UInt8, _ x: Int, _ y: Int) throws -> Data {
            guard (0..<800).contains(x), (0..<1040).contains(y) else { throw PrivateFirefoxError.unavailable }
            var packet = try input(kind)
            packet.appendBE(UInt16(x))
            packet.appendBE(UInt16(y))
            return packet
        }
        switch command {
        case .listing(let item): return try startup(item, demo: false)
        case .frame: return Data([sequence == 0 && !legacy ? UInt8(ascii: "Q") : UInt8(ascii: "F")])
        case .close: throw PrivateFirefoxError.disconnected
        case .tap(let x, let y): return try point(UInt8(ascii: "T"), x, y)
        case .scroll(let x, let y, let steps):
            guard (-8...8).contains(steps), steps != 0 else { throw PrivateFirefoxError.unavailable }
            var packet = try point(UInt8(ascii: "W"), x, y)
            packet.append(UInt8(bitPattern: Int8(steps)))
            return packet
        case .text(let text):
            guard (1...128).contains(text.utf8.count), text.utf8.allSatisfy({ (32...126).contains($0) }) else {
                throw PrivateFirefoxError.unavailable
            }
            return try input(UInt8(ascii: "I")) + Data(text.utf8)
        case .key(let key): return try input(UInt8(ascii: "K")) + Data([key.rawValue])
        case .navigate(let name):
            // A new Firefox process can start at this public host. Never
            // synthesize address-bar keystrokes in an existing form.
            guard sequence == 0, privateFirefoxHost(name) else { throw PrivateFirefoxError.unavailable }
            return Data([legacy ? UInt8(ascii: "N") : UInt8(ascii: "H"), 0, 0, 0, 0]) + Data(name.utf8)
        case .vault:
            guard vault else { throw PrivateFirefoxError.unavailable }
            return try input(UInt8(ascii: "V"))
        case .identity:
            if assignIdentity { return try input(UInt8(ascii: "A")) }
            guard identity, host != nil else { throw PrivateFirefoxError.unavailable }
            return try input(UInt8(ascii: "D"))
        case .card:
            if assignCard { return try input(UInt8(ascii: "B")) }
            guard card, host != nil else { throw PrivateFirefoxError.unavailable }
            return try input(UInt8(ascii: "C"))
        }
    }

    func shortcutChallenge(_ packet: Data, for command: PrivateFirefoxCommand) throws -> PrivateFirefoxChallenge {
        // Bind the challenge to the exact requested key, not merely an advertised key.
        guard command == .card || command == .identity, packet.count >= 37,
              let request = try? request(command), packet.first == request.first,
              packet.dropFirst(33).firstUInt32 == sequence,
              packet.dropFirst(37).elementsEqual((host ?? "about:addons").utf8) else {
            throw PrivateFirefoxError.authentication
        }
        let purpose: PrivateFirefoxChallenge.Purpose
        if let host { purpose = command == .card ? .card(host) : .identity(host) }
        else { purpose = command == .card ? .assignCard : .assignIdentity }
        return PrivateFirefoxChallenge(shortcut: packet, purpose: purpose)
    }

    mutating func reply(_ packet: Data, to command: PrivateFirefoxCommand, authorized: Bool = false) throws -> PrivateFirefoxReply {
        let invalid = PrivateFirefoxError.disconnected
        guard (8...Self.maxPacket).contains(packet.count), packet.first == UInt8(ascii: "J"),
              sequence < .max, packet.dropFirst().firstUInt32 == sequence + 1 else { throw invalid }
        let start = packet.startIndex
        let flags = packet[start + 6], size = Int(packet[start + 7])
        guard let status = PrivateFirefoxStatus(rawValue: packet[start + 5]), !legacy || flags <= 4,
              size <= 120, packet.count > 8 + size else { throw invalid }
        switch command {
        case .card, .identity: guard status != .ready, status != .sent || authorized else { throw invalid }
        case .vault: guard status != .ready else { throw invalid }
        default: guard status != .sent else { throw invalid }
        }
        let name = size == 0 ? nil : String(decoding: packet.dropFirst(8).prefix(size), as: UTF8.self)
        // Page shortcuts require a verified HTTPS host. The manager can
        // only offer assignment, never a menu key that it could record.
        if let name {
            guard privateFirefoxHost(name), flags & ~UInt8(1 | 2 | 8) == 0 else { throw invalid }
        } else {
            guard flags & ~UInt8(4 | 16) == 0 else { throw invalid }
        }
        let jpeg = Data(packet.dropFirst(8 + size))
        guard Self.validImage(jpeg) else { throw invalid }
        // Commit metadata only after validating the entire frame. Never retain old pixels.
        sequence += 1
        host = name
        vault = flags & 1 != 0
        card = flags & 2 != 0
        assignCard = flags & 4 != 0
        identity = flags & 8 != 0
        assignIdentity = flags & 16 != 0
        return PrivateFirefoxReply(jpeg: jpeg, host: host, vault: vault, card: card, status: status,
                                   assignCard: assignCard, identity: identity, assignIdentity: assignIdentity)
    }

    private static func validImage(_ data: Data) -> Bool {
        guard data.starts(with: [0xff, 0xd8, 0xff]), data.suffix(2).elementsEqual([0xff, 0xd9]) else { return false }
        #if canImport(ImageIO)
        // Preflight before UIKit allocates a bitmap, without caching decoded pixels.
        let options = [kCGImageSourceShouldCache: false] as CFDictionary
        guard let source = CGImageSourceCreateWithData(data as CFData, options),
              CGImageSourceGetType(source) as String? == "public.jpeg", CGImageSourceGetCount(source) == 1,
              CGImageSourceGetStatus(source) == .statusComplete,
              let props = CGImageSourceCopyPropertiesAtIndex(source, 0, options) as? [CFString: Any],
              props[kCGImagePropertyPixelWidth] as? Int == 800, props[kCGImagePropertyPixelHeight] as? Int == 1040,
              (props[kCGImagePropertyOrientation] as? Int ?? 1) == 1 else { return false }
        #endif
        return true
    }
}
