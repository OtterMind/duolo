import Foundation

// 列表页需要的全部内容，和 crates/duolo-core/src/wire.rs 一致。

public struct AgentOption: Codable, Hashable, Sendable {
    public var kind: String
    public var name: String
    /// 图标的颜色（插件的 `icon_color`，`#rrggbb`）；没有时用文字的颜色。
    public var color: String?
    /// Whether it can review in the background; nil from computers that don't say.
    public var reviews: Bool?
    /// In `Overview.agents`: installed only on a remote host, not on the computer; never offered for the computer's tasks.
    public var elsewhere: Bool = false
    /// For an agent added in the computer's Settings: the hash of its icon (`AgentIcon`), which the app hasn't built in.
    public var icon: String?

    public init(kind: String, name: String, color: String? = nil, reviews: Bool? = nil, elsewhere: Bool = false, icon: String? = nil) {
        self.kind = kind
        self.name = name
        self.color = color
        self.reviews = reviews
        self.elsewhere = elsewhere
        self.icon = icon
    }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        kind = try c.decode(String.self, forKey: .kind)
        name = try c.decode(String.self, forKey: .name)
        color = try c.decodeIfPresent(String.self, forKey: .color)
        reviews = try c.decodeIfPresent(Bool.self, forKey: .reviews)
        elsewhere = try c.value(.elsewhere, or: false)
        icon = try c.decodeIfPresent(String.self, forKey: .icon)
    }
}

public struct ProjectOverview: Codable, Hashable, Sendable, Identifiable {
    public var id: String
    public var name: String
    public var branch: String
    public var branches: [String]
    /// The remote host it is on, by name (a WSL distro, "Ubuntu"); nil for the computer itself.
    public var host: String? = nil
    /// Features the computer has (`Overview.features`) but this project's host doesn't yet.
    public var missing: [String] = []
    /// The agents installed on its remote host; empty for the computer's own projects and from old computers.
    public var agents: [AgentOption]?
    /// Its repositories by their folder in it, when it holds several (`Feature.multiRepo`): a new task's main one and
    /// the others it changes too.
    public var repos: [String] = []
    /// The branch a new task starts from in each of `repos`, by name, when the project sets one (`Feature.repoBases`).
    public var repoBases: [String: String] = [:]
    /// Quick tasks (no project, no git): listed after the others and named in the phone's language.
    public var quick: Bool = false

    /// What the lists show: the name, and the host for a remote project ("shop · Ubuntu").
    public var label: String { host.map { "\(name) · \($0)" } ?? name }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        id = try c.decode(String.self, forKey: .id)
        name = try c.decode(String.self, forKey: .name)
        branch = try c.value(.branch, or: "")
        branches = try c.value(.branches, or: [])
        host = try c.decodeIfPresent(String.self, forKey: .host)
        missing = try c.value(.missing, or: [])
        agents = try c.decodeIfPresent([AgentOption].self, forKey: .agents)
        repos = try c.value(.repos, or: [])
        repoBases = try c.value(.repoBases, or: [:])
        quick = try c.value(.quick, or: false)
    }
}

/// A project being added from a phone (`Overview.adding`): a clone's progress, or why it failed.
public struct AddingProject: Codable, Hashable, Sendable, Identifiable {
    /// The folder it goes to on the computer.
    public var name: String
    /// What is cloned; nil for a new empty folder.
    public var url: String?
    /// How far the clone is (0–100), when known.
    public var percent: Int?
    /// Why it failed, in the computer's words; nil while it runs.
    public var error: String?

    public var id: String { name }

    public init(name: String, url: String? = nil, percent: Int? = nil, error: String? = nil) {
        self.name = name
        self.url = url
        self.percent = percent
        self.error = error
    }
}

/// A folder on the computer (`DesktopMessage.folders`).
public struct FolderEntry: Codable, Hashable, Sendable, Identifiable {
    public var name: String
    /// Its whole path, sent back to browse into it or to add it (`Command.createProject`'s `path`).
    public var path: String
    /// It is a git repository.
    public var repo: Bool

    public var id: String { path }

    public init(name: String, path: String, repo: Bool = false) {
        self.name = name
        self.path = path
        self.repo = repo
    }

    private enum CodingKeys: String, CodingKey { case name, path, repo }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        name = try c.decode(String.self, forKey: .name)
        path = try c.decode(String.self, forKey: .path)
        repo = try c.value(.repo, or: false)
    }
}

/// A model an agent offers (`DesktopMessage.models`).
public struct ModelOverview: Codable, Hashable, Sendable, Identifiable {
    /// What the agent takes to pick it (`Command.createTask`'s `model`).
    public var id: String
    /// The agent's name for it; empty when it gives none.
    public var name: String
    public var description: String
    /// The one used when none is chosen.
    public var `default`: Bool

    /// What the lists show.
    public var label: String { name.isEmpty ? id : name }

    public init(id: String, name: String = "", description: String = "", default: Bool = false) {
        self.id = id
        self.name = name
        self.description = description
        self.default = `default`
    }

    private enum CodingKeys: String, CodingKey { case id, name, description, `default` }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        id = try c.decode(String.self, forKey: .id)
        name = try c.value(.name, or: "")
        description = try c.value(.description, or: "")
        `default` = try c.value(.default, or: false)
    }
}

public struct PromptOverview: Codable, Hashable, Sendable {
    /// 这条提示的事件编号，回答时带回去。
    public var seq: Int64
    public var question: String
    public var detail: String
    public var options: [String]
    /// A form instead of options: filled in and sent all at once (`Command.answerForm`).
    public var questions: [FormQuestion]

