import CryptoKit
import Foundation
import Testing

@testable import DuoloKit

/// 仓库里的文件。三端共用的样例在 mobile/contract/。
enum Repo {
    static let root = URL(filePath: #filePath).appending(path: "../../../../../..").standardizedFileURL

    static func json(_ path: String) throws -> JSONValue {
        try JSONDecoder().decode(JSONValue.self, from: Data(contentsOf: root.appending(path: path)))
    }
}

extension JSONValue {
    subscript(_ key: String) -> JSONValue {
        if case .object(let o) = self { return o[key] ?? .null }
        return .null
    }
    var array: [JSONValue] { if case .array(let a) = self { a } else { [] } }
    var string: String { if case .string(let s) = self { s } else { "" } }
    var int: Int64? { if case .int(let i) = self { i } else { nil } }
    var bool: Bool { self == .bool(true) }

    func decoded<T: Decodable>(_ type: T.Type) throws -> T {
        try JSONDecoder().decode(type, from: JSONEncoder().encode(self))
    }
    init(encoding value: some Encodable) throws {
        self = try JSONDecoder().decode(JSONValue.self, from: JSONEncoder().encode(value))
    }
}

@Suite struct WireContract {
    let contract = try! Repo.json("mobile/contract/wire.json")

    @Test func phoneMessagesMatchTheDesktop() throws {
        for c in contract["phone"].array {
            let message = try c["json"].decoded(PhoneMessage.self)
            #expect(try JSONValue(encoding: message) == c["json"], "\(c["name"].string)")
        }
    }

    /// Which commands are decisions (sent live, never queued), from the list all three share.
    @Test func decisionsAndIntentsMatchTheContract() throws {
        let live = contract["commands"]["live"].array.map(\.string)
        let queued = contract["commands"]["queued"].array.map(\.string)
        var seen = 0
        for c in contract["phone"].array where c["json"]["type"].string == "command" {
            let kind = c["json"]["command"]["type"].string
            guard case .command(_, _, let command) = try c["json"].decoded(PhoneMessage.self) else { continue }
            #expect(live.contains(kind) || queued.contains(kind), "\(kind) is in neither list")
            #expect(command.isLive == live.contains(kind), "\(kind)")
            seen += 1
        }
        #expect(seen > 20)
    }

