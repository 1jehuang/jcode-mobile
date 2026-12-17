// Inline camera for the composer: a live viewfinder laid over part of the
// app's window instead of a full-screen picker, so the chat stays visible
// while framing a shot. Rust owns the layout and tells this view where its
// slot is (`jcode_camera_frame`). Results use the same callback contract as
// `jcode_media_pick_v2` in Media.swift.
import Foundation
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
    private let session = AVCaptureSession()
    private let output = AVCapturePhotoOutput()
    private let queue = DispatchQueue(label: "sh.jcode.mobile.inline-camera")
    private let view = PreviewView()
    private let shutter = UIButton(type: .custom)
    private let close = UIButton(type: .system)
    private var finished = false
    private var capturing = false
    /// Slot from Rust. It can arrive before the permission prompt is answered.
    private var slot: CGRect?
    private var started = false

    init(_ request: UInt64, _ callback: @escaping MediaCallback) {
        self.request = request
        self.callback = callback
        super.init()
    }

    /// At most one terminal status per camera, then the view goes away.
    /// `notify` is false when Rust closed it and already knows.
    func finish(_ status: Int32, notify: Bool = true) {
        guard !finished else { return }
        finished = true
        view.removeFromSuperview()
        let session = self.session
        queue.async { if session.isRunning { session.stopRunning() } }
        if InlineCamera.current === self { InlineCamera.current = nil }
        if notify { callback(request, status, nil, 0, nil) }
    }

    func start() {
        guard !finished else { return }
        guard let window = keyWindow(),
              let device = AVCaptureDevice.default(.builtInWideAngleCamera, for: .video, position: .back)
                ?? AVCaptureDevice.default(for: .video),
              let input = try? AVCaptureDeviceInput(device: device)
        else { finish(3); return }
        session.beginConfiguration()
        session.sessionPreset = .photo
        guard session.canAddInput(input), session.canAddOutput(output) else {
            session.commitConfiguration()
            finish(3)
            return
        }
        session.addInput(input)
        session.addOutput(output)
        session.commitConfiguration()

        view.previewLayer.session = session
        view.previewLayer.videoGravity = .resizeAspectFill
        view.backgroundColor = .black
        view.clipsToBounds = true
        view.layer.cornerRadius = 14
        view.isHidden = true

        shutter.backgroundColor = .white
        shutter.layer.borderColor = UIColor(white: 0, alpha: 0.35).cgColor
        shutter.layer.borderWidth = 3
        shutter.accessibilityLabel = "Take photo"
        shutter.addTarget(self, action: #selector(capture), for: .touchUpInside)
        view.addSubview(shutter)

        close.setTitle("\u{00D7}", for: .normal)
        close.setTitleColor(.white, for: .normal)
        close.titleLabel?.font = .systemFont(ofSize: 24, weight: .medium)
        close.backgroundColor = UIColor(white: 0, alpha: 0.4)
        close.layer.cornerRadius = 16
        close.accessibilityLabel = "Close camera"
        close.addTarget(self, action: #selector(cancel), for: .touchUpInside)
        view.addSubview(close)

        window.addSubview(view)
        started = true
        if let slot { setFrame(slot) }
        let session = self.session
        queue.async {
            session.startRunning()
            if !session.isRunning { DispatchQueue.main.async { self.finish(3) } }
        }
    }

    func setFrame(_ rect: CGRect) {
        guard !finished else { return }
        slot = rect
        guard started else { return }
        if rect.width < 1 || rect.height < 1 {
            view.isHidden = true
            return
        }
        view.frame = rect
        let side: CGFloat = 58
        shutter.frame = CGRect(x: (rect.width - side) / 2, y: rect.height - side - 12, width: side, height: side)
        shutter.layer.cornerRadius = side / 2
        close.frame = CGRect(x: 8, y: 8, width: 32, height: 32)
        view.isHidden = false
        view.superview?.bringSubviewToFront(view)
    }

    @objc private func capture() {
        guard !finished, !capturing else { return }
        capturing = true
        shutter.alpha = 0.5
        let settings = AVCapturePhotoSettings()
        let output = self.output
        queue.async {
            guard self.session.isRunning, output.connection(with: .video)?.isActive == true else {
                DispatchQueue.main.async { self.finish(3) }
                return
            }
            output.capturePhoto(with: settings, delegate: self)
        }
    }

    @objc private func cancel() { finish(2) }

    func photoOutput(_ output: AVCapturePhotoOutput, didFinishProcessingPhoto photo: AVCapturePhoto, error: Error?) {
        let data = error == nil ? photo.fileDataRepresentation().flatMap(encodePhoto) : nil
        DispatchQueue.main.async {
            guard !self.finished else { return }
            if let data {
                data.withUnsafeBytes { raw in
                    "image/jpeg".withCString { type in
                        self.callback(self.request, 0, raw.bindMemory(to: UInt8.self).baseAddress, data.count, type)
                    }
                }
            } else {
                self.callback(self.request, 6, nil, 0, nil)
            }
            self.finish(1)
        }
    }

    // An interrupted capture may never deliver didFinishProcessingPhoto.
    func photoOutput(_ output: AVCapturePhotoOutput, didFinishCaptureFor resolvedSettings: AVCaptureResolvedPhotoSettings, error: Error?) {
        guard error != nil else { return }
        DispatchQueue.main.async {
            guard !self.finished else { return }
            self.callback(self.request, 6, nil, 0, nil)
            self.finish(1)
        }
    }

    private func keyWindow() -> UIWindow? {
        let scenes = UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }
        return scenes.flatMap { $0.windows }.first { $0.isKeyWindow } ?? scenes.flatMap { $0.windows }.first
    }
}

/// Starts the inline camera. Returns 0 when nothing could be started, in which
/// case the callback is never called. Otherwise the callback reports one image
/// then status 1, or status 2 (closed) or 3 (unavailable). Call on the main thread.
@_cdecl("jcode_camera_open_v2")
public func jcode_camera_open_v2(_ request: UInt64, _ callback: MediaCallback?) -> Int32 {
    guard let callback, InlineCamera.current == nil,
          UIImagePickerController.isSourceTypeAvailable(.camera)
    else { return 0 }
    let camera = InlineCamera(request, callback)
    InlineCamera.current = camera
    switch AVCaptureDevice.authorizationStatus(for: .video) {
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
