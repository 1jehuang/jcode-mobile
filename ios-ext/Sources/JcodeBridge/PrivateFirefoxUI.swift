#if canImport(UIKit)
import UIKit
import LocalAuthentication

/// This entry has no return channel for pixels, input, pairing data or results.
@_cdecl("jcode_private_firefox_v1")
public func jcode_private_firefox_v1(_ name: UnsafePointer<CChar>?) -> Int32 {
    guard let entry = PrivateFirefoxEntry(name) else { return 0 }
    if Thread.isMainThread {
        return MainActor.assumeIsolated { PrivateFirefoxUI.open(entry) }
    }
    DispatchQueue.main.async { _ = PrivateFirefoxUI.open(entry) }
    return 1
}

@_cdecl("jcode_private_firefox_v2")
public func jcode_private_firefox_v2(_ name: UnsafePointer<CChar>?, _ ticket: UInt64,
                                     _ callback: @escaping @convention(c) (UInt64, Int32) -> Void) -> Int32 {
    guard Thread.isMainThread, let entry = PrivateFirefoxEntry(name),
          let handoff = PrivateFirefoxHandoff(entry, ticket: ticket) else { return 0 }
    return MainActor.assumeIsolated { PrivateFirefoxUI.open(entry, handoff, callback) }
}

@_cdecl("jcode_private_firefox_step_v2")
public func jcode_private_firefox_step_v2(_ ticket: UInt64, _ action: Int32) -> Int32 {
    guard Thread.isMainThread, let step = PrivateFirefoxHandoff.Step(rawValue: action) else { return 0 }
    return MainActor.assumeIsolated { PrivateFirefoxUI.step(ticket, step) }
}

@MainActor
private final class PrivateFirefoxUI: UIViewController {
    private static var surface: UIWindow?
    private static weak var current: PrivateFirefoxUI?
    private var handoff: PrivateFirefoxHandoff?
    private var callback: (@convention(c) (UInt64, Int32) -> Void)?
    private var reviewingAfterRead = false
    private var held = false
    private var challenge: LAContext?
    private var unlocked = false
    private var suggestion: PrivateFirefoxHandoff.Step?
    private var scrollDeadline: TimeInterval?
    private weak var ownerRoot: UIViewController?
    private weak var owner: UIWindow?
    private let entry: PrivateFirefoxEntry
    private var page: UIView?
    private var suspended = false
    private var closed = false
    private var notice: String?
    private var client = PrivateFirefoxClient()
    private var scanner: PrivateFirefoxScanner?
    private var invitation: String?
    private var expiry: Timer?
    private var operation: Task<Void, Never>?
    private var refresh: Timer?
    private var browser: PrivateFirefoxView?
    private var launch = PrivateFirefoxLaunch.idle
    private var gate = PrivateFirefoxFrameGate()
    private var lease: PrivateFirefoxLease?
    private var now: TimeInterval { ProcessInfo.processInfo.systemUptime }

    private init(_ entry: PrivateFirefoxEntry, owner: UIWindow) {
        self.entry = entry
        self.owner = owner
        super.init(nibName: nil, bundle: nil)
    }
    required init?(coder: NSCoder) { nil }

    static func open(_ entry: PrivateFirefoxEntry, _ handoff: PrivateFirefoxHandoff? = nil,
                     _ callback: (@convention(c) (UInt64, Int32) -> Void)? = nil) -> Int32 {
        let app = UIApplication.shared
        guard surface == nil, app.applicationState == .active,
              let scene = app.connectedScenes.compactMap({ $0 as? UIWindowScene }).first(where: {
                  $0.activationState == .foregroundActive && $0.session.role == .windowApplication &&
                  $0.keyWindow?.windowLevel == .normal
              }), let owner = scene.keyWindow, let root = owner.rootViewController,
              root.viewIfLoaded?.window === owner, root.presentedViewController == nil else { return 0 }
        // Keep GPUI's responders and window-level inline content out of this
        // hierarchy, including while a system biometric prompt is on screen.
        owner.endEditing(true)
        let controller = PrivateFirefoxUI(entry, owner: owner)
        controller.ownerRoot = root
        controller.handoff = handoff
        current = controller
        let window = UIWindow(windowScene: scene)
        surface = window
        window.windowLevel = .normal + 1
        window.backgroundColor = .systemGroupedBackground
        window.rootViewController = UINavigationController(rootViewController: controller)
        window.makeKeyAndVisible()
        guard window.isKeyWindow, !controller.closed else { controller.done(); return 0 }
        controller.callback = callback
        return 1
    }

    private var captured: Bool { Self.surface?.windowScene?.screen.isCaptured != false }
    private var foreground: Bool {
        !closed && !held && !suspended && UIApplication.shared.applicationState == .active &&
        Self.surface?.isKeyWindow == true && Self.surface?.windowScene?.activationState == .foregroundActive
    }
    private var active: Bool { foreground && !captured }