    private enum CodingKeys: String, CodingKey { case seq, question, detail, options, questions }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        seq = try c.decode(Int64.self, forKey: .seq)
        question = try c.decode(String.self, forKey: .question)
        detail = try c.value(.detail, or: "")
        options = try c.decode([String].self, forKey: .options)
        questions = try c.value(.questions, or: [])
    }

    public func encode(to encoder: Encoder) throws {
        var c = encoder.container(keyedBy: CodingKeys.self)
        try c.encode(seq, forKey: .seq)
        try c.encode(question, forKey: .question)
        try c.encode(detail, forKey: .detail)
        try c.encode(options, forKey: .options)
        if !questions.isEmpty { try c.encode(questions, forKey: .questions) }
    }
}

/// One question of a form an agent asks in chat mode (`Question` in crates/duolo-core/src/event.rs).
public struct FormQuestion: Codable, Hashable, Sendable {
    /// A short name for it, may be empty.
    public var header: String
    public var question: String
    /// May be empty: then only the user's own words answer it.
    public var options: [FormOption]
    /// Any number of options may be picked; otherwise one.
    public var multi: Bool
    /// The user may answer in their own words.
    public var other: Bool
    /// What the user writes is a secret: not shown as it is typed.
    public var secret: Bool
    public var textInput: FormTextInput?

    public init(
        header: String = "", question: String, options: [FormOption] = [], multi: Bool = false, other: Bool = false,
        secret: Bool = false, textInput: FormTextInput? = nil
    ) {
        self.header = header
        self.question = question
        self.options = options
        self.multi = multi
        self.other = other
        self.secret = secret
        self.textInput = textInput
    }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        header = try c.value(.header, or: "")
        question = try c.decode(String.self, forKey: .question)
        options = try c.value(.options, or: [])
        multi = try c.value(.multi, or: false)
        other = try c.value(.other, or: false)
        secret = try c.value(.secret, or: false)
        textInput = try c.decodeIfPresent(FormTextInput.self, forKey: .textInput)
    }

    /// Words may be written for it.
    public var takesWords: Bool { other || options.isEmpty }
}

public struct FormTextInput: Codable, Hashable, Sendable {
    public var multiline: Bool
    public var prefill: String
    public var placeholder: String
}

public struct FormOption: Codable, Hashable, Sendable {
    public var label: String
    public var description: String

    public init(label: String, description: String = "") {
        self.label = label
        self.description = description
    }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        label = try c.decode(String.self, forKey: .label)
        description = try c.value(.description, or: "")
    }
}

/// The answer to one `FormQuestion`: the options picked (from 0) and the user's own words, either may be empty.
/// The rules are the contract's (`forms` in mobile/contract/behavior.json).
public struct FormAnswer: Codable, Hashable, Sendable {
    public var picked: [Int]
    public var text: String

    private enum CodingKeys: String, CodingKey { case picked, text }

    public init(picked: [Int] = [], text: String = "") {
        self.picked = picked
        self.text = text
    }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        picked = try c.value(.picked, or: [])
        text = try c.value(.text, or: "")
    }

    public func encode(to encoder: Encoder) throws {
        var c = encoder.container(keyedBy: CodingKeys.self)
        if !picked.isEmpty { try c.encode(picked, forKey: .picked) }
        if !text.isEmpty { try c.encode(text, forKey: .text) }
    }

    /// It answers `question`: the options exist, no repeats, at most one unless multi-select, words only where they
    /// are taken, and something is answered.
    public func fits(_ question: FormQuestion) -> Bool {
        let words = !text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
        let optionsFit = Set(picked).count == picked.count && picked.allSatisfy { question.options.indices.contains($0) }
            && (question.multi || picked.count <= 1)
        return optionsFit && (!words || question.takesWords) && (words || !picked.isEmpty || question.textInput != nil)
    }

    /// Tapping option `i`: ticks or unticks it in a multi-select; in a single choice picks it (again: unpicks it) and
    /// drops the words written.
    public func toggled(_ i: Int, in question: FormQuestion) -> FormAnswer {
        if question.multi {
            let next = picked.contains(i) ? picked.filter { $0 != i } : (picked + [i]).sorted()
            return FormAnswer(picked: next, text: text)
        }
        return FormAnswer(picked: picked.first == i ? [] : [i])
    }

    /// Words written: in a single choice they stand instead of the picked option; in a multi-select they go with the
    /// ticked ones.
    public func written(_ words: String, in question: FormQuestion) -> FormAnswer {
        if question.multi { return FormAnswer(picked: picked, text: words) }
        let blank = words.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
        return FormAnswer(picked: blank ? picked : [], text: words)
    }

    public func sent(for question: FormQuestion) -> FormAnswer {
        question.textInput == nil ? FormAnswer(picked: picked, text: text.trimmingCharacters(in: .whitespacesAndNewlines)) : self
    }
}

