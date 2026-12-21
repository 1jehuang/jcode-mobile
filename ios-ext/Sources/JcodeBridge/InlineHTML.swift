// The live cards, v1 snapshot and full-screen reader all use the same offline
// WebKit policy. Only Rust supplies documents. There is no script message bridge.
import Foundation

struct PreviewSource: Decodable {
    let title: String
    let document: String
}

// Wire format and layout math are also exercised by the host-side Swift tests.
struct HTMLSurfaceItem: Decodable {
    let id: UInt64
    let source: PreviewSource?
    private let frame: [CGFloat]
    private let clip: [CGFloat]

    static func decode(_ bytes: UnsafePointer<UInt8>?, _ length: Int) -> [Self]? {
        guard let bytes, (1...10_500_000).contains(length),
              let items = try? JSONDecoder().decode([Self].self, from: Data(bytes: bytes, count: length)),
              items.count <= 4, items.allSatisfy({ $0.id != 0 }), Set(items.map(\.id)).count == items.count
        else { return nil }
        return items
    }

    // Both rectangles are absolute window points. Only the outer crop changes
    // as a card crosses a chat edge, not the browser's layout viewport.
    func layout(in window: CGRect) -> (body: CGRect, visible: CGRect)? {
        func rect(_ values: [CGFloat]) -> CGRect? {
            guard values.count == 4, values.allSatisfy({ abs($0) <= 65_535 }),
                  values[2] > 0, values[3] > 0 else { return nil }
            return CGRect(x: values[0], y: values[1], width: values[2], height: values[3])
        }
        guard let body = rect(frame), let crop = rect(clip) else { return nil }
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

#if canImport(UIKit) && canImport(WebKit)
import UIKit
import WebKit

public typealias HTMLFrame = @convention(c) (UInt64, UnsafePointer<UInt8>?, Int) -> Void
public typealias HTMLSurfaceEvent = @convention(c) (UInt64, Int32, Float, Float) -> Void

@_cdecl("jcode_inline_html_v1")
public func jcodeInlineHTML(_ id: UInt64, _ bytes: UnsafePointer<UInt8>?, _ length: Int,
                            _ result: @escaping HTMLFrame) -> Int32 {
    guard let bytes, length > 0, length <= 2_500_000,
          let source = try? JSONDecoder().decode(PreviewSource.self, from: Data(bytes: bytes, count: length))
    else { return 0 }
    DispatchQueue.main.async { HTMLReader.start(id, source, result) }
    return 1
}

// Serialize the copy/decode as well as the enqueue. A tiny position update or
// clear must never overtake its large insertion, even across calling threads.
private let surfaceUpdates = DispatchQueue(label: "sh.jcode.mobile.inline-html")

@_cdecl("jcode_inline_surfaces_v1")
public func jcodeInlineSurfaces(_ bytes: UnsafePointer<UInt8>?, _ length: Int,
                                _ event: @escaping HTMLSurfaceEvent) -> Int32 {
    surfaceUpdates.sync {
        let items = HTMLSurfaceItem.decode(bytes, length)
        DispatchQueue.main.async { LiveHTML.apply(items ?? [], event) }
        return items == nil ? 0 : 1
    }
}

@MainActor private func previewWindow() -> UIWindow? {
    UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }
        .filter { $0.activationState == .foregroundActive }.flatMap { $0.windows }
        .first(where: { $0.isKeyWindow })
}

@MainActor
private final class OfflineWebView: WKWebView, WKNavigationDelegate, WKUIDelegate {
    private static var rules: WKContentRuleList?
    private static var waiting: [(WKContentRuleList?) -> Void] = []
    private let navigation: (Bool) -> Void
    private var awaitingTouch: Bool

