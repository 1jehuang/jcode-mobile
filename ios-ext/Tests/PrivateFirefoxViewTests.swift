// From ios-ext, without UIKit, a camera, browser or network:
// swiftc -swift-version 6 Sources/JcodeBridge/PrivateFirefox{Wire,Controls}.swift Tests/PrivateFirefoxViewTests.swift -o .build/private-view-tests && .build/private-view-tests
import Foundation

@main
struct PrivateFirefoxViewTests {
    static func main() {
        entry()
        launch()
        handoff()
        products()
        lease()
        pixels()
        frameLifecycle()
        cardPin()
        cardTargets()
        identityTargets()
        focus()
        keyboard()
        print("PASS: private handoff, entry, product review, demo gating, launch, touch mapping, scroll, frame races, card and identity fill and setup, focus and keyboard")
    }

    static func handoff() {
        typealias Return = PrivateFirefoxHandoff
        let site = PrivateFirefoxEntry.request("private.test")
        let item = PrivateFirefoxProduct("item/v1/target/12345678/1")!
        let demo = PrivateFirefoxProduct("item/v1/sandbox/flat-stone-34-white/1")!
        precondition(Return(.settings, ticket: 1) == nil && Return(site, ticket: 0) == nil)
        precondition(Return(.product(demo), ticket: 2) == nil)
        precondition(Return(.request("https://private.test"), ticket: 1) == nil)
        precondition(Return.Step(rawValue: -1) == nil && Return.Step(rawValue: 4) == nil)
        precondition(Return.Step(rawValue: 0) == .close && Return.Step(rawValue: 1) == .resume)
        precondition(Return.Step(rawValue: 2) == .down && Return.Step(rawValue: 3) == .up)
        func frame(_ host: String?, _ status: PrivateFirefoxStatus = .ready, focus: Bool = true) -> PrivateFirefoxReply {
            PrivateFirefoxReply(jpeg: Data([1]), host: host, vault: focus, card: false, status: status)
        }
        var chat = Return(site, ticket: .max)!
        let ready = frame("private.test")
        precondition(!chat.matches(ready))
        chat.launched(.frame)
        precondition(!chat.matches(ready))
        chat.launched(.navigate("private.test"))
        precondition(chat.matches(ready) && chat.message.hasPrefix("Continue the task from private.test. "))
        precondition(chat.scroll(.resume, on: ready) == nil && chat.scroll(.close, on: ready) == nil)
        for unsafe in [frame(nil), frame("www.private.test"), frame("private.test", .stale),
                       frame("private.test", .sent), frame("private.test", .unavailable), frame("private.test", focus: false)] {
            precondition(chat.scroll(.up, on: unsafe) == nil && chat.scroll(.down, on: unsafe) == nil)
        }
        precondition(chat.scroll(.up, on: ready) == .scroll(x: 400, y: 520, steps: -3))
        precondition(chat.scroll(.down, on: ready) == .scroll(x: 400, y: 520, steps: 3))
        var product = Return(.product(item), ticket: 123)!
        product.launched(.listing(PrivateFirefoxProduct("item/v1/target/12345679/1")!))
        precondition(!product.matches(frame(item.host)))
        product.launched(.listing(item))
        precondition(product.matches(frame(item.host)) && !product.matches(ready))
        precondition(product.message == "Continue the task from item/v1/target/12345678/1. My private Firefox tab stays open. You can suggest a step with jcode-private://step/resume, jcode-private://step/down or jcode-private://step/up as a Markdown link. No order or account action is authorized.")
    }

