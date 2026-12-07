import Foundation
import Testing

@testable import DuoloKit

/// 推送通知：解开电脑加密的内容、按契约里的样例显示。
@Suite struct PushTests {
    // The hostless iOS package runner lacks the application identifier needed to write keychain items.
    #if os(macOS)
    @Test func concurrentBadgeWritesKeepTheNewestSourceTime() async {
        let namespace = "io.duolo.test.badges." + UUID().uuidString
        let badges = PushBadges(group: nil, namespace: namespace)
        defer { badges.remove("mac") }
        await withTaskGroup(of: Void.self) { group in
            for at in (1...24).reversed() {
                group.addTask { PushBadges(group: nil, namespace: namespace).save("mac", count: at, at: Int64(at)) }
            }
        }
        #expect(badges.total() == 24)
    }

    #endif

    let crypto = try! Repo.json("mobile/contract/crypto.json")
    let behavior = try! Repo.json("mobile/contract/behavior.json")
    func data(_ v: JSONValue) -> Data { Data(base64Encoded: v.string)! }

    func keys(computer: String = "desktop-1", device: String = "phone-1") -> PushKeys {
        PushKeys(
            computer: computer, device: device, desktopKey: data(crypto["desktop"]["publicKey"]),
            privateKey: data(crypto["phone"]["privateKey"]), secret: data(crypto["secret"]), language: "en")
    }

    @Test func opensTheSealedNotice() throws {
        let m = crypto["messages"].array.first { $0["id"].string == "p-1" }!
        let notice = keys().open(id: "p-1", from: "desktop-1", body: m["body"].string)
        #expect(notice?.task == 3 && notice?.title == "Export orders as CSV")
        // 别的电脑、改过编号的、不是通知的都不显示。
        #expect(keys(computer: "desktop-2").open(id: "p-1", from: "desktop-1", body: m["body"].string) == nil)
        #expect(keys().open(id: "p-2", from: "desktop-1", body: m["body"].string) == nil)
        let result = crypto["messages"].array[1]
        #expect(keys().open(id: result["id"].string, from: "desktop-1", body: result["body"].string) == nil)
    }

    @Test func readsTheEnvelopeFromThePush() {
        let envelope = PushEnvelope(["aps": [String: Any](), "duolo": ["id": "p-1", "from": "desktop-1", "body": "x"]])
        #expect(envelope?.id == "p-1" && envelope?.from == "desktop-1")
        #expect(PushEnvelope(["aps": [String: Any]()]) == nil)
    }

    @Test func displaysLikeTheContract() throws {
        let t = Localizer(code: "en", directory: Repo.root.appending(path: "locales"))
        #expect(t.has(behavior["notifications"]["fallback"].string))
        for c in behavior["notifications"]["cases"].array {
            let shown = try c["notice"].decoded(Notice.self).display(t)
            #expect(shown.title == c["title"].string, "\(c["name"].string)")
            #expect(shown.body == c["body"].string, "\(c["name"].string)")
        }
    }

    /// Which delivered notifications an overview from the computer withdraws.
    @Test func withdrawsLikeTheContract() throws {
        for c in behavior["withdraw"]["cases"].array {
            let n = c["notification"]
            let task = c["task"]
            let now = task == .null ? nil : (state: task["state"].string, waiting: task["waiting"].array.map(\.string))
            let stale = Notice.isStale(state: n["state"].string, keys: n["keys"].array.map(\.string), now: now)
            #expect(stale == c["stale"].bool, "\(c["name"].string)")
        }
    }

    /// Which pushes come through a Focus (Time Sensitive): what needs the user now.
    @Test func urgencyLikeTheContract() throws {
        for c in behavior["pushLevels"]["cases"].array {
            var notice = c["notice"]
            if case .object(var o) = notice {
                for (key, value) in ["task": JSONValue.int(1), "project": .string(""), "title": .string(""), "issues": .int(0), "text": .string("")] where o[key] == nil {
                    o[key] = value
                }
                notice = .object(o)
            }
            #expect(try notice.decoded(Notice.self).isUrgent == c["urgent"].bool, "\(c["notice"])")
        }
    }
}

/// What a computer, or the host a task is on, can do (contract `features`).
@Suite struct FeatureTests {
    let behavior = try! Repo.json("mobile/contract/behavior.json")

