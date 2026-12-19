// One account-wide activity. Every visible row and the compact island are
// deep links by session ID. A window position is always presentation-only.
import ActivityKit
import JcodeLiveShared
import SwiftUI
import WidgetKit

@main
struct JcodeWidgets: WidgetBundle {
    var body: some Widget {
        if #available(iOS 16.2, *) { JcodeLiveActivity() }
    }
}

private let graphite = Color(red: 0.065, green: 0.077, blue: 0.105)
private let secondaryText = Color(red: 0.71, green: 0.75, blue: 0.82)
private let accent = Color(red: 0.49, green: 0.78, blue: 1)
private let idle = Color(red: 0.46, green: 0.87, blue: 0.71)

private func stateColor(_ state: String) -> Color {
    switch state {
    case "waiting": return Color(red: 1, green: 0.78, blue: 0.39)
    case "error": return Color(red: 1, green: 0.51, blue: 0.51)
    case "idle": return idle
    default: return accent
    }
}

private func link(_ id: String?) -> URL? {
    guard let id, !id.isEmpty else { return URL(string: "jcode://") }
    return URL(string: "jcode://session/\(id.addingPercentEncoding(withAllowedCharacters: .urlPathAllowed) ?? "")")
}

@available(iOS 16.2, *)
struct JcodeLiveActivity: Widget {
    var body: some WidgetConfiguration {
        ActivityConfiguration(for: JcodeAgentsAttributes.self) { ctx in
            LockScreenView(state: ctx.state.presented(stale: ctx.isStale))
                .activityBackgroundTint(graphite.opacity(0.96))
                .activitySystemActionForegroundColor(.white)
                .widgetURL(link(ctx.state.items.first?.id))
        } dynamicIsland: { ctx in
            let state = ctx.state.presented(stale: ctx.isStale)
            let color = stateColor(JcodeActivityText.top(state))
            return DynamicIsland {
                // Keep the area between the two wings clear for the sensors.
                DynamicIslandExpandedRegion(.leading) {
                    Text("Jcode").font(.subheadline.bold()).foregroundColor(.white).padding(.leading, 5)
                }
                DynamicIslandExpandedRegion(.trailing) {
                    IslandSummary(state: state).padding(.trailing, 5)
                }
                DynamicIslandExpandedRegion(.bottom) {
                    ActivityRows(state: state, island: true).padding(.horizontal, 4)
                }
            } compactLeading: {
                IslandMark(state: state, minimal: false)
            } compactTrailing: {
                HStack(spacing: 3) {
                    Text(state.compactLabel).foregroundColor(color)
                    if state.total > 1 {
                        Text("+\(state.total - 1)").foregroundColor(secondaryText).monospacedDigit()
                    }
                }
                .font(.system(size: 12, weight: .semibold)).lineLimit(1).minimumScaleFactor(0.8)
                .frame(maxWidth: 54).accessibilityElement(children: .ignore)
                .accessibilityLabel(JcodeActivityText.headline(state))
            } minimal: {
                IslandMark(state: state, minimal: true)
            }
            .keylineTint(color)
            .widgetURL(link(state.items.first?.id))
        }
    }
}

/// Fixed ruler: column 1 is always leftmost, row 1 is always on top. The
/// dim slots are guides, not a claim that another window occupies that cell.
@available(iOS 16.2, *)
private struct TileMark: View {
    let tile: JcodeAgentsAttributes.Position
    let color: Color
    let width: CGFloat

    var body: some View {
        let gap = width >= 30 ? 2.0 : 1.5
        VStack(spacing: gap) {
            ForEach(1...2, id: \.self) { row in
                HStack(spacing: gap) {
                    ForEach(1...4, id: \.self) { column in
                        let selected = row == tile.row && column == tile.column
                        RoundedRectangle(cornerRadius: gap, style: .continuous)
                            .fill(selected ? color : Color.white.opacity(0.21))
                            .frame(width: (width - 3 * gap) / 4, height: width * 0.30)
                    }
                }
            }
        }
        .environment(\.layoutDirection, .leftToRight)
    }
}

@available(iOS 16.2, *)
private struct Ring: View {
    let fraction: Double
    let color: Color
    let size: CGFloat
    var body: some View {
        ZStack {
            Circle().stroke(Color.white.opacity(0.22), lineWidth: 2)
            Circle().trim(from: 0, to: min(1, max(0, fraction)))
                .stroke(color, style: StrokeStyle(lineWidth: 2, lineCap: .round))
                .rotationEffect(.degrees(-90))
        }
        .frame(width: size - 2, height: size - 2).padding(1)
    }
}

@available(iOS 16.2, *)
private struct IslandMark: View {
    let state: JcodeAgentsAttributes.ContentState
    let minimal: Bool

