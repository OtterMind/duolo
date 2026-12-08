import Foundation

/// An image sent with a message (crates/duolo-core/src/event.rs `Image`, docs/design/attachments.md). The phone seals a
/// copy onto the server with `key`, which goes only inside the end-to-end encrypted command; the computer keeps the
/// image and the task's events name it without the key.
public struct MessageImage: Codable, Hashable, Sendable, Identifiable {
    public let id: String
    public let mime: String
    public let width: Int
    public let height: Int
    public let bytes: Int64
    /// SHA-256 (hex) of the image itself, checked by the computer.
    public let sha256: String
    /// Base64, 32 bytes: opens the copy sealed onto the server. Nil once the computer has it.
    public var key: String?

    /// Most images in one message, as the computer takes (`Image::MAX`).
    public static let max = 9

    public init(id: String, mime: String, width: Int, height: Int, bytes: Int64, sha256: String, key: String?) {
        self.id = id
        self.mime = mime
        self.width = width
        self.height = height
        self.bytes = bytes
        self.sha256 = sha256
        self.key = key
    }

    private enum Keys: String, CodingKey { case id, mime, width, height, bytes, sha256, key }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: Keys.self)
        id = try c.decode(String.self, forKey: .id)
        mime = try c.decode(String.self, forKey: .mime)
        width = try c.decodeIfPresent(Int.self, forKey: .width) ?? 0
        height = try c.decodeIfPresent(Int.self, forKey: .height) ?? 0
        bytes = try c.decodeIfPresent(Int64.self, forKey: .bytes) ?? 0
        sha256 = try c.decodeIfPresent(String.self, forKey: .sha256) ?? ""
        key = try c.decodeIfPresent(String.self, forKey: .key)
    }

    public func encode(to encoder: Encoder) throws {
        var c = encoder.container(keyedBy: Keys.self)
        try c.encode(id, forKey: .id)
        try c.encode(mime, forKey: .mime)
        try c.encode(width, forKey: .width)
        try c.encode(height, forKey: .height)
        try c.encode(bytes, forKey: .bytes)
        if !sha256.isEmpty { try c.encode(sha256, forKey: .sha256) }
        try c.encodeIfPresent(key, forKey: .key)
    }

    /// The file extension the computer and this phone keep it under; nil for a type Duolo doesn't take.
    public var fileExtension: String? {
        switch mime {
        case "image/jpeg": "jpg"
        case "image/png": "png"
        case "image/webp": "webp"
        case "image/gif": "gif"
        default: nil
        }
    }

    /// Its file's name, when its id and type are ones Duolo makes (`Image::valid_id`): an id from an event can't
    /// name a file anywhere else.
    public var fileName: String? {
        let allowed = (16...64).contains(id.utf8.count)
            && id.utf8.allSatisfy { $0 == UInt8(ascii: "-") || $0 == UInt8(ascii: "_") || (UInt8(ascii: "0")...UInt8(ascii: "9")).contains($0)
                || (UInt8(ascii: "a")...UInt8(ascii: "z")).contains($0) || (UInt8(ascii: "A")...UInt8(ascii: "Z")).contains($0) }
        guard allowed, let fileExtension else { return nil }
        return "\(id).\(fileExtension)"
    }
}
