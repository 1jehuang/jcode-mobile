// The transport caps decoded bytes. It does not dictate the bitrate or the
// length of a temporary recording. Keep the two limits separate.
import Foundation

struct VideoBudget: Sendable {
    let bytes: Int
    var shared: Bool { bytes < maxVideoBytes }

    init(_ bytes: Int) { self.bytes = min(max(0, bytes), maxVideoBytes) }

    // Leave room for sound, variable bitrate and the MOV index. On devices
    // without encoder controls, the same duration and bounded scratch file
    // still apply, followed by the same export as a movie from Photos.
    var canRecord: Bool { bytes >= 64 * 1024 }
    var recordingSeconds: Int { shared ? max(1, min(20, bytes * 20 / (1024 * 1024))) : 90 }
    var scratchBytes: Int64 { Int64(shared ? 16 : 128) * 1024 * 1024 }

    // A muted computer clip can spend the absent soundtrack's 128 kb/s on
    // detail. Don't count on a second export to fit a full-length recording.
    func videoBitRate(hasAudio: Bool) -> Int {
        guard shared else { return 1_080_000 }
        return hasAudio ? 200_000 : 328_000
    }

    // Keep originals byte-for-byte when possible. If we already have to
    // compress, leave a fair share for the rest of this ordered selection.
    func exportBytes(selectionsLeft: Int) -> Int {
        shared ? bytes / max(1, selectionsLeft) : bytes
    }
}

// A track's mere presence doesn't prove the exporter kept its tail. Allow
// rounding at frame boundaries, but never accept a truncated soundtrack.
struct MovieTimeline {
    let duration: Double
    let video: Double
    let audio: Double?

    func covers(_ source: MovieTimeline) -> Bool {
        guard duration.isFinite, duration + 0.1 >= source.duration,
              video.isFinite, video > 0, video + 0.1 >= source.video else { return false }
        guard let expected = source.audio else { return true }
        guard let audio, audio.isFinite, audio > 0 else { return false }
        return audio + 0.1 >= expected
    }
}

/// One instance per native picker or inline camera. Only `stage` needs access
/// to the original. A provider's URL must never reach the detached exporter.
final class VideoPreparation: @unchecked Sendable {
    typealias Encode = @Sendable (URL, Int) async -> Data?
    private let lock = NSLock()
    private var cancelled = false
    private var running: (task: Task<Void, Never>, done: DispatchSemaphore)?
    private var isCancelled: Bool { lock.withLock { cancelled } }

    enum Source: Sendable {
        case ready(PickedMedia)
        case staged(Scratch, Int, label: String)
    }

    // The task can outlive the picker, including when cancellation is slow.
    // Retain the directory until its last user is done with both input and output.
    final class Scratch: Sendable {
        let url: URL

        fileprivate init(mime: String) throws {
            let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
            let ext = mime == "video/quicktime" ? "mov" : mime == "video/webm" ? "webm" : "mp4"
            try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: false,
                                                    attributes: [.posixPermissions: 0o700])
            url = directory.appendingPathComponent("input.\(ext)")
        }