    static func launch() {
        var opening = PrivateFirefoxLaunch.idle
        precondition(opening.take(openSuggestion: true) == nil && opening.take(openSuggestion: false) == nil)
        opening = .authenticated(.settings)
        precondition(opening.take(openSuggestion: true) == nil)
        guard case .frame? = opening.take(openSuggestion: false) else { preconditionFailure() }
        opening = .authenticated(.request("demo.test"))
        var blank = opening
        guard case .frame? = blank.take(openSuggestion: false) else { preconditionFailure() }
        precondition(blank.take(openSuggestion: true) == nil)
        guard let command = opening.take(openSuggestion: true) else { preconditionFailure() }
        let packet = try? PrivateFirefoxWire().request(command)
        precondition(packet == Data([UInt8(ascii: "H"), 0, 0, 0, 0]) + Data("demo.test".utf8))
        precondition(opening.take(openSuggestion: true) == nil && opening.take(openSuggestion: false) == nil)
    }

    static func entry() {
        func decode(_ name: String) -> PrivateFirefoxEntry? { name.withCString { PrivateFirefoxEntry($0) } }
        precondition(PrivateFirefoxEntry(nil) == .settings && decode("") == nil)
        precondition(decode("demo.test") == .request("demo.test"))
        let long = String(repeating: "a", count: 60) + "." + String(repeating: "b", count: 54) + ".test"
        precondition(long.utf8.count == 120 && decode(long) == .request(long))
        for invalid in ["invalid", " ", "https://demo.test", "demo.test/", "demo.test:443", "xn--demo.test", long + "x"] {
            precondition(decode(invalid) == nil)
        }
        // Invalid bytes must not silently fall through to trusted settings.
        let invalid: [CChar] = [-1, 0]
        precondition(invalid.withUnsafeBufferPointer { PrivateFirefoxEntry($0.baseAddress) } == nil)
    }

    static func products() {
        let demo = "item/v1/sandbox/flat-stone-34-white/1"
        func decode(_ name: String) -> PrivateFirefoxEntry? { name.withCString { PrivateFirefoxEntry($0) } }
        for (suffix, host) in [("homedepot/329867052/1", "www.homedepot.com"), ("amazon/B0A1B2C3D4/2", "www.amazon.com"),
                               ("walmart/12345/9", "www.walmart.com"), ("target/12345678/1", "www.target.com")] {
            let path = "item/v1/" + suffix
            let product = PrivateFirefoxProduct(path)!
            precondition(product.host == host && !product.isDemo && product.quantity == Int(path.suffix(1)))
            guard let entry = decode(path), entry == .product(product) else { preconditionFailure() }
            var opening = PrivateFirefoxLaunch.authenticated(entry)
            var blank = opening
            precondition(opening.takeDemo() == nil)
            let first = opening.take(openSuggestion: true)!
            precondition(first == .listing(product) && opening.take(openSuggestion: true) == nil)
            precondition(try! PrivateFirefoxWire().request(first) == Data([76,0,0,0,0]) + Data(path.utf8))
            precondition((try? PrivateFirefoxWire(legacy: true).request(first)) == nil)
            precondition(blank.take(openSuggestion: false) == .frame && blank.take(openSuggestion: true) == nil)
        }
        var test = PrivateFirefoxLaunch.authenticated(decode(demo)!)
        precondition(test.take(openSuggestion: true) == nil)
        let item = test.takeDemo()!
        precondition(item.isDemo && test.takeDemo() == nil && test.take(openSuggestion: false) == nil)
        precondition((try? PrivateFirefoxWire().request(.listing(item))) == nil)
        for bad in [demo + "/", demo + "?pay", "item/v1/sandbox/flat-stone-34-white/2", "item/v1/amazon/abcdEFGHIJ/1",
                    "item/v1/target/12345678/９", "item/v1/target/01234567/1", "item/v1/homedepot/329867052/0",
                    "item/v1/walmart/12345/10", "item/v1/walmart/%2f12/1", "item/v1/walmart/12345/01",
                    "item/v2/target/12345678/1", "item/v1/target/12345678/1#approve", "item/v1/other/12345/1"] {
            precondition(decode(bad) == nil)
        }
    }

