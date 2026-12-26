#if canImport(UIKit)
import UIKit
@preconcurrency import AVFoundation

/// QR metadata only. No photo output, microphone, library or clipboard access.
final class PrivateFirefoxScanner: UIView, @MainActor AVCaptureMetadataOutputObjectsDelegate {
    enum Result { case code(String), denied, unavailable }
    override class var layerClass: AnyClass { AVCaptureVideoPreviewLayer.self }
    private var preview: AVCaptureVideoPreviewLayer { layer as! AVCaptureVideoPreviewLayer }
    private static let queue = DispatchQueue(label: "sh.jcode.mobile.private-firefox.camera")
    private let session = AVCaptureSession()
    private let output = AVCaptureMetadataOutput()
    private var startWork: DispatchWorkItem?
    private var completion: ((Result) -> Void)?
    private var started = false
    private(set) var requestingPermission = false

    func scan(_ completion: @escaping (Result) -> Void) {
        self.completion = completion
        if AVCaptureDevice.authorizationStatus(for: .video) == .notDetermined {
            requestingPermission = true
            AVCaptureDevice.requestAccess(for: .video) { [weak self] _ in
                DispatchQueue.main.async {
                    self?.requestingPermission = false
                    self?.startIfReady()
                }
            }
        } else { startIfReady() }
    }

    private var foreground: Bool {
        window?.isKeyWindow == true && window?.windowScene?.activationState == .foregroundActive &&
        window?.windowScene?.screen.isCaptured == false && UIApplication.shared.applicationState == .active
    }

    // The permission callback may run before iOS brings the app back to the
    // foreground. A canceled or detached scanner must never start the camera.
    func startIfReady() {
        guard completion != nil, !started, !requestingPermission, foreground else { return }
        guard AVCaptureDevice.authorizationStatus(for: .video) == .authorized else {
            finish(.denied)
            return
        }
        started = true
        preview.session = session
        preview.videoGravity = .resizeAspect
        for name in [AVCaptureSession.wasInterruptedNotification, AVCaptureSession.runtimeErrorNotification] {
            NotificationCenter.default.addObserver(self, selector: #selector(interrupted), name: name, object: session)
        }
        output.setMetadataObjectsDelegate(self, queue: .main)
        Self.queue.async { [weak self, session, output] in
            let ready = Self.configure(session, output)
            DispatchQueue.main.async {
                guard let self, self.completion != nil else { return }
                guard ready, self.foreground else {
                    self.finish(.unavailable)
                    return
                }
                let start = DispatchWorkItem { [weak self] in
                    session.startRunning()
                    if !session.isRunning { self?.interrupted() }
                }
                self.startWork = start
                Self.queue.async(execute: start)
            }
        }
    }

    private nonisolated static func configure(_ session: AVCaptureSession, _ output: AVCaptureMetadataOutput) -> Bool {
        guard let device = AVCaptureDevice.default(.builtInWideAngleCamera, for: .video, position: .back),
              let input = try? AVCaptureDeviceInput(device: device), session.canAddInput(input) else { return false }
        session.beginConfiguration()
        defer { session.commitConfiguration() }
        session.addInput(input)
        guard session.canAddOutput(output) else { return false }
        session.addOutput(output)
        guard output.availableMetadataObjectTypes.contains(.qr) else { return false }
        output.metadataObjectTypes = [.qr]
        return true
    }

    func metadataOutput(_ output: AVCaptureMetadataOutput, didOutput objects: [AVMetadataObject],
                        from connection: AVCaptureConnection) {
        guard foreground, objects.count == 1, let code = objects.first as? AVMetadataMachineReadableCodeObject,
              code.type == .qr, let text = code.stringValue else { return }
        finish(.code(text))
    }

    @objc private nonisolated func interrupted() {
        DispatchQueue.main.async { [weak self] in self?.finish(.unavailable) }
    }

    private func finish(_ result: Result) {
        guard let completion else { return }
        stop()
        completion(result)
    }

    func stop() {
        guard completion != nil else { return }
        completion = nil
        startWork?.cancel()
        startWork = nil
        isHidden = true
        NotificationCenter.default.removeObserver(self)
        Self.queue.async { [session, output] in
            output.setMetadataObjectsDelegate(nil, queue: nil)
            if session.isRunning { session.stopRunning() }
        }
    }
}
#endif
