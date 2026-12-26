#if canImport(UIKit)
import UIKit

/// A press belongs to the frame under the finger at touch-down, not whichever
/// frame happened to arrive by the time UIKit delivers the button action.
private final class FirefoxButton: UIButton {
    private var began: TimeInterval?

    init(_ title: String, _ symbol: String?, style: Configuration = .plain(),
         action: @escaping (TimeInterval) -> Void) {
        super.init(frame: .zero)
        var config = style
        config.title = title
        config.image = symbol.flatMap { UIImage(systemName: $0) }
        config.titleAlignment = .center
        config.cornerStyle = .medium
        configuration = config
        isExclusiveTouch = true
        addAction(UIAction { [weak self] _ in
            guard let self, self.window?.isKeyWindow == true else { return }
            action(self.began ?? ProcessInfo.processInfo.systemUptime)
            self.began = nil
        }, for: .primaryActionTriggered)
    }

    required init?(coder: NSCoder) { nil }
    override func beginTracking(_ touch: UITouch, with event: UIEvent?) -> Bool {
        began = touch.timestamp
        return super.beginTracking(touch, with: event)
    }
    override func cancelTracking(with event: UIEvent?) { began = nil; super.cancelTracking(with: event) }
}

/// Scrollable, with wrapping hosts even at large Dynamic Type sizes.
final class PrivateFirefoxReview: UIScrollView {
    private let stack = UIStackView()

    init(_ title: String, symbol: String) {
        super.init(frame: .zero)
        contentInsetAdjustmentBehavior = .never
        stack.axis = .vertical
        stack.spacing = 14
        stack.translatesAutoresizingMaskIntoConstraints = false
        addSubview(stack)
        let content = contentLayoutGuide, frame = frameLayoutGuide
        let width = stack.widthAnchor.constraint(equalTo: frame.widthAnchor, constant: -40)
        let height = content.heightAnchor.constraint(equalTo: frame.heightAnchor)
        width.priority = UILayoutPriority(999)
        height.priority = .defaultLow
        NSLayoutConstraint.activate([
            content.widthAnchor.constraint(equalTo: frame.widthAnchor),
            content.heightAnchor.constraint(greaterThanOrEqualTo: frame.heightAnchor), height,
            stack.widthAnchor.constraint(lessThanOrEqualToConstant: 460), width,
            stack.leadingAnchor.constraint(greaterThanOrEqualTo: content.leadingAnchor, constant: 20),
            stack.centerXAnchor.constraint(equalTo: content.centerXAnchor),
            stack.centerYAnchor.constraint(equalTo: content.centerYAnchor),
            stack.topAnchor.constraint(greaterThanOrEqualTo: content.topAnchor, constant: 16),
        ])
        let icon = UIImageView(image: UIImage(systemName: symbol, withConfiguration: UIImage.SymbolConfiguration(pointSize: 34)))
        icon.contentMode = .center
        stack.addArrangedSubview(icon)
        let heading = label(title, .title2)
        heading.accessibilityTraits = .header
        stack.addArrangedSubview(heading)
    }

    required init?(coder: NSCoder) { nil }

    private func label(_ title: String, _ style: UIFont.TextStyle) -> UILabel {
        let text = UILabel()
        text.text = title
        text.textAlignment = .center
        text.numberOfLines = 0
        text.font = .preferredFont(forTextStyle: style)
        text.adjustsFontForContentSizeCategory = true
        return text
    }

    func note(_ message: String, emphasized: Bool = false) {
        let text = label(message, emphasized ? .headline : .subheadline)
        text.textColor = emphasized ? .label : .secondaryLabel
        stack.addArrangedSubview(text)
    }

