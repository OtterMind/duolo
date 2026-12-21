import Foundation

/// Offering a newer phone app (`appUpdate` in mobile/contract/behavior.json; the server's `GET /v1/app/latest`).
public enum AppUpdate {
    /// How often the server is asked while the app is in the foreground, and how soon again after a failed try.
    public static let everyMs: Int64 = 86_400_000
    public static let retryMs: Int64 = 3_600_000

    /// Whether to ask the server now: `askedAt` is when it was last asked (nil for never), `answered` whether it answered.
    public static func isDue(askedAt: Int64?, answered: Bool, now: Int64) -> Bool {
        guard let askedAt, askedAt <= now else { return true }
        return now >= askedAt + (answered ? everyMs : retryMs)
    }

    /// The newest app for each system, as the server gives it.
    public struct Latest: Codable, Hashable, Sendable {
        public let ios: Release?
        public let android: Release?

        public init(ios: Release?, android: Release?) {
            self.ios = ios
            self.android = android
        }
    }

    public struct Release: Codable, Hashable, Sendable {
        public let version: String
        public let url: String

        public init(version: String, url: String) {
            self.version = version
            self.url = url
        }
    }

    /// A newer app to offer: the version and where to get it.
    public struct Offer: Codable, Hashable, Sendable {
        public let version: String
        public let url: URL

        public init(version: String, url: URL) {
            self.version = version
            self.url = url
        }
    }

    /// The version as numbers (x.y.z, missing parts 0, anything after `-` or `+` dropped); nil when it doesn't parse.
    static func parts(_ version: String) -> [Int]? {
        let core = version.split(omittingEmptySubsequences: false, whereSeparator: { $0 == "-" || $0 == "+" }).first.map(String.init) ?? ""
        let pieces = core.split(separator: ".", omittingEmptySubsequences: false)
        guard (1...3).contains(pieces.count) else { return nil }
        var numbers: [Int] = []
        for piece in pieces {
            guard !piece.isEmpty, piece.allSatisfy(\.isASCII), let n = Int(piece), n >= 0 else { return nil }
            numbers.append(n)
        }
        return numbers + Array(repeating: 0, count: 3 - numbers.count)
    }

    /// Whether `latest` is a newer version than `installed`.
    public static func isNewer(_ latest: String, than installed: String) -> Bool {
        guard let a = parts(latest), let b = parts(installed) else { return false }
        return b.lexicographicallyPrecedes(a)
    }

    /// What to offer this phone: `platform` is `ios` or `android`; an Android app installed by Google Play gets nothing.
    public static func offer(platform: String, fromPlay: Bool, installed: String, latest: Latest, dismissed: String?) -> Offer? {
        let release: Release?
        switch platform {
        case "ios": release = latest.ios
        case "android": release = fromPlay ? nil : latest.android
        default: release = nil
        }
        guard let release, isNewer(release.version, than: installed), release.version != dismissed,
            let url = URL(string: release.url), let scheme = url.scheme?.lowercased(), scheme == "https" || scheme == "http"
        else { return nil }
        return Offer(version: release.version, url: url)
    }

    /// Whether a scanned text is the install QR (`<server>/app`) rather than a pairing code.
    public static func isInstallLink(_ text: String) -> Bool {
        guard let parts = URLComponents(string: text.trimmingCharacters(in: .whitespacesAndNewlines)),
            let scheme = parts.scheme?.lowercased(), scheme == "https" || scheme == "http", parts.host?.isEmpty == false
        else { return false }
        return parts.path == "/app" || parts.path == "/app/"
    }
}
