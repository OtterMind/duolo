import CryptoKit
import Foundation
import Security

/// 推送通知的内容（电脑加密好、经服务器交给苹果的推送服务），和 crates/duolo-core/src/wire.rs 的 `Notice` 一致。
public struct Notice: Codable, Hashable, Sendable {
    public var task: Int64
    public var project: String
    public var title: String
    public var untitled: Bool
    /// 状态码（`TaskState`），文案是 `state.<code>`。
    public var state: String
    public var issues: Int
    public var text: String
    /// Why it was sent (`prompt`, `plan`, `ask`, `decide`, `crashed`, `reviewFailed`, `written`, `reviewed`, `summary`); empty
    /// from old computers.
    public var reason: String
    /// The plan waiting for approval (`reason` is `plan`).
    public var plan: Int64?
    public var planSafe: Bool
    /// What waits for the user on that computer, for the app icon.
    public var badge: Int?
    /// When the computer wrote it (Unix milliseconds).
    public var at: Int64
    /// The review round it is about.
    public var round: Int
    /// A summary: how many tasks are done and how many wait for the user.
    public var done: Int
    public var waiting: Int
    /// What it is about (`TaskOverview.waiting`); empty for a plain state change.
    public var keys: [String]

    public init(
        task: Int64, project: String, title: String, untitled: Bool, state: String, issues: Int, text: String, reason: String = "",
        plan: Int64? = nil, planSafe: Bool = false, badge: Int? = nil, at: Int64 = 0, round: Int = 0, done: Int = 0, waiting: Int = 0,
        keys: [String] = []
    ) {
        self.task = task
        self.project = project
        self.title = title
        self.untitled = untitled
        self.state = state
        self.issues = issues
        self.text = text
        self.reason = reason
        self.plan = plan
        self.planSafe = planSafe
        self.badge = badge
        self.at = at
        self.round = round
        self.done = done
        self.waiting = waiting
        self.keys = keys
    }

    private enum Keys: String, CodingKey {
        case task, project, title, untitled, state, issues, text, reason, plan, planSafe, badge, at, round, done, waiting, keys
    }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: Keys.self)
        task = try c.decode(Int64.self, forKey: .task)
        project = try c.decodeIfPresent(String.self, forKey: .project) ?? ""
        title = try c.decodeIfPresent(String.self, forKey: .title) ?? ""
        untitled = try c.decodeIfPresent(Bool.self, forKey: .untitled) ?? false
        state = try c.decodeIfPresent(String.self, forKey: .state) ?? "not_started"
        issues = try c.decodeIfPresent(Int.self, forKey: .issues) ?? 0
        text = try c.decodeIfPresent(String.self, forKey: .text) ?? ""
        reason = try c.decodeIfPresent(String.self, forKey: .reason) ?? ""
        plan = try c.decodeIfPresent(Int64.self, forKey: .plan)
        planSafe = try c.decodeIfPresent(Bool.self, forKey: .planSafe) ?? false
        badge = try c.decodeIfPresent(Int.self, forKey: .badge)
        at = try c.decodeIfPresent(Int64.self, forKey: .at) ?? 0
        round = try c.decodeIfPresent(Int.self, forKey: .round) ?? 0
        done = try c.decodeIfPresent(Int.self, forKey: .done) ?? 0
        waiting = try c.decodeIfPresent(Int.self, forKey: .waiting) ?? 0
        keys = try c.decodeIfPresent([String].self, forKey: .keys) ?? []
    }

    /// Whether a delivered notification (its task's `state` and `keys` then) no longer says what's true, by the task
    /// (`now`, nil when gone) in an overview the computer sent after it (docs/design/mobile-architecture-rules.md,
    /// rule 4): none of the things it named still waits, whatever the task's state; or, naming none, the task's state
    /// changed (contract `withdraw`).
    public static func isStale(state: String?, keys: [String], now: (state: String, waiting: [String])?) -> Bool {
        guard let now else { return true }
        if !keys.isEmpty { return !keys.contains(where: now.waiting.contains) }
        return now.state != state
    }

    public var isSummary: Bool { reason == "summary" }

    /// Wants the user now (iOS shows it as time-sensitive): a choice, a plan, the bot's question, an agent that stopped with
    /// an error. Old computers don't say why: then by the state (mobile/contract/behavior.json `pushLevels`).
    public var isUrgent: Bool {
        switch reason {
        case "prompt", "plan", "ask", "crashed": true
        case "": state == "needs_you" || state == "crashed"
        case "summary": waiting > 0
        default: false
        }
    }

    /// The title and body a notification shows. Same rules as Android; examples in mobile/contract/behavior.json
    /// (`notifications`). The notification extension is packaged with the texts named in this file only
    /// (mobile/scripts/phone-locales.mjs): name them here, not in a helper elsewhere.
    public func display(_ t: Localizer) -> (title: String, body: String) {
        if reason == "private" { return ("Duolo", t("mobile.push.fallback")) }
        if isSummary {
            let body =
                done == 0
                ? t("mobile.push.summaryWaiting", ["count": "\(waiting)"])
                : waiting == 0
                    ? t("mobile.push.summaryDone", ["count": "\(done)"]) : t("mobile.push.summaryBoth", ["waiting": "\(waiting)", "done": "\(done)"])
            return ("Duolo", body)
        }
        let title = untitled ? t("task.untitled") : title
        let state = t("state.\(TaskRow.State(code: state, issues: issues).code)", ["count": "\(issues)"])
        let line = Excerpt.first(text)
        return (title, line.isEmpty ? state : t("mobile.push.body", ["state": state, "text": line]))
    }
}

