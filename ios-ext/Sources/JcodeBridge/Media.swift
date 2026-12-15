// Composer attachments. Hand Rust scaled JPEGs or unchanged video files.
//
// The library uses PHPickerViewController, which runs out of process and needs
// no photo-library permission. The camera needs NSCameraUsageDescription
// (set in scripts/ios-bundle.sh).
import Foundation
#if canImport(UIKit)
import UIKit
import PhotosUI
import AVFoundation
import ImageIO
import UniformTypeIdentifiers
import ObjectiveC.runtime

/// status 0: one attachment (bytes, len, media type).
/// status 1: finished, every item was processed.
/// status 2: the user cancelled.
/// status 3: unavailable (no camera, permission denied, nothing readable).
/// status 4/5: one video was too large / unreadable. Not terminal.
public typealias MediaCallback = @convention(c) (Int32, UnsafePointer<UInt8>?, Int, UnsafePointer<CChar>?) -> Void

/// Longest side sent to the model. Larger photos are scaled down first: a
/// 48 MP capture would otherwise be tens of megabytes of base64. 1440px keeps
/// text/screens crisp while fitting the 240 KB budget in 1-2 JPEG passes.
private let maxSide: CGFloat = 1440
private let jpegQuality: CGFloat = 0.78
// Four photos plus base64 and command metadata fit in the sync store's row.
private let maxPhotoBytes = 240 * 1024
private let maxVideoBytes = 16 * 1024 * 1024

private enum PickedMedia {
    case file(Data, String)
    case tooLarge, invalidVideo, unavailable
}

/// Read only while the item provider's temporary URL or Files grant is valid.
private func readVideo(_ url: URL?) -> PickedMedia {
    guard let url else { return .invalidVideo }
    let mime: String
    switch url.pathExtension.lowercased() {
    case "mp4", "m4v": mime = "video/mp4"
    case "mov": mime = "video/quicktime"
    case "webm": mime = "video/webm"
    default: return .invalidVideo
    }
    do {
        let file = try FileHandle(forReadingFrom: url)
        defer { try? file.close() }
        var data = Data()
        while let chunk = try file.read(upToCount: min(64 * 1024, maxVideoBytes + 1 - data.count)), !chunk.isEmpty {
            guard data.count + chunk.count <= maxVideoBytes else { return .tooLarge }
            data.append(chunk)
        }
        return data.isEmpty ? .invalidVideo : .file(data, mime)
    } catch { return .invalidVideo }
}

private func topController() -> UIViewController? {
    let scenes = UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }
    let window = scenes.flatMap { $0.windows }.first { $0.isKeyWindow } ?? scenes.flatMap { $0.windows }.first
    var top = window?.rootViewController
    while let next = top?.presentedViewController { top = next }
    return top
}