    static func lease() {
        // Slow replies arriving just before the next 250 ms tick must still
        // leave a full interval for an exact-sequence Quick Fill tap.
        for latency in [0.24, 0.49, 0.74] {
            var clock = PrivateFirefoxLease(started: 0)
            clock.received(.frame, status: .ready, requested: 0, at: latency)
            var gate = PrivateFirefoxFrameGate()
            _ = gate.display(frame(), at: latency)
            precondition(!clock.mayPoll(at: latency + 0.01))
            precondition(!clock.mayPoll(at: latency + 0.24))
            guard case .card? = gate.pin(.card, began: latency + 0.08, polling: false, at: latency + 0.2) else {
                preconditionFailure()
            }
            precondition(clock.mayPoll(at: latency + 0.25))
        }
        var clock = PrivateFirefoxLease(started: 1)
        clock.received(.navigate("demo.test"), status: .ready, requested: 10, at: 12)
        clock.received(.frame, status: .ready, requested: 20, at: 21)
        clock.received(.card, status: .stale, requested: 30, at: 31)
        clock.received(.vault, status: .unavailable, requested: 40, at: 41)
        precondition(clock.deadline == 121 && !clock.mayPoll(at: 121))
        // A held gesture stops polling. A late success cannot revive the lease.
        var held = clock
        held.received(.text("demo"), status: .ready, requested: 120, at: 122)
        precondition(held.deadline == 121)
        clock.received(.card, status: .sent, requested: 50, at: 61)
        precondition(clock.deadline == 170)
        for time in stride(from: 100.0, through: 850, by: 50) {
            clock.received(.tap(x: 1, y: 2), status: .ready, requested: time, at: time + 1)
        }
        precondition(clock.deadline == 901 && !clock.mayPoll(at: 901))
    }

    static func pixels() {
        typealias Pixel = PrivateFirefoxPixel
        for zoom in [0.25, 0.5, 1.0, 2.0, 4.0] {
            let size = CGSize(width: 800 * zoom, height: 1040 * zoom)
            for i in 0..<1040 {
                let point = CGPoint(x: Double(i % 800) * zoom, y: Double(i) * zoom)
                let pixel = Pixel(point, in: size)
                precondition(pixel?.x == i % 800 && pixel?.y == i)
            }
            let corner = Pixel(CGPoint(x: size.width.nextDown, y: size.height.nextDown), in: size)
            precondition(corner?.x == 799 && corner?.y == 1039)
            for point in [CGPoint(x: -1, y: 20), CGPoint(x: 10, y: -1), CGPoint(x: size.width, y: 0),
                          CGPoint(x: 3, y: size.height), CGPoint(x: CGFloat.nan, y: 1)] {
                precondition(Pixel(point, in: size) == nil)
            }
        }
        precondition(Pixel(.zero, in: .zero) == nil)
        precondition(Pixel.scrollSteps(CGPoint(x: 0, y: -20)) == 1)
        precondition(Pixel.scrollSteps(CGPoint(x: 2, y: 88)) == -2)
        precondition(Pixel.scrollSteps(CGPoint(x: 4, y: -1000)) == 8)
        precondition(Pixel.scrollSteps(CGPoint(x: 0, y: 1000)) == -8)
        precondition(Pixel.scrollSteps(CGPoint(x: 40, y: 35)) == nil)
        precondition(Pixel.scrollSteps(CGPoint(x: 0, y: 8)) == nil)
        precondition(Pixel.scrollSteps(CGPoint(x: 0, y: CGFloat.infinity)) == nil)
    }

    static func frame(_ pixels: UInt8 = 1, host: String? = "demo.test", vault: Bool = true, card: Bool = true,
                      status: PrivateFirefoxStatus = .ready, assignCard: Bool = false) -> PrivateFirefoxReply {
        PrivateFirefoxReply(jpeg: Data([pixels]), host: host, vault: vault, card: card, status: status, assignCard: assignCard)
    }

