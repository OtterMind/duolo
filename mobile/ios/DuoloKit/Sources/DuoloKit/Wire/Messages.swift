import Foundation

/// 消息格式的版本，和 crates/duolo-core/src/wire.rs 一致。
public let wireVersion = 1

/// 让电脑做的事，和 crates/duolo-core/src/event.rs 的 `Command` 一致。
public enum Command: Codable, Hashable, Sendable {
    /// `images` need `Feature.images`, like those of `sendMessage`; `account` (`AccountOverview.id`, only that one for the
    /// writer) needs `Feature.taskAccount`. `repo` (the main repository, by its name in `ProjectOverview.repos`), the
    /// others it changes too (`repos`) and its `branch` name need `Feature.multiRepo`; the writer's `model`
    /// (`ModelOverview.id`) needs `Feature.taskModel`; the branch each of `repos` starts from (`bases`, by name) needs
    /// `Feature.repoBases`.
    case createTask(
        project: String, prompt: String, base: String?, writer: String?, reviewer: String?, images: [MessageImage] = [], account: String? = nil,
        repo: String? = nil, branch: String? = nil, repos: [String] = [], model: String? = nil, bases: [String: String] = [:])
    /// Adds a project to the computer's projects folder: a clone of `url` (into a folder `name`, else named after it), or
    /// an empty repository `name`. A clone's progress is in `Overview.adding`. Needs `Feature.createProject`; `urls`
    /// (cloned one after another into the folder `name`, one project) and `path` (a folder on the computer, as
    /// `DesktopMessage.folders` names it) need `Feature.projectSources`.
    case createProject(name: String?, url: String?, urls: [String] = [], path: String? = nil)
    /// The text may be empty when images go with it; those need `Feature.images`.
    case sendMessage(task: Int64, text: String, images: [MessageImage] = [])
    case answer(task: Int64, option: Int, prompt: Int64)
    /// Answers a form (`PromptOverview.questions`): one answer for each question, in their order.
    case answerForm(task: Int64, prompt: Int64, answers: [FormAnswer])
    /// 照着电脑终端的画面按键（`keys` 见 `ScreenKey`）；`screen` 是按的时候看到的画面，电脑上的已经变了就不按。
    case pressKeys(task: Int64, keys: [String], screen: String)
    /// `keep` (needs `Feature.waitingMessages`): the messages the agent has not read stay, on hold.
    case interrupt(task: Int64, keep: Bool = false)
    /// Takes back a message the agent has not read (`TaskOverview.unread`), or stops the agent so that it reads it now.
    /// Need `Feature.waitingMessages`.
    case withdrawMessage(task: Int64, message: Int64)
    case sendMessageNow(task: Int64, message: Int64)
    case startReview(task: Int64)
    case closeTask(task: Int64)
    /// 换账号时开了新会话（`fresh_session`）后，改为接回原来的会话。
    case resumeSession(task: Int64)
    /// 打开调度：电脑上还没有 bot 时新建，结果里带 bot 的任务。
    case openBot
    /// Start Duolo Bot over in a new conversation.
    case newBotConversation
    /// 批准、取消调度 bot 的方案。`items`: only the ticked items (from 1: tasks, automations, actions); nil means all.
    case approvePlan(plan: Int64, items: [Int]? = nil)
    case discardPlan(plan: Int64)
    /// Cancel a wake-up the bot set for itself.
    case cancelWake(wake: Int64)
    /// 写代码的 Agent 不改的那条：`accepted` 同意不改，`must_fix` 还是要改。
    case decideFindingSeen(task: Int64, item: Int, decision: String, round: Int, revision: Int64)
    case decideFinding(task: Int64, item: Int, decision: String)
    /// The user looked at these findings of review round `round` (each at the revision seen) and closed the review: they
    /// leave Duolo Bot's list until they change. Needs `Feature.findingsLooked`.
    case findingsLooked(task: Int64, round: Int, items: [FindingRevision])
    /// 暂停、恢复、立即运行定时任务。
    case setAutomationEnabled(automation: Int64, enabled: Bool)
    case runAutomation(automation: Int64)
    /// Review with `reviewer` (remembered; the task's own when nil); `focus` is what the reviewer should look at.
    /// Needs `Feature.reviewWith`.
    case reviewWith(task: Int64, reviewer: String?, focus: String?)
    /// Changes the task's reviewer (every computer knows it: the way to pick one on a computer without `reviewWith`).
    case setReviewer(task: Int64, agent: String)
    /// Stops the review that started with event `run` (`TaskOverview.reviewRun`). Needs `Feature.cancelReview`.
    case cancelReview(task: Int64, run: Int64)
    /// Sends review round `round`'s open findings (or only `items`) to the writer, worded by the computer. Needs
    /// `Feature.sendFindings`; with a `fixer` (another agent, which takes the task over), `Feature.sendFindingsTo`.
    case sendFindings(task: Int64, round: Int, items: [Int]?, fixer: String? = nil)
    /// Hands the task to agent `to` like `duolo handoff`; `request` is the user's note (the reviewer's focus for a
    /// review). `seen` is the writer the user saw when confirming a relay: the computer refuses (`taskChanged`) when it
    /// changed. Needs `Feature.handoff`.
    case handoff(task: Int64, to: String, mode: HandoffMode, request: String, seen: HandoffSeen?)
    /// Agents of kind `agent` started from now on use this account (`AccountOverview.id`). Needs `Feature.accounts`.
    case changeAccount(agent: String, account: String, previous: String, version: String, expected: String?)
    case chooseAccount(agent: String, account: String)
    /// Switch accounts when usage runs out. Needs `Feature.accounts`.
    case setAutoSwitchAccount(on: Bool)
    /// Spends one of the account's usage-limit resets (`AccountOverview.id`). Needs `Feature.resetLimits`; nothing to
    /// reset now and none left come back as errors (`usageResetNothing`, `usageResetNoCredit`).
    case resetUsageLimit(agent: String, account: String)
    /// The account the task's writer uses (`AccountOverview.id`; nil: the one chosen for the agent), from its next start
    /// or now (`restart`). Needs `Feature.taskAccount`.
    case setTaskAccount(task: Int64, account: String?, restart: Bool)
    /// The task's agent waiting for usage, or that couldn't start after switching accounts, goes on now. Needs
    /// `Feature.restartAgent`.
    case restartAgent(task: Int64)
    /// Runs the task's writer in its terminal (`terminal`) or its chat mode (`chat`), going on with the same conversation.
    /// Needs `Feature.setSurface`: the terminal on the phone switches a chat over to mirror it.
    case setSurface(task: Int64, surface: String)
    /// Commits what is uncommitted, pushes the task's branch and opens a pull request into the remote's default branch, with
    /// the task's title and request; the result's `url` is the pull request's. Needs `Feature.deliver`.
    case createPr(task: Int64, draft: Bool)
    /// Commits what is uncommitted and merges the task's branch into its base, a merge commit only with `mergeCommit`
    /// (asked for after `mergeNotFastForward`); `push` then pushes the branch and the merge. Needs `Feature.deliver`.
    case mergeTask(task: Int64, mergeCommit: Bool, push: Bool)