/// Downscales and encodes a `UIImage` (camera capture or fallback) as JPEG
/// within `maxPhotoBytes`. Reuses the downscaled image on each pass instead of
/// re-rasterizing the full-resolution capture.
private func encode(_ image: UIImage) -> Data? {
    let size = image.size
    guard size.width > 0, size.height > 0 else { return nil }
    let format = UIGraphicsImageRendererFormat.default()
    format.scale = 1
    format.opaque = true
    var current = image
    var side = min(maxSide, max(size.width, size.height))
    for _ in 0..<5 {
        let curSize = current.size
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
        return UIMenu(children: [
            UIAction(title: "Paste") { _ in composerEditCallback?(0) },
            UIAction(title: "Select All") { _ in composerEditCallback?(1) },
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
    if board.hasImages {
        guard let image = board.image, let encoded = encode(image) else { return 0 }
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

/// The same bounded JPEG encoding, for the inline camera (InlineCamera.swift).
func encodePhoto(_ image: UIImage) -> Data? { encode(image) }

/// Hardware-subsampled decode from a photo-library file URL via ImageIO.
/// Avoids decoding a full 12-48 MP HEIC/JPEG bitmap into RAM.
private func encode(fileURL: URL) -> Data? {
    guard let source = CGImageSourceCreateWithURL(fileURL as CFURL, nil) else { return nil }
    let opts: [CFString: Any] = [
        kCGImageSourceCreateThumbnailFromImageAlways: true,
        kCGImageSourceCreateThumbnailWithTransform: true,
        kCGImageSourceShouldCacheImmediately: true,
        kCGImageSourceThumbnailMaxPixelSize: Int(maxSide),
    ]
    guard let cgImage = CGImageSourceCreateThumbnailAtIndex(source, 0, opts as CFDictionary) else {
        return nil
    }
    return encode(UIImage(cgImage: cgImage, scale: 1, orientation: .up))
}

private final class MediaSession: NSObject, UIImagePickerControllerDelegate, UINavigationControllerDelegate,
    PHPickerViewControllerDelegate, UIDocumentPickerDelegate, UIAdaptivePresentationControllerDelegate
{
    static var current: MediaSession?
    private let callback: MediaCallback
    private var finished = false

    init(_ callback: @escaping MediaCallback) { self.callback = callback }

    private func deliver(_ item: PickedMedia) {
        guard !finished else { return }
        switch item {
        case let .file(data, mime):
            data.withUnsafeBytes { raw in
                mime.withCString { type in
                    callback(0, raw.bindMemory(to: UInt8.self).baseAddress, data.count, type)
                }
            }
        case .tooLarge: callback(4, nil, 0, nil)
        case .invalidVideo: callback(5, nil, 0, nil)
        case .unavailable: break
        }
    }

    /// Exactly one terminal status per session.
    func finish(_ status: Int32) {
        guard !finished else { return }
        finished = true
        callback(status, nil, 0, nil)
        if MediaSession.current === self { MediaSession.current = nil }
    }

    // Camera.
    func imagePickerController(_ picker: UIImagePickerController,
                               didFinishPickingMediaWithInfo info: [UIImagePickerController.InfoKey: Any]) {
        let image = info[.originalImage] as? UIImage
        picker.dismiss(animated: true)
        DispatchQueue.global(qos: .userInitiated).async {
            let data = image.flatMap(encode)
            DispatchQueue.main.async {
                if let data { self.deliver(.file(data, "image/jpeg")); self.finish(1) } else { self.finish(3) }
            }
        }
    }

    func imagePickerControllerDidCancel(_ picker: UIImagePickerController) {
        picker.dismiss(animated: true)
        finish(2)
    }

    // Photo library.
    func picker(_ picker: PHPickerViewController, didFinishPicking results: [PHPickerResult]) {
        picker.dismiss(animated: true)
        guard !results.isEmpty else { finish(2); return }
        load(results[...])
    }

    // Preserve selection order and hold at most one additional video in Swift.
    private func load(_ results: ArraySlice<PHPickerResult>, failed: Bool = false) {
        guard !finished else { return }
        guard let provider = results.first?.itemProvider else { finish(failed ? 3 : 1); return }
        let next: (PickedMedia) -> Void = { item in
            DispatchQueue.main.async {
                self.deliver(item)
                if case .unavailable = item { self.load(results.dropFirst(), failed: true) }
                else { self.load(results.dropFirst(), failed: failed) }
            }
        }
        // A movie provider may also offer an image preview. Never send that frame.
        if provider.hasItemConformingToTypeIdentifier(UTType.movie.identifier) {
            provider.loadFileRepresentation(forTypeIdentifier: UTType.movie.identifier) { url, _ in
                next(readVideo(url))
            }
        } else if provider.hasItemConformingToTypeIdentifier(UTType.image.identifier) {
            provider.loadFileRepresentation(forTypeIdentifier: UTType.image.identifier) { url, _ in
                next(url.flatMap(encode(fileURL:)).map { .file($0, "image/jpeg") } ?? .unavailable)
            }
        } else if provider.canLoadObject(ofClass: UIImage.self) {
            provider.loadObject(ofClass: UIImage.self) { object, _ in
                next((object as? UIImage).flatMap(encode).map { .file($0, "image/jpeg") } ?? .unavailable)
            }
        } else { next(.unavailable) }
    }

    // Files also exposes clips (notably WebM) that Photos cannot import.
    func documentPicker(_ controller: UIDocumentPickerViewController, didPickDocumentsAt urls: [URL]) {
        guard let url = urls.first else { finish(2); return }
        DispatchQueue.global(qos: .userInitiated).async {
            let scoped = url.startAccessingSecurityScopedResource()
            defer { if scoped { url.stopAccessingSecurityScopedResource() } }
            var result = PickedMedia.invalidVideo
            NSFileCoordinator().coordinate(readingItemAt: url, options: [], error: nil) { file in
                result = readVideo(file)
            }
            DispatchQueue.main.async { [result] in
                self.deliver(result)
                self.finish(1)
            }
        }
    }

    func documentPickerWasCancelled(_ controller: UIDocumentPickerViewController) { finish(2) }

    // Swipe-to-dismiss on either sheet.
    func presentationControllerDidDismiss(_ presentationController: UIPresentationController) {
        finish(2)
    }
}

private func present(_ source: Int32, _ limit: Int, _ session: MediaSession) {
    guard let top = topController() else { session.finish(3); return }
    if source == 0 {
        guard UIImagePickerController.isSourceTypeAvailable(.camera) else { session.finish(3); return }
        let picker = UIImagePickerController()
        picker.sourceType = .camera
        picker.mediaTypes = ["public.image"]
        picker.delegate = session
        top.present(picker, animated: true)
        picker.presentationController?.delegate = session
    } else if source == 2 {
        var types: [UTType] = [.mpeg4Movie, .quickTimeMovie]
        if let webm = UTType(filenameExtension: "webm") { types.append(webm) }
        if let m4v = UTType(filenameExtension: "m4v") { types.append(m4v) }
        let picker = UIDocumentPickerViewController(forOpeningContentTypes: types)
        picker.delegate = session
        top.present(picker, animated: true)
        picker.presentationController?.delegate = session
    } else {
        var config = PHPickerConfiguration()
        config.filter = .any(of: [.images, .videos])
        config.preferredAssetRepresentationMode = .current
        config.selection = .ordered
        config.selectionLimit = max(1, limit)
        let picker = PHPickerViewController(configuration: config)
        picker.delegate = session
        top.present(picker, animated: true)
        picker.presentationController?.delegate = session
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
/// Presents the camera (0), Photos (1, up to `limit` items), or a video file
/// picker (2). Returns 0 when nothing could be presented, in which case
/// the callback is never called. Call on the main thread.
@_cdecl("jcode_media_pick")
public func jcode_media_pick(_ source: Int32, _ limit: Int32, _ callback: MediaCallback?) -> Int32 {
    guard let callback, MediaSession.current == nil else { return 0 }
    let session = MediaSession(callback)
    MediaSession.current = session
    if source == 0 {
        switch AVCaptureDevice.authorizationStatus(for: .video) {
        case .denied, .restricted:
            session.finish(3)
        case .notDetermined:
            AVCaptureDevice.requestAccess(for: .video) { granted in
                DispatchQueue.main.async {
                    if granted { present(source, 1, session) } else { session.finish(3) }
                }
            }
        default:
            present(source, 1, session)
        }
    } else {
        present(source, Int(limit), session)
    }
    return 1
}
#endif