public struct ReviewOverview: Codable, Hashable, Sendable {
    public var finishedAt: Int64
    public var ok: Bool
    public var verdict: String
    public var issues: Int
    public var summary: String
    /// 第几轮，旧的电脑不发时是 1。
    public var round: Int
    /// 谁审的（Agent 的种类）、为什么审。
    public var reviewer: String?
    public var reason: String?
    /// 逐条问题；结论没照格式写时为空，只显示整段结论。
    public var findings: [FindingOverview]
    /// What the user asked the reviewer to look at.
    public var focus: String?
    /// Earlier rounds the computer still keeps, oldest first (`PhoneMessage.reviewRound`).
    public var truncated: Bool = false
    public var earlier: [Int]
    /// The base branch this round compared with, when the task has been based on another since: its verdict is not
    /// about the current change. Older computers don't send it.
    public var staleBase: String?
    /// In a window the findings are left out and only counted here; they are read with `PhoneMessage.reviewRound`
    /// for `round` (`SyncEngine` fills them in).
    public var brief: ReviewBrief?

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        finishedAt = try c.decode(Int64.self, forKey: .finishedAt)
        ok = try c.decode(Bool.self, forKey: .ok)
        verdict = try c.decode(String.self, forKey: .verdict)
        issues = try c.value(.issues, or: 0)
        summary = try c.value(.summary, or: "")
        round = max(1, try c.value(.round, or: 1))
        reviewer = try c.decodeIfPresent(String.self, forKey: .reviewer)
        reason = try c.decodeIfPresent(String.self, forKey: .reason)
        findings = try c.value(.findings, or: [])
        focus = try c.decodeIfPresent(String.self, forKey: .focus)
        truncated = try c.value(.truncated, or: false)
        earlier = try c.value(.earlier, or: [])
        staleBase = try c.decodeIfPresent(String.self, forKey: .staleBase)
        brief = try c.decodeIfPresent(ReviewBrief.self, forKey: .brief)
    }
}

/// The findings a window's review left out, counted.
public struct ReviewBrief: Codable, Hashable, Sendable {
    public var findings: Int
    /// The writer declined to fix them and the user hasn't decided (`awaitsYou`).
    public var waiting: Int
    /// Of `waiting`, the ones not looked at as they are now.
    public var unlooked: Int
    /// The writer answered some: reviewing again is a recheck.
    public var answered: Bool
    /// The findings' version: changes when any of them does, and only then.
    public var v: String

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        findings = try c.value(.findings, or: 0)
        waiting = try c.value(.waiting, or: 0)
        unlooked = try c.value(.unlooked, or: 0)
        answered = try c.value(.answered, or: false)
        v = try c.value(.v, or: "")
    }
}

/// 审阅的一条问题，和写代码的 Agent 的回应、你的决定。
public struct FindingOverview: Codable, Hashable, Sendable, Identifiable {
    public var revision: Int64?
    public var id: Int
    /// `critical`、`suggestion` 或 `style`。
    public var severity: String
    public var location: String?
    public var text: String
    /// 改了（true）、不改（false，理由在 `note`）；还没回应时为空。
    public var fixed: Bool?
    public var note: String
    /// `accepted`（同意不改）或 `must_fix`（还是要改）。
    public var decision: String?
    /// 还要处理：没改，也没有被同意不改。
    public var open: Bool
    /// Handed to an agent to fix already.
    public var sent: Bool
    /// Handed back and waiting on the computer to reach the agent: not handed back again meanwhile. Older computers
    /// leave it out.
    public var queued = false
    /// Goes back to be fixed by default: P0, or an unverified possible blocker. Older computers leave it out.
    public var blocking: Bool?
    /// Looked at as it is now, the review closed (`Command.findingsLooked`): it no longer waits in Duolo Bot's list.
    public var looked = false

    /// 等你决定：它说不改，你还没表态。
    public var awaitsYou: Bool { open && fixed == false }
    /// Still for the writer to handle, and not sent back already (a "fix it anyway" went back on its own) nor waiting
    /// to be.
    public var toSend: Bool { open && fixed == nil && decision != "must_fix" && !sent && !queued }
    /// Goes back to be fixed by default; on an older computer that doesn't say, only P0 does.
    public var goesBack: Bool { blocking ?? (severity == "critical") }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        id = try c.decode(Int.self, forKey: .id)
        revision = try c.decodeIfPresent(Int64.self, forKey: .revision)
        severity = try c.value(.severity, or: "suggestion")
        location = try c.decodeIfPresent(String.self, forKey: .location)
        text = try c.value(.text, or: "")
        fixed = try c.decodeIfPresent(Bool.self, forKey: .fixed)
        note = try c.value(.note, or: "")
        decision = try c.decodeIfPresent(String.self, forKey: .decision)
        open = try c.value(.open, or: false)
        sent = try c.value(.sent, or: false)
        queued = try c.value(.queued, or: false)
        blocking = try c.decodeIfPresent(Bool.self, forKey: .blocking)
        looked = try c.value(.looked, or: false)
    }
}

extension ReviewOverview {
    /// Findings waiting for the user's decision, as counted in a window (`brief`: the findings read for it may be a little
    /// behind), else as they are here.
    public var waitingCount: Int { brief?.waiting ?? findings.filter(\.awaitsYou).count }
    /// Of those, the ones not looked at as they are now.
    public var unlookedCount: Int { brief?.unlooked ?? findings.filter { $0.awaitsYou && !$0.looked }.count }
    /// The writer answered some findings: reviewing again is a recheck.
    public var answered: Bool { brief?.answered ?? findings.contains { $0.fixed != nil } }
    /// The version of the findings a window left out, the task's `v` from a computer that doesn't give one.
    public func findingsVersion(of task: TaskOverview) -> String { brief.map(\.v).flatMap { $0.isEmpty ? nil : $0 } ?? task.v }
    /// Its findings were left out of the overview and aren't here yet.
    public var findingsLeftOut: Bool { findings.isEmpty && (brief?.findings ?? 0) > 0 }