    /// A decision on what the user sees now (docs/design/mobile-architecture-rules.md, rule 1): sent only while the
    /// computer is online, waiting for its result, never queued; a late "allow" could approve something else. The rest
    /// are intents that still hold later. New commands are decisions (contract `commands`).
    public var isLive: Bool {
        switch self {
        case .createTask, .sendMessage, .closeTask, .openBot, .newBotConversation: false
        default: true
        }
    }

    /// An intent that once is enough: asked again before its result, it isn't sent again (docs/design/realtime-sync.md, D6).
    public var isOnce: Bool {
        switch self {
        case .closeTask, .openBot, .newBotConversation: true
        default: false
        }
    }

    public var task: Int64? {
        switch self {
        case .createTask, .createProject, .openBot, .newBotConversation, .approvePlan, .discardPlan, .cancelWake, .setAutomationEnabled, .runAutomation,
            .chooseAccount, .changeAccount, .setAutoSwitchAccount, .resetUsageLimit:
            nil
        case .sendMessage(let task, _, _), .answer(let task, _, _), .answerForm(let task, _, _), .pressKeys(let task, _, _), .interrupt(let task, _), .withdrawMessage(let task, _), .sendMessageNow(let task, _), .startReview(let task),
            .closeTask(let task), .resumeSession(let task), .decideFinding(let task, _, _), .decideFindingSeen(let task, _, _, _, _), .reviewWith(let task, _, _),
            .findingsLooked(let task, _, _), .setTaskAccount(let task, _, _), .restartAgent(let task), .setSurface(let task, _),
            .createPr(let task, _), .mergeTask(let task, _, _),
            .setReviewer(let task, _), .cancelReview(let task, _), .sendFindings(let task, _, _, _), .handoff(let task, _, _, _, _):
            task
        }
    }

    /// The computer feature it needs (`Overview.features`); nil for what every computer knows.
    public var feature: String? {
        switch self {
        case .reviewWith: Feature.reviewWith
        case .cancelReview: Feature.cancelReview
        case .sendFindings(_, _, _, let fixer): fixer == nil ? Feature.sendFindings : Feature.sendFindingsTo
        case .handoff: Feature.handoff
        case .chooseAccount, .changeAccount, .setAutoSwitchAccount: Feature.accounts
        case .resetUsageLimit: Feature.resetLimits
        case .decideFindingSeen: Feature.decideSeen
        case .findingsLooked: Feature.findingsLooked
        case .setTaskAccount, .createTask(_, _, _, _, _, _, .some, _, _, _, _, _): Feature.taskAccount
        case .restartAgent: Feature.restartAgent
        case .setSurface: Feature.setSurface
        case .withdrawMessage, .sendMessageNow, .interrupt(_, keep: true): Feature.waitingMessages
        case .createPr, .mergeTask: Feature.deliver
        case .sendMessage(_, _, let images) where !images.isEmpty: Feature.images
        case .createTask(_, _, _, _, _, let images, _, _, _, _, _, _) where !images.isEmpty: Feature.images
        case .createTask(_, _, _, _, _, _, _, _, _, _, _, let bases) where !bases.isEmpty: Feature.repoBases
        case .createTask(_, _, _, _, _, _, _, let repo, let branch, let repos, _, _) where repo != nil || branch != nil || !repos.isEmpty: Feature.multiRepo
        case .createTask(_, _, _, _, _, _, _, _, _, _, .some, _): Feature.taskModel
        case .createProject(_, _, let urls, let path) where !urls.isEmpty || path != nil: Feature.projectSources
        case .createProject: Feature.createProject
        default: nil
        }
    }

    /// The images that go with it.
    public var images: [MessageImage] {
        switch self {
        case .sendMessage(_, _, let images), .createTask(_, _, _, _, _, let images, _, _, _, _, _, _): images
        default: []
        }
    }