    static func frameLifecycle() {
        var gate = PrivateFirefoxFrameGate()
        let tap = PrivateFirefoxCommand.tap(x: 6, y: 19)
        precondition(gate.accept(tap, began: 0, polling: false, at: 0) == .reject)
        precondition(gate.display(frame(), at: 1) == nil)
        precondition(gate.accept(tap, began: 1, polling: false, at: 1.1) == .reject)
        precondition(gate.accept(tap, began: 1.1, polling: true, at: 1.2) == .wait)
        precondition(gate.accept(.key(.enter), began: 1.2, polling: true, at: 1.3) == .reject)
        // Only an unchanged, timely read can release a single pending input.
        guard case .tap(x: 6, y: 19)? = gate.display(frame(), at: 1.4) else { preconditionFailure() }
        precondition(gate.pending == nil && gate.accept(tap, began: 1.5, polling: false, at: 1.5) == .reject)
        precondition(gate.display(frame(), at: 2) == nil)
        precondition(gate.accept(.text("x"), began: 2.1, polling: true, at: 2.2) == .wait)
        for changed in [frame(2), frame(host: "other.test"), frame(host: nil), frame(vault: false), frame(card: false),
                        frame(status: .stale), frame(status: .unavailable), frame(status: .sent)] {
            var raced = gate
            precondition(raced.display(changed, at: 2.3) == nil && raced.pending == nil)
            precondition(raced.accept(tap, began: 2.2, polling: false, at: 2.4) == .reject)
        }
        var slow = gate
        precondition(slow.display(frame(), at: 4) == nil && slow.pending == nil)
        // Cancel, error, capture and background all invalidate the old session.
        gate.invalidate()
        precondition(gate.pending == nil && gate.display(frame(), at: 3) == nil)
        precondition(gate.accept(tap, began: 2.2, polling: false, at: 3.2) == .reject)
        precondition(gate.accept(.key(.enter), began: 3.1, polling: false, at: 3.2) == .send)
        precondition(gate.accept(.key(.enter), began: 3.2, polling: false, at: 3.3) == .reject)
        precondition(gate.display(frame(vault: false, card: false), at: 4) == nil)
        for command in [PrivateFirefoxCommand.vault, .card, .frame, .close, .navigate("demo.test")] {
            precondition(gate.accept(command, began: 4.1, polling: false, at: 4.2) == .reject)
        }
        precondition(gate.accept(tap, began: 6, polling: false, at: 6.1) == .reject)
    }

    static func cardPin() {
        var gate = PrivateFirefoxFrameGate()
        precondition(gate.pin(.card, began: 8.1, polling: false, at: 8.2) == nil)
        for invalid in [frame(host: nil), frame(host: "demo.test/path"), frame(card: false)] {
            _ = gate.display(invalid, at: 9)
            precondition(gate.pin(.card, began: 9.1, polling: false, at: 9.2) == nil)
        }
        precondition(gate.display(frame(), at: 10) == nil && gate.pinned == nil)
        precondition(gate.accept(.card, began: 10.1, polling: false, at: 10.2) == .reject)
        precondition(gate.pin(.card, began: 10.1, polling: true, at: 10.2) == nil)
        precondition(gate.pin(.card, began: 10, polling: false, at: 10.2) == nil)
        precondition(gate.pin(.card, began: 10.3, polling: false, at: 10.2) == nil)
        precondition(gate.pin(.card, began: 10.1, polling: false, at: 11.6) == nil)
        var waiting = gate
        precondition(waiting.accept(.text("x"), began: 10.1, polling: true, at: 10.2) == .wait)
        precondition(waiting.pin(.card, began: 10.21, polling: false, at: 10.22) == nil)
        var discarded = gate
        discarded.invalidate() // Read completed while the button was still held.
        precondition(discarded.pin(.card, began: 10.1, polling: false, at: 10.2) == nil)
        precondition(discarded.pending == nil && discarded.pinned == nil)
        // Equal pixels do not mean equal sequence numbers. A completed read
        // between touch-down and lift must invalidate Quick Fill, too.
        for replacement in [frame(), frame(2), frame(host: "other.test"), frame(card: false)] {
            var raced = gate
            precondition(raced.display(replacement, at: 10.25) == nil)
            precondition(raced.pin(.card, began: 10.1, polling: false, at: 10.3) == nil && raced.pinned == nil)
        }
        // No second confirmation step, pending action or automatic submission.
        guard case .card? = gate.pin(.card, began: 10.4, polling: false, at: 10.5) else { preconditionFailure() }
        precondition(gate.pinned == .card && gate.frame?.host == "demo.test" && gate.pending == nil)
        precondition(gate.pin(.card, began: 10.6, polling: false, at: 10.7) == nil)
        precondition(gate.accept(.key(.enter), began: 10.6, polling: false, at: 10.7) == .reject)
        for status in [PrivateFirefoxStatus.sent, .stale, .unavailable] {
            var finished = gate
            precondition(finished.display(frame(status: status), at: 11) == nil && finished.pinned == nil)
            precondition(finished.pin(.card, began: 10.9, polling: false, at: 11.2) == nil)
        }
        let oldFocus = gate.focus
        gate.loseFocus() // The system biometric UI is not a background event.
        precondition(gate.pinned == .card && gate.frame?.jpeg == frame().jpeg)
        precondition(!gate.verifyFocus(oldFocus, active: true) && gate.pinned == nil && gate.frame == nil)
        precondition(gate.pin(.card, began: 11.1, polling: false, at: 11.2) == nil)
    }