    /// What goes back to be fixed unless the user picks otherwise: the P0 ones and unverified possible blockers not
    /// sent yet; none when the reviewer says the approach itself needs rethinking (mobile/contract/behavior.json
    /// `findingPicks`).
    public var defaultPicks: Set<Int> {
        verdict == "rework" ? [] : Set(findings.filter { $0.toSend && $0.goesBack }.map(\.id))
    }
}

/// 调度 bot 拆出来的方案。
public struct PlanOverview: Codable, Hashable, Sendable, Identifiable {
    public var id: Int64
    public var title: String
    /// Unix 毫秒，按它插进和 bot 的对话。
    public var createdAt: Int64
    public var items: [PlanItemOverview]
    /// 新建、删除的定时任务。
    public var automations: [PlanAutomationOverview]
    /// Generic actions (clean, archive…), after tasks and automations.
    public var actions: [PlanActionOverview]
    /// Actions Duolo Bot ran on its own under the settings, not a plan waiting for approval.
    public var direct: Bool
    /// Started without approval because the autonomy setting allowed it.
    public var auto: Bool
    public var agreement: String?
    public var conflicts: [String]
    /// `proposed`（等你批准）、`approved`、`discarded`。
    public var status: String

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        id = try c.decode(Int64.self, forKey: .id)
        title = try c.value(.title, or: "")
        createdAt = try c.value(.createdAt, or: 0)
        items = try c.value(.items, or: [])
        automations = try c.value(.automations, or: [])
        actions = try c.value(.actions, or: [])
        direct = try c.value(.direct, or: false)
        auto = try c.value(.auto, or: false)
        agreement = try c.decodeIfPresent(String.self, forKey: .agreement)
        conflicts = try c.value(.conflicts, or: [])
        status = try c.value(.status, or: "proposed")
    }
}

public struct PlanItemOverview: Codable, Hashable, Sendable {
    public var title: String
    public var project: String?
    /// 接着做的已有任务。
    public var task: Int64?
    public var writer: AgentOption
    public var reviewer: AgentOption
    public var review: Bool
    public var files: [String]
    /// 批准后建好的任务。
    public var created: Int64?
    /// 交给写代码的 Agent 的需求，只在等批准时有。
    public var prompt: String?
    /// 为什么（不）审阅，只在等批准时有。
    public var reviewNote: String?
    /// Unticked when approved.
    public var skipped: Bool

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        title = try c.value(.title, or: "")
        project = try c.decodeIfPresent(String.self, forKey: .project)
        task = try c.decodeIfPresent(Int64.self, forKey: .task)
        writer = try c.decode(AgentOption.self, forKey: .writer)
        reviewer = try c.decode(AgentOption.self, forKey: .reviewer)
        review = try c.value(.review, or: true)
        files = try c.value(.files, or: [])
        created = try c.decodeIfPresent(Int64.self, forKey: .created)
        prompt = try c.decodeIfPresent(String.self, forKey: .prompt)
        reviewNote = try c.decodeIfPresent(String.self, forKey: .reviewNote)
        skipped = try c.value(.skipped, or: false)
    }
}

/// One action in a plan: the title and detail the desktop wrote (translated), shown as is.
public struct PlanActionOverview: Codable, Hashable, Sendable {
    public var kind: String
    public var title: String
    public var detail: String
    /// The task it concerns.
    public var task: Int64?
    /// `read`, `reversible`, `hard`, `external`; null for an unknown action.
    public var risk: String?
    public var reason: String?
    /// Once run: `done`, `failed`, `skipped`; null before.
    public var status: String?
    /// What was done, or why it failed.
    public var note: String

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        kind = try c.value(.kind, or: "")
        title = try c.value(.title, or: "")
        detail = try c.value(.detail, or: "")
        task = try c.decodeIfPresent(Int64.self, forKey: .task)
        risk = try c.decodeIfPresent(String.self, forKey: .risk)
        reason = try c.decodeIfPresent(String.self, forKey: .reason)
        status = try c.decodeIfPresent(String.self, forKey: .status)
        note = try c.value(.note, or: "")
    }
}

/// 方案里的一个定时任务：新建，或者删除（`remove`，这时名字和时间表是它现在的）。
public struct PlanAutomationOverview: Codable, Hashable, Sendable {
    public var remove: Bool
    public var name: String
    /// 5 段的 cron，按电脑的时区。
    public var cron: String
    public var project: String?
    public var task: Int64?
    /// 接下来几次的时间（Unix 毫秒）。
    public var nextRuns: [Int64]
    /// 每次交给 Agent 的需求，只在等批准时有。
    public var prompt: String?
    /// 批准后建好的定时任务编号。
    public var created: Int64?
    /// Unticked when approved.
    public var skipped: Bool

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        remove = try c.value(.remove, or: false)
        name = try c.value(.name, or: "")
        cron = try c.value(.cron, or: "")
        project = try c.decodeIfPresent(String.self, forKey: .project)
        task = try c.decodeIfPresent(Int64.self, forKey: .task)
        nextRuns = try c.value(.nextRuns, or: [])
        prompt = try c.decodeIfPresent(String.self, forKey: .prompt)
        created = try c.decodeIfPresent(Int64.self, forKey: .created)
        skipped = try c.value(.skipped, or: false)
    }
}

