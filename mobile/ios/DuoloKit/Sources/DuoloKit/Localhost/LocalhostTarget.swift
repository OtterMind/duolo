import Foundation

/// 电脑本机上的一个网页：端口和路径（带查询串）。只认 localhost / 127.0.0.1 / 0.0.0.0 / [::1]，
/// 规则和样例在 mobile/contract/localhost.json，和 Android 一致。
public struct LocalhostTarget: Hashable, Sendable, Identifiable {
    public let port: Int
    public let path: String

    /// 网页视图里用的地址前缀（iOS 的网页视图只能把自定义的地址交给应用处理）。
    public static let scheme = "duolo-local"
    static let hosts: Set<String> = ["localhost", "127.0.0.1", "0.0.0.0", "[::1]"]

    public var id: String { url }

    public init(port: Int, path: String) {
        self.port = port
        self.path = path
    }

    /// 给人看的地址：`http://localhost:3000/`。
    public var url: String { "http://localhost:\(port)\(path)" }
    /// 网页视图里加载的地址：`duolo-local://localhost:3000/`。
    public var local: String { "\(Self.scheme)://localhost:\(port)\(path)" }

    /// 地址（`http://localhost:3000/a`，或网页视图里的 `duolo-local://…`）。别的主机、https 都不认。
    public init?(link: String) {
        guard let parsed = Self.parse(link.trimmingCharacters(in: .whitespacesAndNewlines), schemes: ["http", Self.scheme]) else { return nil }
        self = parsed
    }

    /// 用户手动输入的：`3000`、`:5173`、`localhost:8080/admin`，或者完整的地址。
    public init?(input: String) {
        let text = input.trimmingCharacters(in: .whitespacesAndNewlines)
        let digits = text.hasPrefix(":") ? String(text.dropFirst()) : text
        if !digits.isEmpty, digits.allSatisfy({ $0.isASCII && $0.isNumber }) {
            guard let port = Self.port(digits) else { return nil }
            self.init(port: port, path: "/")
            return
        }
        guard !text.isEmpty else { return nil }
        guard let parsed = Self.parse(text.contains("://") ? text : "http://\(text)", schemes: ["http"]) else { return nil }
        self = parsed
    }

    private static func parse(_ text: String, schemes: Set<String>) -> LocalhostTarget? {
        guard let split = text.range(of: "://"), schemes.contains(text[..<split.lowerBound].lowercased()) else { return nil }
        var rest = Substring(text[split.upperBound...])
        if let hash = rest.firstIndex(of: "#") { rest = rest[..<hash] }
        let end = rest.firstIndex { $0 == "/" || $0 == "?" } ?? rest.endIndex
        let authority = rest[..<end].lowercased()
        var path = String(rest[end...])
        if path.isEmpty { path = "/" } else if path.hasPrefix("?") { path = "/" + path }
        guard !authority.contains("@"), path.unicodeScalars.allSatisfy({ $0.value > 0x20 && $0.value < 0x7f }) else { return nil }
        let host: String
        var portText: String?
        if authority.hasPrefix("[") {
            guard let close = authority.firstIndex(of: "]") else { return nil }
            host = String(authority[...close])
            let after = authority[authority.index(after: close)...]
            if !after.isEmpty {
                guard after.hasPrefix(":") else { return nil }
                portText = String(after.dropFirst())
            }
        } else if let colon = authority.lastIndex(of: ":") {
            host = String(authority[..<colon])
            portText = String(authority[authority.index(after: colon)...])
        } else {
            host = authority
        }
        guard hosts.contains(host) else { return nil }
        guard let port = portText.map(Self.port) ?? 80 else { return nil }
        return LocalhostTarget(port: port, path: path)
    }

    private static func port(_ text: String) -> Int? {
        guard (1...5).contains(text.count), text.allSatisfy({ $0.isASCII && $0.isNumber }), let n = Int(text), (1...65535).contains(n) else { return nil }
        return n
    }

    /// 文字里出现的本机地址（去掉句末的标点，重复的只算一次），按出现的先后。
    public static func find(in text: String) -> [String] {
        var found: [String] = []
        for range in ranges(in: text) {
            let link = String(text[range])
            if !found.contains(link) { found.append(link) }
        }
        return found
    }

    /// 文字里每个本机地址的位置（给界面加链接用）。
    public static func ranges(in text: String) -> [Range<String.Index>] {
        var out: [Range<String.Index>] = []
        for match in text.matches(of: /(?i)http:\/\/[^\s<>"'`)\]*]+/) {
            var end = match.range.upperBound
            while end > match.range.lowerBound, ".,;:!?".contains(text[text.index(before: end)]) { end = text.index(before: end) }
            let range = match.range.lowerBound..<end
            if LocalhostTarget(link: String(text[range])) != nil { out.append(range) }
        }
        return out
    }

    /// 重定向到哪里：`Location` 相对这个地址算；跳出本机的返回空。
    public func redirect(_ location: String) -> LocalhostTarget? {
        let location = location.trimmingCharacters(in: .whitespaces)
        if location.contains("://") { return LocalhostTarget(link: location) }
        if location.hasPrefix("//") { return nil }
        let (base, _) = Self.splitQuery(path)
        if location.hasPrefix("?") { return LocalhostTarget(port: port, path: base + location) }
        let (target, query) = Self.splitQuery(location)
        let merged = target.hasPrefix("/") ? target : String(base[...(base.lastIndex(of: "/") ?? base.startIndex)]) + target
        return LocalhostTarget(port: port, path: Self.removeDots(merged) + query)
    }

    private static func splitQuery(_ path: String) -> (String, String) {
        guard let q = path.firstIndex(of: "?") else { return (path, "") }
        return (String(path[..<q]), String(path[q...]))
    }

    /// 去掉路径里的 `.` 和 `..`。
    private static func removeDots(_ path: String) -> String {
        var out: [Substring] = []
        let parts = path.split(separator: "/", omittingEmptySubsequences: false).dropFirst()
        for (i, part) in parts.enumerated() {
            let isLast = i == parts.count - 1
            switch part {
            case ".": if isLast { out.append("") }
            case "..":
                if !out.isEmpty { out.removeLast() }
                if isLast { out.append("") }
            default: out.append(part)
            }
        }
        return "/" + out.joined(separator: "/")
    }
}
