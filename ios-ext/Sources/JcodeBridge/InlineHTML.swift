// Rust marks live documents as connected. Keep older payloads and snapshots
// offline. Resource loading never allows navigation or native privileges.
import Foundation

struct PreviewSource: Decodable {
    let title: String
    let document: String
    private let web: Bool?

    func policy(snapshot: Bool = false) -> HTMLPolicy {
        if snapshot { return .snapshot }
        return web == true ? .web : .offline
    }
}

enum HTMLPolicy {
    case snapshot, offline, web

    var interactive: Bool { self != .snapshot }

    // No popup targets or replacement of the original trusted document.
    // Resources may use HTTPS, but frames must always stay local.
    static func allowsNavigation(_ url: String?, mainFrame: Bool?, committed: Bool) -> Bool {
        guard let mainFrame else { return false }
        if mainFrame { return !committed && url == "about:blank" }
        return url == "about:blank" || url == "about:srcdoc"
    }

    // In addition to the inherited CSP, deny these schemes in WebKit itself.
    // Its content filter regex language does not support disjunction.
    var rules: String {
        let network = self == .web ? ["^http:", "^ws:"] : ["^https?:", "^wss?:"]
        let blocked = network + ["^ftp:", "^file:", "^content:"]
        return "[" + blocked.map {
            #"{"trigger":{"url-filter":"\#($0)"},"action":{"type":"block"}}"#
        }.joined(separator: ",") + "]"
    }
}

// WKScriptMessageHandlerWithReply is visible to all frames. A child message
// must neither spend a tap nor reach the decoder, even during a valid gesture.
struct HTMLActivation {
    private var interval: ClosedRange<DispatchTime>?

    mutating func begin(at time: DispatchTime = .now()) {
        interval = time...(time + .milliseconds(1500))
    }

    mutating func consume(mainFrame: Bool, at time: DispatchTime = .now()) -> Bool {
        guard mainFrame, let interval else { return false }
        self.interval = nil
        return interval.contains(time)
    }
}

public typealias HTMLDraft = @convention(c) (UnsafePointer<UInt8>?, Int) -> Int32

enum HTMLAction: Equatable {
    case openURL(URL), share(String), copyToClipboard(String), sendPrompt(String)

    private struct Request: Decodable {
        let id: Int32
        let action: String
        let value: String
    }

    init?(_ body: Any) {
        guard let text = body as? String, text.utf8.count <= 32 * 1024,
              let request = try? JSONDecoder().decode(Request.self, from: Data(text.utf8)),
              request.id > 0, request.value.utf8.count <= 4096,
              !request.value.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else { return nil }
        switch request.action {
        case "openURL":
            guard let url = Self.browserURL(request.value) else { return nil }
            self = .openURL(url)
        case "share": self = .share(request.value)
        case "copyToClipboard": self = .copyToClipboard(request.value)
        case "sendPrompt": self = .sendPrompt(request.value)
        default: return nil
        }
    }

    // Rust copies the bytes during this call. Only a queued, unsent draft
    // counts as success, not a missing callback or a rejected request.
    func queueDraft(using callback: HTMLDraft?) -> Bool {
        guard case .sendPrompt(let value) = self, let callback else { return false }
        return Array(value.utf8).withUnsafeBufferPointer { callback($0.baseAddress, $0.count) == 1 }
    }