/// 一个定时任务和最近几次的结果（新的在前）。
public struct AutomationOverview: Codable, Hashable, Sendable, Identifiable {
    public var id: Int64
    public var name: String
    /// 5 段的 cron，按电脑的时区。
    public var cron: String
    public var enabled: Bool
    /// 连续失败好几次被自动暂停的。
    public var autoPaused: Bool
    /// 下一次（Unix 毫秒）。
    public var nextRunAt: Int64?
    /// 每次在哪个项目里新建任务（项目名）；不针对哪个项目的没有。
    public var project: String?
    public var task: Int64?
    public var prompt: String
    public var runs: [AutomationRunOverview]

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        id = try c.decode(Int64.self, forKey: .id)
        name = try c.value(.name, or: "")
        cron = try c.value(.cron, or: "")
        enabled = try c.value(.enabled, or: true)
        autoPaused = try c.value(.autoPaused, or: false)
        nextRunAt = try c.decodeIfPresent(Int64.self, forKey: .nextRunAt)
        project = try c.decodeIfPresent(String.self, forKey: .project)
        task = try c.decodeIfPresent(Int64.self, forKey: .task)
        prompt = try c.value(.prompt, or: "")
        runs = try c.value(.runs, or: [])
    }
}

/// 定时任务的一次执行。`status`：`ok`、`attention`、`failed`、`waiting`、还在做的 `running`、
/// 没执行的 `skipped`（原因在 `reason`）、没建成任务的 `error`。
public struct AutomationRunOverview: Codable, Hashable, Sendable {
    /// Unix 毫秒。
    public var at: Int64
    public var task: Int64?
    public var status: String
    public var reason: String?
    public var summary: String

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        at = try c.value(.at, or: 0)
        task = try c.decodeIfPresent(Int64.self, forKey: .task)
        status = try c.value(.status, or: "running")
        reason = try c.decodeIfPresent(String.self, forKey: .reason)
        summary = try c.value(.summary, or: "")
    }
}

public struct DiffOverview: Codable, Hashable, Sendable {
    public var files: Int
    public var insertions: Int
    public var deletions: Int

    public init(files: Int, insertions: Int, deletions: Int) {
        self.files = files
        self.insertions = insertions
        self.deletions = deletions
    }
}

/// A message of the user's an agent in chat mode has not read yet: not in the conversation (`TaskOverview.unread`).
public struct UnreadMessage: Codable, Hashable, Sendable, Identifiable {
    /// Which one, for `Command.withdrawMessage` and `.sendMessageNow`.
    public var id: Int64
    /// Its beginning (`limit` characters).
    public var text: String
    public var images: Int
    /// It doesn't go by itself: the user stopped the agent since.
    public var held: Bool
    public var removable: Bool

    /// As much of a long one as the computer sends, in Unicode scalars.
    static let limit = 500

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        id = try c.decode(Int64.self, forKey: .id)
        text = try c.value(.text, or: "")
        images = try c.value(.images, or: 0)
        held = try c.value(.held, or: false)
        removable = try c.value(.removable, or: false)
    }

    /// Whether this is the message `sent` from here, whose words may be longer.
    public func says(_ sent: String) -> Bool {
        let cut = String(String.UnicodeScalarView(sent.trimmingCharacters(in: .whitespacesAndNewlines).unicodeScalars.prefix(Self.limit)))
        return cut.trimmingCharacters(in: .whitespacesAndNewlines) == text.trimmingCharacters(in: .whitespacesAndNewlines)
    }

    /// Which of the messages `sent` from here to a task, in that order, are among its `unread` ones: from then on the
    /// computer shows them, and one it no longer lists was read or taken back. Each is a message of its own; `counted`:
    /// those an earlier one was, kept for the next time.
    public static func listed(_ sent: [String], in unread: [UnreadMessage], counted: inout Set<Int64>) -> Set<Int> {
        counted.formIntersection(unread.map(\.id))
        var found: Set<Int> = []
        for (at, text) in sent.enumerated() {
            guard let message = unread.first(where: { !counted.contains($0.id) && $0.says(text) }) else { continue }
            counted.insert(message.id)
            found.insert(at)
        }
        return found
    }
}