    override func viewDidLoad() {
        super.viewDidLoad()
        title = "Private Firefox"
        navigationItem.rightBarButtonItem = UIBarButtonItem(barButtonSystemItem: .done, target: self, action: #selector(done))
        view.backgroundColor = .systemGroupedBackground
        view.accessibilityViewIsModal = true
        let center = NotificationCenter.default
        for name in [UIApplication.willResignActiveNotification, UIApplication.didBecomeActiveNotification,
                     UIApplication.didEnterBackgroundNotification, UIApplication.protectedDataWillBecomeUnavailableNotification,
                     UIApplication.userDidTakeScreenshotNotification, UIScreen.capturedDidChangeNotification] {
            center.addObserver(self, selector: #selector(lifecycle(_:)), name: name, object: nil)
        }
        for name in [UIScene.willDeactivateNotification, UIScene.didActivateNotification,
                     UIScene.didEnterBackgroundNotification, UIScene.didDisconnectNotification] {
            center.addObserver(self, selector: #selector(lifecycle(_:)), name: name, object: Self.surface?.windowScene)
        }
        if let owner {
            if handoff != nil {
                center.addObserver(self, selector: #selector(lifecycle(_:)), name: UIWindow.didBecomeHiddenNotification, object: owner)
                center.addObserver(self, selector: #selector(lifecycle(_:)), name: UIWindow.didResignKeyNotification, object: owner)
            }
            center.addObserver(self, selector: #selector(lifecycle(_:)), name: UIWindow.didBecomeKeyNotification, object: owner)
        }
        for name in [UIWindow.didBecomeKeyNotification, UIWindow.didResignKeyNotification] {
            center.addObserver(self, selector: #selector(lifecycle(_:)), name: name, object: Self.surface)
        }
        review()
    }

    @objc private func lifecycle(_ note: Notification) {
        guard !closed else { return }
        if note.object as? UIWindow === owner, note.name == UIWindow.didResignKeyNotification {
            if held { done() }
            return
        }
        if held {
            switch note.name {
            case UIApplication.willResignActiveNotification, UIScene.willDeactivateNotification:
                suspended = true
            case UIApplication.didBecomeActiveNotification, UIScene.didActivateNotification:
                suspended = UIApplication.shared.applicationState != .active || Self.surface?.windowScene?.activationState != .foregroundActive
            case UIWindow.didBecomeKeyNotification, UIWindow.didResignKeyNotification: break
            default: done()
            }
            return
        }
        switch note.name {
        case UIScene.didDisconnectNotification: done()
        case UIWindow.didResignKeyNotification: shield()
        case UIWindow.didBecomeKeyNotification:
            owner?.endEditing(true)
            if note.object as? UIWindow === owner, !suspended { Self.surface?.makeKey() }
            restore()
        case UIApplication.willResignActiveNotification, UIScene.willDeactivateNotification:
            // Face ID can deactivate the scene. Shield immediately, but only a
            // real background transition should tear down that challenge.
            suspended = true
            shield()
        case UIApplication.didBecomeActiveNotification, UIScene.didActivateNotification:
            guard UIApplication.shared.applicationState == .active,
                  Self.surface?.windowScene?.activationState == .foregroundActive else { return }
            owner?.endEditing(true)
            suspended = false
            if Self.surface?.isKeyWindow != true { Self.surface?.makeKey() }
            restore()
        case UIScreen.capturedDidChangeNotification:
            reset("Screen capture changed. Start a new session to continue.")
        case UIApplication.userDidTakeScreenshotNotification:
            reset("Session closed after a screenshot.")
        default:
            suspended = true
            view.isHidden = true
            reset("The private session ended when you left the app.")
        }
    }

    private func shield() {
        view.isHidden = true
        reviewingAfterRead = false
        cancelScroll()
        navigationItem.leftBarButtonItem = nil
        gate.loseFocus()
        browser?.clearInput()
        if scanner?.requestingPermission == false || invitation != nil { reset("Pairing canceled.") }
    }

    private func restore() {
        guard foreground else { return }
        if captured { reset(); return }
        if unlocked { reveal(); return }
        if page == nil { review() }
        // Never reveal old browser pixels on activation. Only display() can
        // unshield them after a verified reply requested in this focus epoch.
        if page !== browser { view.isHidden = false }
        scanner?.startIfReady()
        if case .authenticated(.settings) = launch { openBrowser(openSuggestion: false) }
        poll()
    }

    private func stop() {
        gate = PrivateFirefoxFrameGate()
        lease = nil
        launch = .idle
        operation?.cancel()
        operation = nil
        client.close()
        refresh?.invalidate()
        refresh = nil
        expiry?.invalidate()
        expiry = nil
        invitation = nil
        scanner?.stop()
        scanner = nil
        browser?.clear()
        browser = nil
        page?.removeFromSuperview()
        page = nil
    }

    private func reset(_ message: String? = nil) {
        if let handoff {
            // A hidden tab must never put a window back on screen. A visible
            // connection failure should still explain itself to the user.
            guard !held, active, ownsScene, let message else { done(); return }
            challenge?.invalidate()
            challenge = nil
            unlocked = false
            navigationItem.leftBarButtonItem = nil
            stop()
            callback?(handoff.ticket, 0)
            callback = nil
            self.handoff = nil
            let screen = PrivateFirefoxReview("Private Firefox closed", symbol: "lock.shield")
            screen.note(message)
            screen.button("Done") { [weak self] _ in self?.done() }
            show(screen)
            view.isHidden = false
            return
        }
        stop()
        client = PrivateFirefoxClient()
        notice = message
        if !suspended { review(); view.isHidden = !foreground }
    }

    @objc private func done() {
        guard !closed else { return }
        closed = true
        challenge?.invalidate()
        challenge = nil
        NotificationCenter.default.removeObserver(self)
        viewIfLoaded?.isHidden = true
        stop()
        let window = Self.surface
        window?.isHidden = true
        window?.rootViewController = nil
        Self.surface = nil
        Self.current = nil
        if !held, let owner, !owner.isHidden { owner.makeKey() }
        if let handoff { callback?(handoff.ticket, 0) }
        callback = nil
    }

    private func show(_ content: UIView) {
        guard page !== content else { return }
        page?.removeFromSuperview()
        page = content
        content.translatesAutoresizingMaskIntoConstraints = false
        view.addSubview(content)
        let safe = view.safeAreaLayoutGuide
        let bottom = content === browser ? view.keyboardLayoutGuide.topAnchor : safe.bottomAnchor
        NSLayoutConstraint.activate([
            content.topAnchor.constraint(equalTo: safe.topAnchor), content.bottomAnchor.constraint(equalTo: bottom),
            content.leadingAnchor.constraint(equalTo: safe.leadingAnchor), content.trailingAnchor.constraint(equalTo: safe.trailingAnchor),
        ])
    }

    // MARK: Trust and pairing

    private func review() {
        if captured {
            let screen = PrivateFirefoxReview("Screen capture detected", symbol: "eye.slash")
            screen.note("Turn off recording or mirroring before using Private Firefox.")
            show(screen)
            return
        }
        let address: String?
        switch client.pairing {
        case .absent: address = nil
        case .paired(let paired): address = paired
        case .unavailable:
            let screen = PrivateFirefoxReview("Pairing unavailable", symbol: "lock.shield")
            screen.note("Unlock this device and try again. No pairing has been changed.")
            screen.button("Check Again") { [weak self] _ in self?.review() }
            show(screen)
            return
        }
        let unpaired = entry == .settings ? "Pair a computer" : "Set up Private Firefox"
        let screen = PrivateFirefoxReview(address == nil ? unpaired : "Your private browser", symbol: "lock.shield")
        if let notice { screen.note(notice, emphasized: true); self.notice = nil }
        if case .product(let item) = entry {
            screen.address("Item suggested in chat", "\(item.host)\n\(item.quantity) × \(item.item)", untrusted: true)
            if let address {
                screen.address("Paired computer", address)
                screen.note(item.isDemo ? "Offline checkout test. No store, real card or money is involved."
                            : "Review the item in a separate Firefox session. Opening a listing won’t add it to a cart or pay.")
            }
        } else if case .request(let host) = entry {
            screen.address("Untrusted suggestion from chat", "https://\(host)", untrusted: true)
            if address != nil {
                screen.note("After unlocking, choose this site or a blank window. Nothing opens automatically.")
            }
        } else if let address {
            screen.address("Paired computer", address)
        }
        if address == nil {
            screen.note("Private Firefox pairs separately from chat so your screen and typing stay private.")
            if entry == .settings {
                screen.note("On your trusted Linux computer, install the Private Firefox helper if needed. With its service stopped, run the helper’s pair command in a trusted terminal to show a one-time QR code.")
                screen.note("Never scan a code from chat.")
                screen.button("Scan pairing code", "qrcode.viewfinder") { [weak self] _ in self?.scan() }
            } else {
                screen.note("Set up the Private Firefox helper on your Linux computer. Then go to Settings → Private Firefox → Scan pairing code.")
                screen.note("Scan only the helper’s code, never a code from chat.")
            }
        }
        if address != nil {
            screen.note("Use Face ID or Touch ID to connect directly. Your screen and typing stay out of chat.")
            if case .product = entry {
                screen.note("Connecting is not approval to fill a form or place an order.")
            } else {
                screen.note("The agent’s tab and session aren’t imported. Done or disconnect closes this private window. Extension and profile sign-ins may persist.")
                screen.note("Vault and Quick Fill request shortcuts you configure on the computer. You still review and submit in Firefox.")
            }
            screen.note("Sessions end after 2 minutes idle or 15 minutes total.")
            screen.button("Take Control", "hand.tap") { [weak self] _ in self?.start(.connect) }
            if case .product = entry {
                screen.note("Requires an updated Private Firefox helper.")
            } else {
                screen.button("Older computer (no identity)", style: .plain()) { [weak self] _ in
                    guard let self, self.active, self.operation == nil else { return }
                    self.client = PrivateFirefoxClient(legacy: true)
                    self.start(.connect)
                }
            }
            if entry == .settings {
                screen.button("Shortcut Setup", style: .plain()) { [weak self] _ in self?.setupHelp() }
                screen.button("Remove Pairing", style: .plain(), destructive: true) { [weak self] _ in self?.removePairing() }
            }
        }
        if entry != .settings { screen.button("Decline", style: .plain()) { [weak self] _ in self?.done() } }
        show(screen)
    }

    private func cancelButton(_ screen: PrivateFirefoxReview) {
        screen.button("Cancel", style: .plain()) { [weak self] _ in self?.reset("Canceled.") }
    }

    private func setupHelp() {
        guard active, entry == .settings else { return }
        let screen = PrivateFirefoxReview("Extension shortcuts", symbol: "keyboard")
        screen.note("Install your vault’s Firefox extension in this separate profile. You can always use its own menu or inline picker.")
        screen.note("Optional: enable shortcuts on the computer. Vault sends Ctrl+Shift+U on a focused HTTPS page. Use it only if this opens your vault menu, not a fill or submit command.")
        screen.note("Quick Fill requires a site approved on the computer and a new biometric check. Close any popup and tap outside text fields to focus the page.")
        screen.note("In Firefox use Keys → URL, type about:addons, then press Enter. Choose the gear → Manage Extension Shortcuts.")
        screen.note("Select your vault’s last-used card command for Ctrl+Shift+7 or last-used identity for Ctrl+Shift+8. Tap the matching setup button and verify each binding separately. If a command is missing or conflicts, use the vault picker instead.")
        screen.button("Back") { [weak self] _ in self?.review() }
        show(screen)
    }

    private func removePairing() {
        guard active, entry == .settings, case .paired(let address) = client.pairing else { return }
        let screen = PrivateFirefoxReview("Remove pairing?", symbol: "trash")
        screen.address("Paired computer", address)
        screen.note("This removes the key from this phone. You’ll need a new code to pair again.")
        screen.button("Remove Pairing", destructive: true) { [weak self] _ in
            guard let self, self.active, self.entry == .settings, self.client.pairing == .paired(address) else { return }
            do { try self.client.forget(); self.reset("Pairing removed.") }
            catch { self.reset("Could not remove the pairing.") }
        }
        cancelButton(screen)
        show(screen)
    }

    private func scan() {
        guard active, entry == .settings, client.pairing == .absent, scanner == nil else { return }
        let screen = PrivateFirefoxReview("Scan the pairing code", symbol: "qrcode.viewfinder")
        screen.note("Point the camera at the code on your own computer. You’ll check its address before pairing.")
        let camera = PrivateFirefoxScanner()
        scanner = camera
        camera.backgroundColor = .black
        camera.layer.cornerRadius = 16
        camera.clipsToBounds = true
        camera.heightAnchor.constraint(equalTo: camera.widthAnchor, multiplier: 0.9).isActive = true
        screen.add(camera)
        cancelButton(screen)
        show(screen)
        let timer = Timer(fireAt: Date(timeIntervalSinceNow: 120), interval: 0, target: self,
                          selector: #selector(expired), userInfo: nil, repeats: false)
        expiry = timer
        RunLoop.main.add(timer, forMode: .common)
        camera.scan { [weak self, weak camera] result in
            guard let self, let camera, self.scanner === camera else { return }
            self.scanner = nil
            guard self.active else { self.reset("Pairing canceled."); return }
            switch result {
            case .denied: self.reset("Camera access is off. Allow Camera for Jcode in iOS Settings to scan a code.")
            case .unavailable: self.reset("Camera unavailable or interrupted. Try scanning again.")
            case .code(let qr): self.confirmPairing(qr)
            }
        }
    }

    @objc private func expired() { reset("Pairing timed out. Generate a fresh code on your computer.") }

    private func confirmPairing(_ qr: String) {
        guard entry == .settings, let address = privateFirefoxPairingAddress(qr) else {
            reset("Not a valid Private Firefox code. Scan a fresh code from your computer.")
            return
        }
        invitation = qr
        let screen = PrivateFirefoxReview("Trust this computer?", symbol: "desktopcomputer")
        screen.address("Private network address", address)
        screen.note("Check this address against your computer. Pair with Face ID or Touch ID only if they match.")
        screen.button("Pair Computer", "lock") { [weak self] _ in
            guard let self, self.active, self.entry == .settings, let invitation = self.invitation else { return }
            guard let timer = self.expiry, timer.isValid, timer.fireDate > Date() else { self.expired(); return }
            self.invitation = nil
            self.expiry?.invalidate()
            self.expiry = nil
            self.start(.pair(invitation))
        }
        cancelButton(screen)
        show(screen)
    }

    // MARK: One connection, one outstanding operation

    private enum Job { case pair(String), connect, send(PrivateFirefoxCommand), demo(PrivateFirefoxProduct) }

    private func start(_ job: Job) {
        guard active, operation == nil else { return }
        if case .send = job, !withinLease() { return }
        let requested = now
        let title: String?
        switch job {
        case .pair: title = "Pairing computer…"
        case .connect: title = "Connecting to Firefox…"
        case .demo: title = "Checking the test order…"
        case .send(.navigate), .send(.listing): title = "Opening Firefox…"
        case .send(.frame) where gate.frame == nil: title = "Opening Firefox…"
        case .send: title = nil
        }
        if let title {
            let screen = PrivateFirefoxReview(title, symbol: "lock.shield")
            let spinner = UIActivityIndicatorView(style: .medium)
            spinner.startAnimating()
            screen.add(spinner)
            cancelButton(screen)
            show(screen)
        }
        let focus = gate.focus
        operation = Task { [weak self, client] in
            guard !Task.isCancelled else { return }
            guard self?.active == true, self?.gate.focus == focus else { self?.reset("Canceled."); return }
            do {
                let reply: PrivateFirefoxReply?
                switch job {
                case .pair(let code): try await client.pair(qr: code); reply = nil
                case .connect: try await client.connect(); reply = nil
                case .send(let command): reply = try await client.send(command)
                case .demo(let item):
                    let result = try await client.runDemo(item)
                    guard let self, !Task.isCancelled, self.client === client else { return }
                    self.showDemoResult(result)
                    return
                }
                guard let self, !Task.isCancelled, self.client === client else { return }
                self.operation = nil
                if let reply, case .send(let command) = job {
                    guard self.withinLease() else { return }
                    self.lease?.received(command, status: reply.status, requested: requested, at: self.now)
                    self.display(reply, after: job, requestedIn: focus)
                }
                else if case .pair = job { self.reset("Paired. Take Control when you’re ready.") }
                else { self.connected() }
            } catch {
                guard let self, !Task.isCancelled, self.client === client else { return }
                self.operation = nil
                if case .demo = job {
                    self.reset("Test order not confirmed. No real payment. Check its status before trying again.")
                } else if case .send(.listing) = job {
                    self.reset("Could not open the listing. Check your connection and update the Private Firefox helper.")
                } else if case .send = job, self.gate.frame == nil, self.page !== self.browser {
                    self.reset("Firefox didn’t open. Check the connection and update the computer or choose Older computer.")
                } else { self.reset(Self.message(error, job)) }
            }
        }
    }

    private static func message(_ error: Error, _ job: Job) -> String {
        switch error as? PrivateFirefoxError {
        case .invalidPairing: return "Invalid pairing code. Generate a fresh one on your computer."
        case .authentication: return "Authentication canceled or failed. Check Face ID or Touch ID."
        case .unavailable: return "Private Firefox is unavailable. Check your device and private network."
        case .busy: return "The browser is busy. Try again later."
        default:
            if case .pair = job { return "Pairing failed or expired. Check the network and scan a fresh code." }
            return "Connection lost or expired. Check Firefox before repeating an action."
        }
    }

    private func connected() {
        launch = .authenticated(entry)
        lease = PrivateFirefoxLease(started: now)
        // This tick also expires a held gesture or unanswered site choice.
        let timer = Timer(timeInterval: 0.25, target: self, selector: #selector(poll), userInfo: nil, repeats: true)
        refresh = timer
        RunLoop.main.add(timer, forMode: .common)
        switch entry {
        case .request(let host): offerSite(host)
        case .product(let item): offerProduct(item)
        case .settings: openBrowser(openSuggestion: false)
        }
    }

    private func openBrowser(openSuggestion: Bool) {
        guard active, operation == nil, let first = launch.take(openSuggestion: openSuggestion) else { return }
        handoff?.launched(first)
        installBrowser()
        start(.send(first))
    }

    private func installBrowser() {
        let browser = PrivateFirefoxView(frame: .zero)
        browser.send = { [weak self] in self?.submit($0, began: $1) ?? false }
        browser.requestShortcut = { [weak self] in self?.authorize($0, began: $1) }
        self.browser = browser
    }

    private func withinLease() -> Bool {
        guard let lease else { return false }
        guard now < lease.deadline else {
            reset("Private session expired. Check Firefox before repeating an action.")
            return false
        }
        return true
    }

    @objc private func poll() {
        guard withinLease() else { return }
        if handoff != nil && (!ownsScene || captured || (held && owner?.isKeyWindow != true)) { done(); return }
        guard !held else { return }
        if let scrollDeadline {
            if now >= scrollDeadline { cancelScroll() }
            else if scrollPressed { return }
        }
        guard active, let browser, operation == nil, gate.pinned == nil,
              view.isHidden || (!browser.trackingInput && lease?.mayPoll(at: now) == true) else { return }
        start(.send(.frame))
    }

    private func authorize(_ command: PrivateFirefoxCommand, began: TimeInterval) {
        guard active, !view.isHidden, let browser, page === browser, browser.isUserInteractionEnabled else { return }
        cancelScroll()
        guard let shortcut = gate.pin(command, began: began, polling: operation != nil, at: ProcessInfo.processInfo.systemUptime) else {
            browser.hint("Firefox refreshed. Check the screen and try again.")
            return
        }
        // Keep the exact preview and full host on screen. Done still closes
        // the session and cancels the client's time-limited biometric challenge.
        browser.authorizing(shortcut)
        start(.send(shortcut))
    }

    private func submit(_ command: PrivateFirefoxCommand, began: TimeInterval) -> Bool {
        guard active, !view.isHidden, let browser, page === browser, browser.isUserInteractionEnabled,
              withinLease() else { return false }
        cancelScroll()
        let decision = gate.accept(command, began: began, polling: operation != nil, at: ProcessInfo.processInfo.systemUptime)
        switch decision {
        case .reject:
            browser.hint("Page refreshed. Nothing sent. Check the screen.")
            return false
        case .wait, .send:
            browser.hint()
            browser.isUserInteractionEnabled = false
            if decision == .send { start(.send(command)) }
            return true
        }
    }

    private func display(_ reply: PrivateFirefoxReply, after job: Job, requestedIn focus: UInt) {
        guard let browser else { return }
        // A pin can only be consumed by the very command the user approved.
        if let pinned = gate.pinned {
            guard case .send(let command) = job, command == pinned else {
                reset("The page changed during approval. Action canceled.")
                return
            }
        }
        switch reply.status {
        case .stale:
            if case .send(.frame) = job {
                if browser.hasDraft { browser.hint("The page changed. Unsent text was cleared.") }
            } else { browser.hint("The page changed. Review it before trying again.") }
        case .unavailable: browser.hint("That action isn’t available on this page.")
        case .sent:
            let setup = gate.frame?.assignCard == true || gate.frame?.assignIdentity == true
            browser.hint(setup ? "Keys sent. Verify the binding in Firefox." : "Shortcut sent. Check Firefox before submitting.")
        case .ready: break
        }
        guard gate.verifyFocus(focus, active: active) else {
            view.isHidden = true
            browser.clear()
            poll()
            return
        }
        // A read already in flight at touch-down must not move the button,
        // replace its site or authorize on a newer sequence, even if identical.
        if case .send(.frame) = job, !view.isHidden, browser.trackingShortcut {
            gate.invalidate()
            return
        }
        let pixelsChanged = gate.frame?.jpeg != reply.jpeg
        if scrollDeadline != nil && (scrollPressed || pixelsChanged || gate.changedTarget(reply) || reply.status != .ready) {
            // Even an otherwise identical refresh racing touch-down must not
            // inherit the touch. Continue in manual mode instead.
            cancelScroll()
        }
        let image = pixelsChanged ? UIImage(data: reply.jpeg) : nil
        guard !pixelsChanged || (image?.cgImage != nil && image?.imageOrientation == .up && image?.size == PrivateFirefoxPixel.size) else {
            reset("Could not display Firefox safely. The session ended.")
            return
        }
        if gate.changedTarget(reply) { browser.clearInput() }
        browser.display(image, reply)
        browser.isUserInteractionEnabled = true
        show(browser)
        view.isHidden = false
        let waiting = gate.pending != nil
        if let command = gate.display(reply, at: ProcessInfo.processInfo.systemUptime) {
            browser.isUserInteractionEnabled = false
            start(.send(command))
        } else if waiting { browser.hint("Page changed. Pending action discarded.") }
        if let handoff, scrollDeadline == nil {
            if reviewingAfterRead { reviewingAfterRead = false; reviewReturn() }
            else if let suggestion { offerScroll(suggestion, reply, handoff) }
            else if handoff.matches(reply), operation == nil {
                // Preserve the actual accessibility target between refreshes.
                if navigationItem.leftBarButtonItem == nil {
                    navigationItem.leftBarButtonItem = UIBarButtonItem(title: "Return to agent", style: .plain,
                                                                       target: self, action: #selector(reviewReturn))
                }
            } else { navigationItem.leftBarButtonItem = nil }
        }
    }

    // MARK: Chat handoff

    private var ownsScene: Bool {
        guard let owner, let ownerRoot, let scene = Self.surface?.windowScene else { return false }
        return owner.windowScene === scene && !owner.isHidden && owner.rootViewController === ownerRoot &&
            ownerRoot.viewIfLoaded?.window === owner
    }

    @objc private func reviewReturn() {
        guard active, ownsScene, let handoff, let browser, page === browser, !view.isHidden,
              browser.isUserInteractionEnabled, !browser.trackingInput, handoff.matches(gate.frame),
              gate.pending == nil, gate.pinned == nil, withinLease() else { return }
        // Drain a read rather than abandoning a response on the live wire.
        if operation != nil { reviewingAfterRead = true; return }
        navigationItem.leftBarButtonItem = nil
        browser.clear()
        self.browser = nil
        gate = PrivateFirefoxFrameGate()
        let screen = PrivateFirefoxReview("Return to agent", symbol: "lock.shield")
        screen.note("Only this message will be sent to chat:", emphasized: true)
        screen.note(handoff.message)
        screen.note("Your agent won’t see the private page or control it. Tap the original chat link to reopen it. The tab closes after 2 minutes idle, 15 minutes total, or when you leave the chat. Done closes without sending.")
        screen.button("Send and return") { [weak self, weak screen] _ in
            guard let self, let screen, self.page === screen, self.active, self.withinLease(),
                  self.ownsScene, let owner = self.owner, let window = Self.surface else { return }
            self.held = true
            self.view.isHidden = true
            screen.removeFromSuperview()
            self.page = nil
            window.isHidden = true
            owner.makeKey()
            guard !self.closed, self.ownsScene, owner.isKeyWindow, !self.captured,
                  !self.suspended, self.withinLease() else { self.done(); return }
            self.callback?(handoff.ticket, 1)
        }
        screen.button("Back to Firefox", style: .plain()) { [weak self, weak screen] _ in
            guard let self, let screen, self.page === screen, self.active, self.withinLease() else { return }
            self.reveal()
        }
        show(screen)
    }

    static func step(_ ticket: UInt64, _ action: PrivateFirefoxHandoff.Step) -> Int32 {
        guard let ui = current, !ui.closed, ui.handoff?.ticket == ticket,
              let window = surface else { return 0 }
        if action == .close { ui.done(); return 1 }
        guard ui.held else { return 0 }
        guard ui.ownsScene, ui.owner?.isKeyWindow == true, !ui.captured,
              ui.withinLease() else { ui.done(); return 0 }
        guard !ui.suspended, UIApplication.shared.applicationState == .active,
              window.windowScene?.activationState == .foregroundActive,
              ui.ownerRoot?.presentedViewController == nil else { return 0 }
        ui.owner?.endEditing(true)
        ui.held = false
        ui.suggestion = action
        ui.unlockReview()
        window.makeKeyAndVisible()
        guard ui.active else { ui.done(); return 0 }
        ui.view.isHidden = false
        return 1
    }

    private func unlockReview() {
        let screen = PrivateFirefoxReview("Resume Private Firefox", symbol: "lock.shield")
        if suggestion == .up || suggestion == .down {
            screen.note(suggestion == .up ? "Suggested step: scroll up once." : "Suggested step: scroll down once.")
            screen.note("Unlock to check the page. Nothing scrolls without your confirmation.")
            screen.button("Review step") { [weak self, weak screen] _ in self?.unlock(screen, manual: false) }
        }
        screen.button("Resume manually") { [weak self, weak screen] _ in self?.unlock(screen, manual: true) }
        show(screen)
    }

    private func unlock(_ screen: UIView?, manual: Bool) {
        guard let screen, page === screen, challenge == nil, !unlocked, active, ownsScene, withinLease() else { return }
        if manual { suggestion = nil }
        let context = LAContext()
        context.localizedFallbackTitle = ""
        context.touchIDAuthenticationAllowableReuseDuration = 0
        challenge = context
        screen.isUserInteractionEnabled = false
        Task { [weak self, weak screen] in
            let success = try? await context.evaluatePolicy(.deviceOwnerAuthenticationWithBiometrics,
                                                            localizedReason: "Resume your private Firefox session")
            guard let self, !self.closed, self.challenge === context, self.withinLease() else { return }
            self.challenge = nil
            context.invalidate()
            guard success == true, self.ownsScene, !self.captured else {
                screen?.isUserInteractionEnabled = true
                return
            }
            self.unlocked = true
            if self.active { self.reveal() }
        }
    }

    private func reveal() {
        unlocked = false
        if suggestion == .resume { suggestion = nil }
        installBrowser()
        start(.send(.frame))
    }

    private var scrollPressed: Bool {
        (navigationItem.leftBarButtonItem?.customView as? UIControl)?.isTracking == true
    }

    private func cancelScroll() {
        if scrollDeadline != nil {
            navigationItem.leftBarButtonItem = nil
            browser?.hint()
            scrollDeadline = nil
        }
        if browser != nil { suggestion = nil }
    }

    private func offerScroll(_ step: PrivateFirefoxHandoff.Step, _ frame: PrivateFirefoxReply,
                             _ handoff: PrivateFirefoxHandoff) {
        suggestion = nil
        guard let browser, let input = handoff.scroll(step, on: frame) else {
            browser?.hint("Step unavailable. Continue manually.")
            return
        }
        // Give the user time to read, including with VoiceOver. Only identical,
        // ready frames may keep this option visible. Touch-down freezes reads.
        // The helper rechecks the exact target, focus and pixels at input time.
        let deadline = now + 20
        scrollDeadline = deadline
        browser.hint("Check the page. Use any control to continue manually.")
        let button = FirefoxButton(step == .down ? "Scroll down once" : "Scroll up once", nil) { [weak self] began in
            guard let self, self.scrollDeadline == deadline, self.active, self.ownsScene,
                  !self.view.isHidden, self.now < deadline, self.withinLease() else { return }
            self.cancelScroll()
            guard self.operation == nil else { self.browser?.hint("Page refreshed. Continue manually."); return }
            _ = self.submit(input, began: began)
        }
        navigationItem.leftBarButtonItem = UIBarButtonItem(customView: button)
    }

    private func offerProduct(_ item: PrivateFirefoxProduct) {
        let screen = PrivateFirefoxReview(item.isDemo ? "Review test order" : "Review product", symbol: "bag")
        if item.isDemo {
            // No values from chat or a page appear in the test approval.
            // The wire layer accepts exactly the offer shown below, or fails.
            screen.note("Simulation only · No charge", emphasized: true)
            screen.address("Test merchant", "shop.example")
            screen.note("1 × 34-inch white flat stone mat\n$59.00 + $0.00 shipping + $5.31 tax")
            screen.note("Home demo address · Test wallet\nOne-time total: $64.31 USD", emphasized: true)
            screen.note("The computer must enable the offline demo. A previously recorded order only returns its status.")
            screen.button("Approve $64.31 test order", "lock") { [weak self, weak screen] _ in
                guard let self, self.active, self.page === screen, self.operation == nil,
                      self.withinLease(), let demo = self.launch.takeDemo() else { return }
                self.start(.demo(demo))
            }
        } else {
            screen.address("Store", "https://\(item.host)", untrusted: true)
            screen.address("Suggested item · quantity \(item.quantity)", item.item)
            screen.note("Verify the listing, seller, options, quantity and final total. The private browser may already have a cart. You place the order yourself.")
            screen.note("A site may read your details as soon as they’re filled. Check the site and payment form first. The store and its payment provider handle checkout, not Jcode.")
            screen.button("Open listing in Firefox", "globe") { [weak self] _ in self?.openBrowser(openSuggestion: true) }
        }
        screen.button("Open Blank Window", style: .tinted()) { [weak self] _ in self?.openBrowser(openSuggestion: false) }
        screen.button("Decline", style: .plain()) { [weak self] _ in self?.done() }
        show(screen)
    }

    private func showDemoResult(_ result: PrivateFirefoxDemo) {
        stop()
        let screen = PrivateFirefoxReview("Test checkout", symbol: "bag")
        let message: String
        switch result {
        case .confirmed: message = "Test order confirmed for $64.31 USD."
        case .alreadyConfirmed: message = "Already confirmed. No second test order was sent."
        case .disabled: message = "This computer has the test checkout turned off."
        case .unknown: message = "Test order status unknown. No retry was sent."
        }
        screen.note(message, emphasized: true)
        screen.note("Offline demonstration only. No money moved and no card was used.")
        screen.button("Done") { [weak self] _ in self?.done() }
        show(screen)
        view.isHidden = !foreground
    }

    private func offerSite(_ host: String) {
        let screen = PrivateFirefoxReview("Open this site?", symbol: "globe")
        screen.address("Untrusted suggestion from chat", "https://\(host)", untrusted: true)
        screen.note("Check the full address. Only open it if you trust this site.")
        screen.button("Open https://\(host)") { [weak self] _ in self?.openBrowser(openSuggestion: true) }
        screen.button("Open Blank Window", style: .tinted()) { [weak self] _ in self?.openBrowser(openSuggestion: false) }
        screen.button("Decline", style: .plain()) { [weak self] _ in self?.done() }
        show(screen)
    }
}
#endif