    static func withRules(_ ready: @escaping (WKContentRuleList?) -> Void) {
        if let rules { ready(rules); return }
        waiting.append(ready)
        guard waiting.count == 1 else { return }
        // In addition to the inherited CSP and opaque, scripts-only srcdoc,
        // deny network and filesystem resources at the WebKit process boundary.
        // Content filters use WebKit's restricted regex language, not ICU.
        // A disjunction rejects the entire list and would leave the reader closed.
        let deny = #"[{"trigger":{"url-filter":"^https?:"},"action":{"type":"block"}},{"trigger":{"url-filter":"^wss?:"},"action":{"type":"block"}},{"trigger":{"url-filter":"^ftp:"},"action":{"type":"block"}},{"trigger":{"url-filter":"^file:"},"action":{"type":"block"}},{"trigger":{"url-filter":"^content:"},"action":{"type":"block"}}]"#
        WKContentRuleListStore.default().compileContentRuleList(forIdentifier: "JcodeOfflinePreviewV1",
            encodedContentRuleList: deny) { rules, _ in
                Self.rules = rules
                let callbacks = Self.waiting
                Self.waiting.removeAll()
                for callback in callbacks { callback(rules) }
            }
    }

    init(frame: CGRect, rules: WKContentRuleList, inline: Bool = false, navigation: @escaping (Bool) -> Void) {
        self.awaitingTouch = inline
        self.navigation = navigation
        let config = WKWebViewConfiguration()
        config.websiteDataStore = .nonPersistent()
        config.userContentController = WKUserContentController()
        config.userContentController.add(rules)
        config.preferences.javaScriptCanOpenWindowsAutomatically = false
        config.mediaTypesRequiringUserActionForPlayback = .all
        config.allowsAirPlayForMediaPlayback = false
        config.allowsPictureInPictureMediaPlayback = false
        config.userContentController.addUserScript(WKUserScript(source:
            "for (const k of ['RTCPeerConnection','webkitRTCPeerConnection','WebTransport']) Object.defineProperty(window,k,{value:undefined});",
            injectionTime: .atDocumentStart, forMainFrameOnly: false))
        super.init(frame: frame, configuration: config)
        navigationDelegate = self
        uiDelegate = self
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

    func detach() {
        navigationDelegate = nil
        uiDelegate = nil
        stopLoading()
        removeFromSuperview()
    }

    func webView(_ webView: WKWebView, decidePolicyFor action: WKNavigationAction,
                 decisionHandler: @escaping (WKNavigationActionPolicy) -> Void) {
        let url = action.request.url?.absoluteString ?? ""
        let local = url == "about:blank" || url == "about:srcdoc"
        decisionHandler(local && action.navigationType == .other && action.targetFrame != nil ? .allow : .cancel)
    }
    func webView(_ webView: WKWebView, didFinish navigation: WKNavigation!) { self.navigation(true) }
    func webView(_ webView: WKWebView, didFail navigation: WKNavigation!, withError error: Error) { self.navigation(false) }
    func webView(_ webView: WKWebView, didFailProvisionalNavigation navigation: WKNavigation!, withError error: Error) { self.navigation(false) }
    func webViewWebContentProcessDidTerminate(_ webView: WKWebView) { navigation(false) }
    func webView(_ webView: WKWebView, requestMediaCapturePermissionFor origin: WKSecurityOrigin,
                 initiatedByFrame frame: WKFrameInfo, type: WKMediaCaptureType,
                 decisionHandler: @escaping (WKPermissionDecision) -> Void) { decisionHandler(.deny) }
    func webView(_ webView: WKWebView, requestDeviceOrientationAndMotionPermissionFor origin: WKSecurityOrigin,
                 initiatedByFrame frame: WKFrameInfo,
                 decisionHandler: @escaping (WKPermissionDecision) -> Void) { decisionHandler(.deny) }
    @available(iOS 18.4, *)
    func webView(_ webView: WKWebView, runOpenPanelWith parameters: WKOpenPanelParameters,
                 initiatedByFrame frame: WKFrameInfo, completionHandler: @escaping ([URL]?) -> Void) {
        completionHandler(nil)
    }
}

@MainActor
private final class LiveHTML: UIView, UIGestureRecognizerDelegate {
    private static var mounted: [UInt64: LiveHTML] = [:]
    private let id: UInt64
    private let event: HTMLSurfaceEvent
    private var browser: OfflineWebView?
    private var browserFrame = CGRect.zero
    private var pendingDocument: String?
    private var titleObservation: NSKeyValueObservation?
    private var lastSize: CGSize?
    private let chatPan = UIPanGestureRecognizer()
    private var loaded = false

