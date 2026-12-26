import Foundation

/// Only an absent suggestion can open the trusted settings flow. Never turn a
/// decoding or validation failure into permission to pair another computer.
enum PrivateFirefoxEntry: Equatable, Sendable {
    case settings, request(String), product(PrivateFirefoxProduct)

    init?(_ name: UnsafePointer<CChar>?) {
        guard let name else { self = .settings; return }
        let count = strnlen(name, 121)
        guard count <= 120,
              let target = String(bytes: UnsafeRawBufferPointer(start: name, count: count), encoding: .ascii) else { return nil }
        if let item = PrivateFirefoxProduct(target) { self = .product(item) }
        else if privateFirefoxHost(target) { self = .request(target) }
        else { return nil }
    }
}

/// Navigation is a launch choice at sequence zero, never a later keystroke in
/// a form. The suggested host can only come from this authenticated entry.
enum PrivateFirefoxLaunch {
    case idle, authenticated(PrivateFirefoxEntry), started

    mutating func take(openSuggestion: Bool) -> PrivateFirefoxCommand? {
        guard case .authenticated(let entry) = self else { return nil }
        if openSuggestion {
            if case .product(let item) = entry, !item.isDemo {
                self = .started
                return .listing(item)
            }
            guard case .request(let host) = entry else { return nil }
            self = .started
            return .navigate(host)
        }
        self = .started
        return .frame
    }

    mutating func takeDemo() -> PrivateFirefoxProduct? {
        guard case .authenticated(.product(let item)) = self, item.isDemo else { return nil }
        self = .started
        return item
    }
}

struct PrivateFirefoxPixel: Equatable {
    static let size = CGSize(width: 800, height: 1040)
    let x, y: Int

    // The gesture is measured in image coordinates, not the scroll view. Never
    // clamp taps in a letterbox margin onto a control at the edge of the page.
    init?(_ point: CGPoint, in size: CGSize) {
        guard size.width.isFinite, size.height.isFinite,
              point.x >= 0, point.y >= 0, point.x < size.width, point.y < size.height else { return nil }
        x = Int(min(799, point.x * Self.size.width / size.width))
        y = Int(min(1039, point.y * Self.size.height / size.height))
    }

    static func scrollSteps(_ drag: CGPoint) -> Int? {
        guard drag.y.isFinite, abs(drag.y) >= 16, abs(drag.y) > abs(drag.x) else { return nil }
        let steps = Int(min(8, max(1, (abs(drag.y) / 44).rounded())))
        return drag.y < 0 ? steps : -steps
    }
}

extension PrivateFirefoxReply {
    enum ShortcutAction: Equatable { case fill(String), assign }

    var cardAction: ShortcutAction? { action(enabled: card, setup: assignCard) }
    var identityAction: ShortcutAction? { action(enabled: identity, setup: assignIdentity) }

    private func action(enabled: Bool, setup: Bool) -> ShortcutAction? {
        if let host, privateFirefoxHost(host), enabled, !assignCard, !assignIdentity { return .fill(host) }
        if host == nil, setup, !vault, !card, !identity { return .assign }
        return nil
    }
}

/// The local privacy cutoff does not depend on a network callback, a timer
/// tick landing between gestures, or whether Firefox is still responding.
struct PrivateFirefoxLease {
    private let absolute: TimeInterval
    private(set) var deadline: TimeInterval
    private var nextPoll: TimeInterval

    init(started: TimeInterval) {
        absolute = started + 15 * 60
        deadline = started + 120
        nextPoll = started
    }

    func mayPoll(at now: TimeInterval) -> Bool { now >= nextPoll && now < deadline }

    mutating func received(_ command: PrivateFirefoxCommand, status: PrivateFirefoxStatus,
                           requested: TimeInterval, at now: TimeInterval) {
        guard requested <= now, now < deadline else { return }
        // Give the user a real tap interval after a response, even if the
        // network takes almost exactly a multiple of the timer period.
        nextPoll = now + 0.25
        guard status == .ready || status == .sent else { return }
        switch command {
        case .frame, .navigate, .listing, .close: break
        default: deadline = min(absolute, requested + 120)
        }
    }
}

