import Foundation
import ImageIO
import UniformTypeIdentifiers

/// A file or photo picked for the next message, held in memory until sent.
struct ComposerAttachment: Identifiable, Hashable, Sendable {
    var id = UUID()
    var name: String
    var data: Data
    var isImage: Bool

    var size: Int { data.count }
}

/// Attachment rules shared with the web app and the desktop
/// (`apps/web/src/lib/model/view.ts`, `crates/ui/src/attachments.rs`). Pure, so
/// they are tested without a view.
enum Attachments {
    /// The trailer's header for every attached file, images or not: the
    /// engine, the desktop and the web look for exactly this line.
    static let header = "Attached images (local files — open them to view):"
    /// The engine's cap on one uploaded file (`uploads.rs` `MAX_BYTES`).
    static let maxBytes = 32 * 1024 * 1024
    /// The most files one message carries.
    static let maxCount = 12
    /// Bytes per `UploadChunk`: 680 000 base64 characters, under the relay's
    /// 1 MiB message limit, and a multiple of 3 so chunks encode on their own.
    static let chunkBytes = 510_000
    /// Chunks in flight at once.
    static let window = 3
    /// Tries per chunk on a connection error.
    static let attempts = 3

    private static let imageExtensions: Set<String> = ["png", "jpg", "jpeg", "gif", "webp", "bmp", "heic", "tif", "tiff"]

    /// A path or name the transcript draws as a picture.
    static func isImagePath(_ path: String) -> Bool {
        imageExtensions.contains((path as NSString).pathExtension.lowercased())
    }

    /// Whether a file of `size` bytes passes the engine's check, which
    /// measures the staged base64 and so rounds up to whole 3-byte groups.
    static func fits(size: Int) -> Bool { (size + 2) / 3 * 3 <= maxBytes }

    /// Why a file can't be attached, as a sentence; nil when it can.
    static func problem(name: String, size: Int) -> String? {
        let name = name.isEmpty ? "that file" : name
        if !fits(size: size) { return "Couldn’t attach \(name) because it’s larger than 32 MB." }
        if size == 0 { return "Couldn’t attach \(name) because it’s empty." }
        return nil
    }

    /// The name a file is uploaded under: its own, or `image-2.jpg` /
    /// `file-2` (with the type's extension) when the source has none.
    /// `index` counts from 0 across the message's attachments.
    static func name(original: String?, fileExtension: String?, isImage: Bool, index: Int) -> String {
        let ext = fileExtension.map { $0 == "jpeg" ? "jpg" : $0 }
        if let original, !original.isEmpty {
            // A photo converted to JPEG keeps its stem with the new extension.
            if isImage, let ext, !isImagePath(original) || (original as NSString).pathExtension.lowercased() != ext {
                return "\((original as NSString).deletingPathExtension).\(ext)"
            }
            return original
        }
        let stem = isImage ? "image-\(index + 1)" : "file-\(index + 1)"
        return ext.map { "\(stem).\($0)" } ?? (isImage ? "\(stem).png" : stem)
    }

    // MARK: The prompt's trailer

    /// The prompt text that carries attachment paths (attachments.rs:108-126).
    static func withAttachments(_ text: String, paths: [String]) -> String {
        guard !paths.isEmpty else { return text }
        let body = text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty ? placeholder(paths) : text
        return "\(body)\n\n\(header)\n" + paths.map { "- \($0)" }.joined(separator: "\n")
    }

    /// The text of a message that is only attachments.
    static func placeholder(_ paths: [String]) -> String {
        paths.allSatisfy(isImagePath) ? "See the attached image(s)." : "See the attached file(s)."
    }

    /// The trailer parsed back out of a user message: its text and paths.
    static func split(_ text: String) -> (text: String, paths: [String]) {
        guard let range = text.range(of: "\n\n\(header)\n", options: .backwards) else { return (text, []) }
        let lines = text[range.upperBound...].split(separator: "\n", omittingEmptySubsequences: false).map(String.init)
        guard !lines.isEmpty, lines.allSatisfy({ $0.hasPrefix("- ") }) else { return (text, []) }
        return (String(text[..<range.lowerBound]), lines.map { String($0.dropFirst(2)) })
    }

    /// A path's file name, for a chip.
    static func fileName(_ path: String) -> String {
        let name = (path as NSString).lastPathComponent
        return name.isEmpty ? path : name
    }

    // MARK: Uploading

    static func chunkCount(size: Int) -> Int { max(1, (size + chunkBytes - 1) / chunkBytes) }

    static func chunk(_ data: Data, seq: Int) -> Data {
        let start = data.startIndex + seq * chunkBytes
        let end = min(start + chunkBytes, data.endIndex)
        return start < end ? data.subdata(in: start ..< end) : Data()
    }

    /// "1.4 MB", "820 KB".
    static func sizeLabel(_ bytes: Int) -> String {
        ByteCountFormatter.string(fromByteCount: Int64(bytes), countStyle: .file)
    }

    // MARK: Photos

    /// Formats agents read as they are; anything else becomes JPEG.
    private static let keptImageTypes: [UTType] = [.png, .jpeg, .gif, .webP]

    /// A photo as it is sent: PNG, JPEG, GIF and WebP kept; HEIC, HEIF and the
    /// rest converted to JPEG (agents can't read HEIC). The extension to name
    /// it with. nil when the data isn't an image.
    static func preparePhoto(_ data: Data) -> (data: Data, fileExtension: String)? {
        guard let source = CGImageSourceCreateWithData(data as CFData, nil),
              let typeID = CGImageSourceGetType(source) as String?,
              let type = UTType(typeID) else { return nil }
        if let kept = keptImageTypes.first(where: { type.conforms(to: $0) }) {
            return (data, kept.preferredFilenameExtension ?? "png")
        }
        let out = NSMutableData()
        guard let destination = CGImageDestinationCreateWithData(out, UTType.jpeg.identifier as CFString, 1, nil) else { return nil }
        // Keeps the orientation and the rest of the metadata.
        CGImageDestinationAddImageFromSource(destination, source, 0, [kCGImageDestinationLossyCompressionQuality: 0.9] as CFDictionary)
        guard CGImageDestinationFinalize(destination) else { return nil }
        return (out as Data, "jpg")
    }

    /// A small image for a strip or a chip, decoded off the full size.
    static func thumbnail(_ data: Data, maxPixels: Int) -> CGImage? {
        guard let source = CGImageSourceCreateWithData(data as CFData, nil) else { return nil }
        let options: [CFString: Any] = [
            kCGImageSourceCreateThumbnailFromImageAlways: true,
            kCGImageSourceCreateThumbnailWithTransform: true,
            kCGImageSourceThumbnailMaxPixelSize: maxPixels,
        ]
        return CGImageSourceCreateThumbnailAtIndex(source, 0, options as CFDictionary)
    }
}