    @Test func desktopMessagesAreUnderstood() throws {
        var kinds: [String] = []
        for c in contract["desktop"].array {
            switch try c["json"].decoded(DesktopMessage.self) {
            case .overview(let o) where o.older != nil:
                kinds.append("window")
                // A window: what was left out is counted, the rows carry their versions, findings are only counted.
                #expect(o.older == ["shop": 120, "ubuntu-shop": 3] && o.olderPlans == 30 && o.projects[0].branches.isEmpty)
                let review = o.tasks[1].review!
                #expect(o.tasks[1].v == "pT4n0cW2aRkH" && o.tasks[0].v.isEmpty && review.findingsLeftOut)
                #expect(review.waitingCount == 1 && review.unlookedCount == 1 && review.answered)
                #expect(review.findingsVersion(of: o.tasks[1]) == "Qm9vRkluZGlu")
            case .overview(let o) where o.bot != nil:
                #expect(!o.dispatchDisabled && !o.reviewsDisabled && !o.automationsDisabled)
                #expect(o.theme == nil)
                #expect(o.bot == 1 && o.plans[0].status == "proposed" && o.plans[0].items.count == 2 && !o.plans[0].items[1].review)
                #expect(o.plans[0].items[0].prompt == "Add GET /orders/export that streams CSV" && o.plans[0].items[1].reviewNote == "Docs only")
                let automations = o.plans[0].automations
                #expect(automations.map(\.remove) == [false, true] && automations[0].cron == "0 9 * * 1-5" && automations[0].nextRuns.count == 2)
                #expect(automations[1].task == 4 && automations[1].prompt == nil && o.tasks[1].automation == "Nightly audit" && o.tasks[0].automation == nil)
                let actions = o.plans[0].actions
                #expect(actions.map(\.kind) == ["worktree.clean", "task.archive"] && actions[0].task == 4 && actions[0].status == nil)
                #expect(actions[1].risk == "hard" && actions[1].status == "failed" && !actions[1].note.isEmpty && !o.plans[0].direct)
                let audit = o.automations[0]
                #expect(!audit.enabled && audit.autoPaused && audit.nextRunAt == nil && audit.runs.map(\.status) == ["failed", "skipped"])
                #expect(audit.runs[0].task == 4 && audit.runs[1].reason == "missed")
                let review = o.tasks[1].review!
                #expect(review.round == 2 && review.reviewer == "codex" && review.reason == "touches payments")
                #expect(review.findings.map(\.awaitsYou) == [false, true, false] && review.findings[0].location == "src/order.rs:42")
                #expect(review.findings.map(\.sent) == [true, false, false])
                #expect(o.plans[1].auto && o.plans[1].status == "approved" && !o.plans[0].auto)
                let home = o.botHome!
                #expect(home.groups[0].entries.map(\.id) == ["progress", "split"] && home.groups[0].entries[0].send && !home.groups[0].entries[1].send)
                #expect(home.quick == ["progress"] && home.wakes[0].id == 4 && home.wakes[0].when == "when #15 stops")
                #expect(home.shortcuts.map(\.say) == ["How is everything going?"])
                #expect(o.botAsk?.options == ["Merge", "Open a PR", "Not yet"] && o.botAsk?.question == "Merge #12 now?")
                // What a newer computer adds: what it can do, whether an agent reviews, the running review, earlier rounds.
                #expect(o.features.contains(Feature.reviewWith) && o.agents.map(\.reviews) == [true, true, false])
                #expect(o.tasks[1].reviewRun == 57 && review.focus == "Rounding of amounts" && review.earlier == [1])
                #expect(review.findings.map(\.toSend) == [false, false, false])
                // Handing over: whether it runs in the folder itself, who can pick up their own conversation, its account.
                #expect(o.tasks[0].inPlace && !o.tasks[1].inPlace && o.tasks[1].resumable == ["codex"] && o.tasks[0].resumable.isEmpty)
                #expect(o.tasks[1].account == "9f86d081884c7d65" && o.tasks[0].account == nil && o.features.contains(Feature.accounts))
                // Its writer's replies can't be read on the computer.
                #expect(o.tasks[1].repliesUnseen && !o.tasks[0].repliesUnseen)
                // What the writer has not read yet.
                let unread = o.tasks[1].unread
                #expect(unread.map(\.id) == [7, 8] && unread.map(\.held) == [true, false] && unread.map(\.removable) == [true, false])
                #expect(unread[0].images == 1 && unread[0].says(" Also lint\n") && !unread[1].says("Also lint") && o.tasks[0].unread.isEmpty)
                // Each message sent from here is one of its own, the next time too, until it is no longer listed.
                var counted: Set<Int64> = []
                #expect(UnreadMessage.listed(["Other", "Also lint", "Also lint"], in: unread, counted: &counted) == [1] && counted == [7])
                #expect(UnreadMessage.listed(["Also lint", "And test"], in: unread, counted: &counted) == [1] && counted == [7, 8])
                #expect(UnreadMessage.listed(["Also lint"], in: [], counted: &counted).isEmpty && counted.isEmpty)
            case .accounts(let a) where a.agents.isEmpty && a.request != nil:
                kinds.append("accounts")
                // The checked answer to a named request.
                #expect(a.request == "r-7" && a.checked && a.autoSwitch)
            case .accounts(let a) where a.agents.isEmpty:
                kinds.append("accounts")
                #expect(!a.autoSwitch && a.at == 1_795_370_000_000 && a.request == nil && !a.checked)
            case .accounts(let a):
                kinds.append("accounts")
                #expect(a.autoSwitch && a.agents.map(\.agent.kind) == ["claude", "codex"] && a.agents.allSatisfy(\.usage))
                let claude = a.agents[0].accounts
                #expect(claude.map(\.id) == ["", "9f86d081884c7d65", "60303ae22b998861"] && claude.map(\.chosen) == [false, true, false])
                #expect(claude[1].name == "Work" && claude[1].number == 1 && claude[1].paused && claude[0].name.isEmpty)
                #expect(claude[0].exhaustedAt == 1_795_369_000_000 && claude[0].windows[0].level == "critical" && claude[0].windows[1].model == "Opus")
                #expect(claude[0].extra == .spend(currency: "USD", spent: 12.5, limit: 50.25) && claude[0].plan == "Max 5x")
                #expect(claude[1].inUse == 2 && claude[1].windows[0].percent == 82.5 && claude[1].windows[0].runsOutAt == 1_795_370_900_000)
                #expect(claude[1].extra == .balance(currency: "CNY", balance: 42.5) && claude[0].renewsAt == nil)
                #expect(claude[2].signedIn == false && claude[2].problem == "signedOut" && claude[2].email.isEmpty && claude[2].checkedAt == nil)
                let codex = a.agents[1].accounts[0]
                #expect(codex.extra == .credits(balance: 3.75, unlimited: false) && codex.resetCredits == 2 && codex.renewsAt == 1_797_753_600_000 && codex.windows.isEmpty && codex.problem == "expired")
            case .tokenUsage(let r) where r.request == nil:
                kinds.append("tokenUsage")
                #expect(r.hourly && r.days == 1 && r.total.total == 0 && r.agents.isEmpty && r.buckets.isEmpty)
            case .tokenUsage(let r):
                kinds.append("tokenUsage")
                #expect(r.request == "t-1" && r.days == 2 && !r.hourly && r.sessions == 12 && r.total.total == 10_000)
                #expect(r.agents.map(\.agent) == ["claude", "codex"] && r.agents[0].color == "#d97757" && r.agents[1].color == nil)
                #expect(r.models[1].model == "gpt-5.5" && r.models[1].tokens.cacheRead == 2000)
                #expect(r.buckets.map(\.agents) == [[3000, 0], [4750, 2250]] && r.buckets[1].start == 1_795_334_400)
            case .overview(let o):
                kinds.append("overview")
                #expect(o.dispatchDisabled && o.reviewsDisabled && o.automationsDisabled)
                #expect(o.rev == 7 && o.tasks.count == 4 && o.projects[0].branches == ["main", "develop"])
                // An agent added in the computer's Settings: its icon's hash, to ask for.
                #expect(o.agents.map(\.icon) == [nil, nil, "3f2a9c0b1d4e5f60"])
                // A task on a WSL host: numbered by the computer, labelled with the host.
                #expect(o.projects[0].host == nil && o.projects[0].label == "shop")
                #expect(o.projects[1].host == "Ubuntu" && o.projects[1].label == "shop · Ubuntu")
                // A project of several repositories, quick tasks, and projects being added from a phone.
                #expect(o.projects[0].repos == ["api", "web"] && !o.projects[0].quick && o.projects[1].repos.isEmpty)
                #expect(o.projects[0].repoBases == ["web": "release"] && o.projects[1].repoBases.isEmpty)
                #expect(o.projects[2].quick && o.projects[2].id == "@quick")
                #expect(o.adding.map(\.name) == ["docs", "private", "notes"] && o.adding[0].percent == 42 && o.adding[1].error != nil)
                #expect(o.adding[2].url == nil && o.adding[2].percent == nil)
                #expect(o.features.isEmpty && o.projects[1].missing == [Feature.reviewRounds] && o.agents[0].reviews == nil)
                #expect(o.tasks[3].id == 737_561_848_840_199 && o.tasks[3].host == "Ubuntu" && o.tasks[3].project == o.projects[1].id)
                #expect(o.tasks[0].screen == nil && o.tasks[2].screen == "Pick one\n❯ Red\n  Blue")
                #expect(o.tasks[0].prompt?.seq == 42 && o.tasks[0].diff?.insertions == 96)
                #expect(o.tasks[1].review?.issues == 2)
                #expect(o.voice.disabled && o.voice.organize && o.voice.words == ["Tauri", "Claude Code"])
                #expect(o.theme?.colors(dark: false) == ["bg": 0xFFF5F7, "text": 0x3B2A2F, "green": 0x07C160, "greenText": 0x3B6A4A])
                #expect(o.theme?.colors(dark: true)["bg"] == 0x1E1E2E && o.theme?.colors(dark: true)["dim"] == nil)
            case .events(_, let events, _, let request) where c["name"].string == "a first page fetched":
                kinds.append("page")
                #expect(events.map(\.seq) == [42] && request == "e2")
            case .events(_, let events, _, _) where c["name"].string == "message with images":
                kinds.append("images")
                let image = events[0].images[0]
                #expect(events[0].kind == .message(fromUser: true, text: "Why is this red?") && events[0].images.count == 1)
                #expect(image.id == "q3Zt0123456789-_abcd" && image.width == 1536 && image.height == 2048 && image.key == nil)
                #expect(Timeline(events).images[12] == [image])
            case .events(let task, let events, let latest, _):
                kinds.append("events")
                #expect(task == 3 && latest == 13 && events.map(\.seq) == Array(1...13))
                #expect(!events.contains { $0.kind == .unknown })
                #expect(events[2].transform?.sent == "Export orders as CSV" && events[2].transform?.plugins == ["acme.csv"])
                #expect(events[6].kind == .prompt(question: "Proceed?", detail: "pnpm test", options: ["Yes", "No"]))
                #expect(events[11].kind == .freshSession(tokens: 40002, window: 200_000) && events[12].kind == .writerChanged)
                // 保存的是原样。
                #expect(try JSONValue(encoding: events) == c["json"]["events"])
            case .review(let task, let at, let output):
                kinds.append("review")
                #expect(task == 4 && at == 1_795_361_000_000 && output.hasPrefix("[ISSUES 2]"))
            case .result(let id, let result):
                kinds.append("result")
                switch id {
                case "c-1": #expect(result.ok && result.task == 9)
                case "c-pr": #expect(result.ok && result.url == "https://github.com/acme/shop/pull/12")
                default: #expect(!result.ok && result.error == "promptChanged")
                }
            case .notify(let n):
                kinds.append("notify")
                switch n.reason {
                case "plan": #expect(n.plan == 2 && n.badge == 2 && n.at == 1_795_370_000_000 && !n.planSafe)
                case "decide": #expect(n.round == 2 && n.state == "issues")
                case "summary": #expect(n.isSummary && n.task == 0 && n.done == 3 && n.waiting == 1 && n.isUrgent)
                default: #expect(n.task == 3 && n.state == "needs_you" && n.text == "Do you want to proceed?" && n.reason.isEmpty)
                }
            case .reviewRound(let task, let round, let review, let output, let unavailable, let request):
                kinds.append("reviewRound")
                #expect(task == 4 && round == 1 && (request == "r8") == (review != nil))
                #expect(review == nil ? output.isEmpty : review?.findings.count == 1 && output.hasPrefix("[ISSUES 2]"))
                #expect(review == nil || review?.staleBase == "release")
                #expect(unavailable == c["name"].string.contains("couldn't"))
            case .changes(let task, let changes?, nil, let request):
                kinds.append("changes")
                #expect(request == "r3")
                #expect(task == 4 && changes.from == "a1b2c3" && changes.to == "d4e5f6" && changes.more == 2 && changes.uncommitted && changes.commits == 3)
                #expect(changes.files.map(\.kind) == ["modified", "renamed", "added"] && changes.files[1].oldPath == "src/basket.rs")
                #expect(changes.files[0].insertions == 12 && changes.files[2].binary && !changes.files[0].binary && changes.files[0].name == "order.rs")
            case .changes(_, nil, let error, _):
                kinds.append("changes")
                #expect(error == "needsGit")
            case .changes:
                Issue.record("changes with both a list and an error")
            case .fileDiff(_, let path, let to, let diff?, nil, let request):
                kinds.append("fileDiff")
                #expect(to == "d4e5f6" && (request == "r4") == (path == "src/order.rs"))
                if path == "src/order.rs" {
                    let lines = diff.hunks[0].lines
                    #expect(diff.truncated && !diff.tooLarge && diff.hunks[0].section == "fn total(&self)" && diff.hunks[0].newStart == 40)
                    #expect(lines.map(\.kind) == ["context", "deleted", "added"] && lines[1].new == nil && lines[2].old == nil && lines[2].new == 41)
                } else {
                    #expect(diff.tooLarge && diff.hunks.isEmpty)
                }
            case .fileDiff(_, _, _, nil, let error, _):
                kinds.append("fileDiff")
                #expect(error == "hostNotResponding")
            case .fileDiff:
                Issue.record("a diff with an error")
            case .overviewPatch(let p) where p.whole:
                kinds.append("overviewPatch")
                #expect(p.rev == 22 && p.removed == [5, 6] && p.deleted == [6] && p.set["badge"] == .int(2) && p.keepOlder)
                #expect(p.olderTasks.map(\.id) == [3])
            case .overviewPatch(let p):
                kinds.append("overviewPatch")
                #expect(!p.whole && p.deleted.isEmpty)
                #expect(p.rev == 21 && p.base == 20 && p.removed == [5] && p.order == [3, 4] && p.tasks.count == 1)
                #expect(p.set["badge"] == .int(2) && p.set["theme"] == .null)
            case .taskPage(_, let tasks, _, _, "p9"):
                kinds.append("taskPage")
                let form = tasks[0].prompt!
                #expect(form.options.isEmpty && form.questions.count == 2 && form.questions[0].multi && form.questions[0].other)
                #expect(form.questions[0].options[1] == FormOption(label: "Green", description: "Leaves") && form.questions[1].takesWords)
            case .taskPage(let project, let tasks, let more, let rev, let request):
                kinds.append("taskPage")
                #expect(project == "shop" && more && tasks.count == 1 && tasks[0].v == "Kx8b2m0aZq1L" && rev == 1795370000000 && request == "p7")
            case .planHistory(let plans, let tasks, let states, let more, let rev, let request):
                kinds.append("planHistory")
                #expect(!more && plans.map(\.id) == [3] && rev == 1795370000000 && request == "p8")
                // Each task the plan made, as a row or only how far it got.
                #expect(tasks.map(\.id) == [3] && states == [5: PlanTaskState("issues", issues: 3)])
                #expect(Set(tasks.map(\.id) + states.keys) == Set(plans[0].items.compactMap(\.created)))
                let rows = PlanProgress(plans[0], tasks: tasks, states: states).rows
                #expect(rows.map(\.state) == ["needs_you", "issues"] && rows.map(\.issues) == [0, 3])
            case .branches(let project, let repo, let branch, let branches, let request):
                kinds.append("branches")
                #expect((request == "r5") == (repo != nil))
                if let repo {
                    #expect(project == "shop" && repo == "web" && branch == "main" && branches == ["main", "next"])
                } else {
                    #expect(project == "shop" && branch == "main" && branches == ["main", "develop", "release/1.2"])
                }
            case .folders(let path, let parent, let folders, let error, let request):
                kinds.append("folders")
                if let error {
                    #expect(path == "/gone" && error == "notAFolder" && parent == nil && folders.isEmpty && request == nil)
                } else {
                    #expect(path == "/Users/me/code" && parent == "/Users/me" && request == "f2")
                    #expect(folders.map(\.name) == ["notes", "shop"] && folders.map(\.repo) == [false, true] && folders[1].path == "/Users/me/code/shop")
                }
            case .models(let agent, let models, let request):
                kinds.append("models")
                #expect(agent == "claude" && request == "r6" && models.map(\.id) == ["opus", "sonnet"] && models[0].default && models[0].label == "Opus")
                #expect(models[1].label == "sonnet" && !models[1].default)
            case .agentIcon(let icon, let request):
                kinds.append("agentIcon")
                #expect(request == "r7" && icon.kind == "my-agent" && icon.icon == "3f2a9c0b1d4e5f60" && icon.width == 24.5 && icon.height == 16.5)
                #expect(icon.paths[0].evenOdd && icon.paths[0].stroke == nil && icon.paths[1].stroke == 1.5 && icon.paths[1].cap == "round")
                #expect(IconDrawing(icon)?.shapes.count == 2)
            case .syncAgain:
                kinds.append("syncAgain")
            case .unknown:
                Issue.record("\(c["name"].string) was not understood")
            }
        }
        #expect(kinds == ["overviewPatch", "overviewPatch", "overview", "window", "page", "images", "events", "review", "result", "result", "result", "notify", "notify", "notify", "notify", "reviewRound", "reviewRound", "reviewRound", "accounts", "accounts", "accounts", "tokenUsage", "tokenUsage", "changes", "changes", "fileDiff", "fileDiff", "fileDiff", "taskPage", "taskPage", "planHistory", "branches", "folders", "folders", "branches", "models", "agentIcon", "syncAgain"])
    }