/// At most one deliberate action can wait for a read. A changed frame, a
/// timeout, an interruption or an already issued action invalidates the touch.
struct PrivateFirefoxFrameGate {
    enum Decision { case send, wait, reject }
    private var visibleSince: TimeInterval?
    private var refreshedAt: TimeInterval = 0
    private(set) var focus: UInt = 0
    private(set) var frame: PrivateFirefoxReply?
    private(set) var pending: PrivateFirefoxCommand?
    private(set) var pinned: PrivateFirefoxCommand?

    mutating func invalidate() {
        visibleSince = nil
        pending = nil
    }

    mutating func loseFocus() {
        focus &+= 1
        invalidate()
        // Face ID can temporarily suspend interaction. The in-flight shortcut
        // command owns its frame until its reply or full teardown.
        if pinned == nil { frame = nil }
    }

    /// A response to a request started *before* interruption cannot unshield
    /// the browser, even if it arrives after the window becomes key again.
    mutating func verifyFocus(_ requestFocus: UInt, active: Bool) -> Bool {
        guard active, requestFocus == focus else {
            frame = nil
            pinned = nil
            invalidate()
            return false
        }
        return true
    }

    private func fresh(_ now: TimeInterval) -> Bool {
        visibleSince != nil && (0...1.5).contains(now - refreshedAt)
    }

    func changedTarget(_ next: PrivateFirefoxReply) -> Bool {
        next.status == .stale || next.host != frame?.host || next.card != frame?.card ||
            next.assignCard != frame?.assignCard || next.vault != frame?.vault ||
            next.identity != frame?.identity || next.assignIdentity != frame?.assignIdentity
    }

    mutating func display(_ next: PrivateFirefoxReply, at now: TimeInterval) -> PrivateFirefoxCommand? {
        pinned = nil
        let same = next.status == .ready && !changedTarget(next) && next.jpeg == frame?.jpeg
        frame = next
        if !same || !fresh(now) {
            invalidate()
            // Allow a display pass before accepting a touch on new pixels.
            visibleSince = now + 1.0 / 30
        } else if let pending {
            invalidate()
            return pending
        }
        refreshedAt = now
        return nil
    }

    private func acceptsTouch(_ began: TimeInterval, at now: TimeInterval) -> Bool {
        guard let visibleSince, began >= visibleSince, began <= now else { return false }
        return fresh(now) && pending == nil && pinned == nil
    }

    mutating func accept(_ input: PrivateFirefoxCommand, began: TimeInterval,
                         polling: Bool, at now: TimeInterval) -> Decision {
        guard acceptsTouch(began, at: now), let frame else { return .reject }
        switch input {
        case .frame, .close, .card, .identity, .navigate, .listing: return .reject
        case .vault where !frame.vault: return .reject
        default: break
        }
        if polling { pending = input; return .wait }
        invalidate()
        return .send
    }

    // Each explicit shortcut action goes straight to device biometrics.
    // Never queue or rebase it. Even identical pixels have a new wire sequence.
    mutating func pin(_ command: PrivateFirefoxCommand, began: TimeInterval, polling: Bool, at now: TimeInterval) -> PrivateFirefoxCommand? {
        guard !polling, began > refreshedAt, acceptsTouch(began, at: now),
              let frame else { return nil }
        switch command {
        case .card where frame.cardAction != nil, .identity where frame.identityAction != nil: break
        default: return nil
        }
        pinned = command
        invalidate()
        return command
    }
}

/// The local keyboard accepts one printable ASCII keystroke at a time. In
/// particular neither pasted strings nor Return become input to the browser.
struct PrivateFirefoxDraft {
    private var value = ""
    var count: Int { value.utf8.count }

    mutating func append(_ key: String) -> Bool {
        guard key.utf8.count == 1, let byte = key.utf8.first,
              (32...126).contains(byte), count < 128 else { return false }
        value.append(key)
        return true
    }

    mutating func delete() { _ = value.popLast() }
    mutating func clear() { value = "" }
    var text: String? { value.isEmpty ? nil : value }
}

#if canImport(UIKit)
import UIKit

