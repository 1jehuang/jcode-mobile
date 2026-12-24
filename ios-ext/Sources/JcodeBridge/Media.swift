// Composer attachments. Keep original clips that fit, prepare larger ones locally.
//
// The library uses PHPickerViewController, which runs out of process and needs
// no photo-library permission. Camera capture uses the camera and microphone
// purpose strings set in scripts/ios-bundle.sh.
import Foundation
#if canImport(UIKit)
import UIKit
import PhotosUI
import AVFoundation
import ImageIO
import UniformTypeIdentifiers
import ObjectiveC.runtime
#endif

/// status 0: one attachment (bytes, len, media type).
/// Photos and Files movies include a private ;jcode-source=<hex> suffix for Rust.
/// status 1: finished, every item was processed.
/// status 2: the user cancelled.
/// status 3: unavailable (no camera, permission denied, nothing readable).
/// status 4/5: one video was too large / unreadable. Not terminal.
/// status 6: one photo could not be prepared. Not terminal.
/// status 8: one document (bytes, possibly zero length, display name). Not terminal.
/// status 9/10: one document was too large / unreadable. Not terminal.
/// status 11: a movie could not be recorded. Not terminal.
/// The first argument is the originating Rust request, never a current tab.
public typealias MediaCallback = @convention(c) (UInt64, Int32, UnsafePointer<UInt8>?, Int, UnsafePointer<CChar>?) -> Void

/// Longest side sent to the model. Larger photos are scaled down first: a
/// 48 MP capture would otherwise be tens of megabytes of base64. 1440px keeps
/// text/screens crisp while fitting the 240 KB budget in 1-2 JPEG passes.
private let maxSide: CGFloat = 1440
private let jpegQuality: CGFloat = 0.78
// Four photos plus base64 and command metadata fit in the sync store's row.
private let maxPhotoBytes = 240 * 1024
let maxVideoBytes = 16 * 1024 * 1024
private let maxDocumentBytes = 64 * 1024

enum PickedMedia {
    case file(Data, String)
    case document(Data, String)
    case videoTooLarge, invalidVideo, invalidPhoto
    case documentTooLarge, invalidDocument

    func deliver(_ request: UInt64, _ callback: MediaCallback) {
        func send(_ status: Int32, _ data: Data, _ label: String) {
            data.withUnsafeBytes { raw in
                label.withCString { value in
                    callback(request, status, raw.bindMemory(to: UInt8.self).baseAddress, data.count, value)
                }
            }
        }
        switch self {
        case let .file(data, mime): send(0, data, mime)
        case .videoTooLarge: callback(request, 4, nil, 0, nil)
        case .invalidVideo: callback(request, 5, nil, 0, nil)
        case .invalidPhoto: callback(request, 6, nil, 0, nil)
        case let .document(data, name): send(8, data, name)
        case .documentTooLarge: callback(request, 9, nil, 0, nil)
        case .invalidDocument: callback(request, 10, nil, 0, nil)
        }
    }
}

/// Read at most one byte past the limit. Nil means oversized, not empty or unreadable.
func readBounded(_ url: URL, limit: Int) throws -> Data? {
    let file = try FileHandle(forReadingFrom: url)
    defer { try? file.close() }
    return try readBounded(file, limit: limit)
}

func readBounded(_ file: FileHandle, limit: Int, cancelled: () -> Bool = { false }) throws -> Data? {
    var data = Data()
    while let chunk = try file.read(upToCount: min(64 * 1024, limit + 1 - data.count)), !chunk.isEmpty {
        guard !cancelled() else { throw CancellationError() }
        guard data.count + chunk.count <= limit else { return nil }
        data.append(chunk)
    }
    return data
}

private func movieType(_ fileExtension: String) -> String? {
    switch fileExtension.lowercased() {
    case "mp4", "m4v": return "video/mp4"
    case "mov": return "video/quicktime"
    case "webm": return "video/webm"
    default: return nil
    }
}

func videoMIME(_ url: URL, providerExtension: String? = nil) -> String? {
    movieType(url.pathExtension) ?? providerExtension.flatMap(movieType)
}

