import Foundation

extension SyncEngine {
    /// 经电脑请求它本机的网页（见 `LocalhostTunnel`）。电脑不在线时抛 `computerOffline`，出错抛错误码（`error.localhost*`）。
    ///
    /// `followRedirects`：跟着本机地址之间的重定向走（网页视图没法处理应用给的重定向），跳出本机的原样返回。
    public func load(
        _ target: LocalhostTarget, method: String = "GET", headers: [(String, String)] = [], body: Data = Data(), followRedirects: Bool = true
    ) async throws -> LocalhostResponse {
        guard link == .connected(computerOnline: true) else { throw AppError.computerOffline }
        guard body.count <= Localhost.maxRequestBody else { throw AppError("localhostTooLarge") }
        var current = target
        var method = method.uppercased()
        var body = body
        for _ in 0...Localhost.maxRedirects {
            let request = LocalhostRequest(target: current, method: method, headers: headers, body: body)
            guard let plaintext = try? JSONEncoder().encode(request) else { throw AppError("localhostBadRequest") }
            let (status, received, data) = try await localhost.wait(request.id) { [weak self] in
                await self?.sendTransient(plaintext, id: request.id) ?? false
            }
            let response = LocalhostResponse(status: status, headers: received, body: data, target: current)
            guard followRedirects, response.isRedirect, let next = current.redirect(response.header("location") ?? "") else { return response }
            // 303，以及 301、302 的 POST，浏览器都改成不带正文的 GET。
            if status == 303 || (status <= 302 && method == "POST") {
                method = "GET"
                body = Data()
            }
            current = next
        }
        throw AppError("localhostBadRequest")
    }
}
