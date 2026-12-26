import Foundation

extension URLSession {
    /// The session for Duolo's servers. It keeps no cookies: the account goes by its bearer token, and a session cookie
    /// left from signing in would make the server's sign-in routes refuse a request without an Origin, as a browser's
    /// cross-site one.
    public static let duolo: URLSession = {
        let configuration = URLSessionConfiguration.default
        configuration.httpCookieStorage = nil
        configuration.httpShouldSetCookies = false
        configuration.httpCookieAcceptPolicy = .never
        return URLSession(configuration: configuration)
    }()
}

/// 给用户看的错误：错误码，文案是 `error.<code>`。
public struct AppError: Error, Hashable, Sendable {
    public let code: String
    /// What its text names (`{base}`, `{files}`), as the computer said (`CommandResult.params`). Not part of what the error is.
    public var params: [String: String] = [:]

    public init(_ code: String, params: [String: String] = [:]) {
        self.code = code
        self.params = params
    }

    public static func == (a: AppError, b: AppError) -> Bool { a.code == b.code }
    public func hash(into hasher: inout Hasher) { hasher.combine(code) }

    public static let network = AppError("network")
    public static let server = AppError("server")
    public static let unauthorized = AppError("unauthorized")
    public static let computerOffline = AppError("computerOffline")
    public static let storage = AppError("storage")
    public static let badPairingLink = AppError("badPairingLink")
    /// The install QR (`<server>/app`) was scanned where a pairing code belongs.
    public static let installCode = AppError("installCode")
    /// The server wants this phone signed in before it pairs.
    public static let signInRequired = AppError("signInRequired")
    /// A decision went to the computer but no result came back in time: it may or may not have been done.
    public static let noReply = AppError("noReply")
    /// Something asked of the computer couldn't be: it was away all along.
    public static let offlineToView = AppError("offlineToView")
    /// Something asked of the computer had no answer in time.
    public static let noAnswer = AppError("noAnswer")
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

    /// Ours give `error`; better-auth's give `code`.
    private struct ErrorBody: Decodable { let error: String?; let code: String? }

    let server: URL
    let session: URLSession

    public init(server: URL, session: URLSession = .duolo) {
        self.server = server
        self.session = session
    }

    /// Registers this phone with a pairing code. `account`: the token this phone signed in to the server with; the
    /// computer joins that account. Throws `signInRequired` without one where the server requires it.
    public func claim(code: String, name: String, platform: String, publicKey: Data, account: String? = nil) async throws -> Claim {
        struct Device: Encodable { let name, platform, publicKey: String }
        struct Body: Encodable { let code: String; let device: Device }
        let body = Body(code: code, device: Device(name: String(name.prefix(80)), platform: platform, publicKey: publicKey.base64EncodedString()))
        return try await call("POST", "/v1/pairings/claim", token: account, body: JSONEncoder().encode(body))
    }

    // MARK: Account (docs/design/mobile-sign-in.md)

    private struct Ok: Decodable {}
    private struct Token: Decodable { let token: String }

    /// Whether this server wants phones signed in, and how they can sign in. A server from before accounts: `.none`.
    public func signInOptions() async throws -> SignInOptions {
        do {
            return try await call("GET", "/v1/account/options")
        } catch let error as AppError where error != .network {
            return .none
        }
    }

    /// Mails a sign-in code, in `locale`'s language.
    public func sendCode(email: String, locale: String) async throws {
        struct Body: Encodable { let email: String; let type = "sign-in" }
        let _: Ok = try await call(
            "POST", "/v1/auth/email-otp/send-verification-otp", body: JSONEncoder().encode(Body(email: email)), locale: locale,
            refusals: ["INVALID_EMAIL": AppError("invalidEmail")])
    }

    /// Signs in with a mailed code; the account's token.
    public func signIn(email: String, code: String) async throws -> String {
        struct Body: Encodable { let email: String; let otp: String }
        let wrong = AppError("invalidSignInCode")
        let signed: Token = try await call(
            "POST", "/v1/auth/sign-in/email-otp", body: JSONEncoder().encode(Body(email: email, otp: code)),
            refusals: ["INVALID_OTP": wrong, "OTP_EXPIRED": wrong, "TOO_MANY_ATTEMPTS": wrong])
        return signed.token
    }

    /// Signs in with Apple's id token (and the nonce it was asked for); the account's token. `name` comes only the first
    /// time someone signs in.
    public func signInWithApple(idToken: String, nonce: String, givenName: String?, familyName: String?) async throws -> String {
        struct Name: Encodable { let firstName: String?; let lastName: String? }
        struct User: Encodable { let name: Name }
        struct IdToken: Encodable { let token: String; let nonce: String; let user: User? }
        struct Body: Encodable { let provider = "apple"; let idToken: IdToken }
        let user = givenName == nil && familyName == nil ? nil : User(name: Name(firstName: givenName, lastName: familyName))
        let signed: Token = try await answered(else: AppError("signInFailed")) {
            try await call("POST", "/v1/auth/sign-in/social", body: JSONEncoder().encode(Body(idToken: IdToken(token: idToken, nonce: nonce, user: user))))
        }
        return signed.token
    }