public struct TaskOverview: Codable, Hashable, Sendable, Identifiable {
    public var id: Int64
    public var project: String
    public var title: String
    public var untitled: Bool
    public var branch: String
    public var status: String
    /// 列表上显示的状态，电脑按 crates/duolo-core/src/wire.rs 的 `TaskState` 算好；不认识的当作未启动。
    public var state: String
    /// 改的是项目里的哪个仓库；项目本身就是仓库时为空。
    public var repo: String
    /// The remote host it runs on, by name; nil for the computer itself. Its number is the computer's for it.
    public var host: String? = nil
    public var writer: AgentOption
    public var reviewer: AgentOption
    public var updatedAt: Int64
    public var since: Int64
    public var last: String
    public var prompt: PromptOverview?
    public var reviewingSince: Int64?
    /// The running review, by its `review_started` event (`Command.cancelReview` names it).
    public var reviewRun: Int64?
    public var review: ReviewOverview?
    public var diff: DiffOverview?
    public var seq: Int64
    /// 在等用户、可是电脑认不出要选什么时，终端底部的画面：照着它按键回答（`Command.pressKeys`）。
    public var screen: String?
    /// 由哪个定时任务建的（定时任务的名字）。
    public var automation: String?
    /// Runs in the project folder itself: it can only be relayed, not reviewed or forked.
    public var inPlace: Bool = false
    /// Agents that worked on it before and would pick their own conversation back up when relayed to.
    public var resumable: [String] = []
    /// The account its writer uses (`AccountOverview.id`); nil when its agent has no accounts to pick from.
    public var account: String? = nil
    /// The writer has a saved account for its next launch.
    public var accountPinned: Bool = false
    /// The saved account token can differ from the live one. Older computers only send the flag.
    public var pinnedAccount: String?
    /// How many times its writer was given work since the computer's Duolo started; a relay names the one the user saw.
    public var turn: Int64 = 0
    /// What it waits on the user for, one key per thing with its version (a push's `Notice.keys`); empty from old
    /// computers.
    public var waiting: [String] = []
    /// The computer can't read what its writer says (an agent in the terminal whose record it doesn't read): the
    /// conversation has only what was sent to it. False from old computers.
    public var repliesUnseen: Bool = false
    /// The user's messages its writer has not read yet (chat mode), in the order they go; empty from old computers.
    public var unread: [UnreadMessage] = []
    /// Its version in a window: changes whenever anything of the task does, what was cut from the row included. Empty
    /// in a whole overview.
    public var v: String = ""

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        id = try c.decode(Int64.self, forKey: .id)
        project = try c.decode(String.self, forKey: .project)
        title = try c.decode(String.self, forKey: .title)
        untitled = try c.value(.untitled, or: false)
        branch = try c.value(.branch, or: "")
        status = try c.decode(String.self, forKey: .status)
        state = try c.value(.state, or: "not_started")
        repo = try c.value(.repo, or: "")
        host = try c.decodeIfPresent(String.self, forKey: .host)
        writer = try c.decode(AgentOption.self, forKey: .writer)
        reviewer = try c.decode(AgentOption.self, forKey: .reviewer)
        updatedAt = try c.decode(Int64.self, forKey: .updatedAt)
        since = try c.value(.since, or: 0)
        last = try c.value(.last, or: "")
        prompt = try c.decodeIfPresent(PromptOverview.self, forKey: .prompt)
        reviewingSince = try c.decodeIfPresent(Int64.self, forKey: .reviewingSince)
        reviewRun = try c.decodeIfPresent(Int64.self, forKey: .reviewRun)
        review = try c.decodeIfPresent(ReviewOverview.self, forKey: .review)
        diff = try c.decodeIfPresent(DiffOverview.self, forKey: .diff)
        seq = try c.value(.seq, or: 0)
        screen = try c.decodeIfPresent(String.self, forKey: .screen)
        automation = try c.decodeIfPresent(String.self, forKey: .automation)
        inPlace = try c.value(.inPlace, or: false)
        resumable = try c.value(.resumable, or: [])
        account = try c.decodeIfPresent(String.self, forKey: .account)
        accountPinned = try c.value(.accountPinned, or: false)
        pinnedAccount = try c.decodeIfPresent(String.self, forKey: .pinnedAccount)
        turn = try c.value(.turn, or: 0)
        waiting = try c.value(.waiting, or: [])
        repliesUnseen = try c.value(.repliesUnseen, or: false)
        unread = try c.value(.unread, or: [])
        v = try c.value(.v, or: "")
    }
}

public struct Overview: Codable, Hashable, Sendable {
    public var rev: Int64
    public var projects: [ProjectOverview]
    public var tasks: [TaskOverview]
    public var agents: [AgentOption]
    public var writer: String
    public var reviewer: String
    public var reviewsDisabled: Bool
    public var dispatchDisabled: Bool
    public var automationsDisabled: Bool
    /// 电脑上的语音设置，手机说话时照着用。
    public var voice: VoiceOverview
    /// 调度 bot 的任务：置顶，不放进任务列表。
    public var bot: Int64?
    /// bot 拆出来的方案，按提出的先后。
    public var plans: [PlanOverview]
    /// 定时任务。
    public var automations: [AutomationOverview]
    /// Legacy payload retained for older computers and cached overviews. Never applied to the UI.
    public var theme: PhoneTheme?
    /// What the bot can do and its follow-ups, for the + by its input; nil from computers that don't send it.
    public var botHome: BotHomeOverview?
    /// The bot asks you to pick one of a few options (contract `botAsk`).
    public var botAsk: BotAskOverview?
    /// What the computer can do beyond the first version (`Feature`); empty from old computers.
    public var features: [String]
    /// What waits for the user on the computer and its hosts, for the app icon, as the computer counts it; nil from old
    /// computers. `badgeAt`: when it was counted (the computer's clock), to keep the newer of it and a push's.
    public var badge: Int? = nil
    public var noticeAt: Int64 = 0
    public var badgeAt: Int64 = 0
    /// A window (`PhoneFeature.overviewWindow`): how many tasks of each project (by id) were left out of it, read with
    /// `PhoneMessage.taskPage`. Nil in a whole overview.
    public var older: [String: Int]? = nil
    /// A window: how many plans were left out of it, read with `PhoneMessage.planHistory`.
    public var olderPlans: Int = 0
    /// Projects being added from a phone (`Command.createProject`); one that is in leaves the list.
    public var adding: [AddingProject] = []

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        rev = try c.decode(Int64.self, forKey: .rev)
        projects = try c.value(.projects, or: [])
        tasks = try c.value(.tasks, or: [])
        agents = try c.value(.agents, or: [])
        writer = try c.value(.writer, or: "")
        reviewer = try c.value(.reviewer, or: "")
        dispatchDisabled = try c.value(.dispatchDisabled, or: false)
        automationsDisabled = try c.value(.automationsDisabled, or: false)
        reviewsDisabled = try c.value(.reviewsDisabled, or: false)
        voice = try c.value(.voice, or: VoiceOverview())
        bot = try c.decodeIfPresent(Int64.self, forKey: .bot)
        plans = try c.value(.plans, or: [])
        automations = try c.value(.automations, or: [])
        theme = try? c.decodeIfPresent(PhoneTheme.self, forKey: .theme)
        botHome = try? c.decodeIfPresent(BotHomeOverview.self, forKey: .botHome)
        botAsk = try? c.decodeIfPresent(BotAskOverview.self, forKey: .botAsk)
        features = (try? c.decodeIfPresent([String].self, forKey: .features)) ?? []
        badge = try c.decodeIfPresent(Int.self, forKey: .badge)
        noticeAt = try c.value(.noticeAt, or: 0)
        badgeAt = try c.value(.badgeAt, or: 0)
        older = try? c.decodeIfPresent([String: Int].self, forKey: .older)
        olderPlans = try c.value(.olderPlans, or: 0)
        adding = (try? c.decodeIfPresent([AddingProject].self, forKey: .adding)) ?? []
    }
}

