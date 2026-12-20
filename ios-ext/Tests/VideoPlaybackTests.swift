// Host-only check from ios-ext, no AVKit, network or media fixtures needed:
// swiftc -swift-version 6 Sources/JcodeBridge/VideoPlayback.swift Tests/VideoPlaybackTests.swift -o "$JCODE_SCRATCH_DIR/video-tests" && "$JCODE_SCRATCH_DIR/video-tests"
import Foundation

@main
struct VideoPlaybackTests {
    static func main() {
        var bytes = Array(UInt8.min...UInt8.max)
        let clip = VideoResource(bytes, bytes.count, "video/mp4")!
        let mov = VideoResource(bytes, bytes.count, "video/quicktime")!
        let webm = VideoResource(bytes, bytes.count, "video/webm")!
        precondition(clip.url.scheme == "jcode-video" && clip.url.pathExtension == "mp4")
        precondition(mov.url.pathExtension == "mov" && webm.url.pathExtension == "webm")
        precondition(clip.url != VideoResource(bytes, bytes.count, "video/mp4")!.url)
        precondition(VideoResource(nil, 1, "video/mp4") == nil)
        precondition(VideoResource(bytes, 1, nil) == nil)
        precondition(VideoResource(bytes, -1, "video/mp4") == nil)
        precondition(VideoResource(bytes, 0, "video/mp4") == nil)
        for mime in ["image/jpeg", "video/mp4/../../file", "video/mpeg", "application/x-mpegURL"] {
            precondition(VideoResource(bytes, bytes.count, mime) == nil)
        }
        let limit = 16 * 1024 * 1024
        let large = [UInt8](repeating: 0, count: limit + 1)
        precondition(VideoResource(large, limit, "video/mp4")?.data.count == limit)
        precondition(VideoResource(large, limit + 1, "video/mp4") == nil)

        // The caller can immediately overwrite its buffer. Requests can arrive
        // out of order, across EOF, or with a sentinel instead of a byte count.
        bytes[255] = 0
        precondition(clip.read(offset: 254, length: .max, toEnd: false) == Data([254, 255]))
        precondition(clip.read(offset: 0, length: 2, toEnd: false) == Data([0, 1]))
        precondition(clip.read(offset: 253, length: 1, toEnd: true) == Data([253, 254, 255]))
        precondition(clip.read(offset: 256, length: 3, toEnd: false) == Data())
        precondition(clip.read(offset: 4, length: -1, toEnd: false) == nil)
        for offset: Int64 in [.min, -1, 257, .max] {
            precondition(clip.read(offset: offset, length: .max, toEnd: true) == nil)
        }
    }
}
