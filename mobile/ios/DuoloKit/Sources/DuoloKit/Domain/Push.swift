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

    /// 通知上显示的标题和正文。规则和 Android 一致，样例在 mobile/contract/behavior.json 的 `notifications`。
    public func display(_ t: Localizer) -> (title: String, body: String) {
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
    public let desktopKey: Data
    public let privateKey: Data
    public let secret: Data
    /// 界面语言的代码（`en`、`zh-CN`…），扩展按它显示。
    public let language: String

    public init(computer: String, device: String, desktopKey: Data, privateKey: Data, secret: Data, language: String) {
        self.computer = computer
        self.device = device
        self.desktopKey = desktopKey
        self.privateKey = privateKey
        self.secret = secret
        self.language = language
    }

    /// 解开推送里的 `duolo: { id, from, body }`。不是这台电脑的、解不开的、不是通知的都返回空。
    public func open(id: String, from: String, body: String) -> Notice? {
        guard from == computer,
            let channel = try? SecureChannel(privateKey: privateKey, desktopKey: desktopKey, secret: secret),
            let plaintext = try? channel.open(body, id: id, from: from, to: device),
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
        guard let d = userInfo["duolo"] as? [String: Any], let id = d["id"] as? String, let from = d["from"] as? String,
            let body = d["body"] as? String
        else { return nil }
        self.id = id
        self.from = from
        self.body = body
    }
}

/// 和通知扩展共用的钥匙串（访问组写在两边的 Info.plist 的 `DuoloKeychainGroup`）。只在这台手机上，不进备份。
public struct PushKeychain: Sendable {
    private let service = "io.duolo.app.push"
    private let group: String?

    public init(group: String?) {
        self.group = group?.isEmpty == false ? group : nil
    }

    private func query(_ computer: String) -> [CFString: Any] {
        var q: [CFString: Any] = [kSecClass: kSecClassGenericPassword, kSecAttrService: service, kSecAttrAccount: computer]
        if let group { q[kSecAttrAccessGroup] = group }
        return q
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
    private let service: String
    private let legacy: String
    private let group: String?

    public init(group: String?) { self.init(group: group, namespace: "io.duolo.app.badge") }

    init(group: String?, namespace: String) {
        self.service = namespace + ".v2"
        self.legacy = namespace
        self.group = group?.isEmpty == false ? group : nil
    }

    private struct Entry: Codable {
        var count: Int
        var at: Int64
    }

    private func query(_ service: String, computer: String? = nil) -> [CFString: Any] {
        var q: [CFString: Any] = [kSecClass: kSecClassGenericPassword, kSecAttrService: service]
        if let computer { q[kSecAttrAccount] = computer }
        if let group { q[kSecAttrAccessGroup] = group }
        return q
    }

    /// The generic attribute is a revision used as an atomic predicate on the keychain update.
    public func save(_ computer: String, count: Int, at: Int64) {
        guard let data = try? JSONEncoder().encode(Entry(count: count, at: at)) else { return }
        let key = query(service, computer: computer)
        var read = key
        read[kSecReturnAttributes] = true
        let change: [CFString: Any] = [kSecValueData: data, kSecAttrGeneric: data]
        while true {
            var out: CFTypeRef?
            switch SecItemCopyMatching(read as CFDictionary, &out) {
            case errSecSuccess:
                guard let attributes = out as? [CFString: Any], let seen = attributes[kSecAttrGeneric] as? Data,
                    let prior = try? JSONDecoder().decode(Entry.self, from: seen), prior.at < at else { return }
                var conditional = key
                conditional[kSecAttrGeneric] = seen
                if SecItemUpdate(conditional as CFDictionary, change as CFDictionary) != errSecItemNotFound { return }
            case errSecItemNotFound:
                var new = key.merging(change) { $1 }
                new[kSecAttrAccessible] = kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly
                if SecItemAdd(new as CFDictionary, nil) != errSecDuplicateItem { return }
            default:
                return
            }
        }
    }

    /// Older installations kept unversioned keychain rows. Include them until a newer count arrives.
    public func total() -> Int {
        var latest: [String: Entry] = [:]
        for service in [legacy, service] {
            var read = query(service)
            read[kSecMatchLimit] = kSecMatchLimitAll
            read[kSecReturnAttributes] = true
            var out: CFTypeRef?
            guard SecItemCopyMatching(read as CFDictionary, &out) == errSecSuccess,
                let rows = out as? [[CFString: Any]] else { continue }
            for row in rows {
                guard let computer = row[kSecAttrAccount] as? String else { continue }
                var bytes = row[kSecAttrGeneric] as? Data
                if service == legacy {
                    var old = query(legacy, computer: computer)
                    old[kSecReturnData] = true
                    var result: CFTypeRef?
                    guard SecItemCopyMatching(old as CFDictionary, &result) == errSecSuccess else { continue }
                    bytes = result as? Data
                }
                guard let data = bytes, let entry = try? JSONDecoder().decode(Entry.self, from: data),
                    entry.at >= (latest[computer]?.at ?? 0) else { continue }
                latest[computer] = entry
            }
        }
        return latest.values.reduce(0) { $0 + $1.count }
    }

    public func remove(_ computer: String) {
        for service in [legacy, service] {
            SecItemDelete(query(service, computer: computer) as CFDictionary)
        }
    }
}
