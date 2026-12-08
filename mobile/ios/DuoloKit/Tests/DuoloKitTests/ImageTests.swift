import CoreGraphics
import Foundation
import ImageIO
import Testing
import UniformTypeIdentifiers

@testable import DuoloKit

/// A photo as a phone takes one: big, with where it was taken.
func photo(width: Int = 3000, height: Int = 1000) -> Data {
    let context = CGContext(
        data: nil, width: width, height: height, bitsPerComponent: 8, bytesPerRow: 0, space: CGColorSpaceCreateDeviceRGB(),
        bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue)!
    context.setFillColor(red: 0.9, green: 0.2, blue: 0.2, alpha: 1)
    context.fill(CGRect(x: 0, y: 0, width: width, height: height))
    let out = NSMutableData()
    let destination = CGImageDestinationCreateWithData(out, UTType.jpeg.identifier as CFString, 1, nil)!
    let gps: [CFString: Any] = [kCGImagePropertyGPSLatitude: 31.23, kCGImagePropertyGPSLongitude: 121.47]
    CGImageDestinationAddImage(destination, context.makeImage()!, [kCGImagePropertyGPSDictionary: gps] as CFDictionary)
    CGImageDestinationFinalize(destination)
    return out as Data
}

/// The server's image store, for `URLSession`s made by `session()`: keeps what is put, refuses the ids in `full`.
final class BlobServer: URLProtocol, @unchecked Sendable {
    nonisolated(unsafe) static var kept: [String: (to: String, body: Data)] = [:]
    nonisolated(unsafe) static var full: Set<String> = []
    static let lock = NSLock()

    static func session() -> URLSession {
        let config = URLSessionConfiguration.ephemeral
        config.protocolClasses = [BlobServer.self]
        return URLSession(configuration: config)
    }

    override class func canInit(with request: URLRequest) -> Bool { true }
    override class func canonicalRequest(for request: URLRequest) -> URLRequest { request }
    override func stopLoading() {}

    override func startLoading() {
        let id = request.url!.lastPathComponent
        var body = request.httpBody ?? Data()
        if let stream = request.httpBodyStream {
            stream.open()
            var buffer = [UInt8](repeating: 0, count: 65536)
            while stream.hasBytesAvailable {
                let n = stream.read(&buffer, maxLength: buffer.count)
                if n <= 0 { break }
                body.append(buffer, count: n)
            }
            stream.close()
        }
        let refused = Self.lock.withLock { Self.full.contains(id) }
        if !refused {
            Self.lock.withLock { Self.kept[id] = (request.value(forHTTPHeaderField: "duolo-to") ?? "", body) }
        }
        let status = refused ? 413 : 200
        let reply = refused ? #"{"error":"blobQuotaExceeded"}"# : #"{"ok":true}"#
        client?.urlProtocol(self, didReceive: HTTPURLResponse(url: request.url!, statusCode: status, httpVersion: nil, headerFields: nil)!, cacheStoragePolicy: .notAllowed)
        client?.urlProtocol(self, didLoad: Data(reply.utf8))
        client?.urlProtocolDidFinishLoading(self)
    }
}

func imageStore() -> ImageStore {
    ImageStore(directory: FileManager.default.temporaryDirectory.appending(path: "duolo-images-\(UUID().uuidString)"))
}

@Suite struct Images {
    @Test func photosAreScaledDownWithoutWhereTheyWereTaken() throws {
        let store = imageStore()
        let image = try #require(store.add(photo()))
        #expect(image.mime == "image/jpeg" && image.width == 2048 && image.height == 683 && image.key != nil)
        let data = try #require(store.data(image))
        #expect(Int64(data.count) == image.bytes && image.sha256.count == 64)
        let source = try #require(CGImageSourceCreateWithData(data as CFData, nil))
        let properties = CGImageSourceCopyPropertiesAtIndex(source, 0, nil) as? [CFString: Any] ?? [:]
        #expect(properties[kCGImagePropertyGPSDictionary] == nil)
        #expect(store.add(Data("not an image".utf8)) == nil)
    }

    @Test func sealedImagesMatchTheContract() throws {
        let contract = try Repo.json("mobile/contract/crypto.json")
        for b in contract["blobs"].array {
            let key = Data(base64Encoded: b["key"].string)!
            let plaintext = Data(base64Encoded: b["plaintext"].string)!
            let body = Data(base64Encoded: b["body"].string)!
            let sealed = try ImageSeal.seal(plaintext, key: key, id: b["id"].string, nonce: .init(data: Data(base64Encoded: b["nonce"].string)!))
            #expect(sealed == body)
            #expect(try ImageSeal.open(body, key: key, id: b["id"].string) == plaintext)
            #expect((try? ImageSeal.open(body, key: key, id: "another-image-id")) == nil, "bound to its id")
        }
    }

    @Test func imagesGoUpBeforeTheirMessage() async throws {
        let images = imageStore()
        let image = try #require(images.add(photo(width: 400, height: 300)))
        let rig = try Rig(images: images, session: BlobServer.session())
        try await rig.engine.submit(.sendMessage(task: 3, text: "", images: [image]))
        try await rig.online()
        try await until("sent") { rig.received.contains { $0["command"]["images"].array.first?["id"].string == image.id } }
        let kept = try #require(BlobServer.lock.withLock { BlobServer.kept[image.id] })
        #expect(kept.to == "mac")
        let opened = try ImageSeal.open(kept.body, key: Data(base64Encoded: image.key!)!, id: image.id)
        #expect(opened == images.data(image))
    }

    @Test func aMessageFailsWhenTheServerWontKeepItsImage() async throws {
        let images = imageStore()
        let image = try #require(images.add(photo(width: 400, height: 300)))
        BlobServer.lock.withLock { _ = BlobServer.full.insert(image.id) }
        let rig = try Rig(images: images, session: BlobServer.session())
        try await rig.engine.submit(.sendMessage(task: 3, text: "look", images: [image]))
        try await rig.online()
        try await until("failed") { try rig.store.outbox("mac").first?.error == "blobQuotaExceeded" }
        #expect(!rig.received.contains { $0["type"].string == "command" }, "the message waits for its images")
    }
}
