import Foundation

/// Keeps one voice connection open while a microphone button is on screen, so pressing it doesn't wait for a new one.
/// On mobile networks a new TLS handshake to the server is sometimes reset over and over for 10–20 seconds while
/// connections already open carry on; a connection made before the user speaks rides that out.
///
/// Idle, the connection is pinged every 15 seconds and replaced after 10 minutes (the new one first, so there's
/// always one); a failed connect is tried again after 2, 4 … 30 seconds. One the server refuses (voice not set up, the
/// day's quota used, signed out) isn't: it is tried again once kept anew after a `release` (back in the foreground) or for
/// another server or token, and pressing the microphone says why. Rules shared with Android in `VoiceTiming`.
/// On the main actor so that turning it on and off follows the screen in order.
@MainActor public final class VoiceWarmer {
    private struct Route: Equatable {
        let server: URL
        let token: String
    }

    private let session: URLSession
    private var route: Route?
    private var ready: VoiceStream?
    private var openedAt = ContinuousClock.now
    private var loop: Task<Void, Never>?
    /// The route the server refused: not tried again till kept anew.
    private var refused: Route?

    public nonisolated init(session: URLSession = .duolo) {
        self.session = session
    }

    /// Keeps a connection to `server` ready; a different server or token replaces the one kept.
    public func keep(server: URL, token: String) {
        let next = Route(server: server, token: token)
        guard next != route || (loop == nil && refused != next) else { return }
        release()
        route = next
        loop = Task { await run(next) }
    }

    /// Closes the connection kept and stops making new ones.
    public func release() {
        loop?.cancel()
        loop = nil
        ready?.cancel()
        ready = nil
        route = nil
        refused = nil
    }

    /// The ready connection, if there's one to `server` that's still open; a new one is made for next time.
    public func take(server: URL, token: String) -> VoiceStream? {
        guard route == Route(server: server, token: token), let stream = ready else { return nil }
        ready = nil
        return stream.isOpen ? stream : nil
    }

    private func run(_ route: Route) async {
        let clock = ContinuousClock()
        var failures = 0
        var pingedAt = clock.now
        while !Task.isCancelled {
            if let stream = ready, stream.isOpen, clock.now - openedAt < VoiceTiming.warmLifetime {
                if clock.now - pingedAt >= VoiceTiming.warmPing {
                    pingedAt = clock.now
                    if !(await stream.ping()), ready === stream { ready = nil }
                }
                try? await Task.sleep(for: VoiceTiming.warmCheck)
                continue
            }
            if let stream = ready, !stream.isOpen {
                ready = nil
            }
            do {
                let stream = try await VoiceStream.connect(server: route.server, token: route.token, session: session)
                guard !Task.isCancelled, self.route == route else {
                    stream.cancel()
                    return
                }
                // The old one, past its lifetime, stays usable until the new one is ready.
                ready?.cancel()
                ready = stream
                openedAt = clock.now
                pingedAt = clock.now
                failures = 0
            } catch let error as AppError where VoiceTiming.refusals.contains(error.code) {
                // Tried again it would only be refused again.
                if self.route == route {
                    refused = route
                    loop = nil
                }
                return
            } catch {
                try? await Task.sleep(for: VoiceTiming.warmRetry(after: failures))
                failures += 1
            }
        }
    }
}

/// How long voice input waits on the network; Android's `VoiceTiming` has the same numbers.
public enum VoiceTiming {
    /// Not connected this long after the microphone opened: the panel says the network is slow and it's still trying.
    public static let slowAfter: Duration = .milliseconds(1500)
    /// Not connected this long after the microphone opened: give up and say the server can't be reached.
    public static let giveUpAfter: Duration = .seconds(30)
    /// Between connects while the user is talking; what they say is kept meanwhile.
    public static let retry: Duration = .seconds(1)

    /// What the server says when it won't recognize for this account at all, now: the kept connection isn't tried again.
    static let refusals: Set<String> = ["voiceUnavailable", "voiceQuotaExceeded", AppError.unauthorized.code]

    static let warmCheck: Duration = .seconds(1)
    static let warmPing: Duration = .seconds(15)
    static let warmLifetime: Duration = .seconds(600)

    /// Before trying again to make the kept connection, after `failures` failed tries in a row: 2, 4, 8, 16, then 30 s.
    public static func warmRetry(after failures: Int) -> Duration {
        .seconds(min(30, 2 << min(failures, 4)))
    }

    /// After the user stops, how long to wait for the server's final result. Once something was `heard` live it is on
    /// screen already and goes as it is when the final one is late; with nothing heard yet, longer than the server
    /// waits itself (mobile/contract/behavior.json, `voiceFinalWaitMs`).
    public static func finalWait(heard: Bool) -> Duration {
        .milliseconds(heard ? 3000 : 20000)
    }

    /// What was heard live, when the final result doesn't come: the `latest` result, unless it lost a fifth or more
    /// of the `longest` one so far (the service dropped earlier sentences, not just corrected a word). As on the
    /// desktop (mobile/contract/behavior.json, `voiceHeardLive`).
    public static func heardLive(latest: String, longest: String) -> String {
        latest.count * 5 < longest.count * 4 ? longest : latest
    }
}
