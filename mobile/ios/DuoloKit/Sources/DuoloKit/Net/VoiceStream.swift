import Foundation
import os

/// 一次语音识别：16 kHz、16 位、单声道 PCM 通过 WebSocket 发给服务器的 `/v1/voice`，收回识别中和最终的文字。
/// 协议见 server/src/voice.ts，和电脑端（crates/duolo-voice/src/cloud.rs）一样。
public final class VoiceStream: Sendable {
    public enum Event: Sendable, Equatable {
        /// 整段到目前为止的文字。
        case partial(String)
        /// 最终结果，之后不会再有。
        case final(String)
        case failed(AppError)
    }

    /// 连服务器、等它说"可以"最长多久。手机没有本地识别可退，服务器在海外、走移动网络时几秒很常见，不能像电脑端那样只等 3 秒。
    static let connectTimeout: Duration = .seconds(10)
    /// 服务器用这个关闭码表示登录凭据无效。
    static let closeUnauthorized = 4401

    /// How long a ping may wait for its pong before the connection counts as gone.
    static let pingTimeout: Duration = .seconds(10)

    private let task: URLSessionWebSocketTask
    public let events: AsyncStream<Event>
    /// The server closed the connection or it broke.
    private let ended = OSAllocatedUnfairLock(initialState: false)

    private init(task: URLSessionWebSocketTask) {
        self.task = task
        let (events, continuation) = AsyncStream<Event>.makeStream()
        self.events = events
        Task { [ended] in
            await Self.listen(task, continuation)
            ended.withLock { $0 = true }
        }
    }

    /// Connects, waits for the server's go-ahead and starts recognition. Throws `voiceUnavailable`, `voiceQuotaExceeded`,
    /// `voiceOffline` or `unauthorized` when the server can't be used.
    public static func open(server: URL, token: String, hints: VoiceHints, session: URLSession = .duolo) async throws -> VoiceStream {
        let stream = try await connect(server: server, token: token, session: session)
        stream.begin(hints)
        return stream
    }

    /// Connects and waits for the server's go-ahead without starting recognition, so the connection can be made
    /// before the user speaks (`VoiceWarmer`); `begin` starts it. Throws like `open`.
    public static func connect(server: URL, token: String, session: URLSession = .duolo) async throws -> VoiceStream {
        guard let url = voiceURL(server) else { throw AppError("voiceOffline") }
        var request = URLRequest(url: url)
        request.setValue("Bearer \(token)", forHTTPHeaderField: "authorization")
        let task = session.webSocketTask(with: request)
        task.resume()
        let timer = Task {
            try await Task.sleep(for: connectTimeout)
            task.cancel(with: .goingAway, reason: nil)
        }
        defer { timer.cancel() }
        do {
            while true {
                guard case .string(let text) = try await task.receive() else { continue }
                switch Message(text) {
                case .ready: return VoiceStream(task: task)
                case .error(let code): throw AppError(code)
                default: continue
                }
            }
        } catch let error as AppError {
            task.cancel(with: .normalClosure, reason: nil)
            throw error
        } catch {
            let unauthorized = task.closeCode.rawValue == closeUnauthorized
            task.cancel(with: .goingAway, reason: nil)
            throw unauthorized ? AppError.unauthorized : AppError("voiceOffline")
        }
    }

    static func voiceStart(organize: Bool) throws -> Data {
        try JSONSerialization.data(withJSONObject: ["type": "start", "organize": organize])
    }

    public func begin(_ hints: VoiceHints) {
        let start = try? Self.voiceStart(organize: hints.organize)
        task.send(.string(String(decoding: start ?? Data(), as: UTF8.self))) { _ in }
    }

    /// Still connected, as far as this side knows.
    public var isOpen: Bool { !ended.withLock { $0 } && task.state == .running }

    /// Pings the server; false when no pong comes back in time, and the connection is then closed.
    public func ping() async -> Bool {
        let task = task
        let timer = Task {
            try await Task.sleep(for: Self.pingTimeout)
            task.cancel(with: .goingAway, reason: nil)
        }
        defer { timer.cancel() }
        return await Self.firstAnswer { task.sendPing(pongReceiveHandler: $0) }
    }

    /// Whether the first answer to a ping was a pong; later ones are ignored. URLSession may call the handler again
    /// when the connection breaks around the pong, and resuming a continuation twice kills the app.
    static func firstAnswer(_ send: (@escaping @Sendable ((any Error)?) -> Void) -> Void) async -> Bool {
        await withCheckedContinuation { c in
            let answered = OSAllocatedUnfairLock(initialState: false)
            send { error in
                let first = answered.withLock { done in
                    defer { done = true }
                    return !done
                }
                if first { c.resume(returning: error == nil) }
            }
        }
    }

    /// 一块声音（建议 100 毫秒左右）。
    public func send(_ pcm: Data) {
        task.send(.data(pcm)) { _ in }
    }

    /// 说完了：之后会收到 `.final`。
    public func stop() {
        task.send(.string(#"{"type":"stop"}"#)) { _ in }
    }

    public func cancel() {
        task.cancel(with: .normalClosure, reason: nil)
    }

    private static func listen(_ task: URLSessionWebSocketTask, _ continuation: AsyncStream<Event>.Continuation) async {
        defer { continuation.finish() }
        while true {
            guard let message = try? await task.receive() else {
                continuation.yield(.failed(AppError("voiceFailed")))
                return
            }
            guard case .string(let text) = message else { continue }
            switch Message(text) {
            case .partial(let said): continuation.yield(.partial(said))
            case .final(let said):
                continuation.yield(.final(said))
                return
            case .error(let code):
                continuation.yield(.failed(AppError(code)))
                return
            default: continue
            }
        }
    }

    /// `https://host/path` → `wss://host/path/v1/voice`（http 对应 ws）。
    static func voiceURL(_ server: URL) -> URL? {
        guard var parts = URLComponents(url: server, resolvingAgainstBaseURL: false) else { return nil }
        switch parts.scheme?.lowercased() {
        case "https": parts.scheme = "wss"
        case "http": parts.scheme = "ws"
        default: return nil
        }
        while parts.path.hasSuffix("/") { parts.path.removeLast() }
        parts.path += "/v1/voice"
        return parts.url
    }

    enum Message: Equatable {
        case ready, partial(String), final(String), error(String), other

        init(_ text: String) {
            struct Raw: Decodable { let type: String; let text: String?; let organized: String?; let error: String? }
            guard let raw = try? JSONDecoder().decode(Raw.self, from: Data(text.utf8)) else {
                self = .other
                return
            }
            switch raw.type {
            case "ready": self = .ready
            case "partial": self = .partial(raw.text ?? "")
            // 要了整理且整理出来了时用整理过的。
            case "final": self = .final(raw.organized ?? raw.text ?? "")
            case "error": self = .error(raw.error ?? "voiceFailed")
            default: self = .other
            }
        }
    }
}
