// Direct Cloud receives one still image, not the movie, its audio or its metadata.
import Foundation

@_cdecl("jcode_video_sheet")
public func jcode_video_sheet(_ bytes: UnsafePointer<UInt8>?, _ count: Int, _ mime: UnsafePointer<CChar>?,
                              _ output: UnsafeMutablePointer<UInt8>?, _ capacity: Int) -> Int {
    #if canImport(UIKit) && canImport(AVKit)
    return VideoSheet.run(bytes, count, mime, output, capacity, render: VideoSheet.render)
    #else
    return 0
    #endif
}

// Exactly one writer, and the caller only reads after a successful semaphore
// wait. Neither the renderer nor a late completion has access to Rust pointers.
final class VideoSheet: @unchecked Sendable {
    private static let slot = DispatchSemaphore(value: 1)
    private let finished = DispatchSemaphore(value: 0)
    private var result: Data?

    static func run(_ bytes: UnsafePointer<UInt8>?, _ count: Int, _ mime: UnsafePointer<CChar>?,
                    _ output: UnsafeMutablePointer<UInt8>?, _ capacity: Int,
                    deadline: DispatchTime = .now() + 8,
                    render: @escaping @Sendable (VideoResource, Int) async throws -> Data?) -> Int {
        guard !Thread.isMainThread, let output, capacity > 0,
              slot.wait(timeout: .now()) == .success else { return 0 }
        guard let resource = VideoResource(bytes, count, mime) else { slot.signal(); return 0 }
        let limit = min(capacity, 1536 * 1024)
        let job = VideoSheet()
        let worker = Task.detached(priority: .userInitiated) {
            // Even on timeout, don't admit a second decoder until this one exits.
            if !Task.isCancelled { job.result = try? await render(resource, limit) }
            slot.signal()
            job.finished.signal()
        }
        guard job.finished.wait(timeout: deadline) == .success else {
            // Task.cancel runs cancellation handlers synchronously. Don't make
            // the timing-out caller wait for AVFoundation teardown.
            DispatchQueue.global(qos: .userInitiated).async { worker.cancel() }
            return 0
        }
        guard let data = job.result, !data.isEmpty, data.count <= limit else { return 0 }
        data.copyBytes(to: output, count: data.count)
        return data.count
    }

    // Use the middle of each interval, never EOF. Avoid requesting six nearly
    // identical images for sub-second clips or converting invalid times to Int.
    static func offsets(duration: Double) -> [Double] {
        guard duration > 0, duration <= 86_400 else { return [] }
        let count = Int(ceil(min(1, duration) * 6))
        return (0..<count).map { (Double($0) + 0.5) * duration / Double(count) }
    }

    static func timestamp(_ seconds: Double) -> String? {
        guard (0...86_400).contains(seconds) else { return nil }
        let ticks = Int((seconds * 100).rounded())
        return String(format: "%d:%02d.%02d", ticks / 6000, ticks / 100 % 60, ticks % 100)
    }

    static func canDecode(_ size: CGSize) -> Bool {
        (1...4096).contains(size.width) && (1...4096).contains(size.height)
            && size.width * size.height <= 4096 * 3072
    }
}

// Size from the transformed frames, not the encoded track. A portrait phone
// clip gets three columns of two rows, landscape gets two columns of three.
struct VideoSheetLayout {
    static let frameSide = 960
    private let gap = 6, headerHeight = 56, labelHeight = 42
    private let columns, columnWidth, cellWidth, cellHeight: Int
    let width, height: Int

    init?(width: Int, height: Int, count: Int) {
        guard (1...Self.frameSide).contains(width), (1...Self.frameSide).contains(height),
              (1...6).contains(count) else { return nil }
        switch count {
        case 1...3: columns = width > height ? 1 : count
        case 4: columns = 2
        default: columns = width > height ? 2 : 3
        }
        let rows = (count + columns - 1) / columns
        let horizontal = (columns - 1) * gap
        let vertical = headerHeight + rows * labelHeight + (rows - 1) * gap
        let scale = min(1, Double(1920 - horizontal) / Double(width * columns),
                        Double(1920 - vertical) / Double(height * rows))
        cellWidth = max(1, Int(Double(width) * scale))
        cellHeight = max(1, Int(Double(height) * scale))
        columnWidth = max(480 / columns, cellWidth) // Leave room for text even with tiny input.
        self.width = columns * columnWidth + horizontal
        self.height = rows * cellHeight + vertical
    }

    var header: CGRect { CGRect(x: 0, y: height - headerHeight, width: width, height: headerHeight) }

    func label(at index: Int) -> CGRect {
        // Quartz's origin is bottom-left. Read left to right, top to bottom.
        CGRect(x: (index % columns) * (columnWidth + gap),
               y: height - headerHeight - labelHeight - (index / columns) * (cellHeight + labelHeight + gap),
               width: columnWidth, height: labelHeight)
    }

    func rect(at index: Int) -> CGRect {
        let label = label(at: index)
        return CGRect(x: Int(label.minX) + (columnWidth - cellWidth) / 2,
                      y: Int(label.minY) - cellHeight, width: cellWidth, height: cellHeight)
    }
}

