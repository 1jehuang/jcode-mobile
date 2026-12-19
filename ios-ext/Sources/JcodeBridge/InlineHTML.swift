// Inline HTML has two surfaces: an inert in-chat bitmap and a user-opened,
// interactive reader. They load the same sandbox, never a file or a remote URL.
#if canImport(UIKit) && canImport(WebKit)
import Foundation
import UIKit
import WebKit

public typealias HTMLFrame = @convention(c) (UInt64, UnsafePointer<UInt8>?, Int) -> Void

private struct PreviewSource: Decodable {
    let title: String
    let document: String
}

@_cdecl("jcode_inline_html_v1")
public func jcodeInlineHTML(_ id: UInt64, _ bytes: UnsafePointer<UInt8>?, _ length: Int,
                            _ result: @escaping HTMLFrame) -> Int32 {
    guard let bytes, length > 0, length <= 2_500_000,
          let source = try? JSONDecoder().decode(PreviewSource.self, from: Data(bytes: bytes, count: length))
    else { return 0 }
    DispatchQueue.main.async { HTMLReader.start(id, source, result) }
    return 1
}

@MainActor
private final class HTMLReader: UIViewController, WKNavigationDelegate, WKUIDelegate {
    private static var pending: [UInt64: HTMLReader] = [:]
    private static var rules: WKContentRuleList?
    private let id: UInt64
    private let source: PreviewSource
    private let callback: HTMLFrame
    private var browser: WKWebView?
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
        let windows = UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }
            .filter { $0.activationState == .foregroundActive }.flatMap { $0.windows }
        guard let window = windows.first(where: { $0.isKeyWindow }),
              let root = window.rootViewController else { result(id, nil, 0); return }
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
        if let rules { reader.load(rules); return }
        // In addition to the inherited CSP and opaque, scripts-only srcdoc,
        // deny network and filesystem resources at the WebKit process boundary.
        // Content filters use WebKit's restricted regex language, not ICU.
        // A disjunction rejects the entire list and would leave the reader closed.
        let deny = #"[{"trigger":{"url-filter":"^https?:"},"action":{"type":"block"}},{"trigger":{"url-filter":"^wss?:"},"action":{"type":"block"}},{"trigger":{"url-filter":"^ftp:"},"action":{"type":"block"}},{"trigger":{"url-filter":"^file:"},"action":{"type":"block"}},{"trigger":{"url-filter":"^content:"},"action":{"type":"block"}}]"#
        WKContentRuleListStore.default().compileContentRuleList(forIdentifier: "JcodeOfflinePreviewV1",
            encodedContentRuleList: deny) { [weak reader] rules, _ in
                guard let rules else { reader?.finish(nil); return }
                Self.rules = rules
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
        let web = WKWebView(frame: view.bounds, configuration: config)
        browser = web
        web.navigationDelegate = self
        web.uiDelegate = self
        web.allowsLinkPreview = false
        web.allowsBackForwardNavigationGestures = false
        web.scrollView.contentInsetAdjustmentBehavior = .never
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
        web.loadHTMLString(source.document, baseURL: nil)
    }

    @objc private func close() {
        finished = true
        browser?.stopLoading()
        dismiss(animated: true)
    }

    private func finish(_ frame: Data?) {
        guard !finished else { return }
        finished = true
        browser?.stopLoading()
        browser?.removeFromSuperview()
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

    func webView(_ webView: WKWebView, decidePolicyFor action: WKNavigationAction,
                 decisionHandler: @escaping (WKNavigationActionPolicy) -> Void) {
        let url = action.request.url?.absoluteString ?? ""
        let local = url == "about:blank" || url == "about:srcdoc"
        decisionHandler(local && action.navigationType == .other && action.targetFrame != nil ? .allow : .cancel)
    }
    func webView(_ webView: WKWebView, didFinish navigation: WKNavigation!) {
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
    func webView(_ webView: WKWebView, didFail navigation: WKNavigation!, withError error: Error) { finish(nil) }
    func webView(_ webView: WKWebView, didFailProvisionalNavigation navigation: WKNavigation!, withError error: Error) { finish(nil) }
    func webViewWebContentProcessDidTerminate(_ webView: WKWebView) { finish(nil) }
    func webView(_ webView: WKWebView, requestMediaCapturePermissionFor origin: WKSecurityOrigin,
                 initiatedByFrame frame: WKFrameInfo, type: WKMediaCaptureType,
                 decisionHandler: @escaping (WKPermissionDecision) -> Void) { decisionHandler(.deny) }
    @available(iOS 18.4, *)
    func webView(_ webView: WKWebView, runOpenPanelWith parameters: WKOpenPanelParameters,
                 initiatedByFrame frame: WKFrameInfo, completionHandler: @escaping ([URL]?) -> Void) {
        completionHandler(nil)
    }
}
#endif
