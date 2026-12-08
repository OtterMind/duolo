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

/// The server's image store, for `URLSession`s made by `session()`: keeps what is put, refuses the ids in `full`,
/// and is too busy for those in `busy` as many times as it says.
final class BlobServer: URLProtocol, @unchecked Sendable {
    nonisolated(unsafe) static var kept: [String: (to: String, body: Data)] = [:]
    nonisolated(unsafe) static var full: Set<String> = []
    nonisolated(unsafe) static var busy: [String: Int] = [:]
    nonisolated(unsafe) static var puts: [String: Int] = [:]
    /// Images whose upload hangs until taken out of here.
    nonisolated(unsafe) static var held: Set<String> = []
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
        if Self.lock.withLock({ Self.held.contains(id) }) {
            DispatchQueue.global().asyncAfter(deadline: .now() + .milliseconds(10)) { self.startLoading() }
            return
        }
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
        let busy = Self.lock.withLock {
            Self.puts[id, default: 0] += 1
            guard let left = Self.busy[id], left > 0 else { return false }
            Self.busy[id] = left - 1
            return true
        }
        if !refused && !busy {
            Self.lock.withLock { Self.kept[id] = (request.value(forHTTPHeaderField: "duolo-to") ?? "", body) }
        }
        let status = busy ? 429 : refused ? 413 : 200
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

    @Test func whereAnImageIsDoesNotDependOnAskingTheFileSystem() throws {
        let store = imageStore()
        let image = try #require(store.add(photo(width: 40, height: 30)))
        #expect(store.data(image) != nil)
        // How a folder's URL is written (with or without a trailing /) once came from the file system, and on iOS 27 every
        // image was taken for one outside its folder.
        try FileManager.default.removeItem(at: store.directory)
        #expect(store.url(image)?.lastPathComponent == "\(image.id).jpg")
        #expect(store.url(image)?.deletingLastPathComponent().path(percentEncoded: false).hasPrefix(store.directory.path(percentEncoded: false)) == true)
    }

    @Test func imagesAreKeptOnlyInTheirFolder() throws {
        let store = imageStore()
        let image = try #require(store.add(photo(width: 40, height: 30)))
        #expect(store.file(image) != nil)
        func with(id: String = image.id, mime: String = image.mime) -> MessageImage {
            MessageImage(id: id, mime: mime, width: 1, height: 1, bytes: 1, sha256: "", key: nil)
        }
        #expect(store.file(with(id: "../../../Library/Preferences/x")) == nil)
        #expect(store.file(with(id: "..%2F..%2Fsecret-file-name")) == nil)
        #expect(store.file(with(mime: "text/html")) == nil)
    }

    @Test func imagesWaitingToGoAreNotTakenOutToMakeRoom() throws {
        let store = ImageStore(directory: FileManager.default.temporaryDirectory.appending(path: "duolo-images-\(UUID().uuidString)"), limit: 1)
        let old = Date().addingTimeInterval(-2 * ImageStore.draftAge)
        let waiting = try #require(store.add(photo(width: 40, height: 30)))
        let draft = try #require(store.add(photo(width: 40, height: 30)))
        try FileManager.default.setAttributes([.modificationDate: old], ofItemAtPath: store.url(waiting)!.path)
        _ = try #require(store.add(photo(width: 40, height: 30), keeping: [waiting.id]))
        #expect(FileManager.default.fileExists(atPath: store.url(waiting)!.path), "its message is still to go")
        #expect(FileManager.default.fileExists(atPath: store.url(draft)!.path), "just added: in the message being written")
        _ = try #require(store.add(photo(width: 40, height: 30)))
        #expect(!FileManager.default.fileExists(atPath: store.url(waiting)!.path), "gone once sent")
    }