    func address(_ title: String, _ value: String, untrusted: Bool = false) {
        let heading = label(title, .caption1)
        heading.textColor = untrusted ? .systemOrange : .secondaryLabel
        let text = label(value, .body)
        text.font = UIFontMetrics.default.scaledFont(for: .monospacedSystemFont(ofSize: 16, weight: .medium))
        text.lineBreakMode = .byCharWrapping
        text.semanticContentAttribute = .forceLeftToRight
        let panel = UIStackView(arrangedSubviews: [heading, text])
        panel.axis = .vertical
        panel.spacing = 5
        panel.backgroundColor = .secondarySystemGroupedBackground
        panel.layer.cornerRadius = 14
        panel.isLayoutMarginsRelativeArrangement = true
        panel.directionalLayoutMargins = .init(top: 14, leading: 12, bottom: 14, trailing: 12)
        stack.addArrangedSubview(panel)
    }

    func button(_ title: String, _ symbol: String? = nil, style: UIButton.Configuration = .filled(),
                destructive: Bool = false, action: @escaping (TimeInterval) -> Void) {
        var config = style
        config.imagePadding = 8
        config.contentInsets = .init(top: 14, leading: 10, bottom: 14, trailing: 10)
        config.titleLineBreakMode = .byCharWrapping
        let button = FirefoxButton(title, symbol, style: config, action: action)
        button.titleLabel?.numberOfLines = 0
        if destructive { button.tintColor = .systemRed }
        stack.addArrangedSubview(button)
    }

    func add(_ view: UIView) { stack.addArrangedSubview(view) }
}

final class PrivateFirefoxView: UIStackView {
    var send: ((PrivateFirefoxCommand, TimeInterval) -> Bool)?
    var requestShortcut: ((PrivateFirefoxCommand, TimeInterval) -> Void)?
    private let origin = UILabel()
    private let shortcutPanel = UIStackView()
    private let shortcutNote = UILabel()
    private let canvas = PrivateFirefoxViewport()
    private let status = UILabel()
    private let keyboard = PrivateFirefoxKeyboard()
    private let typing = UIStackView(), keys = UIStackView(), tools = UIStackView()
    private lazy var vault = tool("Vault", "key") { [weak self] in self?.issue(.vault, $0) }
    private lazy var card = shortcut(.card, "Quick Fill last card", "creditcard")
    private lazy var identity = shortcut(.identity, "Quick Fill last identity", "person.text.rectangle")

    private func shortcut(_ command: PrivateFirefoxCommand, _ title: String, _ image: String) -> FirefoxButton {
        FirefoxButton(title, image, style: .filled()) { [weak self] began in
            guard let self, !self.shortcutPanel.isHidden, self.canvas.image != nil, self.canChangeFocus else { return }
            self.requestShortcut?(command, began)
        }
    }

    var trackingShortcut: Bool { card.isTracking || identity.isTracking }
    var hasDraft: Bool { keyboard.hasText }
    var trackingInput: Bool {
        trackingShortcut || canvas.isTracking || canvas.isZooming || [typing, keys, tools].contains { row in
            row.arrangedSubviews.contains { ($0 as? UIControl)?.isTracking == true }
        }
    }