#if canImport(UIKit) && canImport(AVKit)
import AVFoundation
import CoreText
import ImageIO
import UniformTypeIdentifiers

private extension VideoSheet {
    typealias Frame = (image: CGImage, timestamp: String)

    @Sendable static func render(_ resource: VideoResource, limit: Int) async throws -> Data? {
        let asset = resource.makeAsset()
        defer { withExtendedLifetime(resource) {} }
        let generator = AVAssetImageGenerator(asset: asset)
        generator.appliesPreferredTrackTransform = true
        generator.maximumSize = CGSize(width: VideoSheetLayout.frameSide, height: VideoSheetLayout.frameSide)
        return try await withTaskCancellationHandler {
            try Task.checkCancellation()
            guard let track = try await asset.loadTracks(withMediaType: .video).first else { return nil }
            let (size, range) = try await track.load(.naturalSize, .timeRange)
            let offsets = offsets(duration: range.duration.seconds)
            guard canDecode(size), range.start.isNumeric, !offsets.isEmpty else { return nil }
            // Disjoint seek windows keep nearby requests from collapsing onto
            // the same key frame without requiring exact, expensive seeks.
            let tolerance = CMTime(seconds: min(0.1, offsets[0] * 0.9), preferredTimescale: 60_000)
            generator.requestedTimeToleranceBefore = tolerance
            generator.requestedTimeToleranceAfter = tolerance
            var frames: [Frame] = []
            var previous = CMTime.negativeInfinity
            for offset in offsets {
                try Task.checkCancellation()
                let time = range.start + CMTime(seconds: offset, preferredTimescale: 60_000)
                guard time.isNumeric, let (image, actual) = await frame(generator, at: time),
                      actual.isNumeric, actual > previous,
                      let timestamp = timestamp((actual - range.start).seconds) else { continue }
                guard max(image.width, image.height) <= VideoSheetLayout.frameSide else { return nil }
                if let first = frames.first?.image,
                   image.width != first.width || image.height != first.height { continue }
                frames.append((image, timestamp))
                previous = actual
            }
            try Task.checkCancellation()
            return autoreleasepool { jpeg(frames, limit: limit) }
        } onCancel: {
            generator.cancelAllCGImageGeneration()
            asset.cancelLoading()
        }
    }

    // One outstanding decode at a time. This API also supports iOS 15.
    static func frame(_ generator: AVAssetImageGenerator, at time: CMTime) async -> (CGImage, CMTime)? {
        await withCheckedContinuation { continuation in
            generator.generateCGImagesAsynchronously(forTimes: [NSValue(time: time)]) { _, image, actual, result, _ in
                guard result == .succeeded, let image else { continuation.resume(returning: nil); return }
                continuation.resume(returning: (image, actual))
            }
        }
    }

    static func draw(_ text: String, size: CGFloat, in rect: CGRect, on canvas: CGContext) {
        let attributes = [kCTFontAttributeName: CTFontCreateWithName("Helvetica-Bold" as CFString, size, nil),
                          kCTForegroundColorAttributeName: CGColor(gray: 1, alpha: 1)] as CFDictionary
        let line = CTLineCreateWithAttributedString(CFAttributedStringCreate(nil, text as CFString, attributes))
        let bounds = CTLineGetBoundsWithOptions(line, .useGlyphPathBounds)
        canvas.saveGState()
        canvas.clip(to: rect)
        canvas.textPosition = CGPoint(x: (rect.midX - bounds.midX).rounded(), y: (rect.midY - bounds.midY).rounded())
        CTLineDraw(line, canvas)
        canvas.restoreGState()
    }

    static func jpeg(_ frames: [Frame], limit: Int) -> Data? {
        guard let first = frames.first?.image,
              let layout = VideoSheetLayout(width: first.width, height: first.height, count: frames.count),
              let space = CGColorSpace(name: CGColorSpace.sRGB),
              let canvas = CGContext(data: nil, width: layout.width, height: layout.height,
                                     bitsPerComponent: 8, bytesPerRow: 0, space: space,
                                     bitmapInfo: CGImageAlphaInfo.noneSkipLast.rawValue) else { return nil }
        canvas.setFillColor(gray: 0, alpha: 1)
        canvas.fill(CGRect(x: 0, y: 0, width: layout.width, height: layout.height))
        canvas.interpolationQuality = .high
        draw("Video frames · No audio", size: 34, in: layout.header, on: canvas)
        for (index, frame) in frames.enumerated() {
            draw(frame.timestamp, size: 26, in: layout.label(at: index), on: canvas)
            canvas.draw(frame.image, in: layout.rect(at: index))
        }
        guard let sheet = canvas.makeImage() else { return nil }
        for quality in [0.82, 0.62, 0.42] {
            guard !Task.isCancelled else { return nil }
            let data = NSMutableData()
            guard let destination = CGImageDestinationCreateWithData(data, UTType.jpeg.identifier as CFString, 1, nil)
                else { return nil }
            CGImageDestinationAddImage(destination, sheet, [kCGImageDestinationLossyCompressionQuality: quality] as CFDictionary)
            guard CGImageDestinationFinalize(destination) else { return nil }
            if data.length <= limit { return data as Data }
        }
        return nil
    }
}
#endif
