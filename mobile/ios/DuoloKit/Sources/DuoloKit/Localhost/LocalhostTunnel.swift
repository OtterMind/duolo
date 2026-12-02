import Foundation

/// 手机上打开电脑本机的网页：网页视图的每个请求经加密通道发给电脑，电脑请求本机的这个端口，响应分段发回。
/// 消息格式见 mobile/contract/localhost.json 和 crates/duolo-link/src/localhost.rs。
public enum Localhost {
    /// 一个响应最多多大（和电脑一致）。
    public static let maxResponse = 8 * 1024 * 1024
    /// 请求正文最多多大。
    public static let maxRequestBody = 96 * 1024
    /// 等电脑回多久：电脑等本机 20 秒，再加上传输。
    public static let timeout: Duration = .seconds(30)
    /// 最多跟几次重定向。
    public static let maxRedirects = 5
}

/// 网页视图里的一个请求。
public struct LocalhostRequest: Encodable, Hashable, Sendable {
    public var id: String
    /// 发出的时间（Unix 毫秒）：电脑拒绝太旧的和重复的，服务器重放不了。
    public var at: Int64
    public var port: Int
    public var method: String
    public var path: String
    public var headers: [[String]]
    public var body: Data

    public init(
        id: String = UUID().uuidString.lowercased(), at: Int64 = Int64(Date().timeIntervalSince1970 * 1000), target: LocalhostTarget,
        method: String = "GET", headers: [(String, String)] = [], body: Data = Data()
    ) {
        self.id = id
        self.at = at
        port = target.port
        self.method = method.uppercased()
        path = target.path
        self.headers = headers.map { [$0.0, $0.1] }
        self.body = body
    }

    private enum Keys: String, CodingKey { case v, type, id, at, port, method, path, headers, body }

    public func encode(to encoder: Encoder) throws {
        var c = encoder.container(keyedBy: Keys.self)
        try c.encode(wireVersion, forKey: .v)
        try c.encode("http_request", forKey: .type)
        try c.encode(id, forKey: .id)
        try c.encode(at, forKey: .at)
        try c.encode(port, forKey: .port)
        try c.encode(method, forKey: .method)
        try c.encode(path, forKey: .path)
        try c.encode(headers, forKey: .headers)
        try c.encode(body.base64EncodedString(), forKey: .body)
    }
}

/// 响应的一段（`http_response`）。
public struct LocalhostFrame: Decodable, Hashable, Sendable {
    public var id: String
    public var part: Int
    public var last: Int
    public var status: Int?
    public var headers: [[String]]?
    public var error: String?
    public var body: String

    /// 是这种消息才解出来；别的消息返回空，交给 `DesktopMessage`。
    public static func decode(_ plaintext: Data) -> LocalhostFrame? {
        guard let frame = try? JSONDecoder().decode(Tagged.self, from: plaintext), frame.type == "http_response", frame.v == wireVersion else { return nil }
        return try? JSONDecoder().decode(LocalhostFrame.self, from: plaintext)
    }

    private struct Tagged: Decodable {
        let v: Int
        let type: String
    }

    private enum Keys: String, CodingKey { case id, part, last, status, headers, error, body }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: Keys.self)
        id = try c.decode(String.self, forKey: .id)
        part = try c.decode(Int.self, forKey: .part)
        last = try c.decode(Int.self, forKey: .last)
        status = try c.decodeIfPresent(Int.self, forKey: .status)
        headers = try c.decodeIfPresent([[String]].self, forKey: .headers)
        error = try c.decodeIfPresent(String.self, forKey: .error)
        body = try c.decodeIfPresent(String.self, forKey: .body) ?? ""
    }
}

/// 凑齐了的响应。
public struct LocalhostResponse: Hashable, Sendable {
    public var status: Int
    public var headers: [(String, String)]
    public var body: Data
    /// 跟过重定向后，最后是哪个地址。
    public var target: LocalhostTarget

