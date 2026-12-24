// From ios-ext, without a camera or network:
// swiftc -swift-version 6 Sources/JcodeBridge/{Media,VideoPreparation}.swift Tests/VideoPreparationTests.swift -o .build/video-prep-tests && .build/video-prep-tests
import Foundation
import Synchronization

@main
struct VideoPreparationTests {
    static let mib = 1024 * 1024
    static let noExport: VideoPreparation.Encode = { _, _ in preconditionFailure("unexpected export") }

    static func main() throws {
        budgets()
        timelines()
        let base = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: base, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: base) }
        let small = base.appendingPathComponent("sample.MOV")
        let large = base.appendingPathComponent("large.mp4")
        try Data(repeating: 3, count: mib).write(to: small)
        try Data(repeating: 5, count: mib + 1).write(to: large)
        // Export cannot block the UI, even if a provider used the wrong queue.
        tooLarge(VideoPreparation().read(large, budget: VideoBudget(mib), encode: noExport))
        let done = DispatchSemaphore(value: 0)
        DispatchQueue.global().async {
            testPreparation(small, large)
            try! testProviderType(base)
            try! testSourceKeys(base, large)
            try! testFileBounds(base, large)
            cleaned(try! testProvider(base, large))
            cleaned(cancelBeforeExport(large))
            testLateExport(small, large, cancel: false)
            testLateExport(small, large, cancel: true)
            done.signal()
        }
        precondition(done.wait(timeout: .now() + 10) == .success)
        print("PASS: video budgets, originals, picker source keys, local file bounds, provider revocation, export, timeout, cancellation and cleanup")
    }

    static func budgets() {
        let cloud = VideoBudget(.max)
        precondition(!cloud.shared && cloud.bytes == 16 * mib && cloud.exportBytes(selectionsLeft: 4) == 16 * mib)
        precondition(cloud.recordingSeconds == 90 && cloud.scratchBytes <= 128 * mib)
        precondition(VideoBudget(mib).recordingSeconds == 20)
        let local = VideoBudget(mib / 2)
        precondition(local.shared && local.recordingSeconds == 10)
        precondition(local.exportBytes(selectionsLeft: 2) == mib / 4)
        precondition(!VideoBudget(.min).canRecord && !VideoBudget(65535).canRecord)
        for budget in [cloud, VideoBudget(mib), VideoBudget(64 * 1024), local] {
            precondition(budget.canRecord && budget.scratchBytes > budget.bytes)
            precondition(budget.videoBitRate(hasAudio: true) == (budget.shared ? 200_000 : 1_080_000))
            precondition(budget.videoBitRate(hasAudio: false) == (budget.shared ? 328_000 : 1_080_000))
            for sound in [false, true] {
                let rate = budget.videoBitRate(hasAudio: sound) + (sound ? 160_000 : 32_000)
                precondition(rate * budget.recordingSeconds / 8 < budget.bytes)
            }
        }
    }

    static func timelines() {
        let source = MovieTimeline(duration: 20, video: 19, audio: 20)
        precondition(MovieTimeline(duration: 19.98, video: 19.2, audio: 19.95).covers(source))
        precondition(!MovieTimeline(duration: 20, video: 19, audio: nil).covers(source))
        precondition(!MovieTimeline(duration: 20, video: 19, audio: 2).covers(source))
        precondition(!MovieTimeline(duration: 20, video: 18, audio: 20).covers(source))
        precondition(!MovieTimeline(duration: 19, video: 19, audio: 20).covers(source))
        precondition(!MovieTimeline(duration: .infinity, video: 19, audio: 20).covers(source))
        let muted = MovieTimeline(duration: 15, video: 15, audio: nil)
        precondition(muted.covers(muted))
    }

    static func tooLarge(_ item: PickedMedia) {
        guard case .videoTooLarge = item else { preconditionFailure("expected size rejection") }
    }
    static func invalid(_ item: PickedMedia) {
        guard case .invalidVideo = item else { preconditionFailure("expected no clip") }
    }
    static func original(_ item: PickedMedia) {
        guard case let .file(data, type) = item else { preconditionFailure("missing original") }
        precondition(type == "video/quicktime" && data == Data(repeating: 3, count: mib))
    }

    static func testPreparation(_ small: URL, _ large: URL) {
        let work = VideoPreparation()
        let budget = VideoBudget(mib)
        guard case .ready(let item) = work.stage(small, budget: budget, selectionsLeft: 4) else {
            preconditionFailure("fitting originals must not be staged for export")
        }
        original(item)
        original(work.read(small, budget: budget, encode: noExport))
        invalid(work.read(nil, budget: budget, encode: noExport))
        invalid(work.read(URL(string: "https://example.invalid/clip.mp4"), budget: budget, encode: noExport))
        tooLarge(work.read(large, budget: VideoBudget(0), encode: noExport))
        tooLarge(work.read(large, budget: VideoBudget(64 * 1024), selectionsLeft: 2, encode: noExport))
        tooLarge(work.read(large, budget: budget) { _, _ in nil })
        tooLarge(work.read(large, budget: budget) { _, _ in Data() })
        tooLarge(work.read(large, budget: budget) { _, bytes in Data(count: bytes + 1) })
        let clip = work.read(large, budget: budget, selectionsLeft: 2) { file, bytes in
            precondition(file != large && bytes == mib / 2 && !Thread.isMainThread)
            precondition(FileManager.default.contentsEqual(atPath: file.path, andPath: large.path))
            return Data(count: bytes)
        }
        guard case let .file(data, type) = clip else { preconditionFailure("missing compressed clip") }
        precondition(data.count == mib / 2 && type == "video/mp4")
        precondition(callbackLabel(clip, data) == "video/mp4")
        // An end-to-end provider URL must not be deleted or modified by preparation.
        original(work.read(small, budget: VideoBudget(mib), encode: noExport))
    }

    // A C callback can't capture local state. Copy the label and payload while both are valid.
    static let delivered = Mutex<(Int32, Data, String)?>(nil)
    static func callbackLabel(_ item: PickedMedia, _ expected: Data, status: Int32 = 0) -> String {
        item.deliver(42) { request, code, bytes, count, label in
            precondition(request == 42 && bytes != nil && label != nil)
            VideoPreparationTests.delivered.withLock {
                precondition($0 == nil)
                $0 = (code, Data(bytes: bytes!, count: count), String(cString: label!))
            }
        }
        return delivered.withLock { result in
            defer { result = nil }
            guard let (code, data, label) = result else { preconditionFailure("missing callback") }
            precondition(code == status && data == expected)
            return label
        }
    }

    static func sourceKey(_ item: PickedMedia, _ data: Data, mime: String) -> String {
        let label = callbackLabel(item, data)
        let prefix = mime + ";jcode-source="
        let key = label.dropFirst(prefix.count)
        precondition(label.hasPrefix(prefix) && (1...16).contains(key.count))
        precondition(key.allSatisfy { "0123456789abcdef".contains($0) })
        return String(key)
    }

    static func testProviderType(_ base: URL) throws {
        let bytes = Data([0, 0, 0, 24]) + Data("ftypisom".utf8)
        let work = VideoPreparation()
        for name in [UUID().uuidString, "opaque.tmp"] {
            let url = base.appendingPathComponent(name)
            try bytes.write(to: url)
            precondition(videoMIME(url) == nil && videoMIME(url, providerExtension: "avi") == nil)
            let mime = videoMIME(url, providerExtension: "mp4")
            let source = work.stage(url, mime: mime, budget: VideoBudget(mib), includeSourceKey: true)
            try FileManager.default.removeItem(at: url)
            _ = sourceKey(work.prepare(source, encode: noExport), bytes, mime: "video/mp4")
            precondition(videoMIME(url, providerExtension: "MOV") == "video/quicktime")
            precondition(videoMIME(url, providerExtension: "webm") == "video/webm")
        }
        precondition(videoMIME(base.appendingPathComponent("actual.mov"), providerExtension: "mp4") == "video/quicktime")
    }

    static func testSourceKeys(_ base: URL, _ large: URL) throws {
        var original = try Data(contentsOf: large) // Four staging chunks and a one-byte tail.
        let other = base.appendingPathComponent("other.mov")
        try original.write(to: other)
        let work = VideoPreparation()
        let ready = work.stage(other, budget: VideoBudget(original.count), includeSourceKey: true)
        let key = sourceKey(work.prepare(ready, encode: noExport), original, mime: "video/quicktime")

        func exported(_ url: URL, budget: Int, mock: UInt8) -> String {
            let picker = VideoPreparation()
            let source = picker.stage(url, budget: VideoBudget(budget), includeSourceKey: true)
            let clip = picker.prepare(source) { _, limit in
                precondition(limit == budget)
                return Data([mock])
            }
            return sourceKey(clip, Data([mock]), mime: "video/mp4")
        }
        precondition(exported(large, budget: mib, mock: 1) == key)
        precondition(exported(large, budget: mib, mock: 2) == key)
        precondition(exported(other, budget: mib / 2, mock: 3) == key)
        for index in [0, mib / 2, mib] {
            original[index] ^= 1
            try original.write(to: other)
            precondition(exported(other, budget: mib, mock: 1) != key)
            original[index] ^= 1
        }
        let data = Data([1])
        precondition(callbackLabel(.file(data, "image/jpeg"), data) == "image/jpeg")
        precondition(callbackLabel(.document(data, "file.txt"), data, status: 8) == "file.txt")
    }

    static func testFileBounds(_ base: URL, _ large: URL) throws {
        let work = VideoPreparation(), budget = VideoBudget(mib)
        var remote = URLComponents(url: large, resolvingAgainstBaseURL: true)!
        remote.host = "example.invalid"
        invalid(work.read(remote.url, budget: budget, encode: noExport))
        let link = base.appendingPathComponent("link.mov")
        try FileManager.default.createSymbolicLink(at: link, withDestinationURL: large)
        invalid(work.read(link, budget: budget, encode: noExport))
        let pipe = base.appendingPathComponent("pipe.mov")
        precondition(mkfifo(pipe.path, 0o600) == 0)
        invalid(work.read(pipe, budget: budget, encode: noExport))
        let huge = base.appendingPathComponent("huge.mp4")
        try Data().write(to: huge)
        invalid(work.read(huge, budget: budget, encode: noExport))
        let file = try FileHandle(forWritingTo: huge)
        try file.truncate(atOffset: UInt64(512 * mib + 1))
        try file.close()
        tooLarge(work.read(huge, budget: budget, encode: noExport))
    }

    static func testProvider(_ base: URL, _ large: URL) throws -> URL {
        let work = VideoPreparation()
        // A coordinated file need not have the original extension. Revoke the
        // grant before starting the mock exporter, as a provider is free to do.
        let provider = base.appendingPathComponent("provider-temp")
        try FileManager.default.copyItem(at: large, to: provider)
        let source = work.stage(provider, mime: "video/quicktime", budget: VideoBudget(mib), includeSourceKey: true)
        try FileManager.default.removeItem(at: provider)
        guard case .staged(let scratch, _, _) = source else { preconditionFailure("missing staged file") }
        let directory = scratch.url.deletingLastPathComponent()
        let attributes = try FileManager.default.attributesOfItem(atPath: directory.path)
        precondition(attributes[.posixPermissions] as? Int == 0o700)
        let file = try FileManager.default.attributesOfItem(atPath: scratch.url.path)
        precondition(file[.posixPermissions] as? Int == 0o600)
        let clip = work.prepare(source) { file, _ in
            precondition(file.pathExtension == "mov" && !FileManager.default.fileExists(atPath: provider.path))
            precondition(FileManager.default.contentsEqual(atPath: file.path, andPath: large.path))
            return Data([1])
        }
        _ = sourceKey(clip, Data([1]), mime: "video/mp4")
        return directory
    }

    static func cancelBeforeExport(_ large: URL) -> URL {
        let work = VideoPreparation()
        let source = work.stage(large, budget: VideoBudget(mib), includeSourceKey: true)
        guard case .staged(let scratch, _, _) = source else { preconditionFailure("missing staged file") }
        work.cancel()
        invalid(work.prepare(source, encode: noExport))
        return scratch.url.deletingLastPathComponent()
    }

    static func testLateExport(_ small: URL, _ large: URL, cancel: Bool) {
        let work = VideoPreparation(), budget = VideoBudget(mib)
        let cancelled = DispatchSemaphore(value: 0), resume = DispatchSemaphore(value: 0)
        // Leave this scope holding just a URL, not the scratch owner. Only the
        // late task can keep the input and its partial output alive now.
        func start() -> URL {
            let source = work.stage(large, budget: budget, includeSourceKey: true)
            guard case .staged(let scratch, _, _) = source else { preconditionFailure("missing staged file") }
            let item = work.prepare(source, timeout: cancel ? .seconds(3) : .milliseconds(100)) { file, _ in
                if cancel { work.cancel() }
                try? await Task.sleep(nanoseconds: 3_000_000_000)
                precondition(Task.isCancelled)
                let partial = file.deletingLastPathComponent().appendingPathComponent("output.mp4")
                try! Data([42]).write(to: partial)
                cancelled.signal()
                precondition(resume.wait(timeout: .now() + 2) == .success)
                precondition(FileManager.default.contentsEqual(atPath: file.path, andPath: large.path))
                return Data([0])
            }
            if cancel { invalid(item) } else { tooLarge(item) }
            return scratch.url.deletingLastPathComponent()
        }
        let directory = start()
        precondition(cancelled.wait(timeout: .now() + 1) == .success)
        let next = work.read(small, budget: budget, encode: noExport)
        if cancel { invalid(next) } else { original(next) }
        resume.signal()
        cleaned(directory)
    }

    static func cleaned(_ directory: URL) {
        let deadline = DispatchTime.now() + 2
        while FileManager.default.fileExists(atPath: directory.path) {
            precondition(DispatchTime.now() < deadline, "scratch survived completion")
            Thread.sleep(forTimeInterval: 0.005)
        }
    }
}
