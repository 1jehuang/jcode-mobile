// From ios-ext, without a camera or network:
// swiftc -swift-version 6 Sources/JcodeBridge/{Media,VideoPreparation}.swift Tests/VideoPreparationTests.swift -o .build/video-prep-tests && .build/video-prep-tests
import Foundation

@main
struct VideoPreparationTests {
    static let mib = 1024 * 1024
    static let noExport: VideoPreparation.Encode = { _, _ in preconditionFailure("unexpected export") }

    static func main() throws {
        budgets()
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
            testCancellation(small, large)
            done.signal()
        }
        precondition(done.wait(timeout: .now() + 10) == .success)
        print("PASS: video capture budgets, original bytes, export bounds, selection order, timeout and cancellation")
    }

    static func budgets() {
        var cloud = VideoBudget(.max)
        cloud.debit(.file(Data(count: mib), "video/mp4"))
        precondition(!cloud.shared && cloud.bytes == 16 * mib && cloud.exportBytes(selectionsLeft: 4) == 16 * mib)
        precondition(cloud.recordingSeconds == 90 && cloud.scratchBytes <= 128 * mib)
        var local = VideoBudget(mib)
        precondition(local.shared && local.recordingSeconds == 20)
        local.debit(.file(Data(count: mib / 2), "image/jpeg"))
        local.debit(.videoTooLarge)
        local.debit(.invalidVideo)
        local.debit(.file(Data(count: mib), "video/mp4"))
        precondition(local.bytes == mib / 2 && local.recordingSeconds == 10)
        local.debit(.document(Data(count: 10), "doc.txt"))
        precondition(local.exportBytes(selectionsLeft: 2) == mib / 4 - 5)
        precondition(!VideoBudget(.min).canRecord && !VideoBudget(65535).canRecord)
        for budget in [cloud, VideoBudget(mib), VideoBudget(64 * 1024), local] {
            precondition(budget.canRecord && budget.scratchBytes > budget.bytes)
            let estimate = (budget.videoBitRate + 160_000) * budget.recordingSeconds / 8
            precondition(estimate < budget.bytes)
        }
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
        var budget = VideoBudget(mib)
        original(work.read(small, budget: budget, encode: noExport))
        invalid(work.read(nil, budget: budget, encode: noExport))
        invalid(work.read(URL(string: "https://example.invalid/clip.mp4"), budget: budget, encode: noExport))
        tooLarge(work.read(large, budget: VideoBudget(0), encode: noExport))
        tooLarge(work.read(large, budget: budget) { _, _ in nil })
        tooLarge(work.read(large, budget: budget) { _, _ in Data() })
        tooLarge(work.read(large, budget: budget) { _, bytes in Data(count: bytes + 1) })
        let clip = work.read(large, budget: budget, selectionsLeft: 2) { file, bytes in
            precondition(file == large && bytes == mib / 2 && !Thread.isMainThread)
            return Data(count: bytes)
        }
        guard case let .file(data, type) = clip else { preconditionFailure("missing compressed clip") }
        precondition(data.count == mib / 2 && type == "video/mp4")
        budget.debit(clip)
        precondition(budget.bytes == mib / 2)
        // An end-to-end provider URL must not be deleted or modified by preparation.
        original(work.read(small, budget: VideoBudget(mib), encode: noExport))
    }

    static func testCancellation(_ small: URL, _ large: URL) {
        let slow = VideoPreparation(), budget = VideoBudget(mib)
        let late = DispatchSemaphore(value: 0)
        tooLarge(slow.read(large, budget: budget, timeout: .milliseconds(50)) { _, _ in
            try? await Task.sleep(nanoseconds: 2_000_000_000)
            late.signal()
            return Data([0])
        })
        original(slow.read(small, budget: budget, encode: noExport))
        precondition(late.wait(timeout: .now() + 1) == .success)
        let cancelled = VideoPreparation()
        invalid(cancelled.read(large, budget: budget) { _, _ in
            cancelled.cancel()
            return Data([1])
        })
        invalid(cancelled.read(small, budget: budget, encode: noExport))
    }
}