    private static func browserURL(_ value: String) -> URL? {
        // Foundation may silently escape bad input. Check before parsing and
        // reject ambiguous authorities that a browser could interpret differently.
        guard value.rangeOfCharacter(from: .whitespacesAndNewlines) == nil,
              let decoded = value.removingPercentEncoding, !decoded.contains("\\"),
              decoded.rangeOfCharacter(from: .controlCharacters) == nil,
              let parts = URLComponents(string: value), let scheme = parts.scheme?.lowercased(),
              scheme == "http" || scheme == "https", parts.user == nil, parts.password == nil,
              parts.rangeOfPort == nil || (1...65535).contains(parts.port ?? 0),
              let url = parts.url, let host = url.host, !host.isEmpty else { return nil }
        let authority = value.dropFirst(scheme.count + 3).prefix { !"/?#".contains($0) }
        guard !authority.isEmpty, !authority.hasSuffix(":"), !authority.contains("%") else { return nil }
        if authority.hasPrefix("[") {
            var address = in6_addr()
            return inet_pton(AF_INET6, host.trimmingCharacters(in: CharacterSet(charactersIn: "[]")), &address) == 1 ? url : nil
        }
        let name = host.hasSuffix(".") ? host.dropLast() : host[...]
        let labels = name.split(separator: ".", omittingEmptySubsequences: false)
        guard name.utf8.count <= 253, labels.allSatisfy({ label in
            (1...63).contains(label.utf8.count) && label.first != "-" && label.last != "-" &&
            label.allSatisfy { $0.isASCII && ($0.isLetter || $0.isNumber || $0 == "-") }
        }) else { return nil }
        if labels.last?.allSatisfy(\.isNumber) == true {
            var address = in_addr()
            guard inet_pton(AF_INET, String(name), &address) == 1 else { return nil }
        }
        return url
    }
}

// Wire format and layout math are also exercised by the host-side Swift tests.
struct HTMLSurfaceItem: Decodable {
    let id: UInt64
    private(set) var source: PreviewSource?
    private let frame: [CGFloat]
    private let clip: [CGFloat]

    static func decode(_ bytes: UnsafePointer<UInt8>?, _ length: Int) -> [Self]? {
        guard let bytes, (1...10_500_000).contains(length),
              let items = try? JSONDecoder().decode([Self].self, from: Data(bytes: bytes, count: length)),
              items.count <= 4, items.allSatisfy({ $0.id != 0 }), Set(items.map(\.id)).count == items.count
        else { return nil }
        return items
    }

    private var rectangles: (body: CGRect, crop: CGRect)? {
        func rect(_ values: [CGFloat]) -> CGRect? {
            guard values.count == 4, values.allSatisfy({ abs($0) <= 65_535 }),
                  values[2] > 0, values[3] > 0 else { return nil }
            return CGRect(x: values[0], y: values[1], width: values[2], height: values[3])
        }
        guard let body = rect(frame), let crop = rect(clip) else { return nil }
        return (body, crop)
    }

    // Rust sends source exactly once per mount. A move can arrive before the
    // first visible layout, while inactive, or during rule compilation.
    func updating(_ previous: Self?) -> Self? {
        guard rectangles != nil else { return nil }
        if let source { return source.document.isEmpty ? nil : self }
        guard let previous, previous.id == id else { return nil }
        var next = self
        next.source = previous.source
        return next
    }

    mutating func takeSource() -> PreviewSource? {
        defer { source = nil }
        return source
    }

    // Both rectangles are absolute window points. Only the outer crop changes
    // as a card crosses a chat edge, not the browser's layout viewport.
    func layout(in window: CGRect?) -> (body: CGRect, visible: CGRect)? {
        guard let window, let (body, crop) = rectangles else { return nil }
        let visible = body.intersection(crop).intersection(window)
        guard !visible.isEmpty else { return nil }
        return (body, visible)
    }

    // Only the trusted outer document can set this title. No arbitrary title,
    // metadata or other page text is exposed to the application.
    static func measurement(_ title: String?) -> CGSize? {
        guard let title, title.utf8.count <= 19 else { return nil }
        let parts = title.split(separator: ":", omittingEmptySubsequences: false)
        guard parts.count == 3, parts[0] == "jc-size",
              let width = UInt16(parts[1]), let height = UInt16(parts[2]), width > 0, height > 0,
              title == "jc-size:\(width):\(height)" else { return nil }
        return CGSize(width: Int(width), height: Int(height))
    }

