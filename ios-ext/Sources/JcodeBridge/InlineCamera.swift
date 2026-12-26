// Inline camera for the composer: a live viewfinder laid over part of the
// app's window instead of a full-screen picker, so the chat stays visible
// while framing a shot. Rust owns the layout and tells this view where its
// slot is (`jcode_camera_frame`). Results use the same callback contract as
// `jcode_media_pick_v2` in Media.swift.
import Foundation

// Main-thread only. A lift can precede the file delegate (.stopping) or
// follow it (.capped). Both must happen before .released can be prepared.
enum CameraCapture {
    case preview, photo, configuring, movie, stopping, capped(URL)
    case released(URL), preparing(PickedMedia?), finished

    enum Interruption { case resignActive, session, runtimeError }

    func cancels(on interruption: Interruption) -> Bool {
        switch self {
        case .preview: return interruption == .runtimeError // permission prompt
        case .preparing: return interruption != .resignActive // e.g. Control Center
        default: return true
        }
    }

    // Even for a capped clip, an interruption already queued at lift must
    // win before we treat this as an export rather than a capture.
    mutating func release(_ url: URL, prepare: @escaping @MainActor @Sendable () -> Void) {
        self = .released(url)
        DispatchQueue.main.async { prepare() }
    }

    mutating func beginPreparation() -> URL? {
        guard case .released(let url) = self else { return nil }
        self = .preparing(nil)
        return url
    }

    mutating func didPrepare(_ item: PickedMedia) {
        if case .preparing(nil) = self { self = .preparing(item) }
    }

    mutating func takeMovie(active: Bool) -> PickedMedia? {
        guard active, case .preparing(let item?) = self else { return nil }
        self = .preparing(nil)
        return item
    }

    // Once preparation starts, its worker owns and removes the file instead.
    mutating func finish() -> URL? {
        defer { self = .finished }
        switch self {
        case .capped(let url), .released(let url): return url
        default: return nil
        }
    }
}

#if canImport(UIKit)
import UIKit
import AVFoundation

private final class PreviewView: UIView {
    override class var layerClass: AnyClass { AVCaptureVideoPreviewLayer.self }
    var previewLayer: AVCaptureVideoPreviewLayer { layer as! AVCaptureVideoPreviewLayer }
}

private final class InlineCamera: NSObject, AVCapturePhotoCaptureDelegate {
    static var current: InlineCamera?

    private let request: UInt64
    private let callback: MediaCallback
    private let compact: Bool
    private let session = AVCaptureSession()
    private let output = AVCapturePhotoOutput()
    private let movie = AVCaptureMovieFileOutput()
    // Stop the previous session before configuring a replacement, even on a
    // quick close/reopen or a swipe from the tray to the large viewfinder.
    static let queue = DispatchQueue(label: "sh.jcode.mobile.inline-camera")
    private let view = PreviewView()
    private let shutter = UIButton(type: .custom)
    private let close = UIButton(type: .system)
    private let badge = UILabel()
    private let stopMark = UIView()
    private var state = CameraCapture.preview
    private var budget: VideoBudget
    private let preparation = VideoPreparation()
    private var finished: Bool {
        if case .finished = state { return true }
        return false
    }
    /// Slot from Rust. It can arrive before the permission prompt is answered.
    private var slot: CGRect?
    private var started = false

    init(_ request: UInt64, _ callback: @escaping MediaCallback, compact: Bool, budget: VideoBudget) {
        self.request = request
        self.callback = callback
        self.compact = compact
        self.budget = budget
        super.init()
        NotificationCenter.default.addObserver(self, selector: #selector(cancel(_:)),
            name: UIApplication.didEnterBackgroundNotification, object: nil)
        NotificationCenter.default.addObserver(self, selector: #selector(deliverMovie(_:)),
            name: UIApplication.didBecomeActiveNotification, object: nil)
        for name in [UIApplication.willResignActiveNotification, AVCaptureSession.wasInterruptedNotification,
                     AVCaptureSession.runtimeErrorNotification] {
            NotificationCenter.default.addObserver(self, selector: #selector(interrupted), name: name,
                object: name == UIApplication.willResignActiveNotification ? nil : session)
        }
    }