    static func focus() {
        var gate = PrivateFirefoxFrameGate()
        _ = gate.display(frame(), at: 1)
        let old = gate.focus
        precondition(gate.accept(.key(.enter), began: 1.1, polling: true, at: 1.2) == .wait)
        gate.loseFocus()
        precondition(gate.pending == nil && gate.frame == nil)
        precondition(!gate.verifyFocus(old, active: true))
        let fresh = gate.focus
        precondition(!gate.verifyFocus(fresh, active: false))
        precondition(gate.verifyFocus(fresh, active: true) && gate.display(frame(), at: 2) == nil)
        precondition(gate.accept(.text("x"), began: 1.1, polling: false, at: 2.1) == .reject)
    }

    static func cardTargets() {
        let manager = frame(host: nil, vault: false, card: false, assignCard: true)
        let unknown = frame(host: nil, vault: false, card: false)
        precondition(frame().cardAction == .fill("demo.test") && manager.cardAction == .assign)
        for invalid in [unknown, frame(host: nil), frame(card: false), frame(assignCard: true),
                        frame(host: nil, vault: true, card: false, assignCard: true),
                        frame(host: nil, assignCard: true), frame(card: false, assignCard: true)] {
            var gate = PrivateFirefoxFrameGate()
            precondition(invalid.cardAction == nil && gate.display(invalid, at: 1) == nil)
            precondition(gate.pin(.card, began: 1.1, polling: false, at: 1.2) == nil)
        }
        // Identical host, pixels and ordinary flags, but an assignment-only
        // change must still cancel a pending input in either direction.
        for (before, after) in [(unknown, manager), (manager, unknown), (frame(), manager), (manager, frame())] {
            var gate = PrivateFirefoxFrameGate()
            precondition(gate.display(before, at: 1) == nil)
            precondition(gate.accept(.key(.enter), began: 1.1, polling: true, at: 1.2) == .wait)
            precondition(gate.display(after, at: 1.3) == nil && gate.pending == nil)
            precondition(gate.pin(.card, began: 1.1, polling: false, at: 1.4) == nil)
        }
        var gate = PrivateFirefoxFrameGate()
        precondition(gate.display(manager, at: 1) == nil)
        precondition(gate.accept(.vault, began: 1.1, polling: false, at: 1.2) == .reject)
        precondition(gate.pin(.card, began: 1.1, polling: true, at: 1.2) == nil)
        guard case .card? = gate.pin(.card, began: 1.3, polling: false, at: 1.4) else { preconditionFailure() }
        gate.loseFocus()
        precondition(gate.pinned == .card && gate.frame?.cardAction == .assign && gate.pending == nil)
        precondition(gate.pin(.card, began: 1.5, polling: false, at: 1.6) == nil)

        #if !canImport(ImageIO)
        // Linux Wire accepts marker-only image fixtures. Exercise actual
        // command dispatch, never the network, biometrics or browser.
        let cases: [(UInt8, String, UInt8)] = [(2, "demo.test", 67), (4, "", 66)]
        for (flags, host, kind) in cases {
            let packet = Data([74, 0, 0, 0, 1, 0, flags, UInt8(host.utf8.count)]) + Data(host.utf8) + Data([255, 216, 255, 217])
            var wire = PrivateFirefoxWire(), gate = PrivateFirefoxFrameGate()
            guard let reply = try? wire.reply(packet, to: .frame), gate.display(reply, at: 2) == nil,
                  let command = gate.pin(.card, began: 2.1, polling: false, at: 2.2) else { preconditionFailure() }
            precondition((try? wire.request(command)) == Data([kind, 0, 0, 0, 1]))
        }
        #endif
    }