    // Test direction at pan start only. A small tolerance covers subpixel
    // rounding where CSS pixels meet the native scroll view's point bounds.
    static func pansChat(_ delta: CGPoint, offset: CGFloat, overflow: CGFloat) -> Bool {
        guard abs(delta.y) > abs(delta.x) else { return false }
        return overflow <= 0.5 || (delta.y > 0 ? offset <= 0.5 : offset >= overflow - 0.5)
    }
}

// GPUI paints on the main thread and presents Metal in the same display-link
// callback. Posting moves to the next main-queue turn can miss that frame.
// Serialize decode and enqueue (including off-main callers), then apply on
// main without holding the lock across UIKit or a callback into Rust.
final class HTMLSurfaceUpdates: @unchecked Sendable {
    private let lock = NSLock()
    private var pending: [@MainActor @Sendable () -> Void] = []
    @MainActor private var applying = false

    func submit(_ bytes: UnsafePointer<UInt8>?, _ length: Int,
                _ apply: @escaping @MainActor @Sendable ([HTMLSurfaceItem]) -> Void) -> Int32 {
        let valid = lock.withLock {
            let items = HTMLSurfaceItem.decode(bytes, length)
            pending.append { apply(items ?? []) }
            return items != nil
        }
        if Thread.isMainThread {
            MainActor.assumeIsolated { drain() }
        } else {
            DispatchQueue.main.async { self.drain() }
        }
        return valid ? 1 : 0
    }

    @MainActor private func drain() {
        guard !applying else { return }
        applying = true
        defer { applying = false }
        while true {
            let batch = lock.withLock {
                defer { pending = [] }
                return pending
            }
            if batch.isEmpty { return }
            for update in batch { update() }
        }
    }
}

#if canImport(UIKit) && canImport(WebKit)
import UIKit
import WebKit

public typealias HTMLFrame = @convention(c) (UInt64, UnsafePointer<UInt8>?, Int) -> Void
public typealias HTMLSurfaceEvent = @Sendable @convention(c) (UInt64, Int32, Float, Float) -> Void

@_cdecl("jcode_inline_html_v1")
public func jcodeInlineHTML(_ id: UInt64, _ bytes: UnsafePointer<UInt8>?, _ length: Int,
                            _ result: @escaping HTMLFrame) -> Int32 {
    guard let bytes, length > 0, length <= 2_500_000,
          let source = try? JSONDecoder().decode(PreviewSource.self, from: Data(bytes: bytes, count: length))
    else { return 0 }
    DispatchQueue.main.async { HTMLReader.start(id, source, result) }
    return 1
}

private let surfaceUpdates = HTMLSurfaceUpdates()

@_cdecl("jcode_inline_surfaces_v1")
public func jcodeInlineSurfaces(_ bytes: UnsafePointer<UInt8>?, _ length: Int,
                                _ event: @escaping HTMLSurfaceEvent) -> Int32 {
    surfaceUpdates.submit(bytes, length) { items in
        UIView.performWithoutAnimation { LiveHTML.apply(items, event) }
    }
}

@MainActor private func previewWindow() -> UIWindow? {
    UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }
        .filter { $0.activationState == .foregroundActive }.flatMap { $0.windows }
        // Never remount an untrusted chat preview in the private browser window.
        .first(where: { $0.isKeyWindow && $0.windowLevel == .normal })
}

@MainActor
private final class PreviewWebView: WKWebView, WKNavigationDelegate {
    private static var rules: [String: WKContentRuleList] = [:]
    private static var waiting: [String: [(WKContentRuleList?) -> Void]] = [:]
    private let policy: HTMLPolicy
    private let panels: PreviewPanels
    private let navigation: (Bool) -> Void
    private var awaitingTouch: Bool
    private var committed = false
    private var actions: HTMLActions?