    private enum Keys: String, CodingKey {
        case type, project, prompt, repo, base, branch, writer, reviewer, task, text, option, keys, screen, plan, item, decision
        case automation, enabled, items, wake, focus, agent, run, round, to, mode, request, seen, account, on, revision, previous, version, expected, fixer
        case images, keep, message, restart, answers, repos, model, name, url, bases, urls, path, surface, draft
        case mergeCommit = "merge_commit", push
    }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: Keys.self)
        func task() throws -> Int64 { try c.decode(Int64.self, forKey: .task) }
        switch try c.decode(String.self, forKey: .type) {
        case "create_task":
            self = .createTask(
                project: try c.decode(String.self, forKey: .project), prompt: try c.decode(String.self, forKey: .prompt),
                base: try c.decodeIfPresent(String.self, forKey: .base), writer: try c.decodeIfPresent(String.self, forKey: .writer),
                reviewer: try c.decodeIfPresent(String.self, forKey: .reviewer),
                images: try c.decodeIfPresent([MessageImage].self, forKey: .images) ?? [],
                account: try c.decodeIfPresent(String.self, forKey: .account),
                repo: try c.decodeIfPresent(String.self, forKey: .repo), branch: try c.decodeIfPresent(String.self, forKey: .branch),
                repos: try c.decodeIfPresent([String].self, forKey: .repos) ?? [], model: try c.decodeIfPresent(String.self, forKey: .model),
                bases: try c.decodeIfPresent([String: String].self, forKey: .bases) ?? [:])
        case "create_project":
            self = .createProject(
                name: try c.decodeIfPresent(String.self, forKey: .name), url: try c.decodeIfPresent(String.self, forKey: .url),
                urls: try c.decodeIfPresent([String].self, forKey: .urls) ?? [], path: try c.decodeIfPresent(String.self, forKey: .path))
        case "send_message":
            self = .sendMessage(
                task: try task(), text: try c.decode(String.self, forKey: .text),
                images: try c.decodeIfPresent([MessageImage].self, forKey: .images) ?? [])
        case "answer":
            self = .answer(task: try task(), option: try c.decode(Int.self, forKey: .option), prompt: try c.decode(Int64.self, forKey: .prompt))
        case "answer_form":
            self = .answerForm(
                task: try task(), prompt: try c.decode(Int64.self, forKey: .prompt), answers: try c.decode([FormAnswer].self, forKey: .answers))
        case "press_keys":
            self = .pressKeys(task: try task(), keys: try c.decode([String].self, forKey: .keys), screen: try c.decode(String.self, forKey: .screen))
        case "interrupt": self = .interrupt(task: try task(), keep: try c.decodeIfPresent(Bool.self, forKey: .keep) ?? false)
        case "withdraw_message": self = .withdrawMessage(task: try task(), message: try c.decode(Int64.self, forKey: .message))
        case "send_message_now": self = .sendMessageNow(task: try task(), message: try c.decode(Int64.self, forKey: .message))
        case "start_review": self = .startReview(task: try task())
        case "close_task": self = .closeTask(task: try task())
        case "resume_session": self = .resumeSession(task: try task())
        case "open_bot": self = .openBot
        case "new_bot_conversation": self = .newBotConversation
        case "approve_plan":
            self = .approvePlan(plan: try c.decode(Int64.self, forKey: .plan), items: try c.decodeIfPresent([Int].self, forKey: .items))
        case "discard_plan": self = .discardPlan(plan: try c.decode(Int64.self, forKey: .plan))
        case "cancel_wake": self = .cancelWake(wake: try c.decode(Int64.self, forKey: .wake))
        case "set_automation_enabled":
            self = .setAutomationEnabled(automation: try c.decode(Int64.self, forKey: .automation), enabled: try c.decode(Bool.self, forKey: .enabled))
        case "run_automation": self = .runAutomation(automation: try c.decode(Int64.self, forKey: .automation))
        case "decide_finding_seen":
            self = .decideFindingSeen(task: try task(), item: try c.decode(Int.self, forKey: .item), decision: try c.decode(String.self, forKey: .decision), round: try c.decode(Int.self, forKey: .round), revision: try c.decode(Int64.self, forKey: .revision))
        case "change_account":
            self = .changeAccount(agent: try c.decode(String.self, forKey: .agent), account: try c.decode(String.self, forKey: .account), previous: try c.decode(String.self, forKey: .previous), version: try c.decode(String.self, forKey: .version), expected: try c.decodeIfPresent(String.self, forKey: .expected))
        case "decide_finding":
            self = .decideFinding(
                task: try task(), item: try c.decode(Int.self, forKey: .item), decision: try c.decode(String.self, forKey: .decision))
        case "review_with":
            self = .reviewWith(
                task: try task(), reviewer: try c.decodeIfPresent(String.self, forKey: .reviewer),
                focus: try c.decodeIfPresent(String.self, forKey: .focus))
        case "set_reviewer": self = .setReviewer(task: try task(), agent: try c.decode(String.self, forKey: .agent))
        case "cancel_review": self = .cancelReview(task: try task(), run: try c.decode(Int64.self, forKey: .run))
        case "send_findings":
            self = .sendFindings(
                task: try task(), round: try c.decode(Int.self, forKey: .round), items: try c.decodeIfPresent([Int].self, forKey: .items),
                fixer: try c.decodeIfPresent(String.self, forKey: .fixer))
        case "handoff":
            self = .handoff(
                task: try task(), to: try c.decode(String.self, forKey: .to), mode: try c.decode(HandoffMode.self, forKey: .mode),
                request: try c.decodeIfPresent(String.self, forKey: .request) ?? "", seen: try c.decodeIfPresent(HandoffSeen.self, forKey: .seen))
        case "choose_account":
            self = .chooseAccount(agent: try c.decode(String.self, forKey: .agent), account: try c.decode(String.self, forKey: .account))
        case "set_auto_switch_account": self = .setAutoSwitchAccount(on: try c.decode(Bool.self, forKey: .on))
        case "findings_looked":
            self = .findingsLooked(task: try task(), round: try c.decode(Int.self, forKey: .round), items: try c.decode([FindingRevision].self, forKey: .items))
        case "reset_usage_limit":
            self = .resetUsageLimit(agent: try c.decode(String.self, forKey: .agent), account: try c.decode(String.self, forKey: .account))
        case "set_task_account":
            self = .setTaskAccount(
                task: try task(), account: try c.decodeIfPresent(String.self, forKey: .account),
                restart: try c.decodeIfPresent(Bool.self, forKey: .restart) ?? false)
        case "restart_agent": self = .restartAgent(task: try task())
        case "set_surface": self = .setSurface(task: try task(), surface: try c.decode(String.self, forKey: .surface))
        case "create_pr": self = .createPr(task: try task(), draft: try c.decodeIfPresent(Bool.self, forKey: .draft) ?? false)
        case "merge_task":
            self = .mergeTask(
                task: try task(), mergeCommit: try c.decodeIfPresent(Bool.self, forKey: .mergeCommit) ?? false,
                push: try c.decodeIfPresent(Bool.self, forKey: .push) ?? false)
        case let type:
            throw DecodingError.dataCorruptedError(forKey: .type, in: c, debugDescription: "unknown command \(type)")
        }
    }

    public func encode(to encoder: Encoder) throws {
        var c = encoder.container(keyedBy: Keys.self)
        switch self {
        case .createTask(let project, let prompt, let base, let writer, let reviewer, let images, let account, let repo, let branch, let repos, let model, let bases):
            try c.encode("create_task", forKey: .type)
            try c.encode(project, forKey: .project)
            try c.encode(prompt, forKey: .prompt)
            // Nil: the computer's defaults.
            try c.encode(repo, forKey: .repo)
            try c.encode(branch, forKey: .branch)
            try c.encode(base, forKey: .base)
            try c.encode(writer, forKey: .writer)
            try c.encode(reviewer, forKey: .reviewer)
            if !images.isEmpty { try c.encode(images, forKey: .images) }
            try c.encodeIfPresent(account, forKey: .account)
            if !repos.isEmpty { try c.encode(repos, forKey: .repos) }
            try c.encodeIfPresent(model, forKey: .model)
            if !bases.isEmpty { try c.encode(bases, forKey: .bases) }
        case .createProject(let name, let url, let urls, let path):
            try c.encode("create_project", forKey: .type)
            try c.encodeIfPresent(name, forKey: .name)
            try c.encodeIfPresent(url, forKey: .url)
            if !urls.isEmpty { try c.encode(urls, forKey: .urls) }
            try c.encodeIfPresent(path, forKey: .path)
        case .sendMessage(let task, let text, let images):
            try c.encode("send_message", forKey: .type)
            try c.encode(task, forKey: .task)
            try c.encode(text, forKey: .text)
            if !images.isEmpty { try c.encode(images, forKey: .images) }
        case .answer(let task, let option, let prompt):
            try c.encode("answer", forKey: .type)
            try c.encode(task, forKey: .task)
            try c.encode(option, forKey: .option)
            try c.encode(prompt, forKey: .prompt)
        case .answerForm(let task, let prompt, let answers):
            try c.encode("answer_form", forKey: .type)
            try c.encode(task, forKey: .task)
            try c.encode(prompt, forKey: .prompt)
            try c.encode(answers, forKey: .answers)
        case .pressKeys(let task, let keys, let screen):
            try c.encode("press_keys", forKey: .type)
            try c.encode(task, forKey: .task)
            try c.encode(keys, forKey: .keys)
            try c.encode(screen, forKey: .screen)
        case .interrupt(let task, let keep):
            try c.encode("interrupt", forKey: .type)
            try c.encode(task, forKey: .task)
            if keep { try c.encode(keep, forKey: .keep) }
        case .withdrawMessage(let task, let message):
            try c.encode("withdraw_message", forKey: .type)
            try c.encode(task, forKey: .task)
            try c.encode(message, forKey: .message)
        case .sendMessageNow(let task, let message):
            try c.encode("send_message_now", forKey: .type)
            try c.encode(task, forKey: .task)
            try c.encode(message, forKey: .message)
        case .startReview(let task):
            try c.encode("start_review", forKey: .type)
            try c.encode(task, forKey: .task)
        case .closeTask(let task):
            try c.encode("close_task", forKey: .type)
            try c.encode(task, forKey: .task)
        case .resumeSession(let task):
            try c.encode("resume_session", forKey: .type)
            try c.encode(task, forKey: .task)
        case .openBot:
            try c.encode("open_bot", forKey: .type)
        case .newBotConversation:
            try c.encode("new_bot_conversation", forKey: .type)
        case .approvePlan(let plan, let items):
            try c.encode("approve_plan", forKey: .type)
            try c.encode(plan, forKey: .plan)
            try c.encodeIfPresent(items, forKey: .items)
        case .discardPlan(let plan):
            try c.encode("discard_plan", forKey: .type)
            try c.encode(plan, forKey: .plan)
        case .cancelWake(let wake):
            try c.encode("cancel_wake", forKey: .type)
            try c.encode(wake, forKey: .wake)
        case .changeAccount(let agent, let account, let previous, let version, let expected):
            try c.encode("change_account", forKey: .type)
            try c.encode(agent, forKey: .agent)
            try c.encode(account, forKey: .account)
            try c.encode(previous, forKey: .previous)
            try c.encode(version, forKey: .version)
            try c.encodeIfPresent(expected, forKey: .expected)
        case .decideFindingSeen(let task, let item, let decision, let round, let revision):
            try c.encode("decide_finding_seen", forKey: .type)
            try c.encode(task, forKey: .task)
            try c.encode(item, forKey: .item)
            try c.encode(decision, forKey: .decision)
            try c.encode(round, forKey: .round)
            try c.encode(revision, forKey: .revision)
        case .decideFinding(let task, let item, let decision):
            try c.encode("decide_finding", forKey: .type)
            try c.encode(task, forKey: .task)
            try c.encode(item, forKey: .item)
            try c.encode(decision, forKey: .decision)
        case .setAutomationEnabled(let automation, let enabled):
            try c.encode("set_automation_enabled", forKey: .type)
            try c.encode(automation, forKey: .automation)
            try c.encode(enabled, forKey: .enabled)
        case .runAutomation(let automation):
            try c.encode("run_automation", forKey: .type)
            try c.encode(automation, forKey: .automation)
        case .reviewWith(let task, let reviewer, let focus):
            try c.encode("review_with", forKey: .type)
            try c.encode(task, forKey: .task)
            try c.encodeIfPresent(reviewer, forKey: .reviewer)
            try c.encodeIfPresent(focus, forKey: .focus)
        case .setReviewer(let task, let agent):
            try c.encode("set_reviewer", forKey: .type)
            try c.encode(task, forKey: .task)
            try c.encode(agent, forKey: .agent)
        case .cancelReview(let task, let run):
            try c.encode("cancel_review", forKey: .type)
            try c.encode(task, forKey: .task)
            try c.encode(run, forKey: .run)
        case .sendFindings(let task, let round, let items, let fixer):
            try c.encode("send_findings", forKey: .type)
            try c.encode(task, forKey: .task)
            try c.encode(round, forKey: .round)
            try c.encodeIfPresent(items, forKey: .items)
            try c.encodeIfPresent(fixer, forKey: .fixer)
        case .handoff(let task, let to, let mode, let request, let seen):
            try c.encode("handoff", forKey: .type)
            try c.encode(task, forKey: .task)
            try c.encode(to, forKey: .to)
            try c.encode(mode, forKey: .mode)
            if !request.isEmpty { try c.encode(request, forKey: .request) }
            try c.encodeIfPresent(seen, forKey: .seen)
        case .chooseAccount(let agent, let account):
            try c.encode("choose_account", forKey: .type)
            try c.encode(agent, forKey: .agent)
            try c.encode(account, forKey: .account)
        case .setAutoSwitchAccount(let on):
            try c.encode("set_auto_switch_account", forKey: .type)
            try c.encode(on, forKey: .on)
        case .resetUsageLimit(let agent, let account):
            try c.encode("reset_usage_limit", forKey: .type)
            try c.encode(agent, forKey: .agent)
            try c.encode(account, forKey: .account)
        case .setTaskAccount(let task, let account, let restart):
            try c.encode("set_task_account", forKey: .type)
            try c.encode(task, forKey: .task)
            try c.encodeIfPresent(account, forKey: .account)
            try c.encode(restart, forKey: .restart)
        case .restartAgent(let task):
            try c.encode("restart_agent", forKey: .type)
            try c.encode(task, forKey: .task)
        case .setSurface(let task, let surface):
            try c.encode("set_surface", forKey: .type)
            try c.encode(task, forKey: .task)
            try c.encode(surface, forKey: .surface)
        case .createPr(let task, let draft):
            try c.encode("create_pr", forKey: .type)
            try c.encode(task, forKey: .task)
            try c.encode(draft, forKey: .draft)
        case .mergeTask(let task, let mergeCommit, let push):
            try c.encode("merge_task", forKey: .type)
            try c.encode(task, forKey: .task)
            try c.encode(mergeCommit, forKey: .mergeCommit)
            try c.encode(push, forKey: .push)
        case .findingsLooked(let task, let round, let items):
            try c.encode("findings_looked", forKey: .type)
            try c.encode(task, forKey: .task)
            try c.encode(round, forKey: .round)
            try c.encode(items, forKey: .items)
        }
    }
}