/// 解开推送要用的东西。主应用写进和通知扩展共用的钥匙串，扩展只读。
public struct PushKeys: Codable, Hashable, Sendable {
    /// 电脑的设备编号（推送里的 `from`）。
    public let computer: String
    /// 这台手机的设备编号。
    public let device: String
    private let notificationKey: Data
    public let language: String

    public init(computer: String, device: String, channel: SecureChannel, language: String) {
        self.computer = computer
        self.device = device
        self.notificationKey = channel.pushKey.withUnsafeBytes { Data($0) }
        self.language = language
    }

    public func open(id: String, from: String, body: String) -> Notice? {
        guard from == computer, notificationKey.count == 32,
            let sealed = Data(base64Encoded: body), sealed.first == 1,
            let box = try? ChaChaPoly.SealedBox(combined: sealed.dropFirst()),
            let plaintext = try? ChaChaPoly.open(box, using: SymmetricKey(data: notificationKey), authenticating: SecureChannel.header(id, from, device)),
            case .notify(let notice)? = try? JSONDecoder().decode(DesktopMessage.self, from: plaintext)
        else { return nil }
        return notice
    }
}

/// 推送里带的东西（服务器的 server/src/push.ts）。
public struct PushEnvelope: Sendable {
    public let id: String
    public let from: String
    public let body: String

    public init?(_ userInfo: [AnyHashable: Any]) {
        guard let d = userInfo["duolo"] as? [String: Any], let id = d["id"] as? String,
            let from = (d["desktopId"] ?? d["from"]) as? String,
            let body = d["body"] as? String
        else { return nil }
        self.id = id
        self.from = from
        self.body = body
    }
}

/// 和通知扩展共用的钥匙串（访问组写在两边的 Info.plist 的 `DuoloKeychainGroup`）。只在这台手机上，不进备份。
public struct PushKeychain: Sendable {
    private let service = "io.duolo.app.push.v2"
    private let group: String?

    public init(group: String?) {
        self.group = group?.isEmpty == false ? group : nil
    }