#if canImport(UIKit)
private func readDocument(_ url: URL, video: VideoPreparation, budget: VideoBudget) -> PickedMedia {
    func coordinated<T>(_ failure: T, read: (URL) -> T) -> T {
        guard VideoPreparation.isLocalFile(url) else { return failure }
        let scoped = url.startAccessingSecurityScopedResource()
        defer { if scoped { url.stopAccessingSecurityScopedResource() } }
        var result = failure
        NSFileCoordinator().coordinate(readingItemAt: url, options: [], error: nil) { file in
            result = read(file)
        }
        return result
    }

    // A provider's coordinated URL may differ from the name the user picked.
    if let mime = videoMIME(url) {
        let source: VideoPreparation.Source = coordinated(.ready(.invalidVideo)) {
            video.stage($0, mime: mime, budget: budget, includeSourceKey: true)
        }
        // Neither the read coordination nor the security scope spans export.
        return video.prepare(source)
    }
    let ext = url.pathExtension.lowercased()
    if !ext.isEmpty, ext != "svg", ext != "svgz",
       UTType(filenameExtension: ext)?.conforms(to: .image) == true {
        return coordinated(.invalidPhoto) { file in
            encode(fileURL: file).map { .file($0, "image/jpeg") } ?? .invalidPhoto
        }
    }
    return coordinated(.invalidDocument) { file in
        do {
            guard let data = try readBounded(file, limit: maxDocumentBytes) else { return .documentTooLarge }
            return .document(data, url.lastPathComponent)
        } catch { return .invalidDocument }
    }
}

private func topController() -> UIViewController? {
    let scenes = UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }
    let window = scenes.flatMap { $0.windows }.first { $0.isKeyWindow } ?? scenes.flatMap { $0.windows }.first
    guard window?.windowLevel == .normal else { return nil }
    var top = window?.rootViewController
    while let next = top?.presentedViewController { top = next }
    return top
}

/// Downscales and encodes a `UIImage` (camera capture or fallback) as JPEG
/// within `maxPhotoBytes`. Reuses the downscaled image on each pass instead of
/// re-rasterizing the full-resolution capture.
private func encode(_ image: UIImage) -> Data? {
    let size = image.size.applying(CGAffineTransform(scaleX: image.scale, y: image.scale))
    guard size.width.isFinite, size.height.isFinite, size.width > 0, size.height > 0 else { return nil }
    let format = UIGraphicsImageRendererFormat.default()
    format.scale = 1
    format.opaque = true
    var current = image
    var side = min(maxSide, max(size.width, size.height))
    for _ in 0..<5 {
        let curSize = current.size.applying(CGAffineTransform(scaleX: current.scale, y: current.scale))
        let scale = min(1, side / max(curSize.width, curSize.height))
        let target = CGSize(width: max(1, (curSize.width * scale).rounded()), height: max(1, (curSize.height * scale).rounded()))
        let drawn = UIGraphicsImageRenderer(size: target, format: format).image { ctx in
            UIColor.white.setFill()
            ctx.fill(CGRect(origin: .zero, size: target))
            current.draw(in: CGRect(origin: .zero, size: target))
        }
        current = drawn
        var lastBytes = 0
        for quality in [jpegQuality, 0.58] {
            if let data = drawn.jpegData(compressionQuality: quality) {
                lastBytes = data.count
                if data.count <= maxPhotoBytes { return data }
            }
        }
        let ratio = lastBytes > 0 ? sqrt(Double(maxPhotoBytes) / Double(lastBytes)) : 0.72
        side = max(320, (side * CGFloat(min(0.82, max(0.55, ratio)))).rounded())
    }
    guard let data = current.jpegData(compressionQuality: 0.45), data.count <= maxPhotoBytes else { return nil }
    return data
}

// GPUI's UITextInteraction owns the gestures, caret and selection handles.
// Customize its UITextInput menu rather than adding competing recognizers or
// replacing the keyboard responder. Only the composer opts into this policy.
private var composerMenuEnabled = false
private var composerMenuRevision: UInt64 = 0
private var composerEditCallback: ComposerEditCallback?
private var composerMenuInstalled = false
public typealias ComposerEditCallback = @convention(c) (Int32) -> Void