/// A review finding as the user saw it: its number and revision.
public struct FindingRevision: Codable, Hashable, Sendable {
    public var item: Int
    public var revision: Int64

    public init(item: Int, revision: Int64) {
        self.item = item
        self.revision = revision
    }
}

/// How `Command.handoff` hands a task over.
public enum HandoffMode: String, Codable, Hashable, Sendable {
    /// The agent takes over in the same folder; the writer stops.
    case relay
    /// A new task on a copy of the current code; the original goes on. The result's `task` is the new one.
    case fork
    /// The agent reviews the task (and becomes its reviewer).
    case review
}

/// The writer a relay was confirmed for: its kind and when its status began (`TaskOverview.since`).
/// The writer a relay was confirmed for: its kind, `TaskOverview.since` and `TaskOverview.turn`.
public struct HandoffSeen: Codable, Hashable, Sendable {
    public var writer: String
    public var since: Int64
    public var turn: Int64

    public init(writer: String, since: Int64, turn: Int64) {
        self.writer = writer
        self.since = since
        self.turn = turn
    }

    public init(_ task: TaskOverview) { self.init(writer: task.writer.kind, since: task.since, turn: task.turn) }
}

public struct CommandResult: Codable, Hashable, Sendable {
    public var ok: Bool
    public var task: Int64?
    /// The error code; its text is `error.<code>`.
    public var error: String?
    /// A pull request's address (`Command.createPr`).
    public var url: String? = nil
    /// What the error's text names (`{base}`, `{files}`), for `Localizer.error`.
    public var params: [String: String]? = nil

