// Linux host check from ios-ext, with synthetic samples and no device APIs:
// mkdir -p .build && swiftc -swift-version 6 Sources/JcodeBridge/VoicePreview.swift Tests/VoicePreviewTests.swift -o .build/preview-tests && timeout 10 .build/preview-tests
import Foundation

private enum Event: Equatable {
    case text(String), unavailable, cancelled
}
private let events = AsyncStream<Event>.makeStream()

private func receive(_ id: UInt64, _ bytes: UnsafePointer<UInt8>?, _ count: Int) {
    precondition(id == UInt64.max)
    if let bytes {
        events.continuation.yield(.text(String(decoding: UnsafeBufferPointer(start: bytes, count: count), as: UTF8.self)))
    } else {
        precondition(count == 0)
        events.continuation.yield(.unavailable)
    }
}

@main
struct VoicePreviewTests {
    static func main() async {
        #if !canImport(Speech)
        precondition(jcode_voice_preview_start(.max, receive) == nil)
        #endif
        let fr = Locale(identifier: "fr_FR"), en = Locale(identifier: "en-US")
        precondition(VoicePreview.preferredEnglish(in: [fr]) == nil)
        precondition(VoicePreview.preferredEnglish(in: [fr, en]) == en)

        var words = VoicePreviewText()
        precondition(words.replace(start: 0, end: 1, text: "he") == "he")
        precondition(words.replace(start: 0, end: 2, text: "hello") == "hello")
        precondition(words.replace(start: 2, end: 3, text: " world") == "hello world")
        precondition(words.replace(start: 2, end: 4, text: "there") == "hello there")
        precondition(words.replace(start: 0, end: 4, text: "") == "")

        let gate = AsyncStream<Void>.makeStream()
        let session = VoicePreview(.max, receive) { input, report in
            for await _ in gate.stream {}
            var frames = input.makeAsyncIterator()
            let first = await frames.next()
            precondition(first == [42, -1]) // Owned copy, not the caller's mutated buffer.
            report("café")
            report("")
            defer { events.continuation.yield(.cancelled) }
            try await Task.sleep(for: .seconds(5))
            preconditionFailure("overflow did not cancel the worker")
        }!
        precondition(VoicePreview(.max, receive) { _, _ in } == nil)
        let handle = Unmanaged.passRetained(session).toOpaque()
        var samples: [Int16] = [42, -1]
        precondition(jcode_voice_preview_push(handle, samples, 2) == 1)
        samples[0] = 0
        gate.continuation.finish()
        var results = events.stream.makeAsyncIterator()
        for expected in [Event.text("café"), .text("")] {
            let result = await results.next()
            precondition(result == expected) // Empty non-null bytes retract all words.
        }
        let frame = [Int16](repeating: 0, count: 800)
        for _ in 0..<32 { precondition(jcode_voice_preview_push(handle, frame, 800) == 1) }
        precondition(jcode_voice_preview_push(handle, frame, 800) == 0)
        let cancelled = await results.next()
        precondition(cancelled == .cancelled)
        precondition(jcode_voice_preview_push(handle, frame, 1) == 0)
        jcode_voice_preview_stop(handle)

        // The slot is reusable once the cancelled worker has exited.
        var unavailable: VoicePreview?
        repeat {
            await Task.yield()
            unavailable = VoicePreview(.max, receive) { _, _ in }
        } while unavailable == nil
        let failure = await results.next()
        precondition(failure == .unavailable)
        precondition(unavailable!.push(frame, 1) == 0)
        unavailable!.stop()
    }
}