    var body: some View {
        let top = JcodeActivityText.top(state)
        let color = stateColor(top)
        ZStack {
            if let tile = state.items.first?.tile, tile.fitsGrid {
                TileMark(tile: tile, color: color, width: 22)
            } else if let tile = state.items.first?.tile, tile.column < 100, tile.row < 100 {
                // Never wrap a distant window onto somebody else's square.
                VStack(spacing: 0) {
                    Text("C\(tile.column)")
                    Text("R\(tile.row)")
                }
                .font(.system(size: 9, weight: .bold).monospacedDigit()).foregroundColor(color)
            } else {
                if let progress = state.progress { Ring(fraction: progress, color: color, size: 23) }
                if minimal, let item = state.items.first {
                    Text(item.initials).font(.system(size: state.progress == nil ? 12 : 9, weight: .bold))
                        .foregroundColor(color).lineLimit(1).minimumScaleFactor(0.7)
                        .frame(width: state.progress == nil ? 23 : 17)
                } else {
                    Image(systemName: JcodeActivityText.symbol(top))
                        .font(.system(size: state.progress == nil ? 17 : 10, weight: .semibold))
                        .foregroundColor(color)
                }
            }
        }
        .frame(width: 24, height: 24)
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(state.items.first?.spoken ?? JcodeActivityText.headline(state))
    }
}

@available(iOS 16.2, *)
private struct IslandSummary: View {
    let state: JcodeAgentsAttributes.ContentState
    @Environment(\.dynamicTypeSize) private var type
    var body: some View {
        let hidden = state.hidden(showing: rowLimit(type))
        HStack(spacing: 5) {
            if let p = state.progress { Ring(fraction: p, color: accent, size: 14) }
            if hidden > 0 {
                Text("+\(hidden) more")
            } else if state.total > 1 {
                Text("\(state.total) agents")
            } else {
                let key = JcodeActivityText.top(state)
                Text(JcodeActivityText.label(key)).foregroundColor(stateColor(key))
            }
        }
        .font(.caption.bold()).foregroundColor(secondaryText).lineLimit(1).minimumScaleFactor(0.8)
        .accessibilityElement(children: .ignore).accessibilityLabel(JcodeActivityText.headline(state))
    }
}

@available(iOS 16.2, *)
private struct TimeLabel: View {
    let item: JcodeAgentsAttributes.Item
    var body: some View {
        if let start = item.sinceDate, start < Date.distantFuture {
            Text(timerInterval: start...Date.distantFuture, countsDown: false)
                .font(.caption.monospacedDigit()).foregroundColor(secondaryText)
                .multilineTextAlignment(.trailing).lineLimit(1).minimumScaleFactor(0.75)
                .frame(width: 60, alignment: .trailing)
        }
    }
}

@available(iOS 16.2, *)
private struct TaskProgress: View {
    let item: JcodeAgentsAttributes.Item
    let wide: Bool
    var body: some View {
        if let total = item.total, total > 0 {
            let done = max(0, min(total, item.done ?? 0))
            HStack(spacing: wide ? 10 : 5) {
                GeometryReader { g in
                    ZStack(alignment: .leading) {
                        Capsule().fill(Color.white.opacity(0.17))
                        Capsule().fill(stateColor(item.state))
                            .frame(width: g.size.width * CGFloat(done) / CGFloat(total))
                    }
                }
                .frame(width: wide ? nil : 37, height: wide ? 5 : 4)
                Text(wide ? "\(done)/\(total) tasks" : "\(done)/\(total)")
                    .font(.caption2.monospacedDigit().weight(.medium)).foregroundColor(.white)
                    .fixedSize(horizontal: true, vertical: false)
            }
            .accessibilityElement(children: .ignore).accessibilityLabel("\(done) of \(total) tasks completed")
        }
    }
}

@available(iOS 16.2, *)
private struct AgentRow: View {
    let item: JcodeAgentsAttributes.Item
    let solo: Bool
    let island: Bool
    let stacked: Bool

