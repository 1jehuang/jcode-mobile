// A tapped attachment is already in memory. Serve only that copy to AVKit,
// including seeks, without ever creating a file or handing a URL to another app.
import Foundation

final class VideoResource: NSObject, Sendable {
    let url: URL
    let data: Data

    init?(_ bytes: UnsafePointer<UInt8>?, _ count: Int, _ mime: UnsafePointer<CChar>?) {
        guard let bytes, (1...16 * 1024 * 1024).contains(count), let mime else { return nil }
        let suffix: String
        switch String(cString: mime) {
        case "video/mp4": suffix = "mp4"
        case "video/quicktime": suffix = "mov"
        case "video/webm": suffix = "webm"
        default: return nil
        }
        guard let url = URL(string: "jcode-video://local/\(UUID().uuidString).\(suffix)") else { return nil }
        self.url = url
        data = Data(bytes: bytes, count: count) // Rust's pointer expires on return.
    }

    func read(offset: Int64, length: Int, toEnd: Bool) -> Data? {
        guard offset >= 0, offset <= data.count, toEnd || length >= 0 else { return nil }
        let start = Int(offset)
        let available = data.count - start
        // AVFoundation can request NSIntegerMax bytes. Clamp before adding.
        let count = toEnd ? available : min(length, available)
        return data[start..<(start + count)]
    }
}

#if canImport(UIKit) && canImport(AVKit)
import AVKit
import UIKit
import UniformTypeIdentifiers

extension VideoResource: AVAssetResourceLoaderDelegate {
    // The asset holds its loader delegate weakly. Keep this resource alive for
    // the entire playback or sampling operation, including asynchronous seeks.
    func makeAsset() -> AVURLAsset {
        let asset = AVURLAsset(url: url, options: [
            AVURLAssetReferenceRestrictionsKey: NSNumber(value: AVAssetReferenceRestrictions.forbidAll.rawValue),
        ])
        asset.resourceLoader.setDelegate(self, queue: DispatchQueue(label: "sh.jcode.mobile.video"))
        return asset
    }

    func resourceLoader(_ loader: AVAssetResourceLoader,
                        shouldWaitForLoadingOfRequestedResource request: AVAssetResourceLoadingRequest) -> Bool {
        guard request.request.url == url, !request.isCancelled else { return false }
        if let info = request.contentInformationRequest {
            guard let type = UTType(filenameExtension: url.pathExtension)?.identifier else { return false }
            if let allowed = info.allowedContentTypes, !allowed.isEmpty, !allowed.contains(type) { return false }
            info.contentType = type
            info.contentLength = Int64(data.count)
            info.isByteRangeAccessSupported = true
            if #available(iOS 16, *) { info.isEntireLengthAvailableOnDemand = true }
        }
        if let range = request.dataRequest {
            guard let bytes = read(offset: range.requestedOffset, length: range.requestedLength,
                                  toEnd: range.requestsAllDataToEndOfResource) else { return false }
            if !bytes.isEmpty { range.respond(with: bytes) }
        }
        request.finishLoading()
        return true
    }
}

/// Called on the main thread only after the user taps a validated SessionImage.
@MainActor @_cdecl("jcode_play_video")
public func jcode_play_video(_ bytes: UnsafePointer<UInt8>?, _ count: Int, _ mime: UnsafePointer<CChar>?) -> Int32 {
    let windows = UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }
        .filter { $0.activationState == .foregroundActive }.flatMap { $0.windows }
    guard VideoPreview.current == nil, let window = windows.first(where: { $0.isKeyWindow && $0.windowLevel == .normal }),
          let root = window.rootViewController, root.viewIfLoaded?.window === window,
          root.presentedViewController == nil, !root.isBeingPresented, !root.isBeingDismissed,
          let resource = VideoResource(bytes, count, mime) else { return 0 }

    let preview = VideoPreview()
    VideoPreview.current = preview
    preview.resource = resource
    let navigation = UINavigationController(rootViewController: preview)
    navigation.modalPresentationStyle = .fullScreen
    root.present(navigation, animated: true) { [weak preview] in preview?.start() }
    return navigation.presentingViewController === root ? 1 : 0
}

@MainActor @_cdecl("jcode_close_video")
public func jcode_close_video() {
    VideoPreview.current?.close()
}

@MainActor
private final class VideoPreview: UIViewController, @MainActor AVPlayerViewControllerDelegate {
    static weak var current: VideoPreview?
    var resource: VideoResource? // AVAssetResourceLoader's delegate is weak.
    private let video = AVPlayerViewController()
    private let message = UILabel()
    private var status: NSKeyValueObservation?
    private var audio: AVAudioSession?
    private weak var fullScreen: UIViewController?
    private var closing = false