private func installComposerMenu() {
    guard !composerMenuInstalled, let cls = NSClassFromString("GPUIView") else { return }
    let canSelector = NSSelectorFromString("canPerformAction:withSender:")
    guard let canMethod = class_getInstanceMethod(cls, canSelector),
          let pasteMethod = class_getInstanceMethod(cls, NSSelectorFromString("paste:")) else { return }
    typealias CanPerform = @convention(c) (AnyObject, Selector, Selector, AnyObject?) -> Bool
    typealias Paste = @convention(c) (AnyObject, Selector, AnyObject?) -> Void
    let originalCan = unsafeBitCast(method_getImplementation(canMethod), to: CanPerform.self)
    let originalPaste = unsafeBitCast(method_getImplementation(pasteMethod), to: Paste.self)
    let canBlock: @convention(block) (AnyObject, Selector, AnyObject?) -> Bool = { view, action, sender in
        if composerMenuEnabled {
            return action == NSSelectorFromString("paste:") || action == NSSelectorFromString("selectAll:")
        }
        return originalCan(view, canSelector, action, sender)
    }
    class_replaceMethod(cls, canSelector, imp_implementationWithBlock(canBlock), method_getTypeEncoding(canMethod))
    let pasteSelector = NSSelectorFromString("paste:")
    let pasteBlock: @convention(block) (AnyObject, AnyObject?) -> Void = { view, sender in
        if composerMenuEnabled { composerEditCallback?(0) }
        else { originalPaste(view, pasteSelector, sender) }
    }
    class_replaceMethod(cls, pasteSelector, imp_implementationWithBlock(pasteBlock), method_getTypeEncoding(pasteMethod))

    // UITextInput's iOS 16+ menu hook. Discard suggested actions, including
    // Look Up, Translate, AutoFill, Copy and Cut. Both requested actions remain
    // present even for an empty draft or clipboard.
    let menuSelector = NSSelectorFromString("editMenuForTextRange:suggestedActions:")
    let menuBlock: @convention(block) (AnyObject, AnyObject, NSArray) -> UIMenu? = { _, _, _ in
        guard composerMenuEnabled else { return nil }
        let revision = composerMenuRevision
        let send: (Int32) -> Void = { action in
            guard composerMenuEnabled, revision == composerMenuRevision else { return }
            composerEditCallback?(action)
        }
        return UIMenu(children: [
            UIAction(title: "Paste") { _ in send(0) },
            UIAction(title: "Select All") { _ in send(1) },
        ])
    }
    class_addMethod(cls, menuSelector, imp_implementationWithBlock(menuBlock), "@@:@@")
    composerMenuInstalled = true
}

/// Configure on the main thread while rendering the focused input. Does not
/// inspect the clipboard until the user explicitly chooses Paste.
@_cdecl("jcode_composer_menu")
public func jcode_composer_menu(_ enabled: Int32, _ callback: ComposerEditCallback?) {
    installComposerMenu()
    if enabled == 0 { composerMenuRevision &+= 1 }
    composerMenuEnabled = enabled != 0
    composerEditCallback = callback
}

public typealias ClipboardCallback = @convention(c) (UnsafeMutableRawPointer?, Int32, UnsafePointer<UInt8>?, Int) -> Void

/// Synchronous, main-thread clipboard read. The callback must copy bytes before
/// returning. Kind 0 is bounded JPEG, kind 1 is UTF-8 text. Prefer images over
/// accompanying strings (for example a copied photo's URL).
@_cdecl("jcode_clipboard_read")
public func jcode_clipboard_read(_ context: UnsafeMutableRawPointer?, _ callback: ClipboardCallback?) -> Int32 {
    guard let callback else { return 0 }
    let board = UIPasteboard.general
    let data: Data
    let kind: Int32
    let imageType = board.types.first { UTType($0)?.conforms(to: .image) == true }
    if board.hasImages || imageType != nil {
        // Prefer an encoded representation so ImageIO can downsample it before
        // allocating pixels. A HEIC-only pasteboard need not vend a UIImage.
        let raw = imageType.flatMap { board.data(forPasteboardType: $0) }
        guard let encoded = raw.flatMap(encodePhoto) ?? board.image.flatMap(encode) else { return -1 }
        data = encoded
        kind = 0
    } else {
        guard let text = board.string else { return 0 }
        data = Data(text.utf8)
        kind = 1
    }
    data.withUnsafeBytes { raw in
        callback(context, kind, raw.bindMemory(to: UInt8.self).baseAddress, data.count)
    }
    return 1
}