    public init(ok: Bool, task: Int64? = nil, error: String? = nil, url: String? = nil, params: [String: String]? = nil) {
        self.ok = ok
        self.task = task
        self.error = error
        self.url = url
        self.params = params
    }
}

/// A task in the window this phone has, and its version there (`TaskOverview.v`).
public struct RowVersion: Codable, Hashable, Sendable {
    public var id: Int64
    public var v: String
    public init(id: Int64, v: String) {
        self.id = id
        self.v = v
    }
}

/// Where a page of older tasks starts: after the task `id` last updated at `at`, newest first.
public struct TaskCursor: Codable, Hashable, Sendable {
    public var at: Int64
    public var id: Int64
    public init(at: Int64, id: Int64) {
        self.at = at
        self.id = id
    }
}

/// 手机发给电脑的。
public enum PhoneMessage: Codable, Hashable, Sendable {
    /// `features`: what this phone can read (`PhoneFeature.all`); old computers ignore it. `watching`: the tasks whose new
    /// events this phone wants pushed (docs/design/realtime-sync.md, A3b); without it, every task's come.
    /// `rows`: the version of each task in the window this phone has (`TaskOverview.v`), so a computer that doesn't know
    /// what it sent can send only what differs. `older` and `olderStates`: the tasks it keeps outside the window, their
    /// versions, and those the plan history gave only the states (and issues) of (docs/design/push-pacing.md, P5); nil
    /// when it doesn't say (the heartbeat's).
    case sync(
        rev: Int64? = nil, features: [String] = [], watching: [Int64]? = nil, rows: [RowVersion] = [], older: [RowVersion]? = nil,
        olderStates: [Int64: PlanTaskState] = [:])
    /// A task's events after the `after`-th; `request` names it, given back on the first page (`DesktopMessage.events`).
    case fetch(task: Int64, after: Int64, request: String? = nil)
    case command(id: String, at: Int64, command: Command)
    /// An earlier round of a task's review (`ReviewOverview.earlier`). Needs `Feature.reviewRounds`.
    case reviewRound(task: Int64, round: Int, request: String? = nil)
    /// The agents' accounts and usage; `force` asks the providers again, `request` names it for its answers
    /// (`AccountsOverview.request`). Needs `Feature.accounts`.
    case accounts(force: Bool = false, request: String? = nil)
    /// The tokens the agents used in the last `days` days, the days starting `offset` minutes from UTC; `request` names
    /// it for its answer. Needs `Feature.tokenUsage`.
    case tokenUsage(days: Int, offset: Int, request: String? = nil)
    /// The files a task changed. Needs `Feature.changes`.
    case changes(task: Int64, request: String? = nil)
    /// One file's diff; `from` and `to` are the `ChangesOverview`'s. Needs `Feature.changes`.
    case fileDiff(task: Int64, from: String, to: String, path: String, oldPath: String? = nil, request: String? = nil)
    /// Tasks left out of the overview's window, newest first, after `before` (the oldest this phone has); only
    /// `project`'s when given. Only to computers that send windows (`Overview.older`). `request` names it for its
    /// answer.
    case taskPage(project: String? = nil, before: TaskCursor? = nil, limit: Int = 0, request: String? = nil)
    /// Plans left out of the window, newest first, created before `before` (and with an id below `beforeId` when created
    /// then: plans made in the same millisecond); `request` as `taskPage`'s.
    case planHistory(before: Int64? = nil, beforeId: Int64? = nil, limit: Int = 0, request: String? = nil)
    /// A project's branches, for a new task's base: those of its repository `repo` (`ProjectOverview.repos`, needs
    /// `Feature.multiRepo`) when given.
    case branches(project: String, repo: String? = nil, request: String? = nil)
    /// The models `agent` offers, answered with `DesktopMessage.models`. Needs `Feature.taskModel`.
    case models(agent: String, request: String? = nil)
    /// The folders in `path` on the computer (its home folder when nil), to add one as a project; answered with
    /// `DesktopMessage.folders`, `request` as `taskPage`'s. Needs `Feature.projectSources`.
    case folders(path: String? = nil, request: String? = nil)
    /// The icon of an agent added in the computer's Settings, answered with `DesktopMessage.agentIcon`. `icon` is the
    /// hash wanted (`AgentOption.icon`): the same agent may have another icon on a remote host.
    case agentIcon(kind: String, icon: String? = nil, request: String? = nil)
    /// This phone has the overview at `rev`: the computer sends the next one only then (docs/design/push-pacing.md, P2).
    /// Only to computers with `Feature.overviewAck`.
    case overviewAck(rev: Int64)

    private enum Keys: String, CodingKey {
        case v, type, task, after, id, at, command, rev, features, watching, round, force, request, from, to, path, oldPath, rows, project
        case before, beforeId, limit, older, olderStates, olderIssues, days, offset, kind, icon, repo, agent
    }

