// Linux host check from ios-ext, with synthetic samples and no device APIs:
// mkdir -p .build && swiftc -swift-version 6 Sources/JcodeBridge/VoicePreview.swift Tests/VoicePreviewTests.swift -o .build/preview-tests && timeout 10 .build/preview-tests
import Foundation

private enum Event: Equatable {
    case text(String), terminal, cancelled
}
private let events = AsyncStream<Event>.makeStream()

private func receive(_ id: UInt64, _ bytes: UnsafePointer<UInt8>?, _ count: Int) {
    precondition(id == UInt64.max)
    if let bytes {
        events.continuation.yield(.text(String(decoding: UnsafeBufferPointer(start: bytes, count: count), as: UTF8.self)))
    } else {
        precondition(count == 0)
        events.continuation.yield(.terminal)
    }
}

@main
struct VoicePreviewTests {
    // The slot becomes reusable once the preceding worker exits.
    @MainActor private static func mock(
        _ transcribe: @escaping @Sendable (VoicePreview.Input, (String) -> Void) async throws -> Void
    ) async -> UnsafeMutableRawPointer {
        while true {
            if let preview = VoicePreview(.max, receive, transcribe: transcribe) {
                return Unmanaged.passRetained(preview).toOpaque()
            }
            await Task.yield()
        }
    }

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

        let unavailable = await mock { _, _ in }
        let failure = await results.next()
        precondition(failure == .terminal)
        precondition(jcode_voice_preview_push(unavailable, frame, 1) == 0)
        jcode_voice_preview_stop(unavailable)

        // EOF must not wait for startup or discard queued audio. The last word
        // arrives only after the mock has read all the way through EOF.
        let startup = AsyncStream<Void>.makeStream()
        let review = await mock { input, report in
            for await _ in startup.stream {}
            var received: [[Int16]] = []
            for await samples in input {
                received.append(samples)
                if received.count == 1 { report("last") }
            }
            precondition(received == [[1], [2]])
            report("last word")
        }
        let isRetained = { [weak preview = Unmanaged<VoicePreview>.fromOpaque(review).takeUnretainedValue()] in
            preview != nil
        }
        precondition(jcode_voice_preview_push(review, [1], 1) == 1)
        precondition(jcode_voice_preview_push(review, [2], 1) == 1)
        jcode_voice_preview_finish(review)
        precondition(isRetained())
        startup.continuation.finish()
        for expected in [Event.text("last"), .text("last word"), .terminal] {
            let result = await results.next()
            precondition(result == expected)
        }
        jcode_voice_preview_stop(review)
        precondition(!isRetained())

        // Normal cloud completion and timeout during a drain both discard late
        // words and suppress the terminal callback.
        for draining in [false, true] {
            let hold = AsyncStream<Void>.makeStream()
            let pending = await mock { input, report in
                for await _ in input { report("live") }
                if draining {
                    report("draining")
                    for await _ in hold.stream {}
                }
                precondition(Task.isCancelled)
                report("discarded")
                events.continuation.yield(.cancelled)
            }
            precondition(jcode_voice_preview_push(pending, frame, 1) == 1)
            let live = await results.next()
            precondition(live == .text("live"))
            if draining {
                jcode_voice_preview_finish(pending)
                let tail = await results.next()
                precondition(tail == .text("draining"))
            }
            jcode_voice_preview_stop(pending)
            let stopped = await results.next()
            precondition(stopped == .cancelled)
        }

        let failed = await mock { input, report in
            for await _ in input { report("partial") }
            throw CancellationError()
        }
        precondition(jcode_voice_preview_push(failed, frame, 1) == 1)
        jcode_voice_preview_finish(failed)
        let partial = await results.next()
        let terminal = await results.next()
        precondition(partial == .text("partial") && terminal == .terminal)
        jcode_voice_preview_stop(failed)
    }
}