/// The inline camera and clipboard can supply full-resolution HEIC or JPEG.
func encodePhoto(_ data: Data) -> Data? {
    encode(source: CGImageSourceCreateWithData(data as CFData, nil))
}

/// Hardware-subsampled decode from a photo-library file URL via ImageIO.
/// Avoids decoding a full 12-48 MP HEIC/JPEG bitmap into RAM.
private func encode(fileURL: URL) -> Data? {
    encode(source: CGImageSourceCreateWithURL(fileURL as CFURL, nil))
}

private func encode(source: CGImageSource?) -> Data? {
    guard let source, CGImageSourceGetCount(source) > 0 else { return nil }
    let opts: [CFString: Any] = [
        kCGImageSourceCreateThumbnailFromImageAlways: true,
        kCGImageSourceCreateThumbnailWithTransform: true,
        kCGImageSourceShouldCacheImmediately: true,
        kCGImageSourceThumbnailMaxPixelSize: Int(maxSide),
    ]
    let index = CGImageSourceGetPrimaryImageIndex(source)
    guard let cgImage = CGImageSourceCreateThumbnailAtIndex(source, index, opts as CFDictionary) else {
        return nil
    }
    return encode(UIImage(cgImage: cgImage, scale: 1, orientation: .up))
}

private final class MediaSession: NSObject, UIImagePickerControllerDelegate, UINavigationControllerDelegate,
    PHPickerViewControllerDelegate, UIDocumentPickerDelegate, UIAdaptivePresentationControllerDelegate
{
    static var current: MediaSession?
    let request: UInt64
    private let callback: MediaCallback
    private var finished = false
    private var processing = false
    private var progress: Progress?
    private weak var controller: UIViewController?
    private let video = VideoPreparation()
    private(set) var budget: VideoBudget
    private var nextIndex = 0
    private var waiting: ArraySlice<PHPickerResult>?

    init(_ request: UInt64, _ callback: @escaping MediaCallback, budget: VideoBudget) {
        self.request = request
        self.callback = callback
        self.budget = budget
    }

    func show(_ picker: UIViewController, on top: UIViewController) {
        guard !finished, !top.isBeingDismissed, !top.isBeingPresented,
              top.viewIfLoaded?.window != nil else { finish(3); return }
        controller = picker
        top.present(picker, animated: true)
        guard picker.presentingViewController != nil else { finish(3); return }
        picker.presentationController?.delegate = self
    }

    func cancel() {
        finish(2)
        controller?.dismiss(animated: true)
    }

    private func deliver(_ item: PickedMedia) {
        guard !finished else { return }
        item.deliver(request, callback)
    }

    /// Exactly one terminal status per session.
    func finish(_ status: Int32) {
        guard !finished else { return }
        finished = true
        if status == 2 {
            video.cancel()
            progress?.cancel()
        }
        progress = nil
        waiting = nil
        if MediaSession.current === self { MediaSession.current = nil }
        callback(request, status, nil, 0, nil)
    }

    // Camera.
    func imagePickerController(_ picker: UIImagePickerController,
                               didFinishPickingMediaWithInfo info: [UIImagePickerController.InfoKey: Any]) {
        guard !finished, !processing else { return }
        processing = true
        let movieURL = info[.mediaURL] as? URL
        let isMovie = movieURL != nil || info[.mediaType] as? String == UTType.movie.identifier
        let imageURL = info[.imageURL] as? URL
        let image = info[.originalImage] as? UIImage
        // Keep the picker alive only while reading its temporary movie URL.
        if !isMovie { picker.dismiss(animated: true) }
        DispatchQueue.global(qos: .userInitiated).async { [video, budget] in
            let item: PickedMedia
            if isMovie {
                let source = video.stage(movieURL, budget: budget)
                DispatchQueue.main.async { if !self.finished { picker.dismiss(animated: true) } }
                item = video.prepare(source)
            } else {
                let data = imageURL.flatMap(encode(fileURL:)) ?? image.flatMap(encode)
                item = data.map { .file($0, "image/jpeg") } ?? .invalidPhoto
            }
            DispatchQueue.main.async {
                self.deliver(item)
                self.finish(1)
            }
        }
    }

    func imagePickerControllerDidCancel(_ picker: UIImagePickerController) {
        picker.dismiss(animated: true)
        finish(2)
    }

    // Photo library.
    func picker(_ picker: PHPickerViewController, didFinishPicking results: [PHPickerResult]) {
        guard !finished, !processing else { return }
        processing = true
        picker.dismiss(animated: true)
        guard !results.isEmpty else { finish(2); return }
        load(results[...])
    }

    // Preserve selection order and hold at most one additional video in Swift.
    private func load(_ results: ArraySlice<PHPickerResult>) {
        guard !finished else { return }
        guard let provider = results.first?.itemProvider else { finish(1); return }
        let next: (PickedMedia) -> Void = { item in
            DispatchQueue.main.async {
                guard !self.finished, self.nextIndex == results.startIndex else { return }
                self.nextIndex += 1
                // A duplicate, removed or invalid item may cost zero bytes.
                // Only the draft owner knows how much space is actually left.
                let wait = self.budget.shared && results.count > 1
                if wait { self.waiting = results.dropFirst() }
                self.deliver(item)
                if !wait { self.load(results.dropFirst()) }
            }
        }
        // A movie provider may also offer a preview. Only Live Photos should
        // use the still representation when both image and movie are present.
        if provider.hasItemConformingToTypeIdentifier(UTType.movie.identifier),
           !provider.hasItemConformingToTypeIdentifier(UTType.livePhoto.identifier) {
            // The temporary URL can be a UUID or end in .tmp. Only fall back
            // to the type we actually requested, never a different offer or
            // the generic public.movie type.
            let type = provider.registeredTypeIdentifiers.lazy.compactMap { UTType($0) }.first {
                $0.conforms(to: .movie) && $0.preferredFilenameExtension.flatMap(movieType) != nil
            }
            let identifier = type?.identifier ?? UTType.movie.identifier
            let ext = type?.preferredFilenameExtension
            progress = provider.loadFileRepresentation(forTypeIdentifier: identifier) { [video, budget] url, _ in
                // The provider may delete its file as soon as this block returns.
                let mime = url.flatMap { videoMIME($0, providerExtension: ext) }
                let source = video.stage(url, mime: mime, budget: budget, selectionsLeft: results.count, includeSourceKey: true)
                DispatchQueue.global(qos: .userInitiated).async { next(video.prepare(source)) }
            }
        } else if provider.hasItemConformingToTypeIdentifier(UTType.image.identifier) {
            progress = provider.loadFileRepresentation(forTypeIdentifier: UTType.image.identifier) { url, _ in
                if let data = url.flatMap(encode(fileURL:)) {
                    next(.file(data, "image/jpeg"))
                } else {
                    // Some HEIC/iCloud providers advertise a file but only
                    // deliver a readable photo via the UIImage representation.
                    DispatchQueue.main.async { self.loadObject(provider, next) }
                }
            }
        } else { loadObject(provider, next) }
    }

    func advance(_ bytes: Int) {
        guard !finished, let results = waiting else { return }
        waiting = nil
        budget = VideoBudget(bytes)
        load(results)
    }

    private func loadObject(_ provider: NSItemProvider, _ next: @escaping (PickedMedia) -> Void) {
        guard !finished else { return }
        guard provider.canLoadObject(ofClass: UIImage.self) else { next(.invalidPhoto); return }
        progress = provider.loadObject(ofClass: UIImage.self) { object, _ in
            next((object as? UIImage).flatMap(encode).map { .file($0, "image/jpeg") } ?? .invalidPhoto)
        }
    }

    // Files: one user-selected photo, video or document.
    func documentPicker(_ controller: UIDocumentPickerViewController, didPickDocumentsAt urls: [URL]) {
        guard !finished, !processing else { return }
        processing = true
        guard let url = urls.first else { finish(2); return }
        DispatchQueue.global(qos: .userInitiated).async { [video, budget] in
            let result = readDocument(url, video: video, budget: budget)
            DispatchQueue.main.async {
                self.deliver(result)
                self.finish(1)
            }
        }
    }

    func documentPickerWasCancelled(_ controller: UIDocumentPickerViewController) { finish(2) }

    // Swipe-to-dismiss on either sheet.
    func presentationControllerDidDismiss(_ presentationController: UIPresentationController) {
        if !processing { finish(2) }
    }
}