    override init(frame: CGRect) {
        super.init(frame: frame)
        axis = .vertical
        spacing = 5
        isLayoutMarginsRelativeArrangement = true
        directionalLayoutMargins = .init(top: 4, leading: 6, bottom: 4, trailing: 6)
        origin.font = UIFontMetrics(forTextStyle: .body).scaledFont(
            for: .monospacedSystemFont(ofSize: 14, weight: .medium), maximumPointSize: 18)
        origin.adjustsFontForContentSizeCategory = true
        origin.lineBreakMode = .byCharWrapping
        origin.semanticContentAttribute = .forceLeftToRight
        status.font = .systemFont(ofSize: 13)
        status.textColor = .secondaryLabel
        for label in [origin, status] {
            label.numberOfLines = 0
            label.textAlignment = .center
            label.setContentCompressionResistancePriority(.required, for: .vertical)
        }
        canvas.layer.cornerRadius = 9
        canvas.send = { [weak self] in self?.issue($0, $1) }
        configureShortcuts()
        configureTyping()
        configureKeys()
        for row in [typing, keys, tools] {
            let height = row.heightAnchor.constraint(equalToConstant: row === tools ? 52 : 44)
            height.priority = .defaultHigh // Yield to UIStackView's hiding constraint.
            height.isActive = true
        }
        tools.distribution = .fillEqually
        tools.addArrangedSubview(tool("Up", "chevron.up") { [weak self] in self?.canvas.scroll(-3, began: $0) })
        tools.addArrangedSubview(tool("Down", "chevron.down") { [weak self] in self?.canvas.scroll(3, began: $0) })
        tools.addArrangedSubview(tool("Type", "keyboard") { [weak self] _ in
            self?.keys.isHidden = true
            self?.showTyping(true)
            self?.keyboard.becomeFirstResponder()
        })
        tools.addArrangedSubview(tool("Keys", "command") { [weak self] _ in
            guard let self, self.canChangeFocus else { return }
            self.keyboard.clear()
            self.showTyping(false)
            self.keys.isHidden.toggle()
        })
        tools.addArrangedSubview(vault)
        for child in [origin, shortcutPanel, canvas, status, typing, keys, tools] as [UIView] { addArrangedSubview(child) }
        hint()
    }

    required init(coder: NSCoder) { fatalError("Use init(frame:)") }

    private func configureShortcuts() {
        // Eligibility only enables or disables this slot. It never inserts a
        // new target over the page or shifts the other buttons on a refresh.
        shortcutPanel.axis = .vertical
        shortcutPanel.spacing = 3
        let buttons = UIStackView(arrangedSubviews: [card, identity])
        buttons.spacing = 6
        buttons.distribution = .fillEqually
        for button in [card, identity] {
            button.configuration?.imagePadding = 7
            button.configuration?.contentInsets = .init(top: 12, leading: 8, bottom: 12, trailing: 8)
            button.configuration?.titleLineBreakMode = .byWordWrapping
            button.configuration?.titleTextAttributesTransformer = .init { attributes in
                var result = attributes
                result.font = UIFontMetrics(forTextStyle: .headline).scaledFont(
                    for: .systemFont(ofSize: 17, weight: .semibold), maximumPointSize: 23)
                return result
            }
            button.titleLabel?.numberOfLines = 0
            button.isEnabled = false
        }
        shortcutNote.textColor = .secondaryLabel
        shortcutNote.textAlignment = .center
        shortcutNote.numberOfLines = 0
        shortcutNote.font = UIFontMetrics(forTextStyle: .caption1).scaledFont(
            for: .systemFont(ofSize: 13), maximumPointSize: 18)
        shortcutNote.adjustsFontForContentSizeCategory = true
        shortcutPanel.addArrangedSubview(buttons)
        shortcutPanel.addArrangedSubview(shortcutNote)
    }

    private func tool(_ title: String, _ symbol: String, action: @escaping (TimeInterval) -> Void) -> UIButton {
        var config = UIButton.Configuration.plain()
        config.imagePlacement = .top
        config.imagePadding = 4
        config.contentInsets = .zero
        config.titleTextAttributesTransformer = .init { attributes in
            var result = attributes
            result.font = .systemFont(ofSize: 10, weight: .medium)
            return result
        }
        return FirefoxButton(title, symbol, style: config, action: action)
    }

    private func configureTyping() {
        typing.spacing = 6
        typing.isHidden = true
        let discard = FirefoxButton("", "xmark", style: .gray()) { [weak self] _ in self?.clearInput() }
        discard.accessibilityLabel = "Discard unsent text and close keyboard"
        discard.widthAnchor.constraint(equalToConstant: 44).isActive = true
        let insert = FirefoxButton("Insert", nil, style: .filled()) { [weak self] began in
            // Admission consumes the draft. A locally rejected press has
            // not written anything, so the user can still review or edit it.
            guard let self, let text = self.keyboard.text, self.send?(.text(text), began) == true else { return }
            self.clearInput()
        }
        insert.isEnabled = false
        keyboard.changed = { [weak insert] in insert?.isEnabled = $0 }
        keyboard.rejected = { [weak self] in
            let feedback = "Type one ASCII character at a time, up to 128."
            self?.hint(feedback)
            UIAccessibility.post(notification: .announcement, argument: feedback)
        }
        for child in [discard, keyboard, insert] as [UIView] { typing.addArrangedSubview(child) }
    }