    private func query(_ computer: String) -> [CFString: Any] {
        var q: [CFString: Any] = [kSecClass: kSecClassGenericPassword, kSecAttrService: service, kSecAttrAccount: computer]
        if let group { q[kSecAttrAccessGroup] = group }
        return q
    }

    /// Delete all old shared items, including computers no longer in the local cache.
    public func removeLegacyCredentials() {
        var q = query("")
        q.removeValue(forKey: kSecAttrAccount)
        q[kSecAttrService] = "io.duolo.app.push"
        SecItemDelete(q as CFDictionary)
    }

    public func load(_ computer: String) -> PushKeys? {
        var q = query(computer)
        q[kSecReturnData] = true
        var out: CFTypeRef?
        guard SecItemCopyMatching(q as CFDictionary, &out) == errSecSuccess, let data = out as? Data else { return nil }
        return try? JSONDecoder().decode(PushKeys.self, from: data)
    }

    public func save(_ keys: PushKeys) {
        guard let data = try? JSONEncoder().encode(keys) else { return }
        let attributes: [CFString: Any] = [
            kSecValueData: data, kSecAttrAccessible: kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly,
        ]
        if SecItemUpdate(query(keys.computer) as CFDictionary, attributes as CFDictionary) == errSecItemNotFound {
            SecItemAdd(query(keys.computer).merging(attributes) { $1 } as CFDictionary, nil)
        }
    }

    public func remove(_ computer: String) {
        SecItemDelete(query(computer) as CFDictionary)
    }
}

/// What waits for the user on each paired computer, for the number on the app icon: the app and the notification extension
/// each keep the newest count they know per computer (by when the computer counted), and the icon shows the sum. One push
/// is about one computer only, so it can't set the icon's number on its own.
public struct PushBadges: Sendable {
    private let service = "io.duolo.app.badge"
    private let group: String?

    public init(group: String?) {
        self.group = group?.isEmpty == false ? group : nil
    }

    private struct Entry: Codable {
        var count: Int
        var at: Int64
    }

    private func query(_ computer: String) -> [CFString: Any] {
        var q: [CFString: Any] = [kSecClass: kSecClassGenericPassword, kSecAttrService: service, kSecAttrAccount: computer]
        if let group { q[kSecAttrAccessGroup] = group }
        return q
    }

    private func load(_ computer: String) -> Entry? {
        var q = query(computer)
        q[kSecReturnData] = true
        var out: CFTypeRef?
        guard SecItemCopyMatching(q as CFDictionary, &out) == errSecSuccess, let data = out as? Data else { return nil }
        return try? JSONDecoder().decode(Entry.self, from: data)
    }

    /// Keeps `count` for `computer` unless a newer count is already there.
    public func save(_ computer: String, count: Int, at: Int64) {
        if let known = load(computer), known.at > at { return }
        guard let data = try? JSONEncoder().encode(Entry(count: count, at: at)) else { return }
        let attributes: [CFString: Any] = [kSecValueData: data, kSecAttrAccessible: kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly]
        if SecItemUpdate(query(computer) as CFDictionary, attributes as CFDictionary) == errSecItemNotFound {
            SecItemAdd(query(computer).merging(attributes) { $1 } as CFDictionary, nil)
        }
    }

    /// The sum over every computer kept here (the app removes a computer's count when it is disconnected).
    public func total() -> Int {
        var q: [CFString: Any] = [
            kSecClass: kSecClassGenericPassword, kSecAttrService: service, kSecMatchLimit: kSecMatchLimitAll, kSecReturnData: true,
        ]
        if let group { q[kSecAttrAccessGroup] = group }
        var out: CFTypeRef?
        guard SecItemCopyMatching(q as CFDictionary, &out) == errSecSuccess, let items = out as? [Data] else { return 0 }
        return items.compactMap { try? JSONDecoder().decode(Entry.self, from: $0) }.reduce(0) { $0 + $1.count }
    }

    public func remove(_ computer: String) {
        SecItemDelete(query(computer) as CFDictionary)
    }
}