    static func identityTargets() {
        let both = PrivateFirefoxReply(jpeg: frame().jpeg, host: "demo.test", vault: true, card: true,
                                       status: .ready, identity: true)
        let setup = PrivateFirefoxReply(jpeg: both.jpeg, host: nil, vault: false, card: false, status: .ready,
                                        assignCard: true, assignIdentity: true)
        precondition(both.identityAction == .fill("demo.test") && setup.identityAction == .assign)
        for target in [both, setup] {
            var gate = PrivateFirefoxFrameGate()
            _ = gate.display(frame(), at: 1)
            precondition(gate.pin(.identity, began: 1.1, polling: false, at: 1.2) == nil)
            precondition(gate.changedTarget(target))
            _ = gate.display(target, at: 2)
            precondition(gate.accept(.identity, began: 2.1, polling: false, at: 2.2) == .reject)
            precondition(gate.pin(.identity, began: 2.1, polling: true, at: 2.2) == nil)
            _ = gate.display(target, at: 2.3)
            precondition(gate.pin(.identity, began: 2.1, polling: false, at: 2.4) == nil)
            precondition(gate.pin(.identity, began: 2.5, polling: false, at: 2.6) == .identity)
            precondition(gate.pin(.card, began: 2.7, polling: false, at: 2.8) == nil)
            let old = gate.focus
            gate.loseFocus()
            precondition(gate.pinned == .identity && !gate.verifyFocus(old, active: true))
            precondition(gate.frame == nil && gate.pinned == nil)
        }
    }

    static func keyboard() {
        var draft = PrivateFirefoxDraft()
        for invalid in ["", "\n", "\t", "\r", "\u{7f}", "é", "🙂", "paste"] {
            precondition(!draft.append(invalid))
        }
        precondition(draft.text == nil)
        for _ in 0..<128 { precondition(draft.append("~")) }
        precondition(!draft.append("a") && draft.count == 128)
        draft.delete()
        precondition(draft.append(" "))
        let text = String(repeating: "~", count: 127) + " "
        var gate = PrivateFirefoxFrameGate()
        _ = gate.display(frame(), at: 10)
        precondition(gate.accept(.text(draft.text!), began: 9, polling: false, at: 10.1) == .reject)
        precondition(draft.text == text && draft.count == 128)
        precondition(!gate.changedTarget(frame(2)))
        for target in [frame(status: .stale), frame(host: "next.test"), frame(card: false), frame(vault: false)] {
            precondition(gate.changedTarget(target))
        }
        draft.clear()
        precondition(draft.text == nil && draft.count == 0)
        precondition(draft.append("x"))
        draft.clear()
        precondition(draft.text == nil)
    }
}
