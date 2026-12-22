// The transport caps decoded bytes. It does not dictate the bitrate or the
// length of a temporary recording. Keep the two limits separate.
import Foundation

struct VideoBudget: Sendable {
    private(set) var bytes: Int
    var shared: Bool { bytes < maxVideoBytes }

    init(_ bytes: Int) { self.bytes = min(max(0, bytes), maxVideoBytes) }

    // Only a computer command shares space with its siblings. A failed item
    // must not spend the next one's budget. Rust revalidates the actual draft.
    mutating func debit(_ item: PickedMedia) {
        guard shared else { return }
        switch item {
        case .file(let data, _), .document(let data, _):
            if data.count <= bytes { bytes -= data.count }
        default: break
        }
    }

    // Leave room for sound, variable bitrate and the MOV index. On devices
    // without encoder controls, the same duration and bounded scratch file
    // still apply, followed by the same export as a movie from Photos.
    var canRecord: Bool { bytes >= 64 * 1024 }
    var recordingSeconds: Int { shared ? max(1, min(20, bytes * 20 / (1024 * 1024))) : 90 }
    var videoBitRate: Int { shared ? 200_000 : 1_080_000 }
    var scratchBytes: Int64 { Int64(shared ? 16 : 128) * 1024 * 1024 }

    // Keep originals byte-for-byte when possible. If we already have to
    // compress, leave a fair share for the rest of this ordered selection.
    func exportBytes(selectionsLeft: Int) -> Int {
        shared ? bytes / max(1, selectionsLeft) : bytes
    }
}

/// One instance per native picker or inline camera. The provider's temporary
/// URL (or Files read grant) expires on return, so wait only on its background
/// callback. Never block UIKit or the camera session queue on an export.
final class VideoPreparation: @unchecked Sendable {
    typealias Encode = @Sendable (URL, Int) async -> Data?
    private let lock = NSLock()
    private var cancelled = false
    private var task: Task<Void, Never>?

    func cancel() { stopExport(cancelSelection: true) }

    private func stopExport(cancelSelection: Bool) {
        let running = lock.withLock {
            if cancelSelection { cancelled = true }
            defer { task = nil }
            return task
        }
        if let running { DispatchQueue.global(qos: .userInitiated).async { running.cancel() } }
    }

    func read(_ url: URL?, mime: String? = nil, budget: VideoBudget, selectionsLeft: Int = 1,
              timeout: DispatchTimeInterval = .seconds(60), encode: @escaping Encode = VideoPreparation.export) -> PickedMedia {
        guard let url, url.isFileURL, let mime = mime ?? videoMIME(url),
              !lock.withLock({ cancelled }) else { return .invalidVideo }
        guard budget.bytes > 0 else { return .videoTooLarge }
        do {
            let info = try url.resourceValues(forKeys: [.isRegularFileKey, .fileSizeKey])
            guard info.isRegularFile == true, let size = info.fileSize, size > 0 else { return .invalidVideo }
            if size <= budget.bytes {
                guard let data = try readBounded(url, limit: budget.bytes) else { return .videoTooLarge }
                guard !data.isEmpty, !lock.withLock({ cancelled }) else { return .invalidVideo }
                return .file(data, mime)
            }
            // Only file-backed inputs, never a whole oversized Data or a URL
            // received from chat. Bound native decoding and temporary output too.
            let limit = budget.exportBytes(selectionsLeft: selectionsLeft)
            guard size <= 512 * 1024 * 1024, limit >= 64 * 1024, !Thread.isMainThread else { return .videoTooLarge }
            let result = ExportResult()
            let started = lock.withLock {
                guard !cancelled, task == nil else { return false }
                task = Task.detached(priority: .userInitiated) {
                    if !Task.isCancelled { result.data = await encode(url, limit) }
                    result.done.signal()
                }
                return true
            }
            guard started else { return .invalidVideo }
            guard result.done.wait(timeout: .now() + timeout) == .success else {
                // A timeout skips this clip, not the rest of the selection.
                stopExport(cancelSelection: false)
                return .videoTooLarge
            }
            let stopped = lock.withLock { task = nil; return cancelled }
            guard !stopped else { return .invalidVideo }
            guard let data = result.data, !data.isEmpty, data.count <= limit else { return .videoTooLarge }
            return .file(data, "video/mp4")
        } catch { return .invalidVideo }
    }

    // Single writer, read only after the semaphore succeeds. A late timeout
    // completion has no access to the picker callback, Rust pointers or draft.
    private final class ExportResult: @unchecked Sendable {
        let done = DispatchSemaphore(value: 0)
        var data: Data?
    }
}

#if canImport(UIKit)
import AVFoundation

private extension VideoPreparation {
    static func asset(_ url: URL) -> AVURLAsset {
        AVURLAsset(url: url, options: [
            AVURLAssetReferenceRestrictionsKey: NSNumber(value: AVAssetReferenceRestrictions.forbidAll.rawValue),
        ])
    }

    @Sendable static func export(_ url: URL, bytes: Int) async -> Data? {
        let input = asset(url)
        guard let duration = try? await input.load(.duration).seconds,
              duration > 0, duration <= 300, duration * 20_000 <= Double(bytes),
              let track = try? await input.loadTracks(withMediaType: .video).first,
              let (size, range) = try? await track.load(.naturalSize, .timeRange),
              VideoSheet.canDecode(size), let sound = try? await input.loadTracks(withMediaType: .audio) else { return nil }
        let seconds = range.duration.seconds
        // Never trim the tail to get under a byte cap or process an unbounded movie.
        guard seconds > 0, seconds <= 300 else { return nil }
        let rate = Double(bytes) * 8 / duration
        let first = rate >= 1_200_000 ? AVAssetExportPreset1280x720 : AVAssetExportPresetMediumQuality
        for preset in [first, AVAssetExportPresetLowQuality] {
            guard !Task.isCancelled else { return nil }
            guard let session = AVAssetExportSession(asset: input, presetName: preset),
                  session.supportedFileTypes.contains(.mp4) else { continue }
            let output = FileManager.default.temporaryDirectory
                .appendingPathComponent(UUID().uuidString).appendingPathExtension("mp4")
            defer { try? FileManager.default.removeItem(at: output) }
            session.outputURL = output
            session.outputFileType = .mp4
            // AVFoundation's limit is advisory. Check the actual output too.
            session.fileLengthLimit = Int64(bytes - bytes / 12)
            await withTaskCancellationHandler {
                await session.export()
            } onCancel: {
                session.cancelExport()
            }
            guard !Task.isCancelled, session.status == .completed else { continue }
            let result = asset(output)
            guard let video = try? await result.loadTracks(withMediaType: .video).first,
                  let length = try? await video.load(.timeRange).duration.seconds,
                  length > 0, length + 0.1 >= seconds,
                  let audio = try? await result.loadTracks(withMediaType: .audio),
                  sound.isEmpty || !audio.isEmpty,
                  let data = try? readBounded(output, limit: bytes), !data.isEmpty else { continue }
            return data
        }
        return nil
    }
}
#else
private extension VideoPreparation {
    @Sendable static func export(_ url: URL, bytes: Int) async -> Data? { nil }
}
#endif