/// The bot's question with its options; `at` (Unix milliseconds) tells one question from the next.
public struct BotAskOverview: Codable, Hashable, Sendable {
    public var at: Int64
    public var question: String
    public var options: [String]

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        at = try c.value(.at, or: 0)
        question = try c.value(.question, or: "")
        options = try c.value(.options, or: [])
    }
}

/// The bot's home (crates/duolo-core/src/wire.rs `BotHomeOverview`): capabilities by group, shortcuts, follow-ups.
public struct BotHomeOverview: Codable, Hashable, Sendable {
    public var groups: [BotGroupOverview]
    public var quick: [String]
    public var wakes: [BotWakeOverview]

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        groups = try c.value(.groups, or: [])
        quick = try c.value(.quick, or: [])
        wakes = try c.value(.wakes, or: [])
    }
}

public struct BotGroupOverview: Codable, Hashable, Sendable, Identifiable {
    public var id: String
    public var title: String
    public var entries: [BotEntryOverview]

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        id = try c.value(.id, or: "")
        title = try c.value(.title, or: "")
        entries = try c.value(.entries, or: [])
    }
}

/// Picking it fills the input with `say`, or sends it when `send`.
public struct BotEntryOverview: Codable, Hashable, Sendable, Identifiable {
    public var id: String
    public var icon: String
    public var title: String
    public var body: String
    public var say: String
    public var send: Bool

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        id = try c.value(.id, or: "")
        icon = try c.value(.icon, or: "")
        title = try c.value(.title, or: "")
        body = try c.value(.body, or: "")
        say = try c.value(.say, or: "")
        send = try c.value(.send, or: false)
    }
}

public struct BotWakeOverview: Codable, Hashable, Sendable, Identifiable {
    public var id: Int64
    public var message: String
    public var when: String

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        id = try c.decode(Int64.self, forKey: .id)
        message = try c.value(.message, or: "")
        when = try c.value(.when, or: "")
    }
}

/// The computer's theme as phone colors (docs/plugin-p0.md 五.6): name → `#rrggbb`, one set per appearance.
/// Names are the ones in `Palette` (bg, raised, text, green, wait…); unknown names and unreadable values are ignored.
public struct PhoneTheme: Codable, Hashable, Sendable {
    public var light: [String: String]
    public var dark: [String: String]

    public init(light: [String: String] = [:], dark: [String: String] = [:]) {
        self.light = light
        self.dark = dark
    }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        light = Self.strings(try? c.decodeIfPresent(JSONValue.self, forKey: .light))
        dark = Self.strings(try? c.decodeIfPresent(JSONValue.self, forKey: .dark))
    }

    /// The string entries of an object; anything else in it, or a set that is not an object, is dropped.
    private static func strings(_ value: JSONValue??) -> [String: String] {
        guard case .object(let entries)?? = value else { return [:] }
        return entries.compactMapValues { if case .string(let s) = $0 { s } else { nil } }
    }

    /// The readable colors for one appearance, as `0xRRGGBB`.
    public func colors(dark: Bool) -> [String: UInt32] {
        (dark ? self.dark : light).compactMapValues(Self.rgb)
    }

    /// `#rrggbb` → `0xRRGGBB`; anything else is nil.
    public static func rgb(_ hex: String) -> UInt32? {
        guard hex.hasPrefix("#"), hex.count == 7, hex.dropFirst().allSatisfy(\.isHexDigit) else { return nil }
        return UInt32(hex.dropFirst(), radix: 16)
    }
}

/// 语音设置：要认准的词、说完后是否整理成指令（电脑端设置 → 语音）。
public struct VoiceOverview: Codable, Hashable, Sendable {
    public var disabled = false
    public var organize = false
    public var words: [String] = []

    public init() {}

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        disabled = try c.value(.disabled, or: false)
        organize = try c.value(.organize, or: false)
        words = try c.value(.words, or: [])
    }
}

/// The accounts of a computer's agents and their usage (crates/duolo-core/src/wire.rs `AccountsOverview`).
public struct AccountsOverview: Codable, Hashable, Sendable {
    /// When the computer put it together (Unix milliseconds): the latest wins.
    public var at: Int64
    public var autoSwitch: Bool
    public var agents: [AgentAccounts]
    /// The request it answers (`PhoneMessage.accounts`'s `request`); nil from old computers.
    public var request: String? = nil
    /// The answer once sign-ins and usage were checked, the last to its request; false for the one from what the
    /// computer knew at once.
    public var checked: Bool = false