    /// Takes the session a sign-in in the browser left for this phone (`BrowserSignIn`).
    public func exchange(flow: String, verifier: String) async throws -> String {
        struct Body: Encodable { let flow, verifier: String }
        let signed: Token = try await call("POST", "/v1/account/native/exchange", body: JSONEncoder().encode(Body(flow: flow, verifier: verifier)))
        return signed.token
    }

    /// The email of the account; `unauthorized` when the sign-in ended.
    public func accountEmail(token: String) async throws -> String {
        struct User: Decodable { let email: String }
        struct Body: Decodable { let user: User }
        let body: Body = try await call("GET", "/v1/account", token: token)
        return body.user.email
    }

    /// Takes a computer paired before signing in into the account, by this phone's token for it. Throws
    /// `pairingOtherAccount` when it is in another account.
    public func adopt(computerToken: String, token: String) async throws {
        struct Body: Encodable { let token: String }
        let _: Ok = try await call("POST", "/v1/account/adopt", token: token, body: JSONEncoder().encode(Body(token: computerToken)))
    }

    public func signOut(token: String) async throws {
        let _: Ok = try await call("POST", "/v1/account/sign-out", token: token)
    }

    /// Deletes the account: every phone and computer in it is disconnected.
    public func deleteAccount(token: String) async throws {
        let _: Ok = try await call("DELETE", "/v1/account", token: token)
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

    /// What `body` gives; any refusal from the server becomes `refusal`. Only for Apple's sign-in: all its refusals (a
    /// token better-auth can't take, say) come to "couldn't sign in", which a server problem is too.
    private func answered<T>(else refusal: AppError, _ body: () async throws -> T) async throws -> T {
        do {
            return try await body()
        } catch let failure as AppError where failure == .network {
            throw failure
        } catch {
            throw refusal
        }
    }

    /// The newest phone apps this server knows (`GET /v1/app/latest`); nil from a server without the route.
    public func latestApps() async throws -> AppUpdate.Latest? {
        var request = URLRequest(url: server.appending(path: "/v1/app/latest"), timeoutInterval: 20)
        request.httpMethod = "GET"
        let data: Data
        let response: URLResponse
        do {
            (data, response) = try await session.data(for: request)
        } catch {
            throw AppError.network
        }
        switch (response as? HTTPURLResponse)?.statusCode ?? 0 {
        case 200..<300:
            guard let latest = try? JSONDecoder().decode(AppUpdate.Latest.self, from: data) else { throw AppError.server }
            return latest
        case 404: return nil
        default: throw AppError.server
        }
    }

    /// Error reports (`POST /v1/reports`), without the account: nothing says whose they are.
    public func send(reports: [ErrorReport]) async -> ErrorReportQueue.Answer {
        struct Body: Encodable { let reports: [ErrorReport] }
        var request = URLRequest(url: server.appending(path: "/v1/reports"), timeoutInterval: 20)
        request.httpMethod = "POST"
        request.setValue("application/json", forHTTPHeaderField: "content-type")
        request.setValue("Duolo", forHTTPHeaderField: "user-agent")
        request.httpBody = try? JSONEncoder().encode(Body(reports: reports))
        guard let (_, response) = try? await session.data(for: request) else { return .later }
        switch (response as? HTTPURLResponse)?.statusCode ?? 0 {
        case 200..<300: return .taken
        case 400, 413, 422: return .refused
        default: return .later
        }
    }

    /// Error codes the server gives that are shown as they are (`error.<code>`).
    private static let shown: Set<String> = [
        "invalidPairingCode", "signInRequired", "pairingOtherAccount", "signInFailed", "signInExpired", "tooManyCodes",
    ]

    /// `refusals`: what better-auth's error codes mean for this call, so that only a refusal of what the user typed is
    /// shown as one.
    private func call<T: Decodable>(
        _ method: String, _ path: String, token: String? = nil, body: Data? = nil, locale: String? = nil, refusals: [String: AppError] = [:]
    ) async throws -> T {
        var request = URLRequest(url: server.appending(path: path), timeoutInterval: 20)
        request.httpMethod = method
        if let locale { request.setValue(locale, forHTTPHeaderField: "accept-language") }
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
            let error = try? JSONDecoder().decode(ErrorBody.self, from: data)
            if let refusal = error?.code.flatMap({ refusals[$0] }) { throw refusal }
            switch (status, error?.error) {
            case (401, _): throw AppError.unauthorized
            case let (_, code?) where Self.shown.contains(code): throw AppError(code)
            default: throw AppError.server
            }
        }
        guard let value = try? JSONDecoder().decode(T.self, from: data) else { throw AppError.server }
        return value
    }
}
