// Optional local words. Rust owns capture, the authoritative relay, and the
// session id that makes a callback racing stop harmless.
import Foundation
#if canImport(Speech) && compiler(>=6.2)
import AVFAudio
import CoreMedia
import Speech
#endif

public typealias VoicePreviewCallback = @Sendable @convention(c) (UInt64, UnsafePointer<UInt8>?, Int) -> Void

// Rust serializes calls on its network worker. No Apple speech work runs there.
@_cdecl("jcode_voice_preview_start")
public func jcode_voice_preview_start(_ id: UInt64, _ callback: @escaping VoicePreviewCallback) -> UnsafeMutableRawPointer? {
    #if canImport(Speech) && compiler(>=6.2)
    if #available(iOS 26, *), let preview = VoicePreview(id, callback, transcribe: transcribe) {
        return Unmanaged.passRetained(preview).toOpaque()
    }
    #endif
    return nil
}

@_cdecl("jcode_voice_preview_push")
public func jcode_voice_preview_push(_ handle: UnsafeMutableRawPointer, _ samples: UnsafePointer<Int16>, _ sampleCount: Int) -> Int32 {
    guard #available(iOS 26, *) else { return 0 }
    return Unmanaged<VoicePreview>.fromOpaque(handle).takeUnretainedValue().push(samples, sampleCount)
}

// Optional EOF for a review draft. Rust still owns the handle until stop.
@_cdecl("jcode_voice_preview_finish")
public func jcode_voice_preview_finish(_ handle: UnsafeMutableRawPointer) {
    guard #available(iOS 26, *) else { return }
    Unmanaged<VoicePreview>.fromOpaque(handle).takeUnretainedValue().finish()
}

@_cdecl("jcode_voice_preview_stop")
public func jcode_voice_preview_stop(_ handle: UnsafeMutableRawPointer) {
    guard #available(iOS 26, *) else { return }
    Unmanaged<VoicePreview>.fromOpaque(handle).takeRetainedValue().stop()
}

@available(iOS 26, *)
final class VoicePreview {
    typealias Input = AsyncStream<[Int16]>
    private static let slot = DispatchSemaphore(value: 1)
    private let input: Input.Continuation
    private let worker: Task<Void, Never>

    init?(_ id: UInt64, _ callback: @escaping VoicePreviewCallback,
          transcribe: @escaping @Sendable (Input, (String) -> Void) async throws -> Void) {
        // Never wait for a previous session (including a slow model startup).
        guard Self.slot.wait(timeout: .now()) == .success else { return nil }
        // Allow 1.6 s of startup: 32 x 50 ms of copied PCM, at most 51,200 bytes.
        let (stream, continuation) = Input.makeStream(bufferingPolicy: .bufferingOldest(32))
        input = continuation
        worker = Task.detached(priority: .userInitiated) {
            defer { Self.slot.signal() }
            try? await transcribe(stream) { text in
                guard !Task.isCancelled else { return }
                text.withCString(encodedAs: UTF8.self) { callback(id, $0, text.utf8.count) }
            }
            continuation.finish()
            // Terminal on success or failure, always after the last text callback.
            if !Task.isCancelled { callback(id, nil, 0) }
        }
    }

    static func preferredEnglish(in installed: [Locale]) -> Locale? {
        let english = installed.filter { $0.language.languageCode == .english }
        return english.first { $0.region == Locale.current.region }
            ?? english.first { $0.region == .unitedStates }
            ?? english.first
    }

    func push(_ samples: UnsafePointer<Int16>, _ count: Int) -> Int32 {
        guard (1...800).contains(count),
              case .enqueued = input.yield(Array(UnsafeBufferPointer(start: samples, count: count))) else {
            // Never try to transcribe across dropped audio.
            stop()
            return 0
        }
        return 1
    }

    func finish() {
        input.finish()
    }

    func stop() {
        worker.cancel()
        input.finish()
    }
}

// Apple delivers phrases in order, but can revise or revoke a volatile range
// without ever reissuing the preceding phrase as final.
struct VoicePreviewText {
    private var phrases: [(end: Double, text: String)] = []

    mutating func replace(start: Double, end: Double, text: String) -> String {
        while let last = phrases.last, last.end > start { phrases.removeLast() }
        let phrase = text.trimmingCharacters(in: .whitespacesAndNewlines)
        if !phrase.isEmpty { phrases.append((end, phrase)) }
        return phrases.map(\.text).joined(separator: " ")
    }
}

#if canImport(Speech) && compiler(>=6.2)
@available(iOS 26, *)
@Sendable private func transcribe(_ input: VoicePreview.Input, report: (String) -> Void) async throws {
    try Task.checkCancellation()
    let installed = await DictationTranscriber.installedLocales
    try Task.checkCancellation()
    guard let locale = VoicePreview.preferredEnglish(in: installed) else { return }
    let module = DictationTranscriber(locale: locale, preset: .progressiveShortDictation)
    guard await AssetInventory.status(forModules: [module]) == .installed, !Task.isCancelled,
          let format = await module.availableCompatibleAudioFormats.first(where: {
              $0.sampleRate == 16_000 && $0.channelCount == 1 && $0.commonFormat == .pcmFormatInt16
          }) else { return }
    try Task.checkCancellation()

    // Convert lazily as the analyzer pulls each frame. No second queue or mic.
    let buffers = input.map { samples -> AnalyzerInput in
        try Task.checkCancellation()
        let count = AVAudioFrameCount(samples.count)
        guard let buffer = AVAudioPCMBuffer(pcmFormat: format, frameCapacity: count),
              let data = buffer.int16ChannelData?.pointee else { throw CancellationError() }
        buffer.frameLength = count
        _ = UnsafeMutableBufferPointer(start: data, count: samples.count).initialize(from: samples)
        return AnalyzerInput(buffer: buffer)
    }
    // Keep only the model warm for another short recording, not this stream.
    let analyzer = SpeechAnalyzer(modules: [module], options: .init(priority: .userInitiated, modelRetention: .lingering))
    try await withTaskCancellationHandler {
        try Task.checkCancellation()
        try await analyzer.prepareToAnalyze(in: format)
        try Task.checkCancellation()
        // analyzeSequence waits for EOF and returns the last sample time. Consume
        // results concurrently so live words and final revisions stay ordered.
        async let analysis: Void = {
            do {
                guard let end = try await analyzer.analyzeSequence(buffers) else { throw CancellationError() }
                try Task.checkCancellation()
                try await analyzer.finalizeAndFinish(through: end)
            } catch {
                // Empty or failed input must also close the results stream.
                if !Task.isCancelled { await analyzer.cancelAndFinishNow() }
            }
        }()
        var transcript = VoicePreviewText()
        for try await result in module.results {
            try Task.checkCancellation()
            report(transcript.replace(start: result.range.start.seconds, end: result.range.end.seconds,
                                      text: String(result.text.characters)))
        }
        await analysis
    } onCancel: {
        // Stop discards pending words even if finalization is already underway.
        Task { await analyzer.cancelAndFinishNow() }
    }
}
#endif
