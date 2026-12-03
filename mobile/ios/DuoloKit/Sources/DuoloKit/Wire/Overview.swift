import Foundation

// 列表页需要的全部内容，和 crates/duolo-core/src/wire.rs 一致。

public struct AgentOption: Codable, Hashable, Sendable {
    public var kind: String
    public var name: String
    /// 图标的颜色（插件的 `icon_color`，`#rrggbb`）；没有时用文字的颜色。
    public var color: String?

    public init(kind: String, name: String, color: String? = nil) {
        self.kind = kind
        self.name = name
        self.color = color
    }
}

public struct ProjectOverview: Codable, Hashable, Sendable, Identifiable {
    public var id: String
    public var name: String
    public var branch: String
    public var branches: [String]

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        id = try c.decode(String.self, forKey: .id)
        name = try c.decode(String.self, forKey: .name)
        branch = try c.value(.branch, or: "")
        branches = try c.value(.branches, or: [])
    }
}

public struct PromptOverview: Codable, Hashable, Sendable {
    /// 这条提示的事件编号，回答时带回去。
    public var seq: Int64
    public var question: String
    public var detail: String
    public var options: [String]

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        seq = try c.decode(Int64.self, forKey: .seq)
        question = try c.decode(String.self, forKey: .question)
        detail = try c.value(.detail, or: "")
        options = try c.decode([String].self, forKey: .options)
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
    }
}

/// 审阅的一条问题，和写代码的 Agent 的回应、你的决定。
public struct FindingOverview: Codable, Hashable, Sendable, Identifiable {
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

    /// 等你决定：它说不改，你还没表态。
    public var awaitsYou: Bool { open && fixed == false }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        id = try c.decode(Int.self, forKey: .id)
        severity = try c.value(.severity, or: "suggestion")
        location = try c.decodeIfPresent(String.self, forKey: .location)
        text = try c.value(.text, or: "")
        fixed = try c.decodeIfPresent(Bool.self, forKey: .fixed)
        note = try c.value(.note, or: "")
        decision = try c.decodeIfPresent(String.self, forKey: .decision)
        open = try c.value(.open, or: false)
    }
}

/// 调度 bot 拆出来的方案。
public struct PlanOverview: Codable, Hashable, Sendable, Identifiable {
    public var id: Int64
    public var title: String
    /// Unix 毫秒，按它插进和 bot 的对话。
    public var createdAt: Int64
    public var items: [PlanItemOverview]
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
    public var writer: AgentOption
    public var reviewer: AgentOption
    public var updatedAt: Int64
    public var since: Int64
    public var last: String
    public var prompt: PromptOverview?
    public var reviewingSince: Int64?
    public var review: ReviewOverview?
    public var diff: DiffOverview?
    public var seq: Int64
    /// 在等用户、可是电脑认不出要选什么时，终端底部的画面：照着它按键回答（`Command.pressKeys`）。
    public var screen: String?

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
        writer = try c.decode(AgentOption.self, forKey: .writer)
        reviewer = try c.decode(AgentOption.self, forKey: .reviewer)
        updatedAt = try c.decode(Int64.self, forKey: .updatedAt)
        since = try c.value(.since, or: 0)
        last = try c.value(.last, or: "")
        prompt = try c.decodeIfPresent(PromptOverview.self, forKey: .prompt)
        reviewingSince = try c.decodeIfPresent(Int64.self, forKey: .reviewingSince)
        review = try c.decodeIfPresent(ReviewOverview.self, forKey: .review)
        diff = try c.decodeIfPresent(DiffOverview.self, forKey: .diff)
        seq = try c.value(.seq, or: 0)
        screen = try c.decodeIfPresent(String.self, forKey: .screen)
    }
}

public struct Overview: Codable, Hashable, Sendable {
    public var rev: Int64
    public var projects: [ProjectOverview]
    public var tasks: [TaskOverview]
    public var agents: [AgentOption]
    public var writer: String
    public var reviewer: String
    /// 电脑上的语音设置，手机说话时照着用。
    public var voice: VoiceOverview
    /// 调度 bot 的任务：置顶，不放进任务列表。
    public var bot: Int64?
    /// bot 拆出来的方案，按提出的先后。
    public var plans: [PlanOverview]

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        rev = try c.decode(Int64.self, forKey: .rev)
        projects = try c.value(.projects, or: [])
        tasks = try c.value(.tasks, or: [])
        agents = try c.value(.agents, or: [])
        writer = try c.value(.writer, or: "")
        reviewer = try c.value(.reviewer, or: "")
        voice = try c.value(.voice, or: VoiceOverview())
        bot = try c.decodeIfPresent(Int64.self, forKey: .bot)
        plans = try c.value(.plans, or: [])
    }
}

/// 语音设置：要认准的词、说完后是否整理成指令（电脑端设置 → 语音）。
public struct VoiceOverview: Codable, Hashable, Sendable {
    public var organize = false
    public var words: [String] = []

    public init() {}

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        organize = try c.value(.organize, or: false)
        words = try c.value(.words, or: [])
    }
}