    /// Task states by id, with how many issues each found (`issues`, by id).
    private static func states(_ c: KeyedDecodingContainer<Keys>, _ states: Keys, issues: Keys) throws -> [Int64: PlanTaskState] {
        let issues = try c.decodeIfPresent([String: Int].self, forKey: issues) ?? [:]
        return Dictionary(
            (try c.decodeIfPresent([String: String].self, forKey: states) ?? [:]).compactMap { id, state in
                Int64(id).map { ($0, PlanTaskState(state, issues: issues[id] ?? 0)) }
            },
            uniquingKeysWith: { a, _ in a })
    }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: Keys.self)
        switch try c.decode(String.self, forKey: .type) {
        case "sync":
            self = .sync(
                rev: try c.decodeIfPresent(Int64.self, forKey: .rev), features: try c.decodeIfPresent([String].self, forKey: .features) ?? [],
                watching: try c.decodeIfPresent([Int64].self, forKey: .watching), rows: try c.decodeIfPresent([RowVersion].self, forKey: .rows) ?? [],
                older: try c.decodeIfPresent([RowVersion].self, forKey: .older),
                olderStates: try Self.states(c, .olderStates, issues: .olderIssues))
        case "fetch":
            self = .fetch(
                task: try c.decode(Int64.self, forKey: .task), after: try c.decode(Int64.self, forKey: .after),
                request: try c.decodeIfPresent(String.self, forKey: .request))
        case "review_round":
            self = .reviewRound(task: try c.decode(Int64.self, forKey: .task), round: try c.decode(Int.self, forKey: .round), request: try c.decodeIfPresent(String.self, forKey: .request))
        case "accounts":
            self = .accounts(force: try c.decodeIfPresent(Bool.self, forKey: .force) ?? false, request: try c.decodeIfPresent(String.self, forKey: .request))
        case "token_usage":
            self = .tokenUsage(
                days: try c.decode(Int.self, forKey: .days), offset: try c.decodeIfPresent(Int.self, forKey: .offset) ?? 0,
                request: try c.decodeIfPresent(String.self, forKey: .request))
        case "changes": self = .changes(task: try c.decode(Int64.self, forKey: .task), request: try c.decodeIfPresent(String.self, forKey: .request))
        case "task_page":
            self = .taskPage(
                project: try c.decodeIfPresent(String.self, forKey: .project), before: try c.decodeIfPresent(TaskCursor.self, forKey: .before),
                limit: try c.decodeIfPresent(Int.self, forKey: .limit) ?? 0, request: try c.decodeIfPresent(String.self, forKey: .request))
        case "plan_history":
            self = .planHistory(
                before: try c.decodeIfPresent(Int64.self, forKey: .before), beforeId: try c.decodeIfPresent(Int64.self, forKey: .beforeId),
                limit: try c.decodeIfPresent(Int.self, forKey: .limit) ?? 0, request: try c.decodeIfPresent(String.self, forKey: .request))
        case "branches":
            self = .branches(
                project: try c.decode(String.self, forKey: .project), repo: try c.decodeIfPresent(String.self, forKey: .repo), request: try c.decodeIfPresent(String.self, forKey: .request))
        case "models": self = .models(agent: try c.decode(String.self, forKey: .agent), request: try c.decodeIfPresent(String.self, forKey: .request))
        case "folders": self = .folders(path: try c.decodeIfPresent(String.self, forKey: .path), request: try c.decodeIfPresent(String.self, forKey: .request))
        case "agent_icon":
            self = .agentIcon(kind: try c.decode(String.self, forKey: .kind), icon: try c.decodeIfPresent(String.self, forKey: .icon), request: try c.decodeIfPresent(String.self, forKey: .request))
        case "overview_ack": self = .overviewAck(rev: try c.decode(Int64.self, forKey: .rev))
        case "file_diff":
            self = .fileDiff(
                task: try c.decode(Int64.self, forKey: .task), from: try c.decode(String.self, forKey: .from),
                to: try c.decode(String.self, forKey: .to), path: try c.decode(String.self, forKey: .path),
                oldPath: try c.decodeIfPresent(String.self, forKey: .oldPath), request: try c.decodeIfPresent(String.self, forKey: .request))
        case "command":
            self = .command(
                id: try c.decode(String.self, forKey: .id), at: try c.decode(Int64.self, forKey: .at),
                command: try c.decode(Command.self, forKey: .command))
        case let type:
            throw DecodingError.dataCorruptedError(forKey: .type, in: c, debugDescription: "unknown message \(type)")
        }
    }

    public func encode(to encoder: Encoder) throws {
        var c = encoder.container(keyedBy: Keys.self)
        try c.encode(wireVersion, forKey: .v)
        switch self {
        case .sync(let rev, let features, let watching, let rows, let older, let olderStates):
            try c.encode("sync", forKey: .type)
            try c.encodeIfPresent(rev, forKey: .rev)
            if !features.isEmpty { try c.encode(features, forKey: .features) }
            try c.encodeIfPresent(watching, forKey: .watching)
            if !rows.isEmpty { try c.encode(rows, forKey: .rows) }
            try c.encodeIfPresent(older, forKey: .older)
            if !olderStates.isEmpty {
                try c.encode(Dictionary(uniqueKeysWithValues: olderStates.map { (String($0.key), $0.value.state) }), forKey: .olderStates)
            }
            let issues = olderStates.filter { $0.value.issues > 0 }
            if !issues.isEmpty {
                try c.encode(Dictionary(uniqueKeysWithValues: issues.map { (String($0.key), $0.value.issues) }), forKey: .olderIssues)
            }
        case .taskPage(let project, let before, let limit, let request):
            try c.encode("task_page", forKey: .type)
            try c.encodeIfPresent(project, forKey: .project)
            try c.encodeIfPresent(before, forKey: .before)
            try c.encode(limit, forKey: .limit)
            try c.encodeIfPresent(request, forKey: .request)
        case .planHistory(let before, let beforeId, let limit, let request):
            try c.encode("plan_history", forKey: .type)
            try c.encodeIfPresent(before, forKey: .before)
            try c.encodeIfPresent(beforeId, forKey: .beforeId)
            try c.encode(limit, forKey: .limit)
            try c.encodeIfPresent(request, forKey: .request)
        case .branches(let project, let repo, let request):
            try c.encode("branches", forKey: .type)
            try c.encode(project, forKey: .project)
            try c.encodeIfPresent(repo, forKey: .repo)
            try c.encodeIfPresent(request, forKey: .request)
        case .models(let agent, let request):
            try c.encode("models", forKey: .type)
            try c.encode(agent, forKey: .agent)
            try c.encodeIfPresent(request, forKey: .request)
        case .folders(let path, let request):
            try c.encode("folders", forKey: .type)
            try c.encodeIfPresent(path, forKey: .path)
            try c.encodeIfPresent(request, forKey: .request)
        case .agentIcon(let kind, let icon, let request):
            try c.encode("agent_icon", forKey: .type)
            try c.encode(kind, forKey: .kind)
            try c.encodeIfPresent(icon, forKey: .icon)
            try c.encodeIfPresent(request, forKey: .request)
        case .overviewAck(let rev):
            try c.encode("overview_ack", forKey: .type)
            try c.encode(rev, forKey: .rev)
        case .reviewRound(let task, let round, let request):
            try c.encode("review_round", forKey: .type)
            try c.encode(task, forKey: .task)
            try c.encode(round, forKey: .round)
            try c.encodeIfPresent(request, forKey: .request)
        case .accounts(let force, let request):
            try c.encode("accounts", forKey: .type)
            if force { try c.encode(true, forKey: .force) }
            try c.encodeIfPresent(request, forKey: .request)
        case .tokenUsage(let days, let offset, let request):
            try c.encode("token_usage", forKey: .type)
            try c.encode(days, forKey: .days)
            try c.encode(offset, forKey: .offset)
            try c.encodeIfPresent(request, forKey: .request)
        case .changes(let task, let request):
            try c.encode("changes", forKey: .type)
            try c.encode(task, forKey: .task)
            try c.encodeIfPresent(request, forKey: .request)
        case .fileDiff(let task, let from, let to, let path, let oldPath, let request):
            try c.encode("file_diff", forKey: .type)
            try c.encode(task, forKey: .task)
            try c.encode(from, forKey: .from)
            try c.encode(to, forKey: .to)
            try c.encode(path, forKey: .path)
            try c.encodeIfPresent(oldPath, forKey: .oldPath)
            try c.encodeIfPresent(request, forKey: .request)
        case .fetch(let task, let after, let request):
            try c.encode("fetch", forKey: .type)
            try c.encode(task, forKey: .task)
            try c.encode(after, forKey: .after)
            try c.encodeIfPresent(request, forKey: .request)
        case .command(let id, let at, let command):
            try c.encode("command", forKey: .type)
            try c.encode(id, forKey: .id)
            try c.encode(at, forKey: .at)
            try c.encode(command, forKey: .command)
        }
    }
}

