import Foundation
import Network
import Testing

@testable import DuoloKit

/// Voice connections made before the user speaks (`VoiceWarmer`) and how long voice input waits (`VoiceTiming`).
@Suite struct VoiceWarmerTests {
    @Test func warmRetryBacksOffToThirtySeconds() {
        #expect((0...5).map(VoiceTiming.warmRetry(after:)) == [2, 4, 8, 16, 30, 30].map { Duration.seconds($0) })
    }

    /// Connected and told "ready" before anyone speaks; recognition starts only once the connection is taken.
    @MainActor @Test func keepsAConnectionReadyUntilTaken() async throws {
        let server = try await FakeVoiceServer.start()
        defer { server.close() }
        let warmer = VoiceWarmer()
        warmer.keep(server: server.url, token: "t")
        try await until { server.ready > 0 }
        try await Task.sleep(for: .milliseconds(100))
        #expect(server.texts.isEmpty, "nothing is started before speaking")
        #expect(warmer.take(server: server.url, token: "other") == nil, "another token gets nothing")
        var taken: VoiceStream?
        try await until {
            taken = warmer.take(server: server.url, token: "t")
            return taken != nil
        }
        let stream = try #require(taken)
        stream.begin(VoiceHints())
        try await until { !server.texts.isEmpty }
        #expect(server.texts.first?.contains(#""type":"start""#) == true)
        // A new one is made for next time.
        try await until { server.ready >= 2 }
        stream.cancel()
        warmer.release()
    }

    @MainActor private func until(_ done: @MainActor () -> Bool) async throws {
        let deadline = ContinuousClock.now + .seconds(5)
        while !done() {
            guard ContinuousClock.now < deadline else { throw CancellationError() }
            try await Task.sleep(for: .milliseconds(20))
        }
    }
}

/// Answers every WebSocket with `{"type":"ready"}`, like the server's `/v1/voice`, and records the text it's sent.
private final class FakeVoiceServer: @unchecked Sendable {
    private let listener: NWListener
    private let lock = NSLock()
    private var _ready = 0
    private var _texts: [String] = []
    let url: URL

    var ready: Int { lock.withLock { _ready } }
    var texts: [String] { lock.withLock { _texts } }

    private init(listener: NWListener, port: UInt16) {
        self.listener = listener
        url = URL(string: "http://127.0.0.1:\(port)")!
    }

    static func start() async throws -> FakeVoiceServer {
        let parameters = NWParameters.tcp
        let ws = NWProtocolWebSocket.Options()
        ws.autoReplyPing = true
        parameters.defaultProtocolStack.applicationProtocols.insert(ws, at: 0)
        let listener = try NWListener(using: parameters, on: .any)
        let port: UInt16 = try await withCheckedThrowingContinuation { c in
            listener.stateUpdateHandler = { state in
                switch state {
                case .ready: c.resume(returning: listener.port!.rawValue); listener.stateUpdateHandler = nil
                case .failed(let error): c.resume(throwing: error); listener.stateUpdateHandler = nil
                default: break
                }
            }
            listener.newConnectionHandler = { _ in }
            listener.start(queue: .global())
        }
        let server = FakeVoiceServer(listener: listener, port: port)
        listener.newConnectionHandler = { [server] in server.serve($0) }
        return server
    }

    private func serve(_ connection: NWConnection) {
        connection.stateUpdateHandler = { [self] state in
            guard case .ready = state else { return }
            let metadata = NWProtocolWebSocket.Metadata(opcode: .text)
            let context = NWConnection.ContentContext(identifier: "ready", metadata: [metadata])
            connection.send(content: Data(#"{"type":"ready"}"#.utf8), contentContext: context, completion: .contentProcessed { _ in })
            lock.withLock { _ready += 1 }
            receive(connection)
        }
        connection.start(queue: .global())
    }

    private func receive(_ connection: NWConnection) {
        connection.receiveMessage { [self] data, context, _, error in
            guard error == nil else { return connection.cancel() }
            let metadata = context?.protocolMetadata(definition: NWProtocolWebSocket.definition) as? NWProtocolWebSocket.Metadata
            if metadata?.opcode == .text, let data { lock.withLock { _texts.append(String(decoding: data, as: UTF8.self)) } }
            if metadata?.opcode == .close { return connection.cancel() }
            receive(connection)
        }
    }

    func close() { listener.cancel() }
}