    /// At most one terminal status per camera, then the view goes away.
    /// `notify` is false when Rust closed it and already knows.
    func finish(_ status: Int32, notify: Bool = true) {
        guard !finished else { return }
        if let url = state.finish() {
            Self.queue.async { try? FileManager.default.removeItem(at: url) }
        }
        preparation.cancel()
        NotificationCenter.default.removeObserver(self)
        view.removeFromSuperview()
        Self.queue.async { [movie, session] in
            if movie.isRecording { movie.stopRecording() }
            if session.isRunning { session.stopRunning() }
        }
        if InlineCamera.current === self { InlineCamera.current = nil }
        if notify { callback(request, status, nil, 0, nil) }
    }

    @objc private func interrupted(_ notification: Notification) {
        guard Thread.isMainThread else {
            DispatchQueue.main.async { self.interrupted(notification) }
            return
        }
        // Cancel before UIKit can deliver a lift in the same run-loop turn.
        let reason: CameraCapture.Interruption
        switch notification.name {
        case UIApplication.willResignActiveNotification: reason = .resignActive
        case AVCaptureSession.runtimeErrorNotification: reason = .runtimeError
        default: reason = .session
        }
        if state.cancels(on: reason) { finish(2) }
    }

    private func complete(_ item: PickedMedia) {
        guard !finished else { return }
        item.deliver(request, callback)
        finish(1)
    }

    func start() {
        guard !finished else { return }
        // Device discovery and input setup can be slow. Files and Photos
        // must remain responsive even on the first tap of +.
        Self.queue.async {
            let configured = self.configureSession()
            DispatchQueue.main.async {
                guard !self.finished else { return }
                if configured { self.show() } else { self.finish(3) }
            }
        }
    }

    private func configureSession() -> Bool {
        guard let device = AVCaptureDevice.default(.builtInWideAngleCamera, for: .video, position: .back)
                ?? AVCaptureDevice.default(for: .video),
              let input = try? AVCaptureDeviceInput(device: device)
        else { return false }
        session.beginConfiguration()
        defer { session.commitConfiguration() }
        session.sessionPreset = .photo
        guard session.canAddInput(input) else { return false }
        session.addInput(input)
        guard session.canAddOutput(output) else { return false }
        session.addOutput(output)
        return true
    }