    public init(at: Int64, autoSwitch: Bool, agents: [AgentAccounts], request: String? = nil, checked: Bool = false) {
        self.at = at
        self.autoSwitch = autoSwitch
        self.agents = agents
        self.request = request
        self.checked = checked
    }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        at = try c.decode(Int64.self, forKey: .at)
        autoSwitch = try c.value(.autoSwitch, or: false)
        agents = try c.value(.agents, or: [])
        request = try c.decodeIfPresent(String.self, forKey: .request)
        checked = try c.value(.checked, or: false)
    }
}

public struct AgentAccounts: Codable, Hashable, Sendable {
    public var agent: AgentOption
    /// Whether usage can be read for this agent.
    public var usage: Bool
    public var accounts: [AccountOverview]

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        agent = try c.decode(AgentOption.self, forKey: .agent)
        usage = try c.value(.usage, or: false)
        accounts = try c.value(.accounts, or: [])
    }
}

/// One account; its folder stays on the computer (`id` is a hash of it, empty for the default account).
public struct AccountOverview: Codable, Hashable, Sendable, Identifiable {
    public var id: String
    /// `default`, `duolo`, or the other app's name.
    public var source: String
    /// The name the user gave it on the computer, shown instead of the email; empty for none.
    public var name: String
    /// Its number when neither is known ("Account 2"); nil from an older computer: its place in the list then.
    public var number: Int?
    /// The user left it out of switching automatically.
    public var paused: Bool
    public var email: String
    public var signedIn: Bool?
    public var chosen: Bool
    /// Running agents that use it now.
    public var inUse: Int
    /// When it ran out (Unix milliseconds); auto-switching skips it for an hour.
    public var exhaustedAt: Int64?
    public var plan: String?
    public var windows: [UsageWindowOverview]
    public var extra: ExtraUsageOverview?
    public var resetCredits: Int?
    /// When the subscription renews (Unix milliseconds).
    public var renewsAt: Int64?
    /// When the usage shown was read (Unix milliseconds); nil while it is being checked.
    public var checkedAt: Int64?
    /// `signedOut` or `failed`.
    public var problem: String?

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        id = try c.decode(String.self, forKey: .id)
        source = try c.value(.source, or: "")
        name = try c.value(.name, or: "")
        number = try c.decodeIfPresent(Int.self, forKey: .number)
        paused = try c.value(.paused, or: false)
        email = try c.value(.email, or: "")
        signedIn = try c.decodeIfPresent(Bool.self, forKey: .signedIn)
        chosen = try c.value(.chosen, or: false)
        inUse = try c.value(.inUse, or: 0)
        exhaustedAt = try c.decodeIfPresent(Int64.self, forKey: .exhaustedAt)
        plan = try c.decodeIfPresent(String.self, forKey: .plan)
        windows = try c.value(.windows, or: [])
        extra = try c.decodeIfPresent(ExtraUsageOverview.self, forKey: .extra)
        resetCredits = try c.decodeIfPresent(Int.self, forKey: .resetCredits)
        renewsAt = try c.decodeIfPresent(Int64.self, forKey: .renewsAt)
        checkedAt = try c.decodeIfPresent(Int64.self, forKey: .checkedAt)
        problem = try c.decodeIfPresent(String.self, forKey: .problem)
    }
}

/// A usage window as the computer worked it out (level and pace included).
public struct UsageWindowOverview: Codable, Hashable, Sendable {
    /// 300 is five hours, 10080 a week.
    public var minutes: Int
    /// Counts only this model; nil for all models together.
    public var model: String?
    /// 0–100.
    public var percent: Double
    public var resetsAt: Int64?
    /// `normal`, `warning` or `critical`.
    public var level: String
    /// At this pace it runs out then, before it resets.
    public var runsOutAt: Int64?
}

/// Usage paid for beyond the plan.
public enum ExtraUsageOverview: Codable, Hashable, Sendable {
    case spend(currency: String, spent: Double, limit: Double?)
    case credits(balance: Double, unlimited: Bool)
    /// Money paid in ahead and left.
    case balance(currency: String, balance: Double)
    case unknown

    private enum Keys: String, CodingKey { case kind, currency, spent, limit, balance, unlimited }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: Keys.self)
        switch try c.decode(String.self, forKey: .kind) {
        case "spend":
            self = .spend(
                currency: try c.decode(String.self, forKey: .currency), spent: try c.decode(Double.self, forKey: .spent),
                limit: try c.decodeIfPresent(Double.self, forKey: .limit))
        case "credits":
            self = .credits(balance: try c.decode(Double.self, forKey: .balance), unlimited: try c.value(.unlimited, or: false))
        case "balance":
            self = .balance(currency: try c.decode(String.self, forKey: .currency), balance: try c.decode(Double.self, forKey: .balance))
        default: self = .unknown
        }
    }

    public func encode(to encoder: Encoder) throws {
        var c = encoder.container(keyedBy: Keys.self)
        switch self {
        case .spend(let currency, let spent, let limit):
            try c.encode("spend", forKey: .kind)
            try c.encode(currency, forKey: .currency)
            try c.encode(spent, forKey: .spent)
            try c.encodeIfPresent(limit, forKey: .limit)
        case .credits(let balance, let unlimited):
            try c.encode("credits", forKey: .kind)
            try c.encode(balance, forKey: .balance)
            try c.encode(unlimited, forKey: .unlimited)
        case .balance(let currency, let balance):
            try c.encode("balance", forKey: .kind)
            try c.encode(currency, forKey: .currency)
            try c.encode(balance, forKey: .balance)
        case .unknown:
            try c.encode("unknown", forKey: .kind)
        }
    }
}