/// 电脑发给手机的。
public enum DesktopMessage: Decodable, Hashable, Sendable {
    case overview(Overview)
    /// What changed since the overview with `base` (`PhoneFeature.overviewPatch`).
    case overviewPatch(OverviewPatch)
    /// `request`: the `PhoneMessage.fetch` this answers; nil for events pushed (and from older computers).
    case events(task: Int64, events: [TaskEvent], latest: Int64, request: String? = nil)
    case review(task: Int64, finishedAt: Int64, output: String)
    case result(id: String, result: CommandResult)
    /// 推送通知的内容（只在推送里出现）。
    case notify(Notice)
    /// A round of a task's review with its full text; `review` is nil when the computer no longer keeps it.
    /// `unavailable`: the host the task is on couldn't be asked now, not that the round is gone.
    case reviewRound(task: Int64, round: Int, review: ReviewOverview?, output: String, unavailable: Bool, request: String? = nil)
    /// The agents' accounts and usage; keep the one with the latest `at`.
    case accounts(AccountsOverview)
    /// The tokens the agents used (`PhoneMessage.tokenUsage`).
    case tokenUsage(TokenReport)
    /// The files a task changed, or the error code saying why they couldn't be read.
    case changes(task: Int64, changes: ChangesOverview?, error: String?, request: String? = nil)
    /// One file's diff (`path` and `to` as asked), or the error code saying why it couldn't be read.
    case fileDiff(task: Int64, path: String, to: String, diff: FileDiffOverview?, error: String?, request: String? = nil)
    /// Tasks left out of the window (`PhoneMessage.taskPage`); `more` when there are older ones still. `rev` is the
    /// overview's they were read from (0 from an older computer): a later patch's word on a task stands over this.
    /// `request` is the request's (none from an older computer).
    case taskPage(project: String?, tasks: [TaskOverview], more: Bool, rev: Int64, request: String?)
    /// Plans left out of the window (`PhoneMessage.planHistory`), and their tasks the window left out (cut as its rows);
    /// `states` the states of those that didn't fit the page (with how many issues, from `issues`); `rev` and `request` as
    /// `taskPage`'s.
    case planHistory(plans: [PlanOverview], tasks: [TaskOverview], states: [Int64: PlanTaskState], more: Bool, rev: Int64, request: String?)
    /// A project's branches (`PhoneMessage.branches`), of its repository `repo` when asked for those.
    case branches(project: String, repo: String?, branch: String, branches: [String], request: String? = nil)
    /// The models an agent offers (`PhoneMessage.models`); none when it lists none.
    case models(agent: String, models: [ModelOverview], request: String? = nil)
    /// The folders in a folder of the computer (`PhoneMessage.folders`): `parent` the one above it (nil at the top),
    /// `error` an error code when it can't be read.
    case folders(path: String, parent: String?, folders: [FolderEntry], error: String?, request: String?)
    /// An agent's icon (`PhoneMessage.agentIcon`).
    case agentIcon(AgentIcon, request: String? = nil)
    /// The rev the heartbeat's `sync` said isn't the one last sent: sync again, with the rows (`Feature.syncAgain`).
    case syncAgain
    /// 这个版本还不认识的消息，忽略。
    case unknown