    static func withRules(_ policy: HTMLPolicy, _ ready: @escaping (WKContentRuleList?) -> Void) {
        // Network-enabled cards and offline snapshots may start simultaneously.
        let key = policy == .web ? "JcodeWebPreviewV1" : "JcodeOfflinePreviewV1"
        if let cached = rules[key] { ready(cached); return }
        waiting[key, default: []].append(ready)
        guard waiting[key]?.count == 1 else { return }
        WKContentRuleListStore.default().compileContentRuleList(forIdentifier: key,
            encodedContentRuleList: policy.rules) { rules, _ in
                Self.rules[key] = rules
                let callbacks = Self.waiting.removeValue(forKey: key) ?? []
                for callback in callbacks { callback(rules) }
            }
    }

    init(frame: CGRect, rules: WKContentRuleList, policy: HTMLPolicy, inline: Bool = false,
         onDraft: @escaping () -> Void = {}, navigation: @escaping (Bool) -> Void) {
        self.policy = policy
        self.panels = policy.interactive ? PreviewPanels() : SnapshotPanels()
        self.awaitingTouch = inline || !policy.interactive
        self.navigation = navigation
        let config = WKWebViewConfiguration()
        config.websiteDataStore = .nonPersistent()
        config.userContentController = WKUserContentController()
        config.userContentController.add(rules)
        config.preferences.javaScriptCanOpenWindowsAutomatically = false
        config.mediaTypesRequiringUserActionForPlayback = .all
        config.allowsInlineMediaPlayback = policy.interactive
        config.allowsAirPlayForMediaPlayback = false
        config.allowsPictureInPictureMediaPlayback = false
        // Mask WebKit's page-world handler in children as a courtesy. The
        // authoritative frame check is native, independent of this script.
        config.userContentController.addUserScript(WKUserScript(source: """
            for (const k of ['RTCPeerConnection','webkitRTCPeerConnection','WebTransport']) {
                try { Object.defineProperty(window,k,{value:undefined,configurable:false}); } catch {}
            }
            if (window !== top) { try { Object.defineProperty(window,'webkit',{value:undefined,configurable:false}); } catch {} }
            """, injectionTime: .atDocumentStart, forMainFrameOnly: false))
        super.init(frame: frame, configuration: config)
        navigationDelegate = self
        uiDelegate = panels
        isUserInteractionEnabled = policy.interactive
        if policy.interactive { actions = HTMLActions(browser: self, onDraft: onDraft) }
        allowsLinkPreview = false
        allowsBackForwardNavigationGestures = false
        scrollView.contentInsetAdjustmentBehavior = .never
    }
    required init?(coder: NSCoder) { nil }

    // An inline document must not claim the composer's keyboard while loading.
    // Unlock before WebKit handles the first actual touch, not on a second tap.
    override var canBecomeFirstResponder: Bool { !awaitingTouch && super.canBecomeFirstResponder }
    override func becomeFirstResponder() -> Bool { !awaitingTouch && super.becomeFirstResponder() }
    override func hitTest(_ point: CGPoint, with event: UIEvent?) -> UIView? {
        let hit = super.hitTest(point, with: event)
        if hit != nil && event?.type == .touches { awaitingTouch = false }
        return hit
    }

    // Assistive activation can arrive without a touch. Preserve WebKit's own
    // accessibility tree and default action. Focus alone is not activation.
    override func accessibilityActivate() -> Bool {
        guard policy.interactive, isUserInteractionEnabled, window?.isKeyWindow == true else { return false }
        let wasAwaitingTouch = awaitingTouch
        awaitingTouch = false
        guard super.accessibilityActivate() else { awaitingTouch = wasAwaitingTouch; return false }
        actions?.beginActivation()
        return true
    }

    func suspendInput() {
        actions?.cancelActivation()
        awaitingTouch = true
        endEditing(true)
    }

    func deactivate() {
        actions?.detach()
        actions = nil
        isUserInteractionEnabled = false
        stopLoading()
    }

    func detach() {
        navigationDelegate = nil
        uiDelegate = nil
        deactivate()
        removeFromSuperview()
    }