private func present(_ source: Int32, _ limit: Int, _ session: MediaSession) {
    guard MediaSession.current === session else { return }
    guard let top = topController() else { session.finish(3); return }
    if source == 0 {
        guard UIImagePickerController.isSourceTypeAvailable(.camera) else { session.finish(3); return }
        let picker = UIImagePickerController()
        picker.sourceType = .camera
        let available = UIImagePickerController.availableMediaTypes(for: .camera) ?? []
        let choices = session.budget.canRecord ? [UTType.image.identifier, UTType.movie.identifier] : [UTType.image.identifier]
        let types = choices.filter(available.contains)
        guard !types.isEmpty else { session.finish(3); return }
        picker.mediaTypes = types
        if types.contains(UTType.movie.identifier) {
            picker.videoMaximumDuration = Double(session.budget.recordingSeconds)
            picker.videoQuality = session.budget.shared ? .typeLow : .typeMedium
        }
        picker.delegate = session
        session.show(picker, on: top)
    } else if source == 2 {
        let picker = UIDocumentPickerViewController(forOpeningContentTypes: [.data])
        picker.allowsMultipleSelection = false
        picker.delegate = session
        session.show(picker, on: top)
    } else {
        var config = PHPickerConfiguration()
        config.filter = .any(of: [.images, .videos])
        config.preferredAssetRepresentationMode = .current
        config.selection = .ordered
        config.selectionLimit = max(1, limit)
        let picker = PHPickerViewController(configuration: config)
        picker.delegate = session
        session.show(picker, on: top)
    }
}
#endif

