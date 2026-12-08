import CryptoKit
import Foundation
import ImageIO
import UniformTypeIdentifiers

/// The images this phone sent, kept to show in the chat and to upload while the message waits to go
/// (docs/design/attachments.md). One file each, named by the image's id. Android's ImageStore.kt is the same.
public final class ImageStore: @unchecked Sendable {
    /// Over this, the images looked at least recently go first.
    public static let limit: Int64 = 200 * 1024 * 1024
    /// The long side of an image sent: agents scale bigger ones down anyway.
    public static let longSide = 2048
    static let quality = 0.8

    public let directory: URL
    private let lock = NSLock()

    public init(directory: URL) {
        self.directory = directory
        try? FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
    }

    /// The file of `image`, when this phone has it.
    public func file(_ image: MessageImage) -> URL? {
        let url = directory.appending(path: "\(image.id).\(image.fileExtension)")
        guard FileManager.default.fileExists(atPath: url.path) else { return nil }
        // Looked at: kept longer when the folder gets too big.
        try? FileManager.default.setAttributes([.modificationDate: Date()], ofItemAtPath: url.path)
        return url
    }

    /// Scales a picked or taken photo down to `longSide`, as a JPEG without its metadata (where it was taken),
    /// keeps it and returns it with a new key. Nil when it isn't an image.
    public func add(_ data: Data) -> MessageImage? {
        guard let (jpeg, width, height) = Self.prepare(data) else { return nil }
        let image = MessageImage(
            id: Self.newId(), mime: "image/jpeg", width: width, height: height, bytes: Int64(jpeg.count),
            sha256: SHA256.hash(data: jpeg).map { String(format: "%02x", $0) }.joined(),
            key: ImageSeal.newKey().base64EncodedString())
        lock.lock()
        defer { lock.unlock() }
        do {
            try jpeg.write(to: directory.appending(path: "\(image.id).jpg"), options: .atomic)
        } catch {
            return nil
        }
        prune()
        return image
    }

    /// The image itself, for sealing onto the server.
    public func data(_ image: MessageImage) -> Data? {
        file(image).flatMap { try? Data(contentsOf: $0) }
    }

    /// Takes one out (removed from the message before it went).
    public func remove(_ image: MessageImage) {
        try? FileManager.default.removeItem(at: directory.appending(path: "\(image.id).\(image.fileExtension)"))
    }

    /// Everything, when signing out.
    public func clear() {
        try? FileManager.default.removeItem(at: directory)
        try? FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
    }

    private func prune() {
        let keys: [URLResourceKey] = [.contentModificationDateKey, .fileSizeKey]
        guard let files = try? FileManager.default.contentsOfDirectory(at: directory, includingPropertiesForKeys: keys) else { return }
        let found = files.compactMap { url -> (URL, Date, Int64)? in
            guard let values = try? url.resourceValues(forKeys: Set(keys)) else { return nil }
            return (url, values.contentModificationDate ?? .distantPast, Int64(values.fileSize ?? 0))
        }
        var total = found.reduce(0) { $0 + $1.2 }
        for (url, _, size) in found.sorted(by: { $0.1 < $1.1 }) where total > Self.limit {
            try? FileManager.default.removeItem(at: url)
            total -= size
        }
    }

    /// 16 random bytes, base64url: a name nobody else has (`Image::valid_id`).
    static func newId() -> String {
        ImageSeal.newKey().prefix(16).base64EncodedString()
            .replacingOccurrences(of: "+", with: "-").replacingOccurrences(of: "/", with: "_").replacingOccurrences(of: "=", with: "")
    }

    /// The JPEG to send and its size, upright and without metadata.
    static func prepare(_ data: Data) -> (Data, Int, Int)? {
        guard let source = CGImageSourceCreateWithData(data as CFData, nil) else { return nil }
        let options: [CFString: Any] = [
            kCGImageSourceCreateThumbnailFromImageAlways: true,
            kCGImageSourceCreateThumbnailWithTransform: true,
            kCGImageSourceThumbnailMaxPixelSize: longSide,
        ]
        guard let scaled = CGImageSourceCreateThumbnailAtIndex(source, 0, options as CFDictionary) else { return nil }
        let out = NSMutableData()
        guard let destination = CGImageDestinationCreateWithData(out, UTType.jpeg.identifier as CFString, 1, nil) else { return nil }
        // Only the pixels: no EXIF, GPS or maker notes.
        CGImageDestinationAddImage(destination, scaled, [kCGImageDestinationLossyCompressionQuality: quality] as CFDictionary)
        guard CGImageDestinationFinalize(destination) else { return nil }
        return (out as Data, scaled.width, scaled.height)
    }
}