    @Test func newerDesktopsDoNotBreakOldPhones() throws {
        let cases = contract["tolerated"].array
        #expect(try cases[0]["json"].decoded(DesktopMessage.self) == .unknown)
        guard case .events(_, let events, _, _) = try cases[1]["json"].decoded(DesktopMessage.self) else {
            Issue.record("not events")
            return
        }
        #expect(events[0].kind == .unknown && events[1].kind == .message(fromUser: false, text: "hi"))
        #expect(try JSONValue(encoding: events[0])["shape"].string == "cube", "不认识的事件原样保留")
    }
}

@Suite struct CryptoContract {
    let contract = try! Repo.json("mobile/contract/crypto.json")
    func data(_ v: JSONValue) -> Data { Data(base64Encoded: v.string)! }

    @Test func matchesTheReferenceVectors() throws {
        let channel = try SecureChannel(
            privateKey: data(contract["phone"]["privateKey"]), desktopKey: data(contract["desktop"]["publicKey"]),
            secret: data(contract["secret"]))
        for m in contract["messages"].array {
            let (id, from, to) = (m["id"].string, m["from"].string, m["to"].string)
            let plaintext = Data(m["plaintext"].string.utf8)
            if m["direction"].string == "phoneToDesktop" {
                let body = try channel.seal(plaintext, id: id, from: from, to: to, nonce: .init(data: data(m["nonce"])))
                #expect(body == m["body"].string)
            } else {
                #expect(try channel.open(m["body"].string, id: id, from: from, to: to) == plaintext)
            }
        }
    }