/// 1 when this device has a usable camera (0 on the simulator).
@_cdecl("jcode_media_camera_available")
public func jcode_media_camera_available() -> Int32 {
    #if canImport(UIKit)
    return UIImagePickerController.isSourceTypeAvailable(.camera) ? 1 : 0
    #else
    return 0
    #endif
}

#if canImport(UIKit)
/// Presents the camera (0), Photos (1, up to `limit` items), or Files (2,
/// one file). Returns 0 when nothing could be presented, in which case
/// the callback is never called. Call on the main thread.
@_cdecl("jcode_media_pick_v2")
public func jcode_media_pick_v2(_ request: UInt64, _ source: Int32, _ limit: Int32, _ callback: MediaCallback?) -> Int32 {
    jcode_media_pick_v4(request, source, limit, maxVideoBytes, callback)
}

/// v4 pairs each shared-budget library result with a main-thread acknowledgement.
@_cdecl("jcode_media_pick_next")
public func jcode_media_pick_next(_ request: UInt64, _ bytes: Int) {
    guard let session = MediaSession.current, session.request == request else { return }
    session.advance(bytes)
}

@_cdecl("jcode_media_pick_v4")
public func jcode_media_pick_v4(_ request: UInt64, _ source: Int32, _ limit: Int32,
                                _ videoBytes: Int, _ callback: MediaCallback?) -> Int32 {
    guard let callback, MediaSession.current == nil, (1...4).contains(limit),
          (0...maxVideoBytes).contains(videoBytes) else { return 0 }
    let session = MediaSession(request, callback, budget: VideoBudget(videoBytes))
    MediaSession.current = session
    if source == 0 {
        // present() rechecks session identity after a cancellation or tab close.
        let show = { afterInlineCameraStops { present(source, 1, session) } }
        switch AVCaptureDevice.authorizationStatus(for: .video) {
        case .denied, .restricted:
            session.finish(3)
        case .notDetermined:
            AVCaptureDevice.requestAccess(for: .video) { granted in
                DispatchQueue.main.async {
                    if granted { show() } else { session.finish(3) }
                }
            }
        default:
            show()
        }
    } else {
        present(source, Int(limit), session)
    }
    return 1
}

@_cdecl("jcode_media_cancel")
public func jcode_media_cancel(_ request: UInt64) {
    guard let session = MediaSession.current, session.request == request else { return }
    session.cancel()
}
#endif