    func webView(_ webView: WKWebView, decidePolicyFor action: WKNavigationAction,
                 decisionHandler: @escaping @MainActor (WKNavigationActionPolicy) -> Void) {
        // Links and window.open go through the activated action, not here.
        let local = HTMLPolicy.allowsNavigation(action.request.url?.absoluteString,
            mainFrame: action.targetFrame?.isMainFrame, committed: committed)
        decisionHandler(local && action.navigationType == .other ? .allow : .cancel)
    }
    func webView(_ webView: WKWebView, didCommit navigation: WKNavigation!) {
        committed = true
        // A slow script, image or streaming request must not keep the reader's
        // placeholder up or trigger the card watchdog. Size still follows title.
        if policy == .web { self.navigation(true) }
    }
    func webView(_ webView: WKWebView, didFinish navigation: WKNavigation!) {
        if policy != .web { self.navigation(true) }
    }
    func webView(_ webView: WKWebView, didFail navigation: WKNavigation!, withError error: Error) { self.navigation(false) }
    func webView(_ webView: WKWebView, didFailProvisionalNavigation navigation: WKNavigation!, withError error: Error) { self.navigation(false) }
    func webViewWebContentProcessDidTerminate(_ webView: WKWebView) { navigation(false) }
}

// On iOS, leaving runOpenPanel unimplemented gives a real file input Safari's
// own user-activated picker. No JS file bridge or direct filesystem access.
@MainActor
private class PreviewPanels: NSObject, WKUIDelegate {
    func webView(_ webView: WKWebView, requestMediaCapturePermissionFor origin: WKSecurityOrigin,
                 initiatedByFrame frame: WKFrameInfo, type: WKMediaCaptureType,
                 decisionHandler: @escaping @MainActor (WKPermissionDecision) -> Void) { decisionHandler(.deny) }
    func webView(_ webView: WKWebView, requestDeviceOrientationAndMotionPermissionFor origin: WKSecurityOrigin,
                 initiatedByFrame frame: WKFrameInfo,
                 decisionHandler: @escaping @MainActor (WKPermissionDecision) -> Void) { decisionHandler(.deny) }
}

@MainActor
private final class SnapshotPanels: PreviewPanels {
    @available(iOS 18.4, *)
    func webView(_ webView: WKWebView, runOpenPanelWith parameters: WKOpenPanelParameters,
                 initiatedByFrame frame: WKFrameInfo, completionHandler: @escaping @MainActor ([URL]?) -> Void) {
        completionHandler(nil)
    }
}

@MainActor
private final class LiveHTML: UIView, UIGestureRecognizerDelegate {
    private static var mounted: [UInt64: LiveHTML] = [:]
    private var item: HTMLSurfaceItem
    private var id: UInt64 { item.id }
    private let event: HTMLSurfaceEvent
    private var browser: PreviewWebView?
    private var browserFrame = CGRect.zero
    private var compiling = false
    private var timeout: DispatchWorkItem?
    private var boundsObservation: NSKeyValueObservation?
    private var titleObservation: NSKeyValueObservation?
    private var lastSize: CGSize?
    private let chatPan = UIPanGestureRecognizer()
    private var loaded = false