    private enum Keys: String, CodingKey {
        case type, task, events, latest, finishedAt, output, id, result, round, review, unavailable, changes, error, path, to, diff
        case project, tasks, more, plans, branch, branches, rev, request, states, issues, repo, agent, models, parent, folders
    }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: Keys.self)
        switch try c.decode(String.self, forKey: .type) {
        case "overview": self = .overview(try Overview(from: decoder))
        case "overview_patch": self = .overviewPatch(try OverviewPatch(from: decoder))
        case "events":
            self = .events(
                task: try c.decode(Int64.self, forKey: .task), events: try c.decode([TaskEvent].self, forKey: .events),
                latest: try c.decode(Int64.self, forKey: .latest), request: try c.decodeIfPresent(String.self, forKey: .request))
        case "review":
            self = .review(
                task: try c.decode(Int64.self, forKey: .task), finishedAt: try c.decode(Int64.self, forKey: .finishedAt),
                output: try c.decode(String.self, forKey: .output))
        case "result": self = .result(id: try c.decode(String.self, forKey: .id), result: try c.decode(CommandResult.self, forKey: .result))
        case "notify": self = .notify(try Notice(from: decoder))
        case "review_round":
            self = .reviewRound(
                task: try c.decode(Int64.self, forKey: .task), round: try c.decode(Int.self, forKey: .round),
                review: try c.decodeIfPresent(ReviewOverview.self, forKey: .review), output: try c.decodeIfPresent(String.self, forKey: .output) ?? "",
                unavailable: try c.decodeIfPresent(Bool.self, forKey: .unavailable) ?? false, request: try c.decodeIfPresent(String.self, forKey: .request))
        case "accounts": self = .accounts(try AccountsOverview(from: decoder))
        case "token_usage": self = .tokenUsage(try TokenReport(from: decoder))
        case "changes":
            self = .changes(
                task: try c.decode(Int64.self, forKey: .task), changes: try c.decodeIfPresent(ChangesOverview.self, forKey: .changes),
                error: try c.decodeIfPresent(String.self, forKey: .error), request: try c.decodeIfPresent(String.self, forKey: .request))
        case "file_diff":
            self = .fileDiff(
                task: try c.decode(Int64.self, forKey: .task), path: try c.decode(String.self, forKey: .path),
                to: try c.decode(String.self, forKey: .to), diff: try c.decodeIfPresent(FileDiffOverview.self, forKey: .diff),
                error: try c.decodeIfPresent(String.self, forKey: .error), request: try c.decodeIfPresent(String.self, forKey: .request))
        case "task_page":
            self = .taskPage(
                project: try c.decodeIfPresent(String.self, forKey: .project), tasks: try c.decodeIfPresent([TaskOverview].self, forKey: .tasks) ?? [],
                more: try c.decodeIfPresent(Bool.self, forKey: .more) ?? false, rev: try c.decodeIfPresent(Int64.self, forKey: .rev) ?? 0,
                request: try c.decodeIfPresent(String.self, forKey: .request))
        case "plan_history":
            let issues = (try? c.decodeIfPresent([String: Int].self, forKey: .issues)) ?? [:]
            self = .planHistory(
                plans: try c.decodeIfPresent([PlanOverview].self, forKey: .plans) ?? [],
                tasks: try c.decodeIfPresent([TaskOverview].self, forKey: .tasks) ?? [],
                states: Dictionary(
                    ((try? c.decodeIfPresent([String: String].self, forKey: .states)) ?? [:]).compactMap { id, state in
                        Int64(id).map { ($0, PlanTaskState(state, issues: issues[id] ?? 0)) }
                    },
                    uniquingKeysWith: { a, _ in a }),
                more: try c.decodeIfPresent(Bool.self, forKey: .more) ?? false,
                rev: try c.decodeIfPresent(Int64.self, forKey: .rev) ?? 0, request: try c.decodeIfPresent(String.self, forKey: .request))
        case "branches":
            self = .branches(
                project: try c.decode(String.self, forKey: .project), repo: try c.decodeIfPresent(String.self, forKey: .repo),
                branch: try c.decodeIfPresent(String.self, forKey: .branch) ?? "",
                branches: try c.decodeIfPresent([String].self, forKey: .branches) ?? [], request: try c.decodeIfPresent(String.self, forKey: .request))
        case "models":
            self = .models(
                agent: try c.decode(String.self, forKey: .agent), models: try c.decodeIfPresent([ModelOverview].self, forKey: .models) ?? [],
                request: try c.decodeIfPresent(String.self, forKey: .request))
        case "folders":
            self = .folders(
                path: try c.decode(String.self, forKey: .path), parent: try c.decodeIfPresent(String.self, forKey: .parent),
                folders: try c.decodeIfPresent([FolderEntry].self, forKey: .folders) ?? [], error: try c.decodeIfPresent(String.self, forKey: .error),
                request: try c.decodeIfPresent(String.self, forKey: .request))
        case "agent_icon": self = .agentIcon(try AgentIcon(from: decoder), request: try c.decodeIfPresent(String.self, forKey: .request))
        case "sync_again": self = .syncAgain
        default: self = .unknown
        }
    }
}

extension Command {
    /// The command's name on the wire (`create_task`, `answer`…), for logs: says what was sent without its content.
    public var name: String {
        guard let data = try? JSONEncoder().encode(self),
            let object = try? JSONSerialization.jsonObject(with: data) as? [String: Any]
        else { return "?" }
        return object["type"] as? String ?? "?"
    }
}

/// The overview `rev` as a change to the one `base` (docs/design/realtime-sync.md, B1), applied on its JSON: the same rules
/// as Android and the computer (mobile/contract/behavior.json `overviewPatch`).
public struct OverviewPatch: Codable, Hashable, Sendable {
    public var rev: Int64
    public var base: Int64
    /// The tasks that changed or came, each whole.
    public var tasks: [JSONValue]
    public var removed: [Int64]
    /// The tasks' new order, when it changed.
    public var order: [Int64]?
    /// The other fields that changed, each whole; null when it went back to its default.
    public var set: [String: JSONValue]
    /// Tasks gone from the computer, in the window or not. In a window a task in `removed` only left it; what is kept of a
    /// task (its events, reviews, a page's row) goes for these only.
    public var deleted: [Int64] = []
    /// `set` holds every field but the tasks: the ones not in it go. The pages are read again after it, but for
    /// `keepOlder`.
    public var whole: Bool = false
    /// With `whole`: what the phone keeps outside the window and its pages stay, as it said what it keeps in its `sync`
    /// (the rows of it that differ are in `olderTasks`).
    public var keepOlder: Bool = false
    /// In a window: tasks outside it that changed, for the rows read in pages.
    public var olderTasks: [TaskOverview] = []

    private enum Keys: String, CodingKey { case rev, base, tasks, removed, order, set, deleted, whole, keepOlder, olderTasks }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: Keys.self)
        rev = try c.decode(Int64.self, forKey: .rev)
        base = try c.decode(Int64.self, forKey: .base)
        tasks = try c.value(.tasks, or: [])
        removed = try c.value(.removed, or: [])
        order = try c.decodeIfPresent([Int64].self, forKey: .order)
        set = try c.value(.set, or: [:])
        deleted = try c.value(.deleted, or: [])
        whole = try c.value(.whole, or: false)
        keepOlder = try c.value(.keepOlder, or: false)
        olderTasks = try c.value(.olderTasks, or: [])
    }

    /// The overview this makes of `overview`, the JSON of the one with `base`.
    public func apply(to overview: JSONValue) -> JSONValue {
        guard case .object(var fields) = overview else { return overview }
        if whole { fields = fields.filter { $0.key == "tasks" } }
        for (key, value) in set {
            fields[key] = value == .null ? nil : value
        }
        fields["rev"] = .int(rev)
        func id(_ task: JSONValue) -> Int64? {
            if case .object(let o) = task, case .int(let id) = o["id"] { return id }
            return nil
        }
        var list: [JSONValue] = []
        if case .array(let old) = fields["tasks"] { list = old }
        list.removeAll { task in id(task).map(removed.contains) ?? false }
        for task in tasks {
            if let i = list.firstIndex(where: { id($0) == id(task) }) { list[i] = task } else { list.append(task) }
        }
        if let order {
            let place = { (task: JSONValue) in id(task).flatMap { order.firstIndex(of: $0) } ?? Int.max }
            list = list.enumerated().sorted { (place($0.element), $0.offset) < (place($1.element), $1.offset) }.map(\.element)
        }
        fields["tasks"] = .array(list)
        return .object(fields)
    }
}
