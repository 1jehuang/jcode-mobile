// From ios-ext, without a camera:
// swiftc -swift-version 6 Sources/JcodeBridge/{Media,InlineCamera}.swift Tests/CameraLifecycleTests.swift -o .build/camera-tests && .build/camera-tests
import Foundation

@main
@MainActor
struct CameraLifecycleTests {
    static var interrupted = CameraCapture.preview

    static func main() async {
        let url = URL(fileURLWithPath: "/clip.mov")
        let clip = PickedMedia.file(Data([1]), "video/mp4")
        precondition(!CameraCapture.preview.cancels(on: .resignActive))
        precondition(!CameraCapture.preview.cancels(on: .session))
        precondition(CameraCapture.preview.cancels(on: .runtimeError))

        // Neither lift alone (.stopping) nor the delegate alone (.capped)
        // authorizes an export. Interruptions still cancel both.
        for var state in [CameraCapture.photo, .configuring, .movie, .stopping, .capped(url)] {
            precondition(state.cancels(on: .resignActive) && state.cancels(on: .session))
            precondition(state.beginPreparation() == nil)
            state.didPrepare(clip)
            precondition(state.takeMovie(active: true) == nil)
            if case .capped = state { precondition(state.finish() == url) }
        }

        // The interruption already queued at lift runs before the fence.
        for path in [CameraCapture.capped(url), .stopping] {
            interrupted = path
            await withCheckedContinuation { done in
                DispatchQueue.main.async {
                    precondition(interrupted.cancels(on: .resignActive) && interrupted.cancels(on: .session))
                    precondition(interrupted.finish() == url)
                }
                interrupted.release(url) {
                    precondition(interrupted.beginPreparation() == nil && interrupted.finish() == nil)
                    done.resume()
                }
            }
        }

        var state = CameraCapture.released(url)
        precondition(state.beginPreparation() == url && state.beginPreparation() == nil)
        precondition(!state.cancels(on: .resignActive))
        precondition(state.cancels(on: .session) && state.cancels(on: .runtimeError))
        precondition(state.takeMovie(active: true) == nil)

        // Close or background while exporting, or while waiting to re-activate.
        for alreadyPrepared in [false, true] {
            var cancelled = state
            if alreadyPrepared { cancelled.didPrepare(clip) }
            precondition(cancelled.finish() == nil) // worker owns the file
            cancelled.didPrepare(clip)
            precondition(cancelled.takeMovie(active: true) == nil)
        }

        state.didPrepare(clip)
        precondition(state.takeMovie(active: false) == nil && !state.cancels(on: .resignActive))
        guard case .file(Data([1]), "video/mp4")? = state.takeMovie(active: true) else {
            preconditionFailure("lost released clip")
        }
        precondition(state.takeMovie(active: true) == nil)
        print("PASS: camera interruptions, lift fence, file ownership, inactive delivery and cancellation")
    }
}