    @Test func availabilityLikeTheContract() throws {
        for c in behavior["features"]["cases"].array {
            var project: [String: JSONValue] = ["id": .string("p"), "name": .string("shop")]
            if case .object(let o) = c["project"] { project.merge(o) { $1 } }
            let overview: JSONValue = .object([
                "rev": .int(1), "features": c["features"], "projects": .array([.object(project)]),
            ])
            let task = try JSONValue.object([
                "id": .int(3), "project": .string("p"), "title": .string("t"), "status": .string("idle"),
                "writer": .object(["kind": .string("claude"), "name": .string("Claude")]),
                "reviewer": .object(["kind": .string("codex"), "name": .string("Codex")]), "updatedAt": .int(1),
            ]).decoded(TaskOverview.self)
            let availability = try overview.decoded(Overview.self).availability(c["feature"].string, task: task)
            let out: String =
                switch availability {
                case .available: "available"
                case .computerTooOld: "computerTooOld"
                case .hostTooOld: "hostTooOld"
                }
            #expect(out == c["out"].string, "\(c["name"].string)")
        }
    }

    @Test func hostAgentsLikeTheContract() throws {
        let contract = behavior["hostAgents"]
        for c in contract["cases"].array {
            var project: [String: JSONValue] = ["id": c["task"]["project"], "name": .string("shop")]
            if case .array = c["projectAgents"] { project["agents"] = c["projectAgents"] }
            let overview = try JSONValue.object([
                "rev": .int(1), "agents": contract["agents"], "projects": .array([.object(project)]),
            ]).decoded(Overview.self)
            var task: [String: JSONValue] = [
                "id": .int(3), "project": c["task"]["project"], "title": .string("t"), "status": .string("idle"),
                "writer": .object(["kind": .string("claude"), "name": .string("Claude")]),
                "reviewer": .object(["kind": .string("codex"), "name": .string("Codex")]), "updatedAt": .int(1),
            ]
            if case .string = c["task"]["host"] { task["host"] = c["task"]["host"] }
            let agents = overview.agents(for: try JSONValue.object(task).decoded(TaskOverview.self))
            #expect(agents.map(\.kind) == c["out"].array.map(\.string), "\(c["name"].string)")
        }
    }
}

/// The handoff sheet and how usage reads (contract `handoff`, `usage`).
@Suite struct HandoffTests {
    let behavior = try! Repo.json("mobile/contract/behavior.json")

    private func task(_ fields: [String: JSONValue]) throws -> TaskOverview {
        var task: [String: JSONValue] = [
            "id": .int(3), "project": .string("p"), "title": .string("t"), "status": .string("idle"), "updatedAt": .int(1),
            "writer": .object(["kind": fields["writer"] ?? .string("claude"), "name": .string("W")]),
            "reviewer": .object(["kind": fields["reviewer"] ?? .string("codex"), "name": .string("R")]),
        ]
        for key in ["state", "status", "inPlace", "resumable"] where fields[key] != nil { task[key] = fields[key] }
        return try JSONValue.object(task.compactMapValues { $0 }).decoded(TaskOverview.self)
    }

    private func fields(_ value: JSONValue) -> [String: JSONValue] { if case .object(let o) = value { o } else { [:] } }

    @Test func likeTheContract() throws {
        let agents = try behavior["handoff"]["agents"].decoded([AgentOption].self)
        for c in behavior["handoff"]["defaults"].array {
            #expect(Handoff.defaultAgent(try task(fields(c)), agents: agents) == c["out"].string, "\(c["name"].string)")
        }
        for c in behavior["handoff"]["cases"].array {
            let to = agents.first { $0.kind == c["to"].string }!
            let check = Handoff.check(try task(fields(c["task"])), to: to, mode: HandoffMode(rawValue: c["mode"].string)!)
            let out = c["out"]
            let expected = Handoff.Check(
                blocked: out["blocked"] == .null ? nil : out["blocked"].string, foot: out["foot"] == .null ? nil : out["foot"].string,
                action: out["action"].string, confirm: out["confirm"].bool)
            #expect(check == expected, "\(c["name"].string)")
        }
    }

    @Test func usageReadsLikeTheDesktop() throws {
        let t = Localizer(code: "en", directory: Repo.root.appending(path: "locales"))
        for c in behavior["usage"]["windows"].array {
            let model = c["model"] == .null ? nil : c["model"].string
            #expect(Usage.windowName(t, minutes: Int(c["minutes"].int!), model: model) == c["out"].string)
        }
        for c in behavior["usage"]["durations"].array {
            #expect(Usage.duration(t, seconds: c["seconds"].int!) == c["out"].string, "\(c["seconds"])")
        }
    }
}
