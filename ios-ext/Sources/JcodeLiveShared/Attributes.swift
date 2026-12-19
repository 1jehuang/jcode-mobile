#if canImport(ActivityKit)
import ActivityKit
import Foundation

/// One account-wide Live Activity for all running agents (docs/PUSH.md,
/// "Many agents"). Shared by the app (JcodeBridge) and the widget (JcodeLive).
/// The Worker pushes ContentState as JSON, so keys and types must match
/// `jcode_mobile_core::agents::AgentsState` exactly. Times are Unix seconds.
@available(iOS 16.1, *)
public struct JcodeAgentsAttributes: ActivityAttributes {
    /// This is a locator, not a list of other windows. The four ordinals are
    /// the only compositor data carried in an activity.
    public struct Position: Codable, Hashable {
        public var output, workspace, column, row: Int

        public init(from decoder: Decoder) throws {
            // Optional position corruption must not break the whole activity.
            let c = try? decoder.container(keyedBy: CodingKeys.self)
            func ordinal(_ key: CodingKeys) -> Int {
                (try? c?.decode(Int.self, forKey: key)) ?? 0
            }
            output = ordinal(.output)
            workspace = ordinal(.workspace)
            column = ordinal(.column)
            row = ordinal(.row)
        }

        public var valid: Bool { [output, workspace, column, row].allSatisfy { (1...65535).contains($0) } }
        public var caption: String { "W\(workspace) D\(output) · C\(column) R\(row)" }
        public var spoken: String { "Workspace \(workspace), display \(output), column \(column), row \(row)" }
        // Never clamp or wrap a distant column into a false position.
        public var fitsGrid: Bool { valid && column <= 4 && row <= 2 }
    }

    public struct Item: Codable, Hashable {
        public var id: String
        public var title: String
        /// "running", "waiting" or "error".
        public var state: String
        public var detail: String
        /// Where it runs ("Cloud", "XPS 14"). Older hosts omit it.
        public var origin: String?
        public var position: Position?
        /// Unix seconds the current state began. Older hosts omit it.
        public var since: Int?
        /// Plan name (todo plan title). Older hosts omit it.
        public var plan: String?
        /// Todo progress: completed, in progress, total.
        public var done: Int?
        public var active: Int?
        public var total: Int?

        /// Use the same stable name as the notification, even as plans change.
        public var name: String {
            for value in [title, plan ?? ""] {
                let text = value.trimmingCharacters(in: .whitespacesAndNewlines)
                if !text.isEmpty { return text }
            }
            return "Jcode"
        }

        public var tile: Position? {
            guard let position, position.valid,
                  origin?.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() != "cloud" else { return nil }
            return position
        }

        public var location: String { tile?.caption ?? origin ?? "" }

        public var initials: String {
            let words = name.split(whereSeparator: { $0.isWhitespace })
            return words.count > 1 ? String(words.prefix(2).compactMap(\.first)).uppercased() : String(name.prefix(2)).uppercased()
        }

        public var spoken: String {
            var parts = [name, JcodeActivityText.label(state), origin ?? "", tile?.spoken ?? ""]
            if let total, total > 0 { parts.append("\(done ?? 0) of \(total) tasks completed") }
            return parts.filter { !$0.isEmpty }.joined(separator: ", ")
        }

        public var sinceDate: Date? {
            guard let since, since > 0 else { return nil }
            return Date(timeIntervalSince1970: TimeInterval(since))
        }
    }

    public struct ContentState: Codable, Hashable {
        public var running: Int
        public var waiting: Int
        public var errored: Int
        public var items: [Item]
        public var updatedAt: Int
        public var todosDone: Int?
        public var todosTotal: Int?
        public var more: Int?

        public var total: Int { running + waiting + errored }

        public func hidden(showing limit: Int) -> Int { max(0, total - min(limit, items.count)) }

        public var compactLabel: String {
            guard let item = items.first else { return "\(total)" }
            if let tile = item.tile { return "W\(tile.workspace) D\(tile.output)" }
            if total == 1 {
                if item.name.count <= 10 { return item.name }
                if let word = item.name.split(whereSeparator: { $0.isWhitespace }).first,
                   (3...7).contains(word.count) { return String(word) }
            }
            return item.initials
        }

        /// A stale activity can still open its chats, not locate their windows.
        public func presented(stale: Bool) -> Self {
            guard stale else { return self }
            var snapshot = self
            for i in snapshot.items.indices { snapshot.items[i].position = nil }
            return snapshot
        }

        /// ActivityKit has a combined attributes/content budget. The app can
        /// see six long Unicode titles via HTTP even when APNs sent fewer.
        public func forLocalActivity() -> Self {
            var snapshot = self
            let encoder = JSONEncoder()
            guard let data = try? encoder.encode(snapshot), data.count > 3800 else { return self }
            // Local tabs don't pass through the Worker's text limits. Retain
            // visible names before spending space on off-screen metadata.
            func shorten(_ text: String) -> String {
                // One grapheme can itself contain arbitrarily many scalars.
                String(text.prefix(80).unicodeScalars.prefix(160))
            }
            for i in snapshot.items.indices {
                let item = snapshot.items[i]
                snapshot.items[i].title = shorten(item.name)
                snapshot.items[i].plan = nil
                snapshot.items[i].detail = total == 1 ? shorten(item.detail) : ""
            }
            while snapshot.items.count > 1, let data = try? encoder.encode(snapshot), data.count > 3800 {
                snapshot.items.removeLast()
                snapshot.more = max(0, total - snapshot.items.count)
            }
            return snapshot
        }

        /// Overall todo fraction, 0...1, or nil when no agent has todos.
        public var progress: Double? {
            guard let t = todosTotal, t > 0 else { return nil }
            return min(1, Double(todosDone ?? 0) / Double(t))
        }
    }

    public var title: String

    public init(title: String) {
        self.title = title
    }
}

public enum JcodeActivityText {
    public static func label(_ state: String) -> String {
        switch state {
        case "running": return "Running"
        case "waiting": return "Needs input"
        case "error": return "Failed"
        default: return "Idle"
        }
    }

    public static func symbol(_ state: String) -> String {
        switch state {
        case "running": return "waveform"
        case "waiting": return "questionmark.bubble.fill"
        case "error": return "exclamationmark.triangle.fill"
        default: return "checkmark.circle"
        }
    }

    /// Most urgent state present, for the compact island icon.
    @available(iOS 16.1, *)
    public static func top(_ s: JcodeAgentsAttributes.ContentState) -> String {
        if s.waiting > 0 { return "waiting" }
        if s.errored > 0 { return "error" }
        if s.running > 0 { return "running" }
        return "idle"
    }

    @available(iOS 16.1, *)
    public static func headline(_ s: JcodeAgentsAttributes.ContentState) -> String {
        var parts: [String] = []
        if s.waiting > 0 { parts.append("\(s.waiting) need\(s.waiting == 1 ? "s" : "") input") }
        if s.errored > 0 { parts.append("\(s.errored) failed") }
        if s.running > 0 { parts.append("\(s.running) running") }
        return parts.isEmpty ? "All agents idle" : parts.joined(separator: ", ")
    }
}
#endif