    override func viewDidLoad() {
        super.viewDidLoad()
        title = "Video"
        navigationItem.rightBarButtonItem = UIBarButtonItem(barButtonSystemItem: .done, target: self, action: #selector(close))
        navigationItem.rightBarButtonItem?.accessibilityLabel = "Close video"
        view.backgroundColor = .black
        message.text = "Loading video…"
        message.textColor = .white
        message.font = .preferredFont(forTextStyle: .body)
        message.adjustsFontForContentSizeCategory = true
        message.numberOfLines = 0
        message.textAlignment = .center
        view.addSubview(message)

        video.delegate = self
        video.showsPlaybackControls = true
        video.allowsPictureInPicturePlayback = false
        video.updatesNowPlayingInfoCenter = false
        if #available(iOS 16, *) { video.allowsVideoFrameAnalysis = false }
        addChild(video)
        video.view.isHidden = true
        view.addSubview(video.view)
        video.didMove(toParent: self)
        NotificationCenter.default.addObserver(self, selector: #selector(close),
            name: UIApplication.didEnterBackgroundNotification, object: nil)
    }

    override func viewDidLayoutSubviews() {
        super.viewDidLayoutSubviews()
        video.view.frame = view.safeAreaLayoutGuide.layoutFrame
        message.frame = video.view.frame.insetBy(dx: 24, dy: 0)
    }

    func start() {
        // A Rust cancellation may have arrived during the presentation animation.
        guard let resource else { close(); return }
        let item = AVPlayerItem(asset: resource.makeAsset())
        let player = AVPlayer(playerItem: item)
        player.allowsExternalPlayback = false
        player.automaticallyWaitsToMinimizeStalling = false
        video.player = player
        NotificationCenter.default.addObserver(self, selector: #selector(playbackFailed),
            name: AVPlayerItem.failedToPlayToEndTimeNotification, object: item)
        status = item.observe(\.status, options: [.initial, .new]) { [weak self] _, _ in
            DispatchQueue.main.async { self?.statusChanged() }
        }
        DispatchQueue.main.asyncAfter(deadline: .now() + 12) { [weak self] in
            if self?.video.player?.currentItem?.status == .unknown { self?.fail() }
        }
    }

    private func statusChanged() {
        guard let player = video.player, let item = player.currentItem else { return }
        if item.status == .failed { fail(); return }
        guard item.status == .readyToPlay, audio == nil else { return }
        // Some unsupported codecs leave just a playable audio track.
        guard item.tracks.contains(where: { $0.isEnabled && $0.assetTrack?.mediaType == .video }) else {
            fail(); return
        }
        // The voice recorder leaves the shared session in record-only mode.
        let session = AVAudioSession.sharedInstance()
        do { try session.setCategory(.playback, mode: .moviePlayback) }
        catch { fail(); return }
        audio = session
        message.isHidden = true
        video.view.isHidden = false
        if view.window?.windowScene?.activationState == .foregroundActive { player.play() }
    }

    @objc nonisolated private func playbackFailed(_ note: Notification) {
        DispatchQueue.main.async { [weak self] in self?.fail() }
    }

    private func fail() {
        guard resource != nil else { return }
        stop()
        message.text = "This video can’t be played. It may be damaged or use a format this device doesn’t support."
        message.isHidden = false
        UIAccessibility.post(notification: .screenChanged, argument: message)
    }

    private func stop() {
        guard resource != nil else { return }
        resource = nil
        status = nil
        NotificationCenter.default.removeObserver(self, name: AVPlayerItem.failedToPlayToEndTimeNotification, object: nil)
        video.player?.pause()
        video.player?.replaceCurrentItem(with: nil)
        video.player = nil
        video.viewIfLoaded?.isHidden = true
        if let audio, audio.category == .playback, audio.mode == .moviePlayback {
            try? audio.setActive(false, options: .notifyOthersOnDeactivation)
        }
        audio = nil
    }

    func playerViewController(_ playerViewController: AVPlayerViewController,
                              willBeginFullScreenPresentationWithAnimationCoordinator coordinator: UIViewControllerTransitionCoordinator) {
        fullScreen = coordinator.viewController(forKey: .to)
    }

    @objc func close(_ sender: Any? = nil) {
        closing = true
        stop()
        guard let navigation = navigationController, !navigation.isBeingPresented, !navigation.isBeingDismissed,
              let host = navigation.presentingViewController, host.presentedViewController === navigation else { return }
        // Dismissing the host's presentation also dismisses everything above it.
        // Only AVKit's own expanded player may be closed along with this preview.
        if let top = navigation.presentedViewController, top !== fullScreen || top.presentedViewController != nil { return }
        host.dismiss(animated: UIApplication.shared.applicationState == .active)
    }

    override func viewDidAppear(_ animated: Bool) {
        super.viewDidAppear(animated)
        if closing { close() }
    }

    override func viewDidDisappear(_ animated: Bool) {
        super.viewDidDisappear(animated)
        // Entering AVKit's own full-screen mode is not a dismissal.
        if isBeingDismissed || navigationController?.isBeingDismissed == true || navigationController?.presentingViewController == nil {
            stop()
        }
    }
}
#endif