    @Test func aBusyServerIsTriedAgainAndLaterMessagesKeepTheirPlace() async throws {
        let images = imageStore()
        let image = try #require(images.add(photo(width: 400, height: 300)))
        BlobServer.lock.withLock { BlobServer.busy[image.id] = 2 }
        let rig = try Rig(images: images, session: BlobServer.session())
        try await rig.engine.submit(.sendMessage(task: 3, text: "look", images: [image]))
        try await rig.engine.submit(.sendMessage(task: 3, text: "and this"))
        try await rig.engine.submit(.sendMessage(task: 4, text: "elsewhere"))
        try await rig.online()
        try await until("all sent") { rig.received.filter { $0["type"].string == "command" }.count == 3 }
        let texts = rig.received.filter { $0["type"].string == "command" }.map { $0["command"]["text"].string }
        #expect(texts.firstIndex(of: "look")! < texts.firstIndex(of: "and this")!, "\(texts)")
        #expect(texts.first == "elsewhere", "another task's doesn't wait: \(texts)")
        #expect(BlobServer.lock.withLock { BlobServer.puts[image.id] } == 3)
    }

    @Test func imagesGoUpAgainWhenTheComputerCouldNotGetThem() async throws {
        let images = imageStore()
        let image = try #require(images.add(photo(width: 400, height: 300)))
        let rig = try Rig(images: images, session: BlobServer.session())
        try await rig.online()
        try await rig.engine.submit(.sendMessage(task: 3, text: "look", images: [image]))
        try await until("sent") { rig.received.contains { $0["type"].string == "command" } }
        let id = try rig.store.outbox("mac")[0].id
        rig.desktop(#"{"v":1,"type":"result","id":"\#(id)","result":{"ok":false,"error":"imageUnavailable"}}"#)
        try await until("failed") { try rig.store.outbox("mac").first?.state == .failed }
        try await rig.engine.retry(id)
        try await until("up again") { BlobServer.lock.withLock { BlobServer.puts[image.id] } == 2 }
    }

    @Test func aComputersFolderIsAPlainName() {
        #expect(ImageStore.folderName("mac-01_A") == "mac-01_A")
        #expect(ImageStore.folderName("../..").count == 64)
        #expect(ImageStore.folderName("a/b") == ImageStore.folderName("a/b") && !ImageStore.folderName("a/b").contains("/"))
        #expect(ImageStore.folderName(nil) == "none")
    }

    @Test func theOutboxKeepsTheOrderQueuedWithinAMillisecond() throws {
        let store = try LocalStore(path: nil)
        let computer = Computer(
            id: "mac", name: "Mac", platform: "mac", server: URL(string: "https://relay.test")!, deviceId: "phone", desktopKey: Data(count: 32))
        try store.add(computer, now: 0)
        try store.enqueue(OutboxItem(id: "zzz", command: .sendMessage(task: 3, text: "look"), at: 5, state: .queued), for: "mac")
        try store.enqueue(OutboxItem(id: "aaa", command: .sendMessage(task: 3, text: "and this"), at: 5, state: .queued), for: "mac")
        #expect(try store.outbox("mac").map(\.id) == ["zzz", "aaa"])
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

    @Test func whatWaitedBehindAMessageWhoseImagesFailedGoesOn() async throws {
        let images = imageStore()
        let image = try #require(images.add(photo(width: 400, height: 300)))
        BlobServer.lock.withLock { _ = BlobServer.full.insert(image.id) }
        let rig = try Rig(images: images, session: BlobServer.session())
        try await rig.engine.submit(.sendMessage(task: 3, text: "look", images: [image]))
        try await rig.engine.submit(.sendMessage(task: 3, text: "and this"))
        try await rig.online()
        try await until("the text after it went") { rig.received.contains { $0["command"]["text"].string == "and this" } }
        #expect(try rig.store.outbox("mac").first { !$0.command.images.isEmpty }?.error == "blobQuotaExceeded")
    }

    @Test func anotherTasksMessageGoesWhileImagesGoUp() async throws {
        let images = imageStore()
        let image = try #require(images.add(photo(width: 400, height: 300)))
        BlobServer.lock.withLock { _ = BlobServer.held.insert(image.id) }
        let rig = try Rig(images: images, session: BlobServer.session())
        try await rig.online()
        try await rig.engine.submit(.sendMessage(task: 3, text: "look", images: [image]))
        try await rig.engine.submit(.sendMessage(task: 4, text: "meanwhile"))
        func texts() -> [String] { rig.received.compactMap { $0["command"]["text"].string } }
        try await until("the other task's went") { texts().contains("meanwhile") }
        #expect(!texts().contains("look"), "the photo's waits for it")
        BlobServer.lock.withLock { _ = BlobServer.held.remove(image.id) }
        try await until("the photo's went") { texts().contains("look") }
    }
}
