import CryptoKit
import Foundation
import ImageIO
import UniformTypeIdentifiers

/// The images this phone sent to one computer, kept to show in the chat and to upload while the message waits to go
/// (docs/design/attachments.md). One file each, named by the image's id; a folder per computer, deleted with it when
/// unpaired. Android's ImageStore.kt is the same.
public final class ImageStore: @unchecked Sendable {
    /// Over this, the images looked at least recently go first; never one still waiting to go.
    public static let limit: Int64 = 200 * 1024 * 1024
    /// Images added this recently aren't taken out to make room: they may be in the message being written.
    static let draftAge: TimeInterval = 3600
    /// The long side of an image sent: agents scale bigger ones down anyway.
    public static let longSide = 2048
    static let quality = 0.8

    public let directory: URL
    private let limit: Int64
    private let lock = NSLock()

    public init(directory: URL, limit: Int64 = ImageStore.limit) {
        self.directory = directory
        self.limit = limit
        try? FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
    }

    /// Where `image` is kept: in this folder only, whatever its id says. `fileName` takes only letters, digits, `-` and `_`
    /// before the extension, so the name can't lead out of it; checked again on the name itself, not by comparing folder
    /// URLs, whose trailing `/` comes from asking the file system and differs across system versions (on iOS 27 no image
    /// was ever found, and every one failed with `imageUnavailable`).
    func url(_ image: MessageImage) -> URL? {
        guard let name = image.fileName else { return nil }
        let url = directory.appending(path: name, directoryHint: .notDirectory)
        guard url.lastPathComponent == name else { return nil }
        return url
    }

    /// The file of `image`, when this phone has it.
    public func file(_ image: MessageImage) -> URL? {
        guard let url = url(image), FileManager.default.fileExists(atPath: url.path) else { return nil }
        // Looked at: kept longer when the folder gets too big.
        try? FileManager.default.setAttributes([.modificationDate: Date()], ofItemAtPath: url.path)
        return url
    }

    /// Scales a picked or taken photo down to `longSide`, as a JPEG without its metadata (where it was taken),
    /// keeps it and returns it with a new key. Nil when it isn't an image. Making room never takes out those in
    /// `keeping` (messages waiting to go).
    public func add(_ data: Data, keeping: Set<String> = []) -> MessageImage? {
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
        prune(keeping: keeping)
        return image
    }

    /// The image itself, for sealing onto the server.
    public func data(_ image: MessageImage) -> Data? {
        file(image).flatMap { try? Data(contentsOf: $0) }
    }

    /// Takes one out (removed from the message before it went).
    public func remove(_ image: MessageImage) {
        if let url = url(image) { try? FileManager.default.removeItem(at: url) }
    }

    /// Everything, when the computer is unpaired: the photos sent to it go with it.
    public func delete() {
        try? FileManager.default.removeItem(at: directory)
    }

    private func prune(keeping: Set<String>) {
        let keys: [URLResourceKey] = [.contentModificationDateKey, .fileSizeKey]
        guard let files = try? FileManager.default.contentsOfDirectory(at: directory, includingPropertiesForKeys: keys) else { return }
        let found = files.compactMap { url -> (URL, Date, Int64)? in
            guard let values = try? url.resourceValues(forKeys: Set(keys)) else { return nil }
            return (url, values.contentModificationDate ?? .distantPast, Int64(values.fileSize ?? 0))
        }
        var total = found.reduce(0) { $0 + $1.2 }
        let recent = Date().addingTimeInterval(-Self.draftAge)
        let spare = found.filter { url, modified, _ in modified < recent && !keeping.contains(url.deletingPathExtension().lastPathComponent) }
        for (url, _, size) in spare.sorted(by: { $0.1 < $1.1 }) where total > limit {
            try? FileManager.default.removeItem(at: url)
            total -= size
        }
    }

    /// The folder of a computer's images: its id when that is a plain name, otherwise a hash of it.
    public static func folderName(_ computer: String?) -> String {
        guard let computer else { return "none" }
        let plain = (1...64).contains(computer.utf8.count) && computer.unicodeScalars.allSatisfy {
            ("a"..."z").contains($0) || ("A"..."Z").contains($0) || ("0"..."9").contains($0) || $0 == "-" || $0 == "_"
        }
        return plain ? computer : SHA256.hash(data: Data(computer.utf8)).map { String(format: "%02x", $0) }.joined()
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
