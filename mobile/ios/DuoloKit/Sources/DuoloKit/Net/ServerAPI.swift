import Foundation

/// 给用户看的错误：错误码，文案是 `error.<code>`。
public struct AppError: Error, Hashable, Sendable {
    public let code: String

    public init(_ code: String) { self.code = code }

    public static let network = AppError("network")
    public static let server = AppError("server")
    public static let unauthorized = AppError("unauthorized")
    public static let computerOffline = AppError("computerOffline")
    public static let storage = AppError("storage")
    public static let badPairingLink = AppError("badPairingLink")
    /// A decision went to the computer but no result came back in time: it may or may not have been done.
    public static let noReply = AppError("noReply")
}

public struct PeerInfo: Decodable, Hashable, Sendable {
    public let id: String
    public let name: String
    public let platform: String
    public let online: Bool
}

/// 服务端的 HTTP 接口（server/src/app.ts）。
public struct ServerAPI: Sendable {
    public struct Claim: Decodable, Sendable {
        public struct Desktop: Decodable, Sendable {
            public let id: String
            public let name: String
            public let platform: String
            public let publicKey: String
        }

        public let token: String
        public let device: PeerInfo
        public let desktop: Desktop
    }

    private struct ErrorBody: Decodable { let error: String }

    let server: URL
    let session: URLSession

    public init(server: URL, session: URLSession = .shared) {
        self.server = server
        self.session = session
    }

    /// 用配对码登录，登记这台手机。
    public func claim(code: String, name: String, platform: String, publicKey: Data) async throws -> Claim {
        struct Device: Encodable { let name, platform, publicKey: String }
        struct Body: Encodable { let code: String; let device: Device }
        let body = Body(code: code, device: Device(name: String(name.prefix(80)), platform: platform, publicKey: publicKey.base64EncodedString()))
        return try await call("POST", "/v1/pairings/claim", body: JSONEncoder().encode(body))
    }

    /// 上报推送令牌。`sandbox` 是开发版（发到苹果的测试环境），`locale` 用来选解不开时的通用文案。
    public func registerPush(token pushToken: String, sandbox: Bool, locale: String, auth: String) async throws {
        struct Body: Encodable { let kind: String; let token: String; let sandbox: Bool; let locale: String }
        struct Ok: Decodable {}
        let body = Body(kind: "apns", token: pushToken, sandbox: sandbox, locale: locale)
        let _: Ok = try await call("PUT", "/v1/devices/me/push", token: auth, body: JSONEncoder().encode(body))
    }

    /// Keeps an image sealed by this phone on the server for computer `to` (docs/design/attachments.md). Sending the
    /// same image again is fine. Throws `blobQuotaExceeded` or `imageTooLarge` when the server won't keep it.
    public func putImage(id: String, sealed: Data, to: String, token: String) async throws {
        var request = URLRequest(url: server.appending(path: "/v1/blobs/\(id)"), timeoutInterval: 120)
        request.httpMethod = "PUT"
        request.setValue("application/octet-stream", forHTTPHeaderField: "content-type")
        request.setValue("Bearer \(token)", forHTTPHeaderField: "authorization")
        request.setValue(to, forHTTPHeaderField: "duolo-to")
        let response: URLResponse
        let data: Data
        do {
            (data, response) = try await session.upload(for: request, from: sealed)
        } catch {
            throw AppError.network
        }
        switch (response as? HTTPURLResponse)?.statusCode ?? 0 {
        case 200..<300: return
        // Kept already, from a try whose answer was lost (sealed again since, so not the same bytes).
        case 409: return
        case 401: throw AppError.unauthorized
        case 413:
            let code = (try? JSONDecoder().decode(ErrorBody.self, from: data))?.error
            throw code == "blobQuotaExceeded" ? AppError("blobQuotaExceeded") : AppError("imageTooLarge")
        // Busy for now: tried again with the rest of the outbox.
        case 429, 500...: throw AppError.network
        default: throw AppError("imageUnavailable")
        }
    }

    /// 解除这台手机：它的登录一起失效。
    public func unlink(device: String, token: String) async throws {
        struct Ok: Decodable {}
        let _: Ok = try await call("DELETE", "/v1/devices/\(device)", token: token)
    }

    private func call<T: Decodable>(_ method: String, _ path: String, token: String? = nil, body: Data? = nil) async throws -> T {
        var request = URLRequest(url: server.appending(path: path), timeoutInterval: 20)
        request.httpMethod = method
        if let body {
            request.httpBody = body
            request.setValue("application/json", forHTTPHeaderField: "content-type")
        }
        if let token { request.setValue("Bearer \(token)", forHTTPHeaderField: "authorization") }
        let data: Data
        let response: URLResponse
        do {
            (data, response) = try await session.data(for: request)
        } catch {
            throw AppError.network
        }
        let status = (response as? HTTPURLResponse)?.statusCode ?? 0
        guard (200..<300).contains(status) else {
            let code = (try? JSONDecoder().decode(ErrorBody.self, from: data))?.error
            switch (status, code) {
            case (401, _): throw AppError.unauthorized
            case (_, "invalidPairingCode"): throw AppError("invalidPairingCode")
            default: throw AppError.server
            }
        }
        guard let value = try? JSONDecoder().decode(T.self, from: data) else { throw AppError.server }
        return value
    }
}
