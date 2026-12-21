// From ios-ext, without AVFoundation, media fixtures or network access:
// mkdir -p .build && swiftc -swift-version 6 Sources/JcodeBridge/{VideoPlayback,VideoSheet}.swift Tests/VideoSheetTests.swift -o .build/video-sheet-tests && timeout 10 .build/video-sheet-tests
import Foundation

@main
struct VideoSheetTests {
    static func main() {
        timing()
        layout()
        var output: UInt8 = 42
        precondition(VideoSheet.run([1], 1, "video/mp4", &output, 1) { _, _ in
            preconditionFailure("must not run on main")
        } == 0 && output == 42)
        let done = DispatchSemaphore(value: 0)
        DispatchQueue.global().async {
            byteLimits()
            timeout()
            done.signal()
        }
        precondition(done.wait(timeout: .now() + 5) == .success)
    }

    static func timing() {
        for duration in [-1, Double.nan, .infinity, -.infinity, 86_401, .greatestFiniteMagnitude] {
            precondition(VideoSheet.offsets(duration: duration).isEmpty)
            precondition(VideoSheet.timestamp(duration) == nil)
        }
        precondition(VideoSheet.offsets(duration: 0).isEmpty)
        precondition(VideoSheet.offsets(duration: 0.1) == [0.05])
        precondition(VideoSheet.offsets(duration: 12) == [1, 3, 5, 7, 9, 11])
        for duration in [0.01, 0.2, 0.5, 0.99, 1, 3.2, 86_400] {
            let times = VideoSheet.offsets(duration: duration)
            precondition((1...6).contains(times.count))
            precondition(times.first! > 0 && times.last! < duration)
            precondition(zip(times, times.dropFirst()).allSatisfy { $0 < $1 })
        }
        precondition(VideoSheet.timestamp(0) == "0:00.00")
        precondition(VideoSheet.timestamp(59.999) == "1:00.00")
        precondition(VideoSheet.timestamp(61.234) == "1:01.23")
    }

    static func layout() {
        precondition(VideoSheet.canDecode(CGSize(width: 2160, height: 3840)))
        precondition(!VideoSheet.canDecode(CGSize(width: 4096, height: 4096)))
        for edge: CGFloat in [0, -1, 4097, .infinity, .nan] {
            precondition(!VideoSheet.canDecode(CGSize(width: edge, height: 100)))
        }
        precondition(VideoSheetLayout(width: 1, height: 1, count: 0) == nil)
        precondition(VideoSheetLayout(width: 1, height: 1, count: 7) == nil)
        precondition(VideoSheetLayout(width: 0, height: 1, count: 1) == nil)
        precondition(VideoSheetLayout(width: 1, height: .max, count: 1) == nil)
        let portrait = VideoSheetLayout(width: 540, height: 960, count: 6)!
        let landscape = VideoSheetLayout(width: 960, height: 540, count: 6)!
        precondition(portrait.rect(at: 0).minY == portrait.rect(at: 2).minY && portrait.rect(at: 3).minY == 0)
        precondition(landscape.rect(at: 0).minY == landscape.rect(at: 1).minY && landscape.rect(at: 2).minY > 0)
        precondition(portrait.rect(at: 0).height >= 850 && landscape.rect(at: 0).width >= 900)
        for (w, h) in [(540, 960), (960, 540), (960, 960), (1, 960), (960, 1), (1, 1)] {
            for count in 1...6 {
                let layout = VideoSheetLayout(width: w, height: h, count: count)!
                let bounds = CGRect(x: 0, y: 0, width: layout.width, height: layout.height)
                precondition(layout.width <= 1920 && layout.height <= 1920)
                precondition(bounds.contains(layout.header) && layout.header.width >= 480)
                var occupied = [layout.header]
                for index in 0..<count {
                    let frame = layout.rect(at: index), label = layout.label(at: index)
                    precondition(label.width >= 160 && label.minY == frame.maxY)
                    if index > 0 {
                        let previous = layout.rect(at: index - 1)
                        precondition(frame.minY < previous.minY ||
                                     (frame.minY == previous.minY && frame.minX > previous.minX))
                    }
                    for rect in [frame, label] {
                        precondition(!rect.isEmpty && bounds.contains(rect))
                        precondition(occupied.allSatisfy { $0.intersection(rect).isEmpty })
                        occupied.append(rect)
                    }
                }
            }
        }
    }

    static func byteLimits() {
        let invalid: @Sendable (VideoResource, Int) async -> Data? = { _, _ in preconditionFailure() }
        var output = [UInt8](repeating: 42, count: 4)
        precondition(VideoSheet.run([1], 1, "video/mp4", nil, 1, render: invalid) == 0)
        precondition(VideoSheet.run([1], 1, "video/mp4", &output, -1, render: invalid) == 0)
        precondition(VideoSheet.run([1], 1, "text/plain", &output, 4, render: invalid) == 0)
        precondition(VideoSheet.run([1], .max, "video/mp4", &output, 4, render: invalid) == 0)
        precondition(VideoSheet.run([1], 1, "video/mp4", &output, 4) { _, _ in throw CancellationError() } == 0)
        for data: Data? in [nil, Data(), Data([1, 2, 3, 4])] {
            precondition(VideoSheet.run([1], 1, "video/mp4", &output, 3) { _, limit in
                precondition(limit == 3)
                return data
            } == 0)
        }
        precondition(output == [42, 42, 42, 42])
        precondition(VideoSheet.run([1, 2], 2, "video/quicktime", &output, 3) { resource, _ in
            precondition(!Thread.isMainThread && resource.data == Data([1, 2]))
            return Data([3, 4, 5])
        } == 3 && output == [3, 4, 5, 42])
        let cap = 1536 * 1024
        var large = [UInt8](repeating: 42, count: cap + 1)
        precondition(VideoSheet.run([1], 1, "video/webm", &large, cap + 1) { _, limit in
            precondition(limit == cap)
            return Data(repeating: 0, count: limit + 1)
        } == 0 && large[0] == 42)
        precondition(VideoSheet.run([1], 1, "video/mp4", &large, cap) { _, limit in
            Data(repeating: 0, count: limit)
        } == cap && large[cap - 1] == 0 && large[cap] == 42)
    }

    static func timeout() {
        // A late decoder must keep the slot but cannot access either Rust buffer.
        let cancelled = DispatchSemaphore(value: 0), release = DispatchSemaphore(value: 0)
        var input: UInt8 = 1, output: UInt8 = 42
        let count = VideoSheet.run(&input, 1, "video/mp4", &output, 1, deadline: .now() + 0.25) { resource, _ in
            await withTaskCancellationHandler {
                precondition(release.wait(timeout: .now() + 2) == .success)
                precondition(Task.isCancelled && resource.data == Data([1]))
                return Data([2])
            } onCancel: {
                cancelled.signal()
            }
        }
        precondition(count == 0 && output == 42)
        precondition(cancelled.wait(timeout: .now() + 1) == .success)
        input = 9
        precondition(VideoSheet.run(&input, 1, "video/mp4", &output, 1) { _, _ in preconditionFailure() } == 0)
        release.signal()
        let deadline = DispatchTime.now() + 1
        var next: UInt8 = 0
        while VideoSheet.run(&input, 1, "video/mp4", &next, 1, render: { _, _ in Data([3]) }) == 0 {
            precondition(DispatchTime.now() < deadline)
            Thread.sleep(forTimeInterval: 0.001)
        }
        precondition(output == 42 && next == 3)
    }
}