    var body: some View {
        let color = stateColor(item.state)
        let size: CGFloat = solo ? 44 : 32
        VStack(spacing: 10) {
            HStack(spacing: solo ? 12 : 9) {
                Group {
                    if let tile = item.tile, tile.fitsGrid {
                        TileMark(tile: tile, color: color, width: size)
                    } else {
                        Image(systemName: JcodeActivityText.symbol(item.state))
                            .font(.system(size: solo ? 22 : 15, weight: .semibold)).foregroundColor(color)
                            .frame(width: size, height: size)
                            .background(color.opacity(0.13), in: RoundedRectangle(cornerRadius: size * 0.31, style: .continuous))
                    }
                }
                .accessibilityHidden(true)
                VStack(alignment: .leading, spacing: solo ? 3 : 0) {
                    Text(item.name).font(solo ? .title3.bold() : .subheadline.weight(.semibold))
                        .foregroundColor(.white).lineLimit(1)
                    if solo {
                        Text(soloContext).font(.caption).foregroundColor(secondaryText).lineLimit(1)
                    } else if stacked {
                        Text(JcodeActivityText.label(item.state)).font(.caption.weight(.medium)).foregroundColor(color)
                        if !item.location.isEmpty {
                            Text(item.location).font(.caption).foregroundColor(secondaryText).lineLimit(1).minimumScaleFactor(0.8)
                        }
                    } else {
                        let location = item.location.isEmpty ? "" : "  ·  \(item.location)"
                        (Text(JcodeActivityText.label(item.state)).foregroundColor(color)
                            + Text(location).foregroundColor(secondaryText))
                            .font(.caption2.weight(.medium)).lineLimit(1).minimumScaleFactor(0.83)
                    }
                }
                .frame(maxWidth: .infinity, alignment: .leading)
                if !solo || island {
                    VStack(alignment: .trailing, spacing: 1) {
                        if !solo { TaskProgress(item: item, wide: false) }
                        TimeLabel(item: item)
                    }
                    .fixedSize(horizontal: true, vertical: false)
                }
            }
            if solo { TaskProgress(item: item, wide: true) }
        }
        .contentShape(Rectangle())
        .accessibilityElement(children: .ignore).accessibilityLabel(item.spoken)
    }

    private var soloContext: String {
        if let tile = item.tile {
            return [tile.caption, item.origin ?? ""].filter { !$0.isEmpty }.joined(separator: " · ")
        }
        // Waiting and error detail can contain private prompts or raw errors.
        let detail = item.state == "running" ? item.detail : ""
        let context = [item.origin ?? "", detail].filter { !$0.isEmpty && $0 != item.name }
        return context.isEmpty ? "Jcode" : context.joined(separator: " · ")
    }
}

@available(iOS 16.2, *)
private func rowLimit(_ type: DynamicTypeSize) -> Int {
    type.isAccessibilitySize ? 1 : (type > .large ? 2 : 3)
}

@available(iOS 16.2, *)
private struct ActivityRows: View {
    let state: JcodeAgentsAttributes.ContentState
    let island: Bool
    @Environment(\.dynamicTypeSize) private var type

    var body: some View {
        let limit = rowLimit(type)
        let hidden = state.hidden(showing: limit)
        let solo = state.total == 1
        VStack(alignment: .leading, spacing: island ? 3 : 6) {
            if !island { header(hidden: hidden) }
            ForEach(state.items.prefix(limit), id: \.id) { item in
                if let url = link(item.id) {
                    Link(destination: url) {
                        AgentRow(item: item, solo: solo, island: island, stacked: limit == 1)
                    }
                }
            }
        }
        .dynamicTypeSize(...DynamicTypeSize.xxLarge)
    }

    private func header(hidden: Int) -> some View {
        HStack(spacing: 7) {
            Text("Jcode").font(.subheadline.bold()).foregroundColor(.white)
            if state.total == 1, let item = state.items.first {
                Text(JcodeActivityText.label(item.state)).foregroundColor(stateColor(item.state))
                Spacer(minLength: 2)
                TimeLabel(item: item)
            } else {
                Text(hidden > 0 ? "\(state.total - hidden) of \(state.total) agents" : "\(state.total) agents")
                Spacer(minLength: 2)
                if let p = state.progress, let total = state.todosTotal {
                    Ring(fraction: p, color: accent, size: 14)
                    let count = "\(state.todosDone ?? 0)/\(total)"
                    ViewThatFits(in: .horizontal) {
                        Text("\(count) tasks").fixedSize()
                        Text(count).fixedSize()
                    }
                    .monospacedDigit().accessibilityLabel("\(count) tasks")
                }
            }
        }
        .font(.caption.weight(.medium)).foregroundColor(secondaryText)
        .lineLimit(1).minimumScaleFactor(0.8)
        .accessibilityElement(children: .combine)
    }
}

@available(iOS 16.2, *)
private struct LockScreenView: View {
    let state: JcodeAgentsAttributes.ContentState

    var body: some View {
        Group {
            if state.total == 0 {
                HStack(spacing: 10) {
                    Image(systemName: "checkmark.circle.fill").foregroundColor(idle)
                    Text("All agents idle").font(.subheadline.weight(.semibold)).foregroundColor(.white)
                    Spacer()
                    Text("Jcode").font(.caption.bold()).foregroundColor(secondaryText)
                }
                .padding(.vertical, 6)
            } else {
                ActivityRows(state: state, island: false)
            }
        }
        .padding(.horizontal, 16).padding(.vertical, 10)
    }
}
