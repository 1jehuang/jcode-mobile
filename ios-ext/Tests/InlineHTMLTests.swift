// Host-side check from ios-ext, without UIKit or a connected phone:
// mkdir -p .build && swiftc -swift-version 6 Sources/JcodeBridge/InlineHTML.swift Tests/InlineHTMLTests.swift -o .build/inline-tests && .build/inline-tests
import Foundation

@main
struct InlineHTMLTests {
    static func decode(_ json: String) -> [HTMLSurfaceItem]? {
        Array(json.utf8).withUnsafeBufferPointer { HTMLSurfaceItem.decode($0.baseAddress, $0.count) }
    }

    static func main() {
        let window = CGRect(x: 0, y: 0, width: 390, height: 844)
        let inserted = decode(#"[{"id":18446744073709551615,"frame":[10.5,-70,360,320],"clip":[0,90,390,600],"source":{"title":"Café","document":"<p>☕</p>"}}]"#)!.first!
        // Rust may free both the JSON and its document as soon as the call returns.
        precondition(inserted.id == .max && inserted.source?.title == "Café")
        precondition(inserted.source?.document == "<p>☕</p>")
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
            precondition(HTMLSurfaceItem.pansChat(direction, offset: 0, overflow: -20))
            precondition(HTMLSurfaceItem.pansChat(direction, offset: 0, overflow: 0.25))
            precondition(!HTMLSurfaceItem.pansChat(direction, offset: 30, overflow: 60))
        }
        precondition(HTMLSurfaceItem.pansChat(down, offset: 0, overflow: 60))
        precondition(!HTMLSurfaceItem.pansChat(up, offset: 0, overflow: 60))
        precondition(HTMLSurfaceItem.pansChat(up, offset: 59.75, overflow: 60))
        precondition(!HTMLSurfaceItem.pansChat(down, offset: 60, overflow: 60))
        for sliderOrTap in [CGPoint.zero, CGPoint(x: 15, y: 4), CGPoint(x: -10, y: -5)] {
            precondition(!HTMLSurfaceItem.pansChat(sliderOrTap, offset: 0, overflow: 0))
        }
    }
}