    private func show() {
        guard let window = keyWindow() else { finish(3); return }
        view.previewLayer.session = session
        // A portrait photo is taller than the landscape slot. Show its full
        // field of view, including what the JPEG would otherwise reveal later.
        view.previewLayer.videoGravity = compact ? .resizeAspect : .resizeAspectFill
        view.backgroundColor = .black
        view.clipsToBounds = true
        view.layer.cornerRadius = 14
        view.isHidden = true

        // The whole small tile is a single GPUI button. A tap or hold must claim
        // the draft in Rust *before* the shutter fires. Don't steal gestures
        // or expose a second accessibility target here.
        view.isUserInteractionEnabled = !compact
        view.accessibilityElementsHidden = compact
        shutter.backgroundColor = .white
        shutter.layer.borderColor = UIColor(white: 0, alpha: 0.35).cgColor
        shutter.layer.borderWidth = 3
        shutter.accessibilityLabel = "Take photo"
        shutter.accessibilityHint = "Hold to record video. Release to attach."
        shutter.addTarget(self, action: #selector(capture), for: .touchUpInside)
        stopMark.isUserInteractionEnabled = false
        stopMark.backgroundColor = .systemRed
        stopMark.layer.cornerRadius = 4
        stopMark.isHidden = true
        shutter.addSubview(stopMark)
        view.addSubview(shutter)

        badge.isHidden = true
        badge.font = .systemFont(ofSize: 12, weight: .semibold)
        badge.textColor = .white
        badge.textAlignment = .center
        badge.layer.cornerRadius = 12
        badge.clipsToBounds = true
        view.addSubview(badge)
        if !compact {
            // UIKit cancels touchUpInside once the hold wins over a tap.
            shutter.addGestureRecognizer(UILongPressGestureRecognizer(target: self, action: #selector(holdShutter)))
            addCloseButton()
        }
        window.addSubview(view)
        Self.queue.async {
            self.session.startRunning()
            let running = self.session.isRunning
            DispatchQueue.main.async {
                guard !self.finished else { return }
                guard running else { self.finish(3); return }
                self.started = true
                if let slot = self.slot { self.setFrame(slot) }
            }
        }
    }

    private func addCloseButton() {
        close.setTitle("\u{00D7}", for: .normal)
        close.setTitleColor(.white, for: .normal)
        close.titleLabel?.font = .systemFont(ofSize: 24, weight: .medium)
        close.backgroundColor = UIColor(white: 0, alpha: 0.4)
        close.layer.cornerRadius = 22
        close.accessibilityLabel = "Close camera"
        close.addTarget(self, action: #selector(cancel(_:)), for: .touchUpInside)
        view.addSubview(close)
    }

    func setFrame(_ rect: CGRect) {
        guard !finished else { return }
        slot = rect
        guard started else { return }
        if rect.width < 1 || rect.height < 1 {
            view.isHidden = true
            switch state {
            case .configuring, .movie, .capped: finish(2)
            default: break
            }
            return
        }
        switch state {
        case .stopping, .released, .preparing: return
        default: break
        }
        view.frame = rect
        let side: CGFloat = compact ? 40 : 58
        let x = compact ? rect.width - side - 12 : (rect.width - side) / 2
        let y = compact ? (rect.height - side) / 2 : rect.height - side - 12
        shutter.frame = CGRect(x: x, y: y, width: side, height: side)
        shutter.layer.cornerRadius = side / 2
        stopMark.frame = shutter.bounds.insetBy(dx: side * 0.275, dy: side * 0.275)
        close.frame = CGRect(x: 4, y: 4, width: 44, height: 44)
        view.isHidden = false
        view.superview?.bringSubviewToFront(view)
    }

    func snapshot(_ token: UInt64) -> Bool {
        guard compact, token == request, started, case .preview = state,
              !view.isHidden, UIApplication.shared.applicationState == .active else { return false }
        view.isHidden = true
        capture()
        return true
    }

    @objc private func capture() {
        guard case .preview = state else { return }
        state = .photo
        shutter.alpha = 0.5
        let settings = AVCapturePhotoSettings()
        let output = self.output
        Self.queue.async {
            guard self.session.isRunning, output.connection(with: .video)?.isActive == true else {
                DispatchQueue.main.async { self.finish(3) }
                return
            }
            output.capturePhoto(with: settings, delegate: self)
        }
    }

    @objc private func cancel(_ sender: Any?) { finish(2) }

    func photoOutput(_ output: AVCapturePhotoOutput, didFinishProcessingPhoto photo: AVCapturePhoto, error: Error?) {
        let data = error == nil ? photo.fileDataRepresentation().flatMap(encodePhoto) : nil
        DispatchQueue.main.async {
            self.complete(data.map { .file($0, "image/jpeg") } ?? .invalidPhoto)
        }
    }

    // An interrupted capture may never deliver didFinishProcessingPhoto.
    func photoOutput(_ output: AVCapturePhotoOutput, didFinishCaptureFor resolvedSettings: AVCaptureResolvedPhotoSettings, error: Error?) {
        guard error != nil else { return }
        DispatchQueue.main.async { self.complete(.invalidPhoto) }
    }

    private func keyWindow() -> UIWindow? {
        let scenes = UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }
        let window = scenes.flatMap { $0.windows }.first { $0.isKeyWindow } ?? scenes.flatMap { $0.windows }.first
        return window?.windowLevel == .normal ? window : nil
    }
}

extension InlineCamera: AVCaptureFileOutputRecordingDelegate {
    @objc private func holdShutter(_ gesture: UILongPressGestureRecognizer) {
        switch gesture.state {
        case .began: _ = beginMovie(budget)
        case .ended: _ = endMovie()
        case .cancelled:
            if case .preview = state { return } // microphone prompt
            finish(2)
        default: break
        }
    }

    func movieCommand(_ token: UInt64, limit: Int64) -> Int32 {
        guard compact, token == request, limit >= 0 else { return 0 }
        return limit == 0 ? endMovie() : beginMovie(VideoBudget(Int(limit)))
    }

    private func showBadge(_ text: String, recording: Bool = false) {
        badge.text = text
        badge.backgroundColor = recording ? UIColor(red: 0.73, green: 0.11, blue: 0.09, alpha: 1)
                                          : UIColor(white: 0, alpha: 0.75)
        let width = max(48, badge.intrinsicContentSize.width + 16)
        badge.frame = CGRect(x: compact ? 10 : 52, y: 10, width: width, height: 24)
        badge.isHidden = false
    }

    private func beginMovie(_ allowance: VideoBudget) -> Int32 {
        guard case .preview = state, started, !view.isHidden,
              UIApplication.shared.applicationState == .active else { return 0 }
        guard allowance.canRecord else {
            showBadge("Not enough room for video")
            return 3
        }
        budget = allowance
        let audio = AVCaptureDevice.authorizationStatus(for: .audio)
        if audio == .notDetermined {
            // The prompt interrupts the touch. Never start recording from
            // the permission callback, even if it arrives immediately.
            AVCaptureDevice.requestAccess(for: .audio) { [weak self] granted in
                DispatchQueue.main.async {
                    guard let self, case .preview = self.state else { return }
                    self.showBadge(granted ? "Hold again for video" : "Hold for muted video")
                }
            }
            return 2
        }
        state = .configuring
        shutter.backgroundColor = UIColor(white: 0, alpha: 0.4)
        shutter.layer.borderColor = UIColor.white.cgColor
        stopMark.isHidden = false
        showBadge("Starting…")
        let orientation = view.previewLayer.connection?.videoOrientation ?? .portrait
        Self.queue.async {
            self.configureMovie(audio: audio == .authorized, budget: allowance)
            let video = self.movie.connection(with: .video)
            if video?.isVideoOrientationSupported == true { video?.videoOrientation = orientation }
            if let video, self.movie.availableVideoCodecTypes.contains(.h264) {
                let keys = self.movie.supportedOutputSettingsKeys(for: video)
                // Passing unsupported keys to AVCaptureMovieFileOutput throws
                // an Objective-C exception. Fall back to the device preset.
                if keys.contains(AVVideoCodecKey) && keys.contains(AVVideoCompressionPropertiesKey) {
                    let hasAudio = self.session.inputs.contains { input in
                        input.ports.contains { $0.mediaType == .audio }
                    }
                    self.movie.setOutputSettings([
                        AVVideoCodecKey: AVVideoCodecType.h264,
                        AVVideoCompressionPropertiesKey: [AVVideoAverageBitRateKey: allowance.videoBitRate(hasAudio: hasAudio)],
                    ], for: video)
                }
            }
            let ready = self.session.isRunning && video?.isActive == true
            DispatchQueue.main.async {
                // A fast lift or a closed tab can win while hardware is changing modes.
                guard case .configuring = self.state else { return }
                guard ready else { self.movieFailed(); return }
                guard UIApplication.shared.applicationState == .active else { self.finish(2); return }
                self.state = .movie
                let url = FileManager.default.temporaryDirectory
                    .appendingPathComponent(UUID().uuidString).appendingPathExtension("mov")
                Self.queue.async { self.movie.startRecording(to: url, recordingDelegate: self) }
            }
        }
        return 1
    }

    // Keep full-quality photo mode and the microphone off until an actual hold.
    private func configureMovie(audio: Bool, budget: VideoBudget) {
        session.beginConfiguration()
        defer { session.commitConfiguration() }
        session.removeOutput(output)
        let preset: AVCaptureSession.Preset = budget.shared ? .medium : .hd1280x720
        guard session.canSetSessionPreset(preset) else { return }
        session.sessionPreset = preset
        if audio, let mic = AVCaptureDevice.default(for: .audio),
           let input = try? AVCaptureDeviceInput(device: mic), session.canAddInput(input) {
            session.addInput(input)
        }
        guard session.canAddOutput(movie) else { return }
        session.addOutput(movie)
        movie.maxRecordedDuration = CMTime(value: Int64(budget.recordingSeconds), timescale: 1)
        movie.maxRecordedFileSize = budget.scratchBytes
    }

    private func endMovie() -> Int32 {
        switch state {
        case .configuring:
            movieFailed() // never begin a delayed recording after lift
        case .movie:
            state = .stopping
            view.isHidden = true
            Self.queue.async { if self.movie.isRecording { self.movie.stopRecording() } }
        case .capped(let url):
            state.release(url) { self.prepareMovie() }
            view.isHidden = true
        default: return 0
        }
        return 1
    }

    private func movieFailed() {
        guard !finished else { return }
        callback(request, 11, nil, 0, nil)
        finish(1)
    }

    private func prepareMovie() {
        guard let url = state.beginPreparation() else { return }
        DispatchQueue.global(qos: .userInitiated).async { [preparation, budget] in
            defer { try? FileManager.default.removeItem(at: url) }
            let item = preparation.read(url, budget: budget)
            DispatchQueue.main.async {
                self.state.didPrepare(item)
                self.deliverMovie()
            }
        }
    }

    // Inactive can still become background. Let cancellation win until we
    // know the user returned, including if the export finished in between.
    @objc private func deliverMovie(_ sender: Any? = nil) {
        guard let item = state.takeMovie(active: UIApplication.shared.applicationState == .active) else { return }
        if case .invalidVideo = item { movieFailed() } else { complete(item) }
    }

    private func recordingBadge(since start: TimeInterval, sound: Bool) {
        guard case .movie = state else { return }
        let seconds = max(0, budget.recordingSeconds - Int(ProcessInfo.processInfo.systemUptime - start))
        let time = String(format: "%d:%02d left", seconds / 60, seconds % 60)
        showBadge((sound ? "REC · " : "REC · Muted · ") + time, recording: true)
        if seconds > 0 {
            DispatchQueue.main.asyncAfter(deadline: .now() + 1) { [weak self] in
                self?.recordingBadge(since: start, sound: sound)
            }
        }
    }

    func fileOutput(_ output: AVCaptureFileOutput, didStartRecordingTo fileURL: URL,
                    from connections: [AVCaptureConnection]) {
        let sound = connections.contains { $0.inputPorts.contains { $0.mediaType == .audio } }
        DispatchQueue.main.async {
            if case .movie = self.state {
                self.recordingBadge(since: ProcessInfo.processInfo.systemUptime, sound: sound)
                self.shutter.accessibilityLabel = "Recording video. Release to attach."
            } else {
                // Lift can arrive between startRecording and the first sample.
                Self.queue.async { if self.movie.isRecording { self.movie.stopRecording() } }
            }
        }
    }

    func fileOutput(_ output: AVCaptureFileOutput, didFinishRecordingTo url: URL,
                    from connections: [AVCaptureConnection], error: Error?) {
        // A completed file has one owner: preparation after lift, the held
        // camera until lift or cancellation, or the error cleanup below.
        Self.queue.async {
            if self.session.isRunning { self.session.stopRunning() }
            let code = (error as? AVError)?.code
            let capped = code == .maximumFileSizeReached || code == .maximumDurationReached
            let saved = (error as NSError?)?.userInfo[AVErrorRecordingSuccessfullyFinishedKey] as? Bool == true
            DispatchQueue.main.async {
                if error == nil || (capped && saved) {
                    if case .stopping = self.state {
                        self.state.release(url) { self.prepareMovie() }
                        return
                    } else if capped, case .movie = self.state {
                        // Reaching the limit is not consent to attach.
                        self.state = .capped(url)
                        self.stopMark.isHidden = true
                        self.showBadge("Limit reached · Lift to attach")
                        return
                    }
                }
                Self.queue.async { try? FileManager.default.removeItem(at: url) }
                self.movieFailed()
            }
        }
    }
}

/// The system photo/video picker must not contend with the preview that +
/// just closed. Queue its main-thread presentation behind stopRunning().
func afterInlineCameraStops(_ present: @escaping () -> Void) {
    InlineCamera.queue.async { DispatchQueue.main.async(execute: present) }
}

/// Starts the inline camera. Returns 0 when nothing could be started, in which
/// case the callback is never called. Otherwise the callback reports one image
/// then status 1, or status 2 (closed) or 3 (unavailable). Call on the main thread.
@_cdecl("jcode_camera_open_v2")
public func jcode_camera_open_v2(_ request: UInt64, _ callback: MediaCallback?) -> Int32 {
    jcode_camera_open_v3(request, maxVideoBytes, callback)
}

@_cdecl("jcode_camera_open_v3")
public func jcode_camera_open_v3(_ request: UInt64, _ videoBytes: Int, _ callback: MediaCallback?) -> Int32 {
    openCamera(request, callback, compact: false, budget: VideoBudget(videoBytes))
}

/// No system-camera fallback and no capture until the preview is tapped or held.
@_cdecl("jcode_camera_preview")
public func jcode_camera_preview(_ request: UInt64, _ callback: MediaCallback?) -> Int32 {
    openCamera(request, callback, compact: true)
}

@_cdecl("jcode_camera_snapshot")
public func jcode_camera_snapshot(_ request: UInt64) -> Int32 {
    InlineCamera.current?.snapshot(request) == true ? 1 : 0
}

/// Positive limit starts a hold, zero releases it. 1 accepted, 2 ask for
/// microphone permission and retry, 3 insufficient space, 0 unavailable.
@_cdecl("jcode_camera_movie")
public func jcode_camera_movie(_ request: UInt64, _ limit: Int64) -> Int32 {
    InlineCamera.current?.movieCommand(request, limit: limit) ?? 0
}

private func openCamera(_ request: UInt64, _ callback: MediaCallback?, compact: Bool,
                        budget: VideoBudget = VideoBudget(maxVideoBytes)) -> Int32 {
    guard let callback, InlineCamera.current == nil, UIApplication.shared.applicationState != .background,
          UIImagePickerController.isSourceTypeAvailable(.camera)
    else { return 0 }
    let authorization = AVCaptureDevice.authorizationStatus(for: .video)
    if compact && (authorization == .denied || authorization == .restricted) { return 0 }
    let camera = InlineCamera(request, callback, compact: compact, budget: budget)
    InlineCamera.current = camera
    switch authorization {
    case .denied, .restricted:
        // Report asynchronously, like every other terminal status.
        DispatchQueue.main.async { camera.finish(3) }
    case .notDetermined:
        AVCaptureDevice.requestAccess(for: .video) { granted in
            DispatchQueue.main.async {
                if granted { camera.start() } else { camera.finish(3) }
            }
        }
    default:
        camera.start()
    }
    return 1
}

/// Window rectangle (points) the viewfinder covers. Under one point in either
/// dimension hides it while the camera keeps running.
@_cdecl("jcode_camera_frame")
public func jcode_camera_frame(_ x: Double, _ y: Double, _ width: Double, _ height: Double) {
    InlineCamera.current?.setFrame(CGRect(x: x, y: y, width: width, height: height))
}

/// Stops the inline camera without a callback: the caller already knows.
@_cdecl("jcode_camera_close")
public func jcode_camera_close() {
    InlineCamera.current?.finish(2, notify: false)
}
#endif