        deinit {
            let directory = url.deletingLastPathComponent()
            DispatchQueue.global(qos: .utility).async { try? FileManager.default.removeItem(at: directory) }
        }
    }

    func cancel() { stopExport(cancelSelection: true) }

    private func stopExport(cancelSelection: Bool) {
        let work = lock.withLock {
            if cancelSelection { cancelled = true }
            defer { running = nil }
            return running
        }
        guard let work else { return }
        if cancelSelection { work.done.signal() }
        // AVFoundation cancellation handlers may block the thread calling cancel().
        DispatchQueue.global(qos: .userInitiated).async { work.task.cancel() }
    }

    static func isLocalFile(_ url: URL) -> Bool {
        let host = url.host ?? ""
        return url.isFileURL && (host.isEmpty || host == "localhost") && url.path.hasPrefix("/")
    }

    func stage(_ url: URL?, mime: String? = nil, budget: VideoBudget, selectionsLeft: Int = 1,
               includeSourceKey: Bool = false) -> Source {
        guard let url, Self.isLocalFile(url), let mime = mime ?? videoMIME(url), !isCancelled else {
            return .ready(.invalidVideo)
        }
        guard budget.bytes > 0 else { return .ready(.videoTooLarge) }
        // Inspect and read the same descriptor. Don't follow a substituted link
        // or block on a named pipe masquerading as a movie.
        let fd = open(url.path, O_RDONLY | O_CLOEXEC | O_NOFOLLOW | O_NONBLOCK)
        guard fd >= 0 else { return .ready(.invalidVideo) }
        let input = FileHandle(fileDescriptor: fd, closeOnDealloc: true)
        defer { try? input.close() }
        var info = stat()
        guard fstat(fd, &info) == 0, info.st_mode & S_IFMT == S_IFREG, info.st_size > 0 else {
            return .ready(.invalidVideo)
        }
        let size = Int(info.st_size)
        // Export bytes can change across picks. Hash the original byte stream,
        // independent of read boundaries, and keep its key local to this launch.
        var sourceHash = includeSourceKey ? Hasher() : nil
        func label(_ mime: String) -> String {
            guard let sourceHash else { return mime }
            let key = UInt(bitPattern: sourceHash.finalize())
            return "\(mime);jcode-source=\(String(key, radix: 16))"
        }
        do {
            if size <= budget.bytes {
                guard let data = try readBounded(input, limit: size, cancelled: { isCancelled }),
                      data.count == size, !isCancelled else {
                    return .ready(.invalidVideo)
                }
                data.withUnsafeBytes { sourceHash?.combine(bytes: $0) }
                return .ready(.file(data, label(mime)))
            }
            let limit = budget.exportBytes(selectionsLeft: selectionsLeft)
            guard size <= 512 * 1024 * 1024, limit >= 64 * 1024, !Thread.isMainThread else {
                return .ready(.videoTooLarge)
            }
            // Bound the copy even if the provider file grows after fstat.
            let scratch = try Scratch(mime: mime)
            let destination = open(scratch.url.path, O_WRONLY | O_CREAT | O_EXCL | O_CLOEXEC, 0o600)
            guard destination >= 0 else { return .ready(.invalidVideo) }
            let output = FileHandle(fileDescriptor: destination, closeOnDealloc: true)
            defer { try? output.close() }
            var remaining = size
            while !isCancelled {
                guard let chunk = try input.read(upToCount: min(256 * 1024, remaining + 1)), !chunk.isEmpty else {
                    guard remaining == 0 else { return .ready(.invalidVideo) }
                    return .staged(scratch, limit, label: label("video/mp4"))
                }
                guard chunk.count <= remaining else { return .ready(.invalidVideo) }
                chunk.withUnsafeBytes { sourceHash?.combine(bytes: $0) }
                try output.write(contentsOf: chunk)
                remaining -= chunk.count
            }
            return .ready(.invalidVideo)
        } catch { return .ready(.invalidVideo) }
    }

    // Camera callers already own their file and run off the capture queue.
    func read(_ url: URL?, mime: String? = nil, budget: VideoBudget, selectionsLeft: Int = 1,
              timeout: DispatchTimeInterval = .seconds(60), encode: @escaping Encode = VideoPreparation.export) -> PickedMedia {
        prepare(stage(url, mime: mime, budget: budget, selectionsLeft: selectionsLeft), timeout: timeout, encode: encode)
    }

    func prepare(_ source: Source, timeout: DispatchTimeInterval = .seconds(60),
                 encode: @escaping Encode = VideoPreparation.export) -> PickedMedia {
        let scratch: Scratch, limit: Int, label: String
        switch source {
        case .ready(let item): return isCancelled ? .invalidVideo : item
        case .staged(let file, let bytes, let mime):
            scratch = file
            limit = bytes
            label = mime
        }
        guard !Thread.isMainThread else { return .videoTooLarge }
        let result = ExportResult()
        let started = lock.withLock {
            guard !cancelled, running == nil else { return false }
            let task = Task.detached(priority: .userInitiated) {
                if !Task.isCancelled { result.data = await encode(scratch.url, limit) }
                withExtendedLifetime(scratch) {}
                result.done.signal()
            }
            running = (task, result.done)
            return true
        }
        guard started else { return .invalidVideo }
        guard result.done.wait(timeout: .now() + timeout) == .success else {
            // A timeout skips this clip, not the rest of the selection.
            stopExport(cancelSelection: false)
            return .videoTooLarge
        }
        let stopped = lock.withLock { running = nil; return cancelled }
        guard !stopped else { return .invalidVideo }
        guard let data = result.data, !data.isEmpty, data.count <= limit else { return .videoTooLarge }
        return .file(data, label)
    }

    // Single writer, read only after a non-cancelled wait succeeds. A late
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

    // An export can decode more than the first track. Display size alone can
    // hide a much larger encoded frame, including after a format change.
    static func inspect(_ input: AVURLAsset, bytes: Int, padding: Double = 0) async -> MovieTimeline? {
        await withTaskCancellationHandler {
            guard !Task.isCancelled, let duration = try? await input.load(.duration).seconds,
                  duration > 0, duration <= 300 + padding, (duration - padding) * 20_000 <= Double(bytes),
                  !Task.isCancelled, let tracks = try? await input.loadTracks(withMediaType: .video),
                  (1...8).contains(tracks.count) else { return nil }
            var seconds = 0.0
            for track in tracks {
                guard !Task.isCancelled,
                      let (size, range, formats) = try? await track.load(.naturalSize, .timeRange, .formatDescriptions),
                      VideoSheet.canDecode(size), (1...16).contains(formats.count),
                      range.duration.seconds > 0, range.duration.seconds <= 300 + padding else { return nil }
                for format in formats {
                    guard CMFormatDescriptionGetMediaType(format) == kCMMediaType_Video else { return nil }
                    let frame = CMVideoFormatDescriptionGetDimensions(format)
                    guard VideoSheet.canDecode(CGSize(width: Int(frame.width), height: Int(frame.height))) else { return nil }
                }
                seconds = max(seconds, range.duration.seconds)
            }
            guard !Task.isCancelled, let sound = try? await input.loadTracks(withMediaType: .audio),
                  sound.count <= 8 else { return nil }
            var audio: Double?
            for track in sound {
                guard !Task.isCancelled, let length = try? await track.load(.timeRange).duration.seconds,
                      length > 0, length <= 300 + padding else { return nil }
                audio = max(audio ?? 0, length)
            }
            return MovieTimeline(duration: duration, video: seconds, audio: audio)
        } onCancel: {
            input.cancelLoading()
        }
    }

    @Sendable static func export(_ url: URL, bytes: Int) async -> Data? {
        guard !Task.isCancelled else { return nil }
        let input = asset(url)
        guard let source = await inspect(input, bytes: bytes) else { return nil }
        let rate = Double(bytes) * 8 / source.duration
        // Keep the original timeout across retries. If 720p doesn't fit,
        // give the intermediate preset a chance before dropping to Low.
        var presets = [AVAssetExportPresetMediumQuality, AVAssetExportPresetLowQuality]
        if rate >= 1_200_000 { presets.insert(AVAssetExportPreset1280x720, at: 0) }
        for preset in presets {
            guard !Task.isCancelled else { return nil }
            guard let session = AVAssetExportSession(asset: input, presetName: preset),
                  session.supportedFileTypes.contains(.mp4) else { continue }
            let output = url.deletingLastPathComponent().appendingPathComponent("output.mp4")
            defer { try? FileManager.default.removeItem(at: output) }
            // AVFoundation's limit is advisory. Check the actual output too.
            session.fileLengthLimit = Int64(bytes - bytes / 12)
            do {
                try Task.checkCancellation()
                try await session.export(to: output, as: .mp4)
            } catch { continue }
            guard !Task.isCancelled else { return nil }
            // Never trim the tail or drop the soundtrack to fit the byte cap.
            guard let result = await inspect(asset(output), bytes: bytes, padding: 0.1), result.covers(source),
                  !Task.isCancelled, let data = try? readBounded(output, limit: bytes), !data.isEmpty else { continue }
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
