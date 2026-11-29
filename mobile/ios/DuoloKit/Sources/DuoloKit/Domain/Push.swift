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

    public init(task: Int64, project: String, title: String, untitled: Bool, state: String, issues: Int, text: String) {
        self.task = task
        self.project = project
        self.title = title
        self.untitled = untitled
        self.state = state
        self.issues = issues
        self.text = text
    }

    private enum Keys: String, CodingKey { case task, project, title, untitled, state, issues, text }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: Keys.self)
        task = try c.decode(Int64.self, forKey: .task)
        project = try c.decodeIfPresent(String.self, forKey: .project) ?? ""
        title = try c.decodeIfPresent(String.self, forKey: .title) ?? ""
        untitled = try c.decodeIfPresent(Bool.self, forKey: .untitled) ?? false
        state = try c.decodeIfPresent(String.self, forKey: .state) ?? "not_started"
        issues = try c.decodeIfPresent(Int.self, forKey: .issues) ?? 0
        text = try c.decodeIfPresent(String.self, forKey: .text) ?? ""
    }

    /// 通知上显示的标题和正文。规则和 Android 一致，样例在 mobile/contract/behavior.json 的 `notifications`。
    public func display(_ t: Localizer) -> (title: String, body: String) {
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