    private init(_ item: HTMLSurfaceItem, _ event: @escaping HTMLSurfaceEvent) {
        self.item = item
        self.event = event
        super.init(frame: .zero)
        clipsToBounds = true
        autoresizesSubviews = false
        // While the rules compile this is an empty view over the transcript.
        // Let GPUI own the whole contact, even if WebKit arrives mid-swipe.
        isUserInteractionEnabled = false
        chatPan.addTarget(self, action: #selector(pan(_:)))
        chatPan.delegate = self
        chatPan.maximumNumberOfTouches = 1
        chatPan.cancelsTouchesInView = false
        chatPan.delaysTouchesBegan = false
        chatPan.delaysTouchesEnded = false
        addGestureRecognizer(chatPan)
        let center = NotificationCenter.default
        center.addObserver(self, selector: #selector(cancelWatchdog(_:)), name: UIScene.willDeactivateNotification, object: nil)
        for name in [UIScene.didActivateNotification, UIWindow.didBecomeKeyNotification, UIWindow.didBecomeVisibleNotification] {
            center.addObserver(self, selector: #selector(windowReady(_:)), name: name, object: nil)
        }
    }
    required init?(coder: NSCoder) { nil }

    static func apply(_ items: [HTMLSurfaceItem], _ event: @escaping HTMLSurfaceEvent) {
        let ids = Set(items.map(\.id))
        for (id, card) in mounted where !ids.contains(id) { card.remove() }
        guard !items.isEmpty else { return }
        let window = previewWindow()
        for item in items {
            // Source marks an insertion, including reappearance after removal.
            if item.source != nil { mounted[item.id]?.remove() }
            guard let next = item.updating(mounted[item.id]?.item) else {
                mounted[item.id]?.remove()
                event(item.id, 2, 0, 0)
                continue
            }
            let card = mounted[item.id] ?? LiveHTML(next, event)
            card.item = next
            mounted[item.id] = card
            card.place(in: window)
        }
    }

    @objc private func cancelWatchdog(_ notification: Notification? = nil) {
        if let scene = notification?.object as? UIScene, let current = window?.windowScene, scene !== current { return }
        timeout?.cancel()
        timeout = nil
    }

    @objc private func windowReady(_ notification: Notification) {
        DispatchQueue.main.async { [weak self] in self?.resume() }
    }

    private func resume() {
        guard Self.mounted[id] === self, isHidden || (!loaded && timeout == nil) else { return }
        place(in: previewWindow())
    }

    private func place(in window: UIWindow?) {
        // A queued move can land after handing a link to the system browser,
        // or before UIKit has caught up with GPUI's resized viewport. Rust
        // deduplicates positions, so retry the latest one without reloading.
        guard let window, let parent = window.rootViewController?.viewIfLoaded,
              let layout = item.layout(in: window.bounds) else {
            cancelWatchdog()
            if !isHidden { browser?.suspendInput(); isHidden = true }
            boundsObservation = window?.layer.observe(\.bounds, options: [.new]) { [weak self] _, _ in
                DispatchQueue.main.async { self?.resume() }
            }
            return
        }
        boundsObservation = nil
        // Above GPUI, but inside the presenting view so Open and other
        // UIKit modals always cover the cards. Never reparent on a move.
        if superview !== parent { parent.addSubview(self) }
        let body = parent.convert(layout.body, from: window)
        let visible = parent.convert(layout.visible, from: window)
        frame = visible
        bounds.origin = CGPoint(x: visible.minX - body.minX, y: visible.minY - body.minY)
        browserFrame = CGRect(origin: .zero, size: body.size)
        if browser?.frame != browserFrame { browser?.frame = browserFrame }
        if isHidden { isHidden = false; measure() }
        guard !loaded, timeout == nil else { return }
        let watchdog = DispatchWorkItem { [weak self] in
            guard let self, !self.loaded, Self.mounted[self.id] === self else { return }
            let window = previewWindow()
            if window?.rootViewController?.viewIfLoaded == nil || self.item.layout(in: window?.bounds) == nil {
                self.place(in: window)
            } else { self.fail() }
        }
        timeout = watchdog
        DispatchQueue.main.asyncAfter(deadline: .now() + 8, execute: watchdog)
        // Only geometry belongs on the paint path. Even cached rules can
        // construct a WebView, so wait until after this frame to start it.
        if !compiling, let policy = item.source?.policy() {
            compiling = true
            DispatchQueue.main.async { [weak self] in self?.start(policy) }
        }
    }

    private func start(_ policy: HTMLPolicy) {
        // The rules may still be compiling when the user scrolls past a card.
        // Keep its document on the card, not in the shared callback queue.
        guard Self.mounted[id] === self else { return }
        PreviewWebView.withRules(policy) { [weak self] rules in
            guard let self, Self.mounted[self.id] === self else { return }
            self.compiling = false
            guard let rules else { self.fail(); return }
            guard self.timeout != nil else { return } // Paused before the rules arrived.
            guard let document = self.item.takeSource()?.document else { self.fail(); return }
            let web = PreviewWebView(frame: self.browserFrame, rules: rules, policy: policy, inline: true) { [weak self] success in
                if success { self?.loaded = true; self?.cancelWatchdog() } else { self?.fail() }
            }
            self.browser = web
            web.scrollView.scrollsToTop = false
            web.scrollView.bounces = false
            web.scrollView.delaysContentTouches = false
            self.addSubview(web)
            self.isUserInteractionEnabled = true
            // Pick exactly one owner for a vertical drag. WebKit keeps ordinary
            // scrolling and controls, including horizontal range inputs.
            web.scrollView.panGestureRecognizer.require(toFail: self.chatPan)
            self.titleObservation = web.observe(\.title, options: [.new]) { [weak self] _, _ in
                DispatchQueue.main.async { self?.measure() }
            }
            if web.loadHTMLString(document, baseURL: nil) == nil { self.fail() }
        }
    }

    private func measure() {
        guard Self.mounted[id] === self, !isHidden, let size = HTMLSurfaceItem.measurement(browser?.title),
              size != lastSize else { return }
        lastSize = size
        event(id, 1, Float(size.width), Float(size.height))
    }

    override func gestureRecognizerShouldBegin(_ gestureRecognizer: UIGestureRecognizer) -> Bool {
        guard gestureRecognizer === chatPan else { return super.gestureRecognizerShouldBegin(gestureRecognizer) }
        guard let scroll = browser?.scrollView, !scroll.isZooming else { return false }
        let inset = scroll.adjustedContentInset
        let delta = chatPan.translation(in: window)
        return HTMLSurfaceItem.pansChat(delta == .zero ? chatPan.velocity(in: window) : delta,
            offset: scroll.contentOffset.y + inset.top,
            overflow: scroll.contentSize.height + inset.top + inset.bottom - scroll.bounds.height)
    }

    @objc private func pan(_ gesture: UIPanGestureRecognizer) {
        guard Self.mounted[id] === self, !isHidden,
              gesture.state == .began || gesture.state == .changed || gesture.state == .ended
        else { return }
        // The clipped card itself moves under the finger. Measure in window
        // coordinates so that motion isn't subtracted again on the next event.
        let dy = gesture.translation(in: window).y
        gesture.setTranslation(.zero, in: window)
        if dy != 0 && dy.isFinite { event(id, 3, 0, Float(dy)) }
    }

    private func fail() {
        guard Self.mounted[id] === self else { return }
        remove()
        event(id, 2, 0, 0)
    }

    private func remove() {
        Self.mounted[id] = nil
        NotificationCenter.default.removeObserver(self)
        cancelWatchdog()
        boundsObservation = nil
        titleObservation?.invalidate()
        titleObservation = nil
        browser?.endEditing(true)
        browser?.detach()
        browser = nil
        removeFromSuperview()
    }
}

@MainActor
private final class HTMLReader: UIViewController {
    private static var pending: [UInt64: HTMLReader] = [:]
    private let id: UInt64
    private let source: PreviewSource
    private let callback: HTMLFrame
    private var browser: PreviewWebView?
    private var finished = false
    private let placeholder = UILabel()

    private init(_ id: UInt64, _ source: PreviewSource, _ callback: @escaping HTMLFrame) {
        self.id = id
        self.source = source
        self.callback = callback
        super.init(nibName: nil, bundle: nil)
        title = source.title
    }
    required init?(coder: NSCoder) { nil }

    static func start(_ id: UInt64, _ source: PreviewSource, _ result: @escaping HTMLFrame) {
        guard let window = previewWindow(), let root = window.rootViewController else { result(id, nil, 0); return }
        let reader = HTMLReader(id, source, result)
        if id == 0 {
            guard root.presentedViewController == nil else { return }
            let navigation = UINavigationController(rootViewController: reader)
            navigation.modalPresentationStyle = .fullScreen
            reader.navigationItem.rightBarButtonItem = UIBarButtonItem(
                barButtonSystemItem: .done, target: reader, action: #selector(close))
            root.present(navigation, animated: true)
            DispatchQueue.main.asyncAfter(deadline: .now() + 8) { [weak reader] in
                if let reader, !reader.placeholder.isHidden { reader.finish(nil) }
            }
        } else {
            // Mount below the opaque GPUI surface, never above its hit targets.
            pending[id] = reader
            reader.view.frame = CGRect(x: 0, y: 0, width: 390, height: 300)
            reader.view.isUserInteractionEnabled = false
            reader.view.accessibilityElementsHidden = true
            window.insertSubview(reader.view, at: 0)
            DispatchQueue.main.asyncAfter(deadline: .now() + 6) { [weak reader] in reader?.finish(nil) }
        }
        let policy = source.policy(snapshot: id != 0)
        PreviewWebView.withRules(policy) { [weak reader] rules in
            guard let rules else { reader?.finish(nil); return }
            reader?.load(rules, policy)
        }
    }

    override func viewDidLoad() {
        super.viewDidLoad()
        view.backgroundColor = .systemBackground
        placeholder.text = "Preparing preview…"
        placeholder.textAlignment = .center
        placeholder.textColor = .secondaryLabel
        placeholder.frame = view.bounds
        placeholder.autoresizingMask = [.flexibleWidth, .flexibleHeight]
        view.addSubview(placeholder)
    }

    private func load(_ rules: WKContentRuleList, _ policy: HTMLPolicy) {
        guard !finished else { return }
        loadViewIfNeeded()
        let web = PreviewWebView(frame: view.bounds, rules: rules, policy: policy,
                                 onDraft: { [weak self] in self?.close() }) { [weak self] success in
            if success { self?.loaded() } else { self?.finish(nil) }
        }
        browser = web
        web.translatesAutoresizingMaskIntoConstraints = false
        view.insertSubview(web, belowSubview: placeholder)
        placeholder.backgroundColor = .systemBackground
        let safe = id == 0 ? view.safeAreaLayoutGuide : nil
        NSLayoutConstraint.activate([
            web.topAnchor.constraint(equalTo: safe?.topAnchor ?? view.topAnchor),
            web.bottomAnchor.constraint(equalTo: safe?.bottomAnchor ?? view.bottomAnchor),
            web.leadingAnchor.constraint(equalTo: view.leadingAnchor),
            web.trailingAnchor.constraint(equalTo: view.trailingAnchor),
        ])
        view.layoutIfNeeded()
        if web.loadHTMLString(source.document, baseURL: nil) == nil { finish(nil) }
    }

    @objc private func close() {
        finished = true
        // Disable the bridge immediately, but keep the page visible throughout
        // UIKit's dismissal animation.
        browser?.deactivate()
        dismiss(animated: true)
    }

    private func finish(_ frame: Data?) {
        guard !finished else { return }
        finished = true
        browser?.detach()
        browser = nil
        if id == 0 {
            placeholder.isHidden = false
            placeholder.text = "Preview unavailable. Close and try again."
            return
        }
        view.removeFromSuperview()
        Self.pending.removeValue(forKey: id)
        guard let frame else { callback(id, nil, 0); return }
        frame.withUnsafeBytes { callback(id, $0.bindMemory(to: UInt8.self).baseAddress, $0.count) }
    }

    private func loaded() {
        placeholder.isHidden = true
        guard id != 0 else { return }
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.15) { [weak self] in
            guard let self, let browser = self.browser else { return }
            let options = WKSnapshotConfiguration()
            options.afterScreenUpdates = true
            options.snapshotWidth = 300
            browser.takeSnapshot(with: options) { [weak self] image, _ in self?.finish(image?.pngData()) }
        }
    }
}
#endif