    /// Large messages to a phone that reads `deflate` were deflated before they were sealed (a body starting with 2).
    @Test func opensDeflatedMessages() throws {
        let channel = try SecureChannel(
            privateKey: data(contract["phone"]["privateKey"]), desktopKey: data(contract["desktop"]["publicKey"]),
            secret: data(contract["secret"]))
        #expect(contract["deflated"].array.count == 2)
        for m in contract["deflated"].array {
            let opened = try channel.open(m["body"].string, id: m["id"].string, from: m["from"].string, to: m["to"].string)
            #expect(String(decoding: opened, as: UTF8.self) == m["plaintext"].string)
        }
    }

    @Test func rejectsAnythingChanged() throws {
        let channel = try SecureChannel(
            privateKey: data(contract["phone"]["privateKey"]), desktopKey: data(contract["desktop"]["publicKey"]),
            secret: data(contract["secret"]))
        let m = contract["messages"].array[1]
        let body = m["body"].string
        func fails(_ body: String, id: String = "m-2", from: String = "desktop-1", to: String = "phone-1") -> Bool {
            (try? channel.open(body, id: id, from: from, to: to)) == nil
        }
        #expect(!fails(body))
        #expect(fails(body, id: "m-9"), "换编号重放")
        #expect(fails(body, from: "desktop-2") && fails(body, to: "phone-2"))
        #expect(fails("") && fails("AQ==") && fails("not base64"))
        var bytes = Data(base64Encoded: body)!
        bytes[bytes.count - 1] ^= 1
        #expect(fails(bytes.base64EncodedString()))
        bytes = Data(base64Encoded: body)!
        bytes[0] = 2
        #expect(fails(bytes.base64EncodedString()), "不认识的版本")
    }