    private init(_ id: UInt64, _ event: @escaping HTMLSurfaceEvent) {
        self.id = id
        self.event = event
        super.init(frame: .zero)
        clipsToBounds = true
        autoresizesSubviews = false
        chatPan.addTarget(self, action: #selector(pan(_:)))
        chatPan.delegate = self
        chatPan.maximumNumberOfTouches = 1
        chatPan.cancelsTouchesInView = false
        chatPan.delaysTouchesBegan = false
        chatPan.delaysTouchesEnded = false
        addGestureRecognizer(chatPan)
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
            guard let window, let parent = window.rootViewController?.viewIfLoaded,
                  let layout = item.layout(in: window.bounds),
                  item.source != nil || mounted[item.id] != nil else {
                mounted[item.id]?.remove()
                event(item.id, 2, 0, 0)
                continue
            }
            let card = mounted[item.id] ?? LiveHTML(item.id, event)
            mounted[item.id] = card
            // Above GPUI, but inside the presenting view so Open and other
            // UIKit modals always cover the cards. Never reparent on a move.
            if card.superview !== parent { parent.addSubview(card) }
            let body = parent.convert(layout.body, from: window)
            let visible = parent.convert(layout.visible, from: window)
            card.frame = visible
            card.bounds.origin = CGPoint(x: visible.minX - body.minX, y: visible.minY - body.minY)
            card.browserFrame = CGRect(origin: .zero, size: body.size)
            if card.browser?.frame != card.browserFrame { card.browser?.frame = card.browserFrame }
            if let source = item.source { card.start(source) }
        }
    }

    private func start(_ source: PreviewSource) {
        guard !source.document.isEmpty else { fail(); return }
        // The rules may still be compiling when the user scrolls past a card.
        // Keep its document on the card, not in the shared callback queue.
        pendingDocument = source.document
        DispatchQueue.main.asyncAfter(deadline: .now() + 8) { [weak self] in
            if let self, !self.loaded { self.fail() }
        }
        OfflineWebView.withRules { [weak self] rules in
            guard let self, Self.mounted[self.id] === self else { return }
            guard let rules, let document = self.pendingDocument else { self.fail(); return }
            self.pendingDocument = nil
            let web = OfflineWebView(frame: self.browserFrame, rules: rules, inline: true) { [weak self] success in
                if success { self?.loaded = true } else { self?.fail() }
            }
            self.browser = web
            web.scrollView.scrollsToTop = false
            web.scrollView.bounces = false
            web.scrollView.delaysContentTouches = false
            self.addSubview(web)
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
        guard Self.mounted[id] === self, let size = HTMLSurfaceItem.measurement(browser?.title),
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
        guard Self.mounted[id] === self, gesture.state == .began || gesture.state == .changed || gesture.state == .ended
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
        pendingDocument = nil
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
    private var browser: OfflineWebView?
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
        } else {
            // Mount below the opaque GPUI surface, never above its hit targets.
            pending[id] = reader
            reader.view.frame = CGRect(x: 0, y: 0, width: 390, height: 300)
            reader.view.isUserInteractionEnabled = false
            reader.view.accessibilityElementsHidden = true
            window.insertSubview(reader.view, at: 0)
            DispatchQueue.main.asyncAfter(deadline: .now() + 6) { [weak reader] in reader?.finish(nil) }
        }
        OfflineWebView.withRules { [weak reader] rules in
            guard let rules else { reader?.finish(nil); return }
            reader?.load(rules)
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

    private func load(_ rules: WKContentRuleList) {
        guard !finished else { return }
        loadViewIfNeeded()
        let web = OfflineWebView(frame: view.bounds, rules: rules) { [weak self] success in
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
        browser?.stopLoading()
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