    private func configureKeys() {
        keys.distribution = .fillEqually
        keys.isHidden = true
        let rows: [(String, String, PrivateFirefoxKey)] = [
            ("Back", "Go back", .back), ("URL", "Focus address bar", .address), ("All", "Select all", .selectAll),
            ("Tab", "Tab", .tab), ("Esc", "Escape", .escape), ("⌫", "Backspace", .backspace),
            ("Enter", "Press Enter. This can submit a form.", .enter),
        ]
        for (title, description, key) in rows {
            let button = FirefoxButton(title, nil) { [weak self] in self?.issue(.key(key), $0) }
            button.configuration?.contentInsets = .zero
            button.titleLabel?.font = .systemFont(ofSize: 13, weight: .medium)
            button.accessibilityLabel = description
            if key == .enter { button.tintColor = .systemRed }
            keys.addArrangedSubview(button)
        }
    }

    private var canChangeFocus: Bool {
        if keyboard.hasText { hint("Insert or discard your unsent text first."); return false }
        return true
    }

    private func showTyping(_ visible: Bool) {
        // Keep the complete verified site visible above a compact keyboard.
        typing.isHidden = !visible
        shortcutPanel.isHidden = visible
        tools.isHidden = visible
    }

    private func issue(_ command: PrivateFirefoxCommand, _ began: TimeInterval) {
        guard canChangeFocus, send?(command, began) == true else { return }
        keyboard.clear()
        showTyping(false)
    }

    func authorizing(_ command: PrivateFirefoxCommand) {
        isUserInteractionEnabled = false
        card.isEnabled = false
        identity.isEnabled = false
        let button = command == .identity ? identity : card
        button.configuration?.showsActivityIndicator = true
        hint("Authorizing. Done closes the session.")
    }

    func display(_ image: UIImage?, _ frame: PrivateFirefoxReply) {
        if let image { canvas.image = image }
        let setup = frame.cardAction == .assign || frame.identityAction == .assign
        let site = setup ? "Firefox · Add-ons Manager" : frame.host.map { "Tab: https://\($0)" }
        origin.text = site ?? "No verified HTTPS site"
        origin.textColor = site == nil ? .secondaryLabel : .label
        vault.isEnabled = frame.vault
        if setup {
            shortcutNote.text = "Select the matching last-used command: card (Ctrl+Shift+7) or identity (Ctrl+Shift+8)."
        } else if frame.cardAction != nil || frame.identityAction != nil {
            shortcutNote.text = "Approve each shortcut with Face ID or Touch ID. Review before submitting."
        } else {
            shortcutNote.text = "Focus an approved page outside text fields, or use your vault’s picker."
        }
        for (button, name, action) in [(card, "card", frame.cardAction), (identity, "identity", frame.identityAction)] {
            let title = setup ? "Set \(name) shortcut" : "Quick Fill last \(name)"
            if button.configuration?.title != title { button.configuration?.title = title }
            if button.configuration?.showsActivityIndicator == true { button.configuration?.showsActivityIndicator = false }
            button.accessibilityLabel = site.map { "\(title) on \($0)" }
            button.accessibilityHint = shortcutNote.text
            button.isEnabled = action != nil
        }
    }

    func hint(_ message: String = "Tap to click · Swipe to scroll · Pinch to zoom") { status.text = message }
    func clearInput() { keyboard.clear(); showTyping(false); keys.isHidden = true }
    func clear() {
        clearInput()
        canvas.image = nil
        origin.text = nil
        for button in [card, identity] {
            button.accessibilityLabel = nil
            button.isEnabled = false
        }
    }
}
#endif