    @Test func wrongSecretMeansADifferentKey() throws {
        let other = try SecureChannel(
            privateKey: data(contract["phone"]["privateKey"]), desktopKey: data(contract["desktop"]["publicKey"]),
            secret: Data(repeating: 9, count: 32))
        let m = contract["messages"].array[1]
        #expect(throws: SecureChannel.Failure.self) {
            try other.open(m["body"].string, id: "m-2", from: "desktop-1", to: "phone-1")
        }
    }

    @Test func rejectsBadKeys() {
        let mine = DeviceKey()
        #expect(throws: (any Error).self) {
            try SecureChannel(privateKey: mine.privateKey, desktopKey: Data(count: 32), secret: Data(repeating: 1, count: 32))
        }
        #expect(throws: (any Error).self) {
            try SecureChannel(privateKey: mine.privateKey, desktopKey: DeviceKey().publicKey, secret: Data(count: 8))
        }
    }
}

@Suite struct BehaviorContract {
    let contract = try! Repo.json("mobile/contract/behavior.json")

    @Test func outboxStatus() throws {
        for c in contract["outboxStatus"]["cases"].array {
            let item = OutboxItem(id: "c", command: .openBot, at: 0, state: c["state"].string == "sent" ? .sent : .queued)
            let out = item.status(computerOnline: c["computerOnline"].bool, now: (c["waited"].int ?? 0) * 1000)
            #expect(out == c["out"].array.map(\.string), "\(c)")
        }
    }

    @Test func overviewPatches() throws {
        for c in contract["overviewPatch"]["cases"].array {
            let patch = try c["patch"].decoded(OverviewPatch.self)
            #expect(patch.apply(to: c["base"]) == c["next"], "\(c["name"].string)")
        }
    }

    /// 样例里只写关心的字段，其余补默认值。
    func task(_ partial: JSONValue) throws -> TaskOverview {
        guard case .object(var o) = partial else { throw CocoaError(.coderInvalidValue) }
        let agent: JSONValue = .object(["kind": .string("claude"), "name": .string("Claude")])
        let defaults: [String: JSONValue] = [
            "id": .int(1), "project": .string("shop"), "title": .string("t"), "writer": agent, "reviewer": agent, "updatedAt": .int(0),
        ]
        o.merge(defaults) { mine, _ in mine }
        return try JSONValue.object(o).decoded(TaskOverview.self)
    }

