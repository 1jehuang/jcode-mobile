// Host-side check from ios-ext, without UIKit or a connected phone:
// mkdir -p .build && swiftc -swift-version 6 Sources/JcodeBridge/InlineHTML.swift Tests/InlineHTMLTests.swift -o .build/inline-tests && .build/inline-tests
import Foundation

@main
struct InlineHTMLTests {
    static func decode(_ json: String) -> [HTMLSurfaceItem]? {
        Array(json.utf8).withUnsafeBufferPointer { HTMLSurfaceItem.decode($0.baseAddress, $0.count) }
    }

    static func policies() {
        func source(_ web: String) -> PreviewSource? {
            let json = #"{"title":"Demo","document":"<p>demo</p>","web":\#(web)}"#
            return try? JSONDecoder().decode(PreviewSource.self, from: Data(json.utf8))
        }
        precondition(source("false")?.policy() == .offline && source("null")?.policy() == .offline)
        precondition(source("1") == nil && source(#""true""#) == nil)
        let web = source("true")!
        precondition(web.policy() == .web && web.policy(snapshot: true) == .snapshot)
        precondition(HTMLPolicy.web.interactive && HTMLPolicy.offline.interactive && !HTMLPolicy.snapshot.interactive)
        precondition(HTMLPolicy.snapshot.rules == HTMLPolicy.offline.rules)

        struct Rule: Decodable {
            let trigger: [String: String]
            let action: [String: String]
        }
        for policy in [HTMLPolicy.web, .offline, .snapshot] {
            let rules = try! JSONDecoder().decode([Rule].self, from: Data(policy.rules.utf8))
            precondition(rules.allSatisfy { $0.action == ["type": "block"] })
            func blocked(_ url: String) -> Bool {
                rules.contains { url.range(of: $0.trigger["url-filter"]!, options: [.regularExpression, .caseInsensitive]) != nil }
            }
            for url in ["file:///tmp/x", "Content://files/x", "ftp://host/x", "http://example.org/", "ws://host/"] {
                precondition(blocked(url), url)
            }
            for url in ["https://cdn.example.org/x.js", "WSS://host/"] {
                precondition(blocked(url) == (policy != .web), url)
            }
            for url in ["about:blank", "about:srcdoc", "data:text/plain,test", "blob:null/id"] {
                precondition(!blocked(url), url)
            }
        }
        precondition(HTMLPolicy.allowsNavigation("about:blank", mainFrame: true, committed: false))
        precondition(!HTMLPolicy.allowsNavigation("about:blank", mainFrame: true, committed: true))
        precondition(!HTMLPolicy.allowsNavigation("about:srcdoc", mainFrame: true, committed: false))
        precondition(HTMLPolicy.allowsNavigation("about:srcdoc", mainFrame: false, committed: true))
        precondition(!HTMLPolicy.allowsNavigation("about:blank", mainFrame: nil, committed: false))
        for url in ["https://example.org", "jcode://new", "javascript:alert(1)", "file:///", "data:text/html,test", "about:blank?x"] {
            precondition(!HTMLPolicy.allowsNavigation(url, mainFrame: true, committed: false))
            precondition(!HTMLPolicy.allowsNavigation(url, mainFrame: false, committed: true))
        }
    }

    static func actions() {
        var activation = HTMLActivation()
        let now = DispatchTime.now()
        precondition(!activation.consume(mainFrame: true, at: now))
        activation.begin(at: now)
        precondition(!activation.consume(mainFrame: false, at: now + .milliseconds(100)))
        precondition(activation.consume(mainFrame: true, at: now + .milliseconds(200)))
        precondition(!activation.consume(mainFrame: true, at: now + .milliseconds(300)))
        activation.begin(at: now)
        precondition(!activation.consume(mainFrame: true, at: now + .milliseconds(1501)))
        activation.begin(at: now + .seconds(1))
        precondition(!activation.consume(mainFrame: true, at: now))

        func message(_ action: String, _ value: String) -> String {
            let data = try! JSONSerialization.data(withJSONObject: ["id": 1, "action": action, "value": value])
            return String(decoding: data, as: UTF8.self)
        }
        let sample = "  Café\n🍕  "
        precondition(HTMLAction(message("share", sample)) == .share(sample))
        precondition(HTMLAction(message("copyToClipboard", sample)) == .copyToClipboard(sample))
        let prompt = HTMLAction(message("sendPrompt", sample))!
        precondition(prompt == .sendPrompt(sample))
        precondition(prompt.queueDraft(using: { bytes, count in
            let text = String(decoding: UnsafeBufferPointer(start: bytes, count: count), as: UTF8.self)
            return text == "  Café\n🍕  " ? 1 : 0
        }))
        precondition(!prompt.queueDraft(using: nil))
        precondition(!prompt.queueDraft(using: { _, _ in 0 }))
        precondition(!prompt.queueDraft(using: { _, _ in 2 }))
        precondition(!HTMLAction.share(sample).queueDraft(using: { _, _ in preconditionFailure() }))
        precondition(HTMLAction(#"{"id":2147483647,"action":"share","value":"x"}"#) == .share("x"))
        let max = String(repeating: "🍕", count: 1024)
        precondition(HTMLAction(message("sendPrompt", max)) == .sendPrompt(max))
        precondition(HTMLAction(message("sendPrompt", max + "x")) == nil)
        let raw = message("share", sample)
        let padded = raw + String(repeating: " ", count: 32 * 1024 - raw.utf8.count)
        precondition(HTMLAction(padded) == .share(sample) && HTMLAction(padded + " ") == nil)
        precondition(HTMLAction(["id": 1, "action": "share", "value": "x"] as [String: Any]) == nil)
        for id in ["0", "-1", "1.1", "2147483648", "true", "null", #""1""#] {
            precondition(HTMLAction(#"{"id":\#(id),"action":"share","value":"x"}"#) == nil, id)
        }
        for bad in ["", "{}", "null", "[]", "not json", message("send", "x"), message("share", ""), message("sendPrompt", " \n\t"),
                    #"{"id":1,"action":"share","value":42}"#, #"{"action":"share","value":"x"}"#] {
            precondition(HTMLAction(bad) == nil, bad)
        }

        for url in ["https://example.org/", "HTTP://docs.example.org:8080/a%20b?q=a@b#test", "https://localhost:443",
                    "https://[2001:db8::1]:8443/", "http://127.0.0.1", "https://xn--bcher-kva.example/"] {
            precondition(HTMLAction(message("openURL", url)) == .openURL(URL(string: url)!), url)
        }
        for url in ["", "//example.org", "https:example.org", "https://", "https:///path", "https://:80/",
                    "jcode://new?text=x", "javascript:alert(1)", "data:text/plain,x", "mailto:a@b.c", "tel:123",
                    "file:///secret", "content://external", "ftp://host", "wss://host", "https://user@example.org/",
                    "https://user:p@example.org/", "https://@example.org", "http://a%40b.com", "http://host%2Fbad",
                    "https://example.org\\@evil.org", "https://example.org/hello world", "https://bad\n.example",
                    "https://example.org/\u{7f}", "https://example.org/%0D%0A", "http://.", "http://-.org",
                    "http://a..b", "http://.host", "http://[bad]", "http://999.0.0.1", "https://example.org:0",
                    "https://host:", "https://host:65536", "https://host:99999999999999999999999"] {
            precondition(HTMLAction(message("openURL", url)) == nil, url)
        }
    }

    static func deferredMounts() {
        func item(_ frame: String, clip: String = "[0,0,844,844]", document: String? = nil, id: UInt64 = 42) -> HTMLSurfaceItem {
            let source = document.map { #", "source":{"title":"Card","document":"\#($0)","web":true}"# } ?? ""
            let batch = #"[{"id":\#(id),"frame":\#(frame),"clip":\#(clip)\#(source)}]"#
            return decode(batch)!.first!
        }
        let portrait = CGRect(x: 0, y: 0, width: 390, height: 844)
        let landscape = CGRect(x: 0, y: 0, width: 844, height: 390)
        let fresh = item("[10,80,320,200]", document: "keep")
        var pending = fresh.updating(nil)!
        // No active scene at insertion. Multiple source-less moves supersede
        // the geometry without losing the only copy of the document.
        precondition(pending.layout(in: nil) == nil)
        let moving = item("[5,120,320,200]")
        pending = moving.updating(pending)!
        pending = item("[400,65,320,200]").updating(pending)!
        precondition(pending.layout(in: portrait) == nil && pending.layout(in: .zero) == nil)
        precondition(pending.layout(in: landscape)?.visible == CGRect(x: 400, y: 65, width: 320, height: 200))
        let source = pending.takeSource()!
        precondition(source.policy() == .web && source.document == "keep")
        // A running card keeps its WKWebView across external-browser handoff
        // and a temporary clip mismatch. No move may resurrect a consumed source.
        pending = moving.updating(pending)!
        precondition(pending.layout(in: nil) == nil && pending.source == nil)
        pending = item("[5,120,320,200]", clip: "[0,330,390,80]").updating(pending)!
        precondition(pending.layout(in: portrait) == nil)
        pending = moving.updating(pending)!
        precondition(pending.layout(in: portrait)?.body == CGRect(x: 5, y: 120, width: 320, height: 200))
        precondition(pending.takeSource() == nil)
        // An explicit new insertion starts afresh. An orphaned move, empty
        // document or malformed rectangle remains a hard error, even inactive.
        precondition(fresh.updating(pending)?.source?.document == "keep")
        precondition(moving.updating(nil) == nil)
        precondition(item("[0,0,10,10]", id: 43).updating(pending) == nil)
        precondition(item("[0,0,10,10]", document: "").updating(nil) == nil)
        precondition(item("[0,0,0,10]").updating(pending) == nil)
        precondition(item("[0,0,10,10]", clip: "[0,0,-1,1]").updating(pending) == nil)
    }

    // GPUI presents Metal before its display-link callback returns. No run-loop
    // turn separates sending a batch from sampling the overlay for that frame.
    @MainActor static func presentationOrder() {
        let updates = HTMLSurfaceUpdates()
        var placed: [CGFloat] = []
        var card: HTMLSurfaceItem?
        let apply: @MainActor @Sendable ([HTMLSurfaceItem]) -> Void = { items in
            guard let item = items.first else { card = nil; placed.append(-1); return }
            card = item.updating(card)!
            precondition(card?.source?.document == "keep")
            let layout = card!.layout(in: CGRect(x: 0, y: 0, width: 390, height: 844))!
            precondition(layout.visible.minY == max(90, layout.body.minY))
            placed.append(layout.body.minY)
        }
        @Sendable func send(_ json: String) -> Int32 {
            Array(json.utf8).withUnsafeBufferPointer { updates.submit($0.baseAddress, $0.count, apply) }
        }
        // A worker can finish decoding an insertion before main gets to drain it.
        // A same-frame move must not skip that insertion or be replayed behind it.
        let queued = DispatchSemaphore(value: 0)
        DispatchQueue.global().async {
            precondition(send(#"[{"id":1,"frame":[0,96,320,260],"clip":[0,90,390,600],"source":{"title":"Card","document":"keep"}}]"#) == 1)
            queued.signal()
        }
        precondition(queued.wait(timeout: .now() + 5) == .success)
        var expected: [CGFloat] = [96]
        for y: CGFloat in [93.5, 90, 89.75, 84, 87.25, 92] {
            precondition(send(#"[{"id":1,"frame":[0,\#(y),320,260],"clip":[0,90,390,600]}]"#) == 1)
            expected.append(y)
            precondition(placed == expected, "Overlay not ready for Metal presentation: \(placed) vs \(expected)")
        }
        precondition(send("[]") == 1 && card == nil && placed == expected + [-1])
        precondition(send("{bad") == 0 && placed == expected + [-1, -1])
    }

    static func main() {
        presentationOrder()
        policies()
        actions()
        deferredMounts()
        let window = CGRect(x: 0, y: 0, width: 390, height: 844)
        let inserted = decode(#"[{"id":18446744073709551615,"frame":[10.5,-70,360,320],"clip":[0,90,390,600],"source":{"title":"Café","document":"<p>☕</p>"}}]"#)!.first!
        // Rust may free both the JSON and its document as soon as the call returns.
        precondition(inserted.id == .max && inserted.source?.title == "Café")
        precondition(inserted.source?.document == "<p>☕</p>")
        precondition(inserted.source?.policy() == .offline)
        let first = inserted.layout(in: window)!
        precondition(first.body == CGRect(x: 10.5, y: -70, width: 360, height: 320))
        precondition(first.visible == CGRect(x: 10.5, y: 90, width: 360, height: 160))
        let moved = decode(#"[{"id":18446744073709551615,"frame":[-20,650,360,320],"clip":[-10,655,315,280]}]"#)!.first!
        precondition(moved.id == inserted.id && moved.source == nil)
        let second = moved.layout(in: window)!
        precondition(first.body.size == second.body.size)
        precondition(second.visible == CGRect(x: 0, y: 655, width: 305, height: 189))

        for frame in ["[]", "[0,1,2]", "[0,1,2,3,4]", "[0,0,-1,2]", "[0,0,0,1]", "[0,0,1e30,2]", "[400,0,50,50]"] {
            let invalid = decode("[{\"id\":1,\"frame\":\(frame),\"clip\":[0,0,390,844]}]")!.first!
            precondition(invalid.layout(in: window) == nil)
        }
        func batch(_ ids: [Int]) -> String {
            "[" + ids.map { "{\"id\":\($0),\"frame\":[0,0,1,1],\"clip\":[0,0,1,1]}" }.joined(separator: ",") + "]"
        }
        precondition(decode("[]")?.isEmpty == true)
        precondition(decode(batch([1, 2, 3, 4]))?.count == 4)
        for json in ["", "{bad", "[{}]", batch([0]), batch([-1]), batch([1, 1]), batch([1, 2, 3, 4, 5])] {
            precondition(decode(json) == nil)
        }
        precondition(HTMLSurfaceItem.decode(nil, 12) == nil)
        let limit = "[]" + String(repeating: " ", count: 10_500_000 - 2)
        precondition(decode(limit)?.isEmpty == true && decode(limit + " ") == nil)

        precondition(HTMLSurfaceItem.measurement("jc-size:390:844") == CGSize(width: 390, height: 844))
        precondition(HTMLSurfaceItem.measurement("jc-size:1:65535") == CGSize(width: 1, height: 65_535))
        precondition(HTMLSurfaceItem.measurement("jc-size:65535:65535") == CGSize(width: 65_535, height: 65_535))
        precondition(HTMLSurfaceItem.measurement(nil) == nil)
        for title in ["", "Café", "jc-size:123", "jc-size::2", "jc-size:01:2", "jc-size:1:+2", "jc-size:1:-2",
                      "jc-size:1:0", "jc-size:0:1", "jc-size:65536:1", "jc-size:1:65536", "jc-size:1.0:2",
                      "jc-size:1: 2", "jc-size:1:2\n", "jc-size:1:2:", "jc-size:1:2:3", "jc-size:１:2", "JC-SIZE:1:2"] {
            precondition(HTMLSurfaceItem.measurement(title) == nil, title)
        }

        let down = CGPoint(x: 1, y: 10), up = CGPoint(x: 2, y: -10)
        for direction in [down, up] {
            precondition(HTMLSurfaceItem.pansChat(direction, offset: 0, overflow: 0))
            precondition(HTMLSurfaceItem.pansChat(direction, offset: 0, overflow: -20))
            precondition(HTMLSurfaceItem.pansChat(direction, offset: 0, overflow: 0.25))
            precondition(!HTMLSurfaceItem.pansChat(direction, offset: 30, overflow: 60))
        }
        precondition(HTMLSurfaceItem.pansChat(down, offset: 0, overflow: 60))
        precondition(!HTMLSurfaceItem.pansChat(up, offset: 0, overflow: 60))
        precondition(HTMLSurfaceItem.pansChat(up, offset: 59.75, overflow: 60))
        precondition(!HTMLSurfaceItem.pansChat(down, offset: 60, overflow: 60))
        for sliderOrTap in [CGPoint.zero, CGPoint(x: 15, y: 4), CGPoint(x: -10, y: -5), CGPoint(x: 4, y: -4)] {
            precondition(!HTMLSurfaceItem.pansChat(sliderOrTap, offset: 0, overflow: 0))
        }
    }
}