final class PrivateFirefoxViewport: UIScrollView, UIScrollViewDelegate, UIGestureRecognizerDelegate {
    var send: ((PrivateFirefoxCommand, TimeInterval) -> Void)?
    private let picture = UIImageView(frame: CGRect(origin: .zero, size: PrivateFirefoxPixel.size))
    private lazy var swipe = UIPanGestureRecognizer(target: self, action: #selector(drag(_:)))
    private var viewport = CGSize.zero
    private var anchor: PrivateFirefoxPixel?
    private var began: TimeInterval = 0

    override init(frame: CGRect) {
        super.init(frame: frame)
        delegate = self
        backgroundColor = .black
        scrollsToTop = false
        contentInsetAdjustmentBehavior = .never
        bouncesZoom = false
        bounces = false
        picture.isUserInteractionEnabled = true
        picture.accessibilityIgnoresInvertColors = true
        addSubview(picture)
        contentSize = picture.bounds.size
        let tap = UITapGestureRecognizer(target: self, action: #selector(click(_:)))
        tap.delegate = self
        swipe.maximumNumberOfTouches = 1
        swipe.delegate = self
        picture.addGestureRecognizer(tap)
        picture.addGestureRecognizer(swipe)
        panGestureRecognizer.require(toFail: swipe)
        tap.require(toFail: swipe)
    }

    required init?(coder: NSCoder) { nil }

    var image: UIImage? {
        get { picture.image }
        set { picture.image = newValue }
    }

    override func layoutSubviews() {
        super.layoutSubviews()
        guard bounds.size != viewport, bounds.width > 0, bounds.height > 0 else { return }
        // A keyboard resize or rotation invalidates the original touch location.
        anchor = nil
        let magnified = zoomScale > minimumZoomScale + 0.001
        let oldScale = zoomScale
        viewport = bounds.size
        let fit = min(bounds.width / picture.bounds.width, bounds.height / picture.bounds.height)
        maximumZoomScale = max(1, fit * 5)
        minimumZoomScale = fit
        zoomScale = magnified ? max(fit, min(maximumZoomScale, oldScale)) : fit
        centerImage()
    }

    func viewForZooming(in scrollView: UIScrollView) -> UIView? { picture }
    func scrollViewDidZoom(_ scrollView: UIScrollView) { centerImage() }

    private func centerImage() {
        picture.center = CGPoint(x: max(bounds.width, picture.frame.width) / 2,
                                 y: max(bounds.height, picture.frame.height) / 2)
    }

    func gestureRecognizer(_ gestureRecognizer: UIGestureRecognizer, shouldReceive touch: UITouch) -> Bool {
        // At fit, vertical swipes scroll Firefox. Once magnified, one-finger
        // pans inspect the local image and the arrow buttons still scroll Firefox.
        guard !isDecelerating, !isZooming, !isDragging,
              gestureRecognizer !== swipe || zoomScale <= minimumZoomScale + 0.001 else { return false }
        began = touch.timestamp
        anchor = PrivateFirefoxPixel(touch.location(in: picture), in: picture.bounds.size)
        return anchor != nil
    }

    @objc private func click(_ gesture: UITapGestureRecognizer) {
        guard anchor != nil, !isZooming, !isDecelerating,
              let p = PrivateFirefoxPixel(gesture.location(in: picture), in: picture.bounds.size) else { return }
        send?(.tap(x: p.x, y: p.y), began)
    }

    @objc private func drag(_ gesture: UIPanGestureRecognizer) {
        guard gesture.state == .ended, let anchor, !isZooming,
              let steps = PrivateFirefoxPixel.scrollSteps(gesture.translation(in: self)) else { return }
        send?(.scroll(x: anchor.x, y: anchor.y, steps: steps), began)
    }

    func scroll(_ steps: Int, began: TimeInterval) {
        let point = picture.convert(CGPoint(x: bounds.midX, y: bounds.midY), from: self)
        guard let p = PrivateFirefoxPixel(point, in: picture.bounds.size) else { return }
        send?(.scroll(x: p.x, y: p.y, steps: steps), began)
    }
}

/// Not a chat text field or a paste target. The keyboard sees a secure input
/// with no surrounding document. Only the explicit Insert button takes text.
final class PrivateFirefoxKeyboard: UIControl, UIKeyInput {
    private let label = UILabel()
    private var draft = PrivateFirefoxDraft()
    var changed: ((Bool) -> Void)?
    var rejected: (() -> Void)?
    var isSecureTextEntry = true
    var keyboardType: UIKeyboardType = .asciiCapable
    var returnKeyType: UIReturnKeyType = .done
    var autocapitalizationType: UITextAutocapitalizationType = .none
    var autocorrectionType: UITextAutocorrectionType = .no
    var spellCheckingType: UITextSpellCheckingType = .no
    var smartQuotesType: UITextSmartQuotesType = .no
    var smartDashesType: UITextSmartDashesType = .no
    var smartInsertDeleteType: UITextSmartInsertDeleteType = .no
    @available(iOS 17.0, *) var inlinePredictionType: UITextInlinePredictionType { get { .no } set {} }

    override init(frame: CGRect) {
        super.init(frame: frame)
        backgroundColor = .tertiarySystemFill
        layer.cornerRadius = 10
        isAccessibilityElement = true
        accessibilityLabel = "Private keyboard"
        accessibilityHint = "Type up to 128 printable ASCII characters. Tap Insert to type in Firefox."
        accessibilityTraits = .button
        label.font = .monospacedSystemFont(ofSize: 14, weight: .medium)
        label.textAlignment = .center
        label.adjustsFontSizeToFitWidth = true
        addSubview(label)
        inputAssistantItem.leadingBarButtonGroups = []
        inputAssistantItem.trailingBarButtonGroups = []
        addAction(UIAction { [weak self] _ in self?.becomeFirstResponder() }, for: .primaryActionTriggered)
        refresh()
    }

    required init?(coder: NSCoder) { nil }
    override func layoutSubviews() { super.layoutSubviews(); label.frame = bounds }
    override var canBecomeFirstResponder: Bool { window?.isKeyWindow == true && !isHidden }
    override func canPerformAction(_ action: Selector, withSender sender: Any?) -> Bool { false }
    override func paste(_ sender: Any?) {}
    var hasText: Bool { draft.count > 0 }

    func insertText(_ text: String) {
        guard isFirstResponder else { return }
        if text == "\n" || text == "\r" { resignFirstResponder(); return }
        if draft.append(text) { refresh() }
        else { rejected?() }
    }

    func deleteBackward() { draft.delete(); refresh() }
    var text: String? { draft.text }
    func clear() { resignFirstResponder(); draft.clear(); refresh() }

    private func refresh() {
        label.text = hasText ? "•••  \(draft.count)/128" : "ASCII  0/128"
        accessibilityValue = "\(draft.count) characters"
        changed?(hasText)
    }
}
#endif

/// The review is generated exclusively from the validated launch argument.
/// No part of the browser response crosses back into chat.
struct PrivateFirefoxHandoff: Sendable {
    enum Step: Int32 { case close, resume, down, up }
    let ticket: UInt64
    let host: String
    let message: String
    private let expected: PrivateFirefoxCommand
    private(set) var opened = false

    init?(_ entry: PrivateFirefoxEntry, ticket: UInt64) {
        guard ticket != 0 else { return nil }
        let target: String
        switch entry {
        case .request(let name) where privateFirefoxHost(name): host = name; target = name; expected = .navigate(name)
        case .product(let product) where !product.isDemo: host = product.host; target = product.path; expected = .listing(product)
        default: return nil
        }
        self.ticket = ticket
        message = "Continue the task from \(target). My private Firefox tab stays open. You can suggest a step with jcode-private://step/resume, jcode-private://step/down or jcode-private://step/up as a Markdown link. No order or account action is authorized."
    }

    mutating func launched(_ command: PrivateFirefoxCommand) {
        opened = command == expected
    }

    func matches(_ frame: PrivateFirefoxReply?) -> Bool {
        opened && frame?.status == .ready && frame?.host == host
    }

    func scroll(_ step: Step, on frame: PrivateFirefoxReply) -> PrivateFirefoxCommand? {
        // The helper advertises these bits only for a sole browser with
        // document focus. Host alone cannot exclude a popup or focused field.
        // Use them as evidence only, never as permission for a shortcut.
        guard matches(frame), frame.vault || frame.card || frame.identity,
              !frame.assignCard, !frame.assignIdentity, step == .up || step == .down else { return nil }
        return .scroll(x: 400, y: 520, steps: step == .down ? 3 : -3)
    }
}