    @Test func botAccountChoices() throws {
        let fixture = contract["botAccount"]
        let accounts = try fixture["accounts"].decoded([AccountOverview].self)
        for c in fixture["cases"].array {
            let row = try task(c["task"])
            let pick = try c["pick"].decoded(String?.self)
            let saved = try c["saved"].decoded(String?.self)
            #expect(Usage.savedAccount(row) == saved)
            #expect(Usage.canSwitch(row, to: pick, accounts: accounts) == c["canSwitch"].bool)
        }
    }

    @Test func findingPicks() throws {
        for c in contract["findingPicks"]["cases"].array {
            let review = try JSONValue.object([
                "finishedAt": .int(1), "ok": .bool(true), "verdict": c["verdict"], "findings": c["findings"],
            ]).decoded(ReviewOverview.self)
            #expect(review.defaultPicks == Set(c["picks"].array.compactMap(\.int).map(Int.init)), "\(c["name"].string)")
        }
    }

    @Test func previews() {
        for c in contract["preview"].array { #expect(Excerpt.first(c["in"].string) == c["out"].string, "\(c["in"].string)") }
    }

    @Test func markdownBlocks() {
        let strings = { (list: [String]) in JSONValue.array(list.map(JSONValue.string)) }
        func json(_ block: MarkdownBlock) -> JSONValue {
            switch block {
            case .paragraph(let text): .object(["paragraph": .string(text)])
            case .heading(let text): .object(["heading": .string(text)])
            case .item(let text, let marker): .object(["item": .string(text), "marker": .string(marker)])
            case .code(let text): .object(["code": .string(text)])
            case .table(let t):
                .object(["table": .object([
                    "header": strings(t.header),
                    "align": strings(t.alignments.map(\.rawValue)),
                    "rows": .array(t.rows.map(strings)),
                ])])
            }
        }
        for c in contract["markdown"].array {
            #expect(JSONValue.array(MarkdownBlocks.parse(c["in"].string).map(json)) == c["blocks"], "\(c["name"].string)")
        }
    }

    @Test func rows() throws {
        for c in contract["rows"].array {
            // 状态由电脑算好（Rust 的测试核对规则），这里核对分组和第二行。
            guard case .object(var fields) = c["task"] else { continue }
            fields["state"] = c["state"]
            let row = TaskRow(try task(.object(fields)))
            #expect(row.state.code == c["state"].string, "\(c["name"].string)")
            #expect(row.group.rawValue == c["group"].string, "\(c["name"].string)")
            #expect(row.detail == c["detail"].string, "\(c["name"].string)")
        }
    }

    @Test func plans() throws {
        let agent: JSONValue = .object(["kind": .string("claude"), "name": .string("Claude")])
        for c in contract["plans"]["cases"].array {
            let items: [JSONValue] = c["plan"]["items"].array.map { item in
                guard case .object(var o) = item else { return item }
                o["writer"] = agent
                o["reviewer"] = agent
                return .object(o)
            }
            var fields: [String: JSONValue] = ["id": .int(1), "status": c["plan"]["status"], "items": .array(items)]
            let actions: [JSONValue] = c["plan"]["actions"].array.map { action in
                guard case .object(var o) = action else { return action }
                o["kind"] = .string("worktree.clean")
                o["title"] = .string("Clean")
                return .object(o)
            }
            fields["actions"] = .array(actions)
            let plan = try JSONValue.object(fields).decoded(PlanOverview.self)
            let p = PlanProgress(plan, tasks: try c["tasks"].array.map(task))
            let out = c["out"]
            let name = c["name"].string
            let rows: [JSONValue] = p.rows.map { .object(["task": .int($0.id), "state": .string($0.state), "done": .bool($0.done)]) }
            #expect(JSONValue.array(rows) == out["rows"], "\(name)")
            #expect(Int64(p.done) == out["done"].int, "\(name)")
            #expect(Int64(p.total) == out["total"].int, "\(name)")
            #expect(.bool(p.finished) == out["finished"], "\(name)")
            #expect(p.group.rawValue == out["group"].string, "\(name)")
        }
    }

    @Test func pending() throws {
        let agent: JSONValue = .object(["kind": .string("claude"), "name": .string("Claude")])
        for c in contract["pending"]["cases"].array {
            let plans = try c["plans"].array.map { plan -> PlanOverview in
                guard case .object(var o) = plan else { throw CocoaError(.coderInvalidValue) }
                o["items"] = .array(o["items"]?.array.map { item in
                    guard case .object(var i) = item else { return item }
                    i["title"] = .string("Part")
                    i["writer"] = agent
                    i["reviewer"] = agent
                    return .object(i)
                } ?? [])
                return try JSONValue.object(o).decoded(PlanOverview.self)
            }
            let tasks = try c["tasks"].array.map { t -> TaskOverview in
                guard case .object(var o) = t else { throw CocoaError(.coderInvalidValue) }
                o["status"] = .string("idle")
                o["state"] = .string(o["prompt"] == .bool(true) || o["screen"] == .bool(true) ? "needs_you" : "written")
                if o["prompt"] == .bool(true) {
                    o["prompt"] = .object(["seq": .int(1), "question": .string("Keep it?"), "detail": .string(""), "options": .array([.string("Yes")])])
                } else {
                    o["prompt"] = nil
                }
                o["screen"] = o["screen"] == .bool(true) ? .string("Pick one\n❯ Red") : nil
                if let findings = o["findings"] {
                    let list: [JSONValue] = findings.array.enumerated().map { n, f in
                        guard case .object(var x) = f else { return f }
                        x["id"] = .int(Int64(n + 1))
                        x["severity"] = .string("critical")
                        x["text"] = .string("x")
                        return .object(x)
                    }
                    o["review"] = .object(["finishedAt": .int(1), "ok": .bool(true), "verdict": .string("issues"), "issues": .int(1), "summary": .string(""), "findings": .array(list)])
                    o["findings"] = nil
                }
                return try task(.object(o))
            }
            let ask = c["ask"] == .null ? nil : try c["ask"].decoded(BotAskOverview.self)
            #expect(Pending.items(plans: plans, tasks: tasks, ask: ask).map(\.id) == c["out"].array.map(\.string), "\(c["name"].string)")
        }
    }

    @Test func botAsks() {
        for c in contract["botAsk"]["cases"].array { #expect(BotAsk.shown(c["text"].string) == c["shown"].string, "\(c["name"].string)") }
    }

    @Test func botIcons() {
        let icons = contract["botIcons"]
        guard case .object(let map) = icons["map"] else { Issue.record("no map"); return }
        #expect(map.mapValues(\.string) == BotIcon.map)
        for c in icons["cases"].array { #expect(BotIcon.phone(c.array[0].string) == c.array[1].string) }
    }

    @Test func order() throws {
        let tasks = try contract["sort"]["tasks"].array.map(task)
        #expect(TaskRow.rows(tasks).map(\.id) == contract["sort"]["order"].array.compactMap(\.int))
    }

    @Test func greeting() throws {
        for c in contract["greeting"]["cases"].array {
            let hour = Int(c.array[0].int ?? -1)
            #expect(BotGreeting.key(hour: hour) == c.array[1].string, "\(hour)")
        }
    }

    @Test func crew() throws {
        let tasks = try contract["crew"]["tasks"].array.map(task)
        let now = contract["crew"]["now"].int ?? 0
        #expect(TaskRow.crew(TaskRow.rows(tasks), now: now).map(\.id) == contract["crew"]["out"].array.compactMap(\.int))
        for c in contract["crew"]["summaries"].array {
            let summary = TaskRow.crewSummary(TaskRow.rows(try c["tasks"].array.map(task)))
            let expected: TaskRow.CrewSummary? =
                switch c["summary"]["kind"].string {
                case "active": .active(Int(c["summary"]["count"].int ?? 0))
                case "attention": .attention(Int(c["summary"]["count"].int ?? 0))
                case "done": .done(Int(c["summary"]["count"].int ?? 0))
                default: nil
                }
            #expect(summary == expected, "\(c["name"].string)")
        }
    }

    @Test func folds() throws {
        let c = contract["folds"]
        let (rows, folds) = TaskRow.fold(TaskRow.rows(try c["tasks"].array.map(task)))
        #expect(rows.map(\.id) == c["rows"].array.compactMap(\.int))
        #expect(folds.map(\.name) == c["folds"].array.map { $0["name"].string })
        #expect(folds.map(\.project) == c["folds"].array.map { $0["project"].string })
        for (fold, want) in zip(folds, c["folds"].array) {
            #expect(fold.rows.map(\.id) == want["rows"].array.compactMap(\.int), "\(fold.name)")
            #expect(Int64(fold.active) == want["active"].int, "\(fold.name)")
        }
    }

    @Test func timelines() throws {
        for c in contract["timeline"].array {
            let t = Timeline(try c["events"].decoded([TaskEvent].self))
            func json(_ item: Timeline.Item) -> JSONValue {
                switch item {
                case .notices(let group):
                    .object(["kind": .string("notices"), "seq": .int(group.seq), "items": .array(group.items.map(json))])
                case .notice(let seq, let text): .object(["kind": .string("notice"), "seq": .int(seq), "text": .string(text)])
                case .error(let seq, let text): .object(["kind": .string("error"), "seq": .int(seq), "text": .string(text)])
                case .user(let seq, let text): .object(["kind": .string("user"), "seq": .int(seq), "text": .string(text)])
                case .agent(let seq, let text): .object(["kind": .string("agent"), "seq": .int(seq), "text": .string(text)])
                case .steps(let steps):
                    .object({
                        let n = Timeline.Counts(steps)
                        return [
                            "kind": .string("steps"), "seq": .int(item.id), "read": .int(Int64(n.read)), "edit": .int(Int64(n.edit)),
                            "run": .int(Int64(n.run)), "other": .int(Int64(n.other)),
                            "steps": .array(steps.map { .string("\($0.kind.rawValue) \($0.target)") }),
                        ]
                    }())
                case .review(let seq, let reviewer, let ok, let verdict, let issues, let summary):
                    .object([
                        "kind": .string("review"), "seq": .int(seq), "reviewer": .string(reviewer), "ok": .bool(ok),
                        "verdict": .string(verdict), "issues": .int(Int64(issues)), "summary": .string(summary),
                    ])
                case .fresh(let seq, let tokens, let window, let current):
                    .object([
                        "kind": .string("fresh"), "seq": .int(seq), "tokens": .int(tokens), "window": .int(window),
                        "current": .bool(current),
                    ])
                case .account(let seq, let note, let resetsAt):
                    .object([
                        "kind": .string("account"), "seq": .int(seq), "note": .string(note),
                        "resetsAt": resetsAt.map { .int($0) } ?? .null,
                    ])
                }
            }
            let items = t.items.map(json)
            #expect(items == c["items"].array, "\(c["name"].string)")
            #expect(t.activity.map { "\($0.kind.rawValue) \($0.target)" } ?? "" == c["activity"].string)
            #expect((t.diff.map { [$0.files, $0.insertions, $0.deletions].map { Int64($0) } } ?? []) == c["diff"].array.compactMap(\.int))
            #expect(t.closed == c["closed"].bool)
            #expect(t.earlier.count == Int(c["earlier"].int ?? 0), "\(c["name"].string)")
        }
    }

    @Test func pairingLinks() {
        for c in contract["pairing"]["valid"].array {
            let link = PairingLink(c["link"].string)
            #expect(link?.server.absoluteString == c["server"].string)
            #expect(link?.code == c["code"].string)
            #expect(link?.desktopKey.base64EncodedString() == c["key"].string)
            #expect(link?.secret.base64EncodedString() == c["secret"].string)
        }
        for c in contract["pairing"]["invalid"].array { #expect(PairingLink(c["link"].string) == nil, "\(c["why"].string)") }
    }

    @Test func appUpdates() throws {
        let rules = contract["appUpdate"]
        #expect(rules["everyMs"].int == AppUpdate.everyMs)
        #expect(rules["retryMs"].int == AppUpdate.retryMs)
        for c in rules["due"].array {
            #expect(AppUpdate.isDue(askedAt: c["askedAt"].int, answered: c["answered"].bool, now: c["now"].int!) == c["due"].bool, "\(c["why"].string)")
        }
        for c in rules["newer"].array {
            #expect(AppUpdate.isNewer(c["latest"].string, than: c["installed"].string) == c["newer"].bool, "\(c["latest"].string) > \(c["installed"].string)")
        }
        for c in rules["offers"].array {
            let offer = AppUpdate.offer(
                platform: c["platform"].string, fromPlay: c["fromPlay"].bool, installed: c["installed"].string,
                latest: try c["latest"].decoded(AppUpdate.Latest.self), dismissed: c["dismissed"] == .null ? nil : c["dismissed"].string)
            let expected = c["offer"] == .null ? nil : AppUpdate.Offer(version: c["offer"]["version"].string, url: URL(string: c["offer"]["url"].string)!)
            #expect(offer == expected, "\(c["why"].string)")
        }
        for link in rules["installLinks"]["yes"].array { #expect(AppUpdate.isInstallLink(link.string), "\(link.string)") }
        for link in rules["installLinks"]["no"].array { #expect(!AppUpdate.isInstallLink(link.string), "\(link.string)") }
    }

    @Test func plurals() {
        let dir = Repo.root.appending(path: "locales")
        for c in contract["plurals"]["cases"].array {
            // The cases are texts, not keys: a missing key comes back as itself.
            let t = Localizer(code: c["code"].string, directory: dir)
            #expect(t(c["text"].string, ["n": "\(c["n"].int ?? 0)"]) == c["expect"].string, "\(c["code"].string) \(c["n"].int ?? 0)")
        }
    }

    @Test func locales() {
        for c in contract["locales"].array { #expect(Localizer.match(c["tags"].array.map(\.string)) == c["code"].string) }
    }

    @Test func everyLanguageHasEveryKey() throws {
        let dir = Repo.root.appending(path: "locales")
        let base = try JSONDecoder().decode([String: String].self, from: Data(contentsOf: dir.appending(path: "en.json")))
        for (code, _) in Localizer.locales {
            let t = Localizer(code: code, directory: dir)
            #expect(t("mobile.send") != "mobile.send", "\(code)")
            let mine = try JSONDecoder().decode([String: String].self, from: Data(contentsOf: dir.appending(path: "\(code).json")))
            #expect(Set(mine.keys) == Set(base.keys), "\(code)")
        }
        let zh = Localizer(code: "zh-CN", directory: dir)
        #expect(zh("state.issues", ["count": "2"]) == "2 项需要处理")
        #expect(zh("no.such.key") == "no.such.key")
        #expect(zh.error("promptChanged") != "promptChanged" && zh.error("weird").contains("weird"))
        // The phone gets only the code, so a plugin's or host's name is never shown as a raw placeholder.
        for (code, _) in Localizer.locales {
            let t = Localizer(code: code, directory: dir)
            #expect(t.error("pluginUnavailable") == t("error.pluginUnavailableUnnamed") && !t.error("pluginUnavailable").contains("{"), "\(code)")
            #expect(t.error("hostTooOld") == t("error.hostTooOldUnnamed") && !t.error("hostTooOld").contains("{"), "\(code)")
            #expect(t.error("findingNotFound") == t("error.findingNotFoundUnnamed") && !t.error("findingNotFound").contains("{"), "\(code)")
            #expect(t.error("pathExists") == t("error.pathExistsUnnamed") && !t.error("pathExists").contains("{"), "\(code)")
        }
    }
}