    public init(status: Int, headers: [(String, String)], body: Data, target: LocalhostTarget) {
        self.status = status
        self.headers = headers
        self.body = body
        self.target = target
    }

    public func header(_ name: String) -> String? {
        headers.first { $0.0.caseInsensitiveCompare(name) == .orderedSame }?.1
    }

    /// `content-type` 里的类型和字符集。
    public var mimeType: String? {
        header("content-type")?.split(separator: ";").first.map { $0.trimmingCharacters(in: .whitespaces).lowercased() }
    }

    public var isRedirect: Bool { [301, 302, 303, 307, 308].contains(status) && header("location") != nil }

    public static func == (a: Self, b: Self) -> Bool {
        a.status == b.status && a.body == b.body && a.target == b.target && a.headers.map { [$0.0, $0.1] } == b.headers.map { [$0.0, $0.1] }
    }

    public func hash(into hasher: inout Hasher) {
        hasher.combine(status)
        hasher.combine(body)
    }
}

/// 把一个响应的几段按序号拼起来（可能乱序、重复）。
public struct LocalhostAssembler: Sendable {
    private var parts: [Int: Data] = [:]
    private var head: (status: Int, headers: [(String, String)])?
    private var last: Int?
    private var size = 0

    public init() {}

    /// 收到一段。凑齐了返回状态码、头和正文；出错抛错误码；还差的返回空。
    public mutating func add(_ frame: LocalhostFrame) throws -> (status: Int, headers: [(String, String)], body: Data)? {
        if let error = frame.error { throw AppError(error) }
        guard frame.part >= 0, frame.part <= frame.last, parts[frame.part] == nil, let data = Data(base64Encoded: frame.body) else { return nil }
        size += data.count
        if size > Localhost.maxResponse { throw AppError("localhostTooLarge") }
        parts[frame.part] = data
        last = frame.last
        if frame.part == 0 {
            head = (frame.status ?? 502, (frame.headers ?? []).compactMap { $0.count == 2 ? ($0[0], $0[1]) : nil })
        }
        guard let last, let head, parts.count == last + 1 else { return nil }
        let body = (0...last).reduce(into: Data()) { $0.append(parts[$1] ?? Data()) }
        return (head.status, head.headers, body)
    }
}

/// 在等电脑回的请求。同步引擎收到 `http_response` 交给这里，断线时全部失败。
public actor LocalhostTunnel {
    private var waiting: [String: (assembler: LocalhostAssembler, continuation: CheckedContinuation<(Int, [(String, String)], Data), any Error>)] = [:]

    public init() {}

    func wait(_ id: String, send: @escaping @Sendable () async -> Bool) async throws -> (Int, [(String, String)], Data) {
        try await withCheckedThrowingContinuation { continuation in
            waiting[id] = (LocalhostAssembler(), continuation)
            Task {
                if await !send() { self.finish(id, .failure(AppError.network)) }
            }
            Task {
                try? await Task.sleep(for: Localhost.timeout)
                self.finish(id, .failure(AppError.network))
            }
        }
    }

    func receive(_ frame: LocalhostFrame) {
        guard var entry = waiting[frame.id] else { return }
        do {
            guard let done = try entry.assembler.add(frame) else {
                waiting[frame.id] = entry
                return
            }
            finish(frame.id, .success(done))
        } catch {
            finish(frame.id, .failure(error))
        }
    }

    /// 服务器说电脑不在线。是这里的请求返回 true。
    func fail(_ id: String, _ error: AppError) -> Bool {
        guard waiting[id] != nil else { return false }
        finish(id, .failure(error))
        return true
    }

    func failAll(_ error: AppError) {
        for id in Array(waiting.keys) { finish(id, .failure(error)) }
    }

    private func finish(_ id: String, _ result: Result<(Int, [(String, String)], Data), any Error>) {
        guard let entry = waiting.removeValue(forKey: id) else { return }
        entry.continuation.resume(with: result)
    }
}
