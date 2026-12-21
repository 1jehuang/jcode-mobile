#if canImport(UIKit) && canImport(WebKit)
import UIKit
import WebKit

@_cdecl("jcode_set_inline_draft_v1")
public func jcodeSetInlineDraft(_ draft: @escaping HTMLDraft) {
    DispatchQueue.main.async { HTMLActions.draft = draft }
}

// WKUserContentController retains its handlers. Keep only a weak reference
// back to this particular live view and invalidate it before detaching.
@MainActor
final class HTMLActions: NSObject, WKScriptMessageHandlerWithReply, UIGestureRecognizerDelegate {
    fileprivate static var draft: HTMLDraft?
    private weak var browser: WKWebView?
    private let onDraft: () -> Void
    private let observer = UITapGestureRecognizer()
    private var activation = HTMLActivation()

    init(browser: WKWebView, onDraft: @escaping () -> Void) {
        self.browser = browser
        self.onDraft = onDraft
        super.init()
        observer.delegate = self
        observer.cancelsTouchesInView = false
        observer.delaysTouchesEnded = false
        browser.addGestureRecognizer(observer)
        browser.configuration.userContentController.addScriptMessageHandler(self, contentWorld: .page, name: "jcode")
        NotificationCenter.default.addObserver(self, selector: #selector(cancelActivation(_:)),
            name: UIScene.willDeactivateNotification, object: nil)
    }

    func detach() {
        NotificationCenter.default.removeObserver(self)
        browser?.configuration.userContentController.removeScriptMessageHandler(forName: "jcode", contentWorld: .page)
        browser?.removeGestureRecognizer(observer)
        browser = nil
    }

    // The wrapper checks the actual trusted click or key. WKScriptMessage has
    // no public user-gesture flag, so independently require recent native input.
    func beginActivation() { activation.begin() }

    @objc func cancelActivation(_ notification: Notification? = nil) { activation = HTMLActivation() }

    // Always decline recognition to leave WebKit and the chat pan untouched.
    func gestureRecognizer(_ gestureRecognizer: UIGestureRecognizer, shouldReceive touch: UITouch) -> Bool {
        beginActivation()
        return false
    }

    func gestureRecognizer(_ gestureRecognizer: UIGestureRecognizer, shouldReceive press: UIPress) -> Bool {
        switch press.key?.keyCode {
        case .keyboardReturnOrEnter, .keypadEnter, .keyboardSpacebar: beginActivation()
        case nil where press.type == .select: beginActivation()
        default: break
        }
        return false
    }

    func userContentController(_ userContentController: WKUserContentController, didReceive message: WKScriptMessage,
                               replyHandler: @escaping @MainActor (Any?, String?) -> Void) {
        guard let browser, message.webView === browser,
              activation.consume(mainFrame: message.frameInfo.isMainFrame),
              let window = browser.window, window.isKeyWindow, window.windowScene?.activationState == .foregroundActive,
              let root = window.rootViewController, let parent = browser.superview,
              let action = HTMLAction(message.body) else { replyHandler(false, nil); return }

        // A sheet or reader can cover a still-mounted card. Test the visible
        // crop, not the center of the full (possibly much taller) document.
        let presenter = root.presentedViewController ?? root
        let crop = parent.convert(parent.bounds, to: window).intersection(window.bounds)
            .intersection(browser.convert(browser.bounds, to: window))
        let center = CGPoint(x: crop.midX, y: crop.midY)
        guard presenter.presentedViewController == nil, !presenter.isBeingPresented, !presenter.isBeingDismissed,
              let view = presenter.viewIfLoaded, browser.isDescendant(of: view), !crop.isEmpty,
              let hit = window.hitTest(center, with: nil),
              hit.isDescendant(of: browser) else { replyHandler(false, nil); return }

        switch action {
        case .openURL(let url):
            UIApplication.shared.open(url) { replyHandler($0, nil) }
        case .share(let value):
            let sheet = UIActivityViewController(activityItems: [value], applicationActivities: nil)
            sheet.popoverPresentationController?.sourceView = view
            sheet.popoverPresentationController?.sourceRect = CGRect(origin: view.convert(center, from: window), size: .zero)
            presenter.present(sheet, animated: true)
            replyHandler(sheet.presentingViewController != nil, nil)
        case .copyToClipboard(let value):
            UIPasteboard.general.string = value
            replyHandler(true, nil)
        case .sendPrompt:
            let queued = action.queueDraft(using: Self.draft)
            replyHandler(queued, nil)
            if queued { onDraft() }
        }
    }
}
#endif
