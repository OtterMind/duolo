import Foundation

/// What a computer can do beyond the first version of the messages (`Overview.features`, crates/duolo-core/src/wire.rs
/// `feature`). The phone greys out what the computer lacks rather than sending it.
public enum Feature {
    public static let reviewWith = "review_with"
    public static let cancelReview = "cancel_review"
    public static let sendFindings = "send_findings"
    /// `send_findings` with a `fixer`: another agent takes the task over to fix them.
    public static let sendFindingsTo = "send_findings_to"
    public static let reviewRounds = "review_rounds"
    public static let handoff = "handoff"
    public static let accounts = "accounts"
    public static let decideSeen = "decide_seen"
    /// The files a task changed and their diffs (`PhoneMessage.changes`, `.fileDiff`).
    public static let changes = "changes"
    /// Images with messages and new tasks, sealed onto the server first.
    public static let images = "images"
    /// Spending one of an account's usage-limit resets (`Command.resetUsageLimit`).
    public static let resetLimits = "reset_limits"
    /// Saying the user looked at a review's findings (`Command.findingsLooked`).
    public static let findingsLooked = "findings_looked"
    /// An account for a task (`Command.createTask` with an `account`, `Command.setTaskAccount`, `TaskOverview.accountPinned`).
    public static let taskAccount = "task_account"
    /// Going on now after running out of usage (`Command.restartAgent`).
    public static let restartAgent = "restart_agent"
    /// Switching the writer between its terminal and chat mode (`Command.setSurface`).
    public static let setSurface = "set_surface"
    /// Opening a pull request and merging from the phone (`Command.createPr`, `Command.mergeTask`).
    public static let deliver = "deliver"
    /// Mirroring a task's terminal and typing into it (`SyncEngine.openTerminal`).
    public static let terminal = "terminal"
    /// Waits for `PhoneMessage.overviewAck` before the next overview.
    public static let overviewAck = "overview_ack"
    /// Answers a heartbeat's `sync` with only the rev with `DesktopMessage.syncAgain` when it isn't the one last sent.
    public static let syncAgain = "sync_again"
    /// The tokens the agents used (`PhoneMessage.tokenUsage`); only while the computer's token usage plugin is on.
    public static let tokenUsage = "token_usage"
    /// A project's repositories (`ProjectOverview.repos`): a new task in one or across several, each one's branches, and
    /// a new task's branch name (`Command.createTask`'s `repo`, `repos`, `branch`).
    public static let multiRepo = "multi_repo"
    /// The models an agent offers (`PhoneMessage.models`) and a new task's (`Command.createTask`'s `model`).
    public static let taskModel = "task_model"
    /// A project added from the phone (`Command.createProject`, `Overview.adding`).
    public static let createProject = "create_project"
    /// The branch each repository of a new task starts from (`Command.createTask`'s `bases`), and each repository's
    /// default (`ProjectOverview.repoBases`).
    public static let repoBases = "repo_bases"
    /// More ways to add a project: several repositories cloned as one (`Command.createProject`'s `urls`), or a folder on
    /// the computer (`path`), found by browsing it (`PhoneMessage.folders`).
    public static let projectSources = "project_sources"
    /// The messages an agent has not read yet (`TaskOverview.unread`), taking one back or having it read now
    /// (`Command.withdrawMessage`, `.sendMessageNow`), and stopping the agent without dropping them (`.interrupt`'s `keep`).
    public static let waitingMessages = "waiting_messages"
}

/// What this phone can read beyond the first version, told to the computer with every sync.
public enum PhoneFeature {
    /// A push that sums up several (`Notice.reason` is `summary`).
    public static let summary = "summary"
    public static let pushKey = "push_key"
    /// Only what changed in the overview (`DesktopMessage.overviewPatch`).
    public static let overviewPatch = "overview_patch"
    /// A bounded window of the overview, each row cut to what the list shows; the rest is asked for
    /// (docs/design/overview-size.md).
    public static let overviewWindow = "overview_window"
    /// Messages past a few KB deflated before they are sealed (a body starting with 2).
    public static let deflate = "deflate"
    /// Says it has each overview (`PhoneMessage.overviewAck`) to a computer with `Feature.overviewAck`.
    public static let overviewAck = "overview_ack"
    /// Says in each `sync` the tasks it keeps outside the window and their versions (`PhoneMessage.sync`'s `older`), all
    /// of them.
    public static let olderVersions = "older_versions"
    /// To a computer with `Feature.syncAgain`, the heartbeat's `sync` has only the rev; it syncs in full when told to.
    public static let syncAgain = "sync_again"
    public static let all = [summary, pushKey, overviewPatch, overviewWindow, deflate, overviewAck, olderVersions, syncAgain]
}

/// Whether something can be done on a task, and if not, why (mobile/contract/behavior.json `features`).
public enum Availability: Hashable, Sendable {
    case available
    /// The computer's Duolo doesn't know it yet.
    case computerTooOld
    /// The computer does, the remote host the task is on (named) doesn't yet.
    case hostTooOld(String)

    public var isAvailable: Bool { self == .available }

    /// What to say under a greyed-out entry; nil when it is available.
    public func explanation(_ t: Localizer) -> String? {
        switch self {
        case .available: nil
        case .computerTooOld: t("mobile.needsNewerComputer")
        case .hostTooOld(let host): t("mobile.needsNewerHost", ["host": host])
        }
    }
}

extension Overview {
    /// Whether `feature` can be used, on `task` when given (its project's host may be older than the computer).
    public func availability(_ feature: String, task: TaskOverview? = nil) -> Availability {
        guard features.contains(feature) else { return .computerTooOld }
        guard let task, let project = projects.first(where: { $0.id == task.project }), project.missing.contains(feature) else {
            return .available
        }
        return .hostTooOld(project.host ?? task.host ?? "")
    }

    /// The agents `task` can be reviewed by or handed to: those on the host it runs on, as that host knows them
    /// (docs/design/mobile-architecture-rules.md, rule 3). An old computer doesn't tell them apart: all of them.
    public func agents(for task: TaskOverview) -> [AgentOption] {
        if task.host != nil, let project = projects.first(where: { $0.id == task.project }), let known = project.agents {
            return known
        }
        return agents.filter { !$0.elsewhere }
    }
}
