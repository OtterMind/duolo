//! 需要让用户看懂并处理的错误。
//!
//! 每个变体对应界面语言包里的一条 `error.<code>` 文案，参数原样交给界面填进去，
//! 所以界面能用任何语言显示；`Display` 给出英文，用于日志和命令行。
//! 其他内部错误直接用 `anyhow`，界面显示通用文案并附上英文详情。
//!
//! 新增变体时：在这里加上 `code`，并在 `locales/*.json` 的 `error.*` 里补上每种语言的文案。

use std::collections::BTreeMap;

/// 用户可处理的错误。
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum UserError {
    #[error("{path} is not inside a git repository")]
    NotGitRepo { path: String },
    #[error("git is not installed or not on PATH")]
    GitMissing,
    #[error("git {command} failed: {detail}")]
    GitFailed { command: String, detail: String },
    #[error("cannot start {program}; make sure it is installed and on PATH")]
    CommandNotFound { program: String },
    #[error("voice input needs a Duolo server (server)")]
    VoiceNotConfigured,
    #[error("microphone permission was denied")]
    VoicePermission,
    #[error("no speech was recognized")]
    NothingRecognized,
    #[error("speech recognition failed")]
    VoiceFailed,
    #[error("the server has no speech recognition right now")]
    VoiceUnavailable,
    #[error("today's voice input quota is used up")]
    VoiceQuotaExceeded,
    #[error("cannot reach the Duolo server")]
    VoiceOffline,
    #[error("not recording")]
    NotRecording,
    #[error("cannot open system settings")]
    SystemSettingsUnavailable,
    #[error("no Duolo server is configured")]
    LinkNotConfigured,
    #[error("cannot reach the Duolo server")]
    LinkOffline,
    #[error("the Duolo server refused the request")]
    LinkRefused,
    #[error("signed out of the Duolo server")]
    LinkSignedOut,
    #[error("review command is not configured (review_command)")]
    ReviewNotConfigured,
    #[error("this task has not been reviewed yet")]
    NoReview,
    #[error("the latest review has no item {item}")]
    FindingNotFound { item: u32 },
    #[error("plan {plan} not found")]
    PlanNotFound { plan: u64 },
    #[error("plan {plan} was already approved or discarded")]
    PlanDecided { plan: u64 },
    #[error("plan {plan} is the dispatch bot's and cannot be replaced from outside it")]
    PlanNotYours { plan: u64 },
    #[error("plan item {item} needs a project or an existing task")]
    PlanItemIncomplete { item: u32 },
    #[error("this is the dispatch bot's own task")]
    BotTask,
    #[error("the agent is not running")]
    AgentNotRunning,
    /// It may run on where an earlier Duolo left it, and that doesn't answer (yet).
    #[error("an agent left running earlier does not answer")]
    AgentOutOfReach,
    #[error("an image sent with the message could not be received")]
    ImageUnavailable,
    #[error("the chat cannot go back to before this message")]
    CannotRewind,
    #[error("the agent did not go back: {reason}")]
    RewindFailed { reason: String },
    #[error("the conversation went back, but the files did not: {reason}")]
    RewindFilesFailed { reason: String },
    #[error("too many images in one message")]
    TooManyImages,
    #[error("cannot reach the Duolo server")]
    ServerUnreachable,
    #[error("too many logs sent from this network within an hour")]
    TooManyBundles,
    #[error("this agent cannot run in chat mode")]
    ChatUnsupported,
    #[error("this agent's chat mode cannot continue a conversation started in its terminal")]
    ChatCannotContinue,
    #[error("this agent's terminal cannot continue a conversation started in its chat mode")]
    TerminalCannotContinue,
    #[error("this agent runs only in chat mode")]
    ChatOnly,
    #[error("this task's agent runs in chat mode, which has no terminal to show")]
    TerminalInChat,
    #[error("an agent needs a name and a command that starts it, with its quotes closed")]
    CustomAgentIncomplete,
    #[error("{kind} was not added in Settings, so it cannot be removed there")]
    AgentNotRemovable { kind: String },
    #[error("{file} is not {command}")]
    AgentLocationWrong { file: String, command: String },
    #[error("{file} did not answer --version")]
    AgentLocationFailed { file: String, command: String },
    #[error("{agent} has no build for this system in the ACP Registry")]
    AcpNoBuild { agent: String },
    #[error("{agent} is no longer in the ACP Registry")]
    AcpNotListed { agent: String },
    #[error("{agent}'s build from the ACP Registry can't be used: {detail}")]
    AcpBadBuild { agent: String, detail: String },
    #[error("the session of this conversation is not known yet")]
    SessionNotKnownYet,
    #[error("which session this conversation is in cannot be told")]
    SessionUnknown,
    #[error("the session history could not be read")]
    HistoryUnavailable,
    #[error("the session cannot be imported from this folder")]
    SessionUnavailable,
    #[error("Orca's data could not be read")]
    OrcaUnreadable,
    /// Orca has the project otherwise than it was shown before moving over, or not any more.
    #[error("{path} changed in Orca since it was listed")]
    OrcaChanged { path: String },
    #[error("cannot write {path}, which the agent needs to run safely: {detail}")]
    AgentFilesFailed { path: String, detail: String },
    #[error("could not verify that all MCP servers are disabled")]
    McpVerificationFailed { servers: String },
    #[error("the account is gone")]
    AccountNotFound,
    #[error("cannot move the account's folder {path}, so the account stays, maybe signed out: {detail}")]
    AccountNotMoved { path: String, detail: String },
    #[error("{agent} couldn't start after switching accounts, and no account is left that it may switch to by itself")]
    ChooseAccount { agent: String },
    #[error("the model does not support that reasoning effort")]
    UnsupportedEffort,
    #[error("not a model name")]
    ModelInvalid,
    #[error("cannot safely resume this session after changing model settings")]
    ModelRestartUnsafe,
    #[error("the agent's terminal can't take a command now")]
    ModelSwitchWait,
    #[error("the agent's default model isn't known")]
    ModelDefaultUnknown,
    #[error("this agent's provider has no usage-limit resets")]
    UsageResetNotOffered,
    #[error("the account isn't signed in, so its usage limit can't be reset")]
    UsageResetSignedOut,
    #[error("the usage limit couldn't be reset")]
    UsageResetFailed,
    #[error("no usage limit is used up now: no reset was spent")]
    UsageResetNothing,
    #[error("no usage-limit resets are left")]
    UsageResetNoCredit,
    #[error("the system's credential store failed: {detail}")]
    CredentialStoreFailed { detail: String },
    #[error("the earlier session can no longer be resumed")]
    EarlierSessionGone,
    #[error("the agent is no longer waiting for this answer")]
    PromptChanged,
    #[error("the command arrived too late")]
    CommandExpired,
    /// A phone sent a command this version of Duolo doesn't know: the phone app is newer than the computer's.
    #[error("Duolo on the computer is too old for this command")]
    ComputerTooOld,
    #[error("it is not known whether the command was carried out")]
    CommandUnconfirmed,
    /// A phone's command named a review run or round that is no longer the latest.
    #[error("the review has moved on to another round")]
    ReviewChanged,
    /// A phone's handoff was confirmed for a writer or status that changed since (`HandoffSeen`).
    #[error("the task changed since it was looked at")]
    TaskChanged,
    /// The account to go on with isn't the one chosen for the agent any more.
    #[error("another account was chosen meanwhile")]
    AccountChanged,
    /// Which session the task's conversation is in isn't known, or it can't be resumed: started again, its agent couldn't
    /// go on with it.
    #[error("the session of task {task:?} is not known, so it was not started again")]
    WouldStartOver { task: String },
    #[error("task not found")]
    TaskNotFound,
    #[error("the task is being closed")]
    TaskClosing,
    /// Duolo is stopping everything to quit: nothing starts any more.
    #[error("Duolo is quitting")]
    Quitting,
    #[error("project not found")]
    ProjectNotFound,
    #[error("the project still has tasks")]
    ProjectHasTasks,
    #[error("cancelled")]
    Cancelled,
    #[error("automation not found")]
    AutomationNotFound,
    #[error("this task was not started by an automation")]
    NotAutomationRun,
    #[error("the dispatch bot proposes automations in a plan")]
    BotProposesAutomations,
    #[error("no action named \"{kind}\"")]
    UnknownAction { kind: String },
    #[error("action \"{kind}\" has invalid params: {detail}")]
    ActionInvalid { kind: String, detail: String },
    #[error("action \"{kind}\" needs the user's approval")]
    ActionNeedsApproval { kind: String },
    #[error("the task's agent is still working")]
    TaskBusy,
    #[error("{location} is not a plugin Duolo can install: {detail}")]
    PluginSourceInvalid { location: String, detail: String },
    #[error("cannot download {location}: {detail}")]
    PluginFetchFailed { location: String, detail: String },
    #[error("the plugin {plugin} is not in the plugin catalog")]
    PluginNotInCatalog { plugin: String },
    #[error("the plugin {plugin} is not installed")]
    PluginNotInstalled { plugin: String },
    #[error("the plugin catalog cannot be read: {detail}")]
    CatalogUnavailable { detail: String },
    #[error("\"{text}\" is not a time Duolo understands")]
    InvalidTime { text: String },
    #[error("no wake-up #{wake}")]
    WakeNotFound { wake: u64 },
    #[error("too many wake-ups are waiting (at most {limit})")]
    TooManyWakes { limit: usize },
    #[error("\"{expr}\" is not a valid schedule")]
    InvalidSchedule { expr: String },
    #[error("no agent named \"{kind}\" in config")]
    UnknownAgent { kind: String },
    #[error("{path} already exists")]
    PathExists { path: String },
    #[error("\"{url}\" is not a git URL")]
    InvalidCloneUrl { url: String },
    #[error("{path} is not a folder")]
    NotAFolder { path: String },
    /// What was to run in this folder can't: it was moved or deleted, or its drive isn't connected.
    #[error("the folder {path} is gone")]
    FolderGone { path: String },
    /// The folder new tasks and projects go to (see [`crate::storage`]) can't be made or written to.
    #[error("cannot create files in {path}, where new tasks and projects are stored")]
    StorageUnavailable { path: String },
    #[error("cannot open {path}")]
    CannotOpenFile { path: String },
    #[error("{path} was changed or removed since it was opened")]
    FileChanged { path: String },
    #[error("{path} already exists")]
    FileExists { path: String },
    #[error("{name} can't be the name of a file")]
    InvalidFileName { name: String },
    #[error("cannot save {path}: {detail}")]
    CannotSaveFile { path: String, detail: String },
    #[error("cannot serve browsers on {address}: {detail}")]
    CannotListen { address: String, detail: String },
    #[error("cannot move {path} to the trash")]
    CannotTrashFile { path: String },
    #[error("access denied to project folder {path}")]
    ProjectAccessDenied { path: String },
    /// A session's folder is the home folder or a drive's top: too much to add as a project.
    #[error("{path} is too broad to add as a project")]
    ProjectTooBroad { path: String },
    #[error("this project has no git repository yet")]
    NoRepository,
    #[error("this task runs right in the project folder, without git")]
    NeedsGit,
    #[error("\"{name}\" is not a valid branch name")]
    InvalidBranch { name: String },
    #[error("branch \"{name}\" already exists")]
    BranchExists { name: String },
    /// The task works right on a branch with no other to go into, see `Task::base_is_commit`.
    #[error("the task works right on \"{name}\": there is no branch to merge it into")]
    NoMergeTarget { name: String },
    /// A task can't work right on a branch another folder has checked out: git allows one at a time.
    #[error("branch \"{name}\" is already checked out in {path}")]
    BranchInUse { name: String, path: String },
    #[error("\"{name}\" can't be this task's base branch")]
    BaseNotUsable { name: String },
    /// The task's branch can't be made next to the local branch that tracks its remote base (`topic/fix` next to
    /// `topic`, or `MAIN` next to `main` where file names ignore case).
    #[error("branch \"{name}\" can't be made next to \"{base}\", the local branch that tracks the base")]
    BranchBesideBase { name: String, base: String },
    #[error("{path} is a separate git repository inside the task and cannot be saved automatically")]
    NestedRepo { path: String },
    #[error("files in {path} are still being changed, so the task was kept")]
    StillChanging { path: String },
    #[error("{path} is being used by another program, so the task was kept")]
    FolderInUse { path: String },
    #[error("{path} is locked with `git worktree lock`, so the task was kept")]
    WorktreeLocked { path: String },
    #[error("could not save uncommitted changes, so the task was kept: {detail}")]
    SaveChangesFailed { detail: String },
    #[error("state.json was damaged and has been restored from its backup; the damaged file is at {path}")]
    StateRestored { path: String },
    #[error("state.json was damaged and has no usable backup; the damaged file is at {path}")]
    StateReset { path: String },
    #[error("{path} is not valid, so defaults are used: {detail}")]
    ConfigInvalid { path: String, detail: String },
    #[error("the agent plugin {path} is not valid and was skipped: {detail}")]
    AgentPluginInvalid { path: String, detail: String },
    #[error("Duolo cannot start: {detail}")]
    CannotStart { detail: String },
    #[error("the GitHub CLI (gh) is not installed or not on PATH")]
    GhMissing,
    #[error("the GitHub CLI (gh) is not signed in")]
    GhSignedOut,
    #[error("{path} has no GitHub remote named origin")]
    NotGitHubRepo { path: String },
    #[error("gh failed: {detail}")]
    GhFailed { detail: String },
    #[error("gh did not answer within {seconds} s")]
    GhTimedOut { seconds: u64 },
    #[error("the GitLab CLI (glab) is not installed or not on PATH")]
    GlabMissing,
    #[error("the GitLab CLI (glab) is not signed in to {host}")]
    GlabSignedOut { host: String },
    #[error("glab failed: {detail}")]
    GlabFailed { detail: String },
    #[error("glab did not answer within {seconds} s")]
    GlabTimedOut { seconds: u64 },
    /// The remote is on a host Duolo can only push to (not GitHub, not a GitLab `glab` knows).
    #[error("{host} is not GitHub or a GitLab that glab is signed in to")]
    NoCodeHost { host: String },
    /// The task's branch has no pull request (merge request) yet.
    #[error("{branch} has no pull request")]
    NoPullRequest { branch: String },
    /// Nothing failed in the pull request's checks, or no review comment is open: nothing to hand the agent.
    #[error("nothing to fix in the pull request")]
    NothingToFix,
    #[error("refresh the pull request")]
    RefreshPr,
    /// The host won't merge the review now: still working out whether it can, a conflict, or a rule that blocks it.
    #[error("the review can't be merged now")]
    ReviewNotMergeable,
    #[error("nothing to merge into {base}")]
    NothingToMerge { base: String },
    /// A multi-repo task's merge that went into some repositories (`merged`, their names) and then failed in `repo`.
    #[error("merged {merged}, then {repo} failed: {detail}")]
    MergedPartly { merged: String, repo: String, detail: String },
    /// A multi-repo task's pull requests that opened in some repositories (`opened`, their links) and then failed in
    /// `repo`.
    #[error("opened {opened}, then {repo} failed: {detail}")]
    PrOpenedPartly { opened: String, repo: String, detail: String },
    #[error("{base} is not a branch on the remote")]
    PrBaseMissing { base: String },
    #[error("no commits to open a pull request into {base}")]
    PrNoCommits { base: String },
    #[error("the task still has uncommitted changes")]
    MergeUncommitted,
    #[error("{base} is not a local branch")]
    MergeBaseMissing { base: String },
    #[error("the task's base branch is now {base}")]
    BaseChanged { base: String },
    #[error("{base} has new commits; a merge commit is needed")]
    MergeNotFastForward { base: String },
    #[error("merging into {base} conflicts in {files}")]
    MergeConflict { base: String, files: String },
    #[error("{path} has uncommitted changes")]
    MergeBaseDirty { path: String },
    #[error("{path} is in the middle of a merge, rebase or similar")]
    MergeBaseBusy { path: String },
    #[error("merging would overwrite files in {path}: {files}")]
    MergeWouldOverwrite { path: String, files: String },
    #[error("the repository has no remote")]
    NoRemote,
    /// Merging and pushing: the remote's copy of the branch has commits the local one lacks. Nothing was changed.
    #[error("{base} on {remote} has commits the local {base} doesn't have")]
    PushBehind { base: String, remote: String },
    /// Merging and pushing: the remote's copy of the task's branch has commits the local one lacks (it was rebased
    /// since it was pushed). Nothing was changed.
    #[error("{branch} on {remote} has commits the local {branch} doesn't have")]
    BranchDiverged { branch: String, remote: String },
    /// Merged locally, but pushing the result failed (the merge stays; push again later).
    #[error("merged into {base}, but pushing to {remote} failed: {detail}")]
    MergedNotPushed { base: String, remote: String, detail: String },
    #[error("the task is not on a branch")]
    NotOnBranch,
    /// A plugin is not installed, is off, or is being restarted after a crash.
    #[error("the plugin {plugin} is not available right now")]
    PluginUnavailable { plugin: String },
    /// A plugin could not be started or did not answer.
    #[error("the plugin {plugin} did not work: {detail}")]
    PluginFailed { plugin: String, detail: String },
    /// A JS plugin cannot start until Node has been downloaded.
    #[error("the plugin {plugin} needs Node.js, which is not ready yet")]
    PluginNeedsNode { plugin: String },
    /// A plugin asks for something other than what the consent dialog showed (it was updated meanwhile).
    #[error("the plugin {plugin} changed what it asks for")]
    PluginChanged { plugin: String },
    /// No plugin that turns issues into tasks is on.
    #[error("no plugin that creates tasks from issues is on")]
    NoTaskSource,
    /// This program was built without voice input (the standalone Linux `duolo`).
    #[error("this duolo has no voice input")]
    VoiceNotBuilt,
    /// Voice input is turned off in settings.
    #[error("voice input is off")]
    VoiceOff,
    /// A plugin's tool was used from outside the agent of a Duolo task (no token, or a stale one).
    #[error("only an agent working in a Duolo task can use plugin tools")]
    ToolAccess,
    #[error("wait for the terminal input prompt")]
    ContextWait,
    #[error("the reference has expired")]
    ContextExpired,
    #[error("too many references or too much data")]
    ContextSize,
    /// The dispatch bot is turned off in settings.
    #[error("the dispatch bot is off")]
    DispatchOff,
    /// No plugin that is on offers this tool.
    #[error("no plugin offers the tool {tool}")]
    ToolNotFound { tool: String },
    /// A remote host (a WSL distro) isn't connected right now.
    #[error("{host} isn't connected")]
    HostNotConnected { host: String },
    /// A phone's command for a remote host's task that the Duolo there doesn't know yet.
    #[error("Duolo on {host} is too old for this")]
    HostTooOld { host: String },
    /// A remote host is connected but didn't answer in time.
    #[error("{host} isn't answering")]
    HostNotResponding { host: String },
    /// A remote host's `duolo serve` went away.
    #[error("lost the connection to {host}")]
    HostDisconnected { host: String },
    /// A remote host runs another build of Duolo than this desktop.
    #[error("{host} runs Duolo {theirs}, this is {ours}")]
    HostOtherBuild { host: String, theirs: String, ours: String },
    /// The Duolo on a server is a later release than this desktop.
    #[error("{host} runs Duolo {theirs}, newer than this {ours}")]
    HostIsNewer { host: String, theirs: String, ours: String },
    /// The Duolo on a server is an older release, and replacing it interrupts the agents running there: the user
    /// says when.
    #[error("{host} runs Duolo {theirs} with {count} agents; this is {ours}")]
    HostUpdateWaiting { host: String, count: usize, theirs: String, ours: String },
    /// The home folder on a server is shared between machines, and Duolo already runs on another of them.
    #[error("Duolo already runs on {other}, which shares its home folder with {host}")]
    HostOnOtherMachine { host: String, other: String },
    /// Another desktop connected to the server and took over.
    #[error("{host} was opened on another computer")]
    HostReplaced { host: String },
    /// A server that isn't a kind Duolo runs on (`os` and `arch` as `uname` says them).
    #[error("Duolo doesn't run on {host} ({os} {arch})")]
    HostUnsupported { host: String, os: String, arch: String },
    /// The connection to a server dropped: its agents go on, and it is connected again by itself.
    #[error("lost the connection to {host}")]
    SshDisconnected { host: String },
    /// This computer has no `ssh` program, and the host needs it.
    #[error("connecting to {host} needs the ssh program")]
    SshMissing { host: String },
    /// Nothing opens VS Code's links.
    #[error("VS Code isn't installed")]
    VscodeMissing,
    /// Not something `ssh` could connect to.
    #[error("{target:?} isn't an SSH host")]
    SshBadTarget { target: String },
    #[error("couldn't reach {host}: {detail}")]
    SshUnreachable { host: String, detail: String },
    /// The server took none of the keys or passwords.
    #[error("{host} refused the sign-in: {detail}")]
    SshRefused { host: String, detail: String },
    /// Signing in takes the user (a password, a code), who isn't being asked now.
    #[error("{host} needs you to sign in")]
    SshSignInNeeded { host: String },
    /// The server's key isn't the one it had before.
    #[error("the host key of {host} changed: {detail}")]
    SshHostKeyChanged { host: String, detail: String, command: String },
    /// Any other reason, in `ssh`'s own words.
    #[error("connecting to {host} failed: {detail}")]
    SshFailed { host: String, detail: String },
    /// WSL isn't installed on this computer; `command` installs it.
    #[error("WSL isn't installed")]
    WslMissing { command: String },
    /// A plugin asked for something it can only do on this computer's own tasks (their folders, terminals,
    /// grants) for a task or project on a WSL host.
    #[error("plugins can't do this for tasks on WSL hosts yet")]
    PluginOnHost,
    /// A file pasted for an agent on a remote host is larger than it takes.
    #[error("{file} is larger than {limit}")]
    FileTooLarge { file: String, limit: String },
    /// Duolo has no build for the distro's processor.
    #[error("Duolo isn't built for {arch} ({distro})")]
    WslUnsupportedMachine { distro: String, arch: String },
    /// Installing `duolo` in the distro failed.
    #[error("couldn't install Duolo in {distro}: {detail}")]
    WslInstallFailed { distro: String, detail: String },
    /// The distro's glibc is older than the `duolo` command needs.
    #[error("{distro} has glibc {version}; Duolo needs {needed} or newer")]
    WslGlibcTooOld { distro: String, version: String, needed: String },
    /// The distro has no glibc (Alpine uses musl).
    #[error("{distro} has no glibc")]
    WslNoGlibc { distro: String },
    /// Downloading the `duolo` command for a distro failed.
    #[error("couldn't download {url}: {detail}")]
    DownloadFailed { url: String, detail: String },
    /// A download's SHA-256 isn't the one the release states.
    #[error("{file} didn't download correctly")]
    ChecksumMismatch { file: String },
    #[error("LAN peer service is disabled")]
    LanDisabled,
    #[error("LAN peer {peer} not found")]
    LanPeerNotFound { peer: String },
    #[error("LAN peer {peer} has been unpaired")]
    LanPeerRevoked { peer: String },
    #[error("LAN peer {peer} is unreachable")]
    LanPeerUnreachable { peer: String },
    #[error("invalid peer address: {detail}")]
    LanInvalidAddress { detail: String },
    #[error("invalid invite payload: {detail}")]
    LanInvalidInvite { detail: String },
    #[error("invite has expired or is no longer active")]
    LanInviteExpired,
    #[error("invite locked after too many failed attempts")]
    LanInviteLocked,
    #[error("invalid invite code")]
    LanInvalidCode,
    #[error("pairing request {request} not found or expired")]
    LanPairRequestNotFound { request: String },
    #[error("cryptographic signature verification failed")]
    LanSignatureInvalid,
    #[error("file checksum verification failed")]
    LanChecksumMismatch,
    #[error("file size {size} bytes exceeds maximum {max} bytes")]
    LanFileTooLarge { size: u64, max: u64 },
    #[error("LAN message text is {size} bytes, which exceeds {max} bytes")]
    LanTextTooLarge { size: u64, max: u64 },
    #[error("LAN exchange {exchange} not found")]
    LanExchangeNotFound { exchange: String },
    #[error("LAN exchange {exchange} is already resolved")]
    LanExchangeResolved { exchange: String },
    #[error("LAN exchange {exchange} changed while you were reviewing it")]
    LanExchangeStaleGeneration { exchange: String },
    #[error("this LAN action requires the running Duolo desktop app or host")]
    LanHostRequired,
    #[error("another Duolo process already owns the LAN service")]
    LanAlreadyRunning,
    #[error("invalid LAN message kind: {kind}")]
    LanInvalidExchangeKind { kind: String },
    #[error("no projects are shared in LAN settings")]
    LanNoAllowedProjects,
    #[error("project {project} is not shared in LAN settings")]
    LanProjectNotAllowed { project: String },
    #[error("none of the shared LAN projects exist in this workspace")]
    LanAllowedProjectsMissing,
    #[error("no read-only agent CLI is installed for LAN investigation")]
    LanNoReadOnlyAgent,
    #[error("LAN investigation timed out after {seconds}s")]
    LanTriageTimedOut { seconds: u64 },
    #[error("LAN investigation failed: {detail}")]
    LanTriageFailed { detail: String },
    #[error("LAN bot {bot} was not found")]
    LanBotNotFound { bot: String },
    #[error("LAN bot {bot} is disabled")]
    LanBotDisabled { bot: String },
    #[error("LAN bot {bot} has no bound local projects")]
    LanBotNoProjects { bot: String },
    #[error("multiple LAN bots match {bot}; specify the bot ID")]
    LanBotAmbiguous { bot: String },
    #[error("invalid LAN bot card: {detail}")]
    LanBotInvalid { detail: String },
}

impl UserError {
    /// 语言包里的键名后缀：`error.<code>`。
    pub fn code(&self) -> &'static str {
        match self {
            Self::NotGitRepo { .. } => "notGitRepo",
            Self::GitMissing => "gitMissing",
            Self::GitFailed { .. } => "gitFailed",
            Self::CommandNotFound { .. } => "commandNotFound",
            Self::VoiceNotConfigured => "voiceNotConfigured",
            Self::VoicePermission => "voicePermission",
            Self::NothingRecognized => "nothingRecognized",
            Self::VoiceFailed => "voiceFailed",
            Self::VoiceUnavailable => "voiceUnavailable",
            Self::VoiceQuotaExceeded => "voiceQuotaExceeded",
            Self::VoiceOffline => "voiceOffline",
            Self::NotRecording => "notRecording",
            Self::SystemSettingsUnavailable => "systemSettingsUnavailable",
            Self::LinkNotConfigured => "linkNotConfigured",
            Self::LinkOffline => "linkOffline",
            Self::LinkRefused => "linkRefused",
            Self::LinkSignedOut => "linkSignedOut",
            Self::ReviewNotConfigured => "reviewNotConfigured",
            Self::NoReview => "noReview",
            Self::FindingNotFound { .. } => "findingNotFound",
            Self::PlanNotFound { .. } => "planNotFound",
            Self::PlanDecided { .. } => "planDecided",
            Self::PlanNotYours { .. } => "planNotYours",
            Self::PlanItemIncomplete { .. } => "planItemIncomplete",
            Self::BotTask => "botTask",
            Self::AgentNotRunning => "agentNotRunning",
            Self::AgentOutOfReach => "agentOutOfReach",
            Self::ImageUnavailable => "imageUnavailable",
            Self::CannotRewind => "cannotRewind",
            Self::RewindFailed { .. } => "rewindFailed",
            Self::RewindFilesFailed { .. } => "rewindFilesFailed",
            Self::TooManyImages => "tooManyImages",
            Self::ServerUnreachable => "serverUnreachable",
            Self::TooManyBundles => "tooManyBundles",
            Self::ChatUnsupported => "chatUnsupported",
            Self::ChatCannotContinue => "chatCannotContinue",
            Self::TerminalCannotContinue => "terminalCannotContinue",
            Self::ChatOnly => "chatOnly",
            Self::TerminalInChat => "terminalInChat",
            Self::CustomAgentIncomplete => "customAgentIncomplete",
            Self::AgentNotRemovable { .. } => "agentNotRemovable",
            Self::AgentLocationWrong { .. } => "agentLocationWrong",
            Self::AgentLocationFailed { .. } => "agentLocationFailed",
            Self::AcpNoBuild { .. } => "acpNoBuild",
            Self::AcpNotListed { .. } => "acpNotListed",
            Self::AcpBadBuild { .. } => "acpBadBuild",
            Self::SessionNotKnownYet => "sessionNotKnownYet",
            Self::HistoryUnavailable => "historyUnavailable",
            Self::SessionUnavailable => "sessionUnavailable",
            Self::OrcaUnreadable => "orcaUnreadable",
            Self::OrcaChanged { .. } => "orcaChanged",
            Self::SessionUnknown => "sessionUnknown",
            Self::AgentFilesFailed { .. } => "agentFilesFailed",
            Self::McpVerificationFailed { servers } if servers.is_empty() => "mcpVerificationFailed",
            Self::McpVerificationFailed { .. } => "mcpServerVerificationFailed",
            Self::AccountNotFound => "accountNotFound",
            Self::AccountNotMoved { .. } => "accountNotMoved",
            Self::ChooseAccount { .. } => "chooseAccount",
            Self::UnsupportedEffort => "unsupportedEffort",
            Self::ModelInvalid => "modelInvalid",
            Self::ModelRestartUnsafe => "modelRestartUnsafe",
            Self::ModelSwitchWait => "modelSwitchWait",
            Self::ModelDefaultUnknown => "modelDefaultUnknown",
            Self::UsageResetNotOffered => "usageResetNotOffered",
            Self::UsageResetSignedOut => "usageResetSignedOut",
            Self::UsageResetFailed => "usageResetFailed",
            Self::UsageResetNothing => "usageResetNothing",
            Self::UsageResetNoCredit => "usageResetNoCredit",
            Self::CredentialStoreFailed { .. } => "credentialStoreFailed",
            Self::EarlierSessionGone => "earlierSessionGone",
            Self::PromptChanged => "promptChanged",
            Self::CommandExpired => "commandExpired",
            Self::ComputerTooOld => "computerTooOld",
            Self::CommandUnconfirmed => "commandUnconfirmed",
            Self::ReviewChanged => "reviewChanged",
            Self::TaskChanged => "taskChanged",
            Self::AccountChanged => "accountChanged",
            Self::WouldStartOver { .. } => "wouldStartOver",
            Self::TaskNotFound => "taskNotFound",
            Self::TaskClosing => "taskClosing",
            Self::Quitting => "quitting",
            Self::ProjectNotFound => "projectNotFound",
            Self::ProjectHasTasks => "projectHasTasks",
            Self::Cancelled => "cancelled",
            Self::AutomationNotFound => "automationNotFound",
            Self::NotAutomationRun => "notAutomationRun",
            Self::BotProposesAutomations => "botProposesAutomations",
            Self::UnknownAction { .. } => "unknownAction",
            Self::ActionInvalid { .. } => "actionInvalid",
            Self::ActionNeedsApproval { .. } => "actionNeedsApproval",
            Self::TaskBusy => "taskBusy",
            Self::PluginSourceInvalid { .. } => "pluginSourceInvalid",
            Self::PluginFetchFailed { .. } => "pluginFetchFailed",
            Self::PluginNotInCatalog { .. } => "pluginNotInCatalog",
            Self::PluginNotInstalled { .. } => "pluginNotInstalled",
            Self::CatalogUnavailable { .. } => "catalogUnavailable",
            Self::InvalidTime { .. } => "invalidTime",
            Self::WakeNotFound { .. } => "wakeNotFound",
            Self::TooManyWakes { .. } => "tooManyWakes",
            Self::InvalidSchedule { .. } => "invalidSchedule",
            Self::UnknownAgent { .. } => "unknownAgent",
            Self::PathExists { .. } => "pathExists",
            Self::InvalidCloneUrl { .. } => "invalidCloneUrl",
            Self::CannotOpenFile { .. } => "cannotOpenFile",
            Self::FileChanged { .. } => "fileChanged",
            Self::FileExists { .. } => "fileExists",
            Self::InvalidFileName { .. } => "invalidFileName",
            Self::CannotSaveFile { .. } => "cannotSaveFile",
            Self::CannotListen { .. } => "cannotListen",
            Self::CannotTrashFile { .. } => "cannotTrashFile",
            Self::ProjectAccessDenied { .. } => "projectAccessDenied",
            Self::ProjectTooBroad { .. } => "projectTooBroad",
            Self::NotAFolder { .. } => "notAFolder",
            Self::FolderGone { .. } => "folderGone",
            Self::StorageUnavailable { .. } => "storageUnavailable",
            Self::NoRepository => "noRepository",
            Self::NeedsGit => "needsGit",
            Self::InvalidBranch { .. } => "invalidBranch",
            Self::BranchExists { .. } => "branchExists",
            Self::NoMergeTarget { .. } => "noMergeTarget",
            Self::BranchInUse { .. } => "branchInUse",
            Self::BaseNotUsable { .. } => "baseNotUsable",
            Self::BranchBesideBase { .. } => "branchBesideBase",
            Self::NestedRepo { .. } => "nestedRepo",
            Self::StillChanging { .. } => "stillChanging",
            Self::FolderInUse { .. } => "folderInUse",
            Self::WorktreeLocked { .. } => "worktreeLocked",
            Self::SaveChangesFailed { .. } => "saveChangesFailed",
            Self::StateRestored { .. } => "stateRestored",
            Self::StateReset { .. } => "stateReset",
            Self::ConfigInvalid { .. } => "configInvalid",
            Self::AgentPluginInvalid { .. } => "agentPluginInvalid",
            Self::CannotStart { .. } => "cannotStart",
            Self::GhMissing => "ghMissing",
            Self::GhSignedOut => "ghSignedOut",
            Self::NotGitHubRepo { .. } => "notGitHubRepo",
            Self::GhFailed { .. } => "ghFailed",
            Self::GhTimedOut { .. } => "ghTimedOut",
            Self::GlabMissing => "glabMissing",
            Self::GlabSignedOut { .. } => "glabSignedOut",
            Self::GlabFailed { .. } => "glabFailed",
            Self::GlabTimedOut { .. } => "glabTimedOut",
            Self::NoCodeHost { .. } => "noCodeHost",
            Self::NoPullRequest { .. } => "noPullRequest",
            Self::NothingToFix => "nothingToFix",
            Self::RefreshPr => "refreshPr",
            Self::ReviewNotMergeable => "reviewNotMergeable",
            Self::NothingToMerge { .. } => "nothingToMerge",
            Self::MergedPartly { .. } => "mergedPartly",
            Self::PrOpenedPartly { .. } => "prOpenedPartly",
            Self::PrBaseMissing { .. } => "prBaseMissing",
            Self::PrNoCommits { .. } => "prNoCommits",
            Self::MergeUncommitted => "mergeUncommitted",
            Self::MergeBaseMissing { .. } => "mergeBaseMissing",
            Self::BaseChanged { .. } => "baseChanged",
            Self::MergeNotFastForward { .. } => "mergeNotFastForward",
            Self::MergeConflict { .. } => "mergeConflict",
            Self::MergeBaseDirty { .. } => "mergeBaseDirty",
            Self::MergeBaseBusy { .. } => "mergeBaseBusy",
            Self::MergeWouldOverwrite { .. } => "mergeWouldOverwrite",
            Self::NoRemote => "noRemote",
            Self::PushBehind { .. } => "pushBehind",
            Self::BranchDiverged { .. } => "branchDiverged",
            Self::MergedNotPushed { .. } => "mergedNotPushed",
            Self::NotOnBranch => "notOnBranch",
            Self::PluginUnavailable { .. } => "pluginUnavailable",
            Self::PluginFailed { .. } => "pluginFailed",
            Self::PluginNeedsNode { .. } => "pluginNeedsNode",
            Self::PluginChanged { .. } => "pluginChanged",
            Self::NoTaskSource => "noTaskSource",
            Self::VoiceOff => "voiceOff",
            Self::VoiceNotBuilt => "voiceNotBuilt",
            Self::ToolAccess => "toolAccess",
            Self::ContextWait => "contextWait",
            Self::ContextExpired => "contextExpired",
            Self::ContextSize => "contextSize",
            Self::DispatchOff => "dispatchOff",
            Self::ToolNotFound { .. } => "toolNotFound",
            Self::HostNotConnected { .. } => "hostNotConnected",
            Self::HostTooOld { .. } => "hostTooOld",
            Self::HostDisconnected { .. } => "hostDisconnected",
            Self::HostNotResponding { .. } => "hostNotResponding",
            Self::HostOtherBuild { .. } => "hostOtherBuild",
            Self::HostIsNewer { .. } => "hostIsNewer",
            Self::HostUpdateWaiting { .. } => "hostUpdateWaiting",
            Self::HostOnOtherMachine { .. } => "hostOnOtherMachine",
            Self::HostReplaced { .. } => "hostReplaced",
            Self::HostUnsupported { .. } => "hostUnsupported",
            Self::SshDisconnected { .. } => "sshDisconnected",
            Self::SshMissing { .. } => "sshMissing",
            Self::VscodeMissing => "vscodeMissing",
            Self::SshBadTarget { .. } => "sshBadTarget",
            Self::SshUnreachable { .. } => "sshUnreachable",
            Self::SshRefused { .. } => "sshRefused",
            Self::SshSignInNeeded { .. } => "sshSignInNeeded",
            Self::SshHostKeyChanged { .. } => "sshHostKeyChanged",
            Self::SshFailed { .. } => "sshFailed",
            Self::WslMissing { .. } => "wslMissing",
            Self::FileTooLarge { .. } => "fileTooLarge",
            Self::PluginOnHost => "pluginOnHost",
            Self::WslUnsupportedMachine { .. } => "wslUnsupportedMachine",
            Self::WslInstallFailed { .. } => "wslInstallFailed",
            Self::WslGlibcTooOld { .. } => "wslGlibcTooOld",
            Self::WslNoGlibc { .. } => "wslNoGlibc",
            Self::DownloadFailed { .. } => "downloadFailed",
            Self::ChecksumMismatch { .. } => "checksumMismatch",
            Self::LanDisabled => "lanDisabled",
            Self::LanPeerNotFound { .. } => "lanPeerNotFound",
            Self::LanPeerRevoked { .. } => "lanPeerRevoked",
            Self::LanPeerUnreachable { .. } => "lanPeerUnreachable",
            Self::LanInvalidAddress { .. } => "lanInvalidAddress",
            Self::LanInvalidInvite { .. } => "lanInvalidInvite",
            Self::LanInviteExpired => "lanInviteExpired",
            Self::LanInviteLocked => "lanInviteLocked",
            Self::LanInvalidCode => "lanInvalidCode",
            Self::LanPairRequestNotFound { .. } => "lanPairRequestNotFound",
            Self::LanSignatureInvalid => "lanSignatureInvalid",
            Self::LanChecksumMismatch => "lanChecksumMismatch",
            Self::LanFileTooLarge { .. } => "lanFileTooLarge",
            Self::LanTextTooLarge { .. } => "lanTextTooLarge",
            Self::LanExchangeNotFound { .. } => "lanExchangeNotFound",
            Self::LanExchangeResolved { .. } => "lanExchangeResolved",
            Self::LanExchangeStaleGeneration { .. } => "lanExchangeStaleGeneration",
            Self::LanHostRequired => "lanHostRequired",
            Self::LanAlreadyRunning => "lanAlreadyRunning",
            Self::LanInvalidExchangeKind { .. } => "lanInvalidExchangeKind",
            Self::LanNoAllowedProjects => "lanNoAllowedProjects",
            Self::LanProjectNotAllowed { .. } => "lanProjectNotAllowed",
            Self::LanAllowedProjectsMissing => "lanAllowedProjectsMissing",
            Self::LanNoReadOnlyAgent => "lanNoReadOnlyAgent",
            Self::LanTriageTimedOut { .. } => "lanTriageTimedOut",
            Self::LanTriageFailed { .. } => "lanTriageFailed",
            Self::LanBotNotFound { .. } => "lanBotNotFound",
            Self::LanBotDisabled { .. } => "lanBotDisabled",
            Self::LanBotNoProjects { .. } => "lanBotNoProjects",
            Self::LanBotAmbiguous { .. } => "lanBotAmbiguous",
            Self::LanBotInvalid { .. } => "lanBotInvalid",
        }
    }

    /// 当前语言的说明（命令行和终端界面使用；桌面界面用错误码自己翻译）。
    pub fn localized(&self) -> String {
        let params = self.params();
        let vars: Vec<(&str, &dyn std::fmt::Display)> =
            params.iter().map(|(k, v)| (*k, v as &dyn std::fmt::Display)).collect();
        crate::i18n::tf(&format!("error.{}", self.code()), &vars)
    }

    /// 填进文案的参数。
    pub fn params(&self) -> BTreeMap<&'static str, String> {
        let mut params = BTreeMap::new();
        match self {
            Self::NotGitRepo { path } => {
                params.insert("path", path.clone());
            }
            Self::GitFailed { command, detail } => {
                params.insert("command", command.clone());
                params.insert("detail", detail.clone());
            }
            Self::MergedPartly { merged, repo, detail } => {
                params.insert("merged", merged.clone());
                params.insert("repo", repo.clone());
                params.insert("detail", detail.clone());
            }
            Self::PrOpenedPartly { opened, repo, detail } => {
                params.insert("opened", opened.clone());
                params.insert("repo", repo.clone());
                params.insert("detail", detail.clone());
            }
            Self::CredentialStoreFailed { detail } => {
                params.insert("detail", detail.clone());
            }
            Self::CommandNotFound { program } => {
                params.insert("program", program.clone());
            }
            Self::FindingNotFound { item } | Self::PlanItemIncomplete { item } => {
                params.insert("item", item.to_string());
            }
            Self::PlanNotFound { plan } | Self::PlanDecided { plan } | Self::PlanNotYours { plan } => {
                params.insert("plan", plan.to_string());
            }
            Self::UnknownAgent { kind } => {
                params.insert("kind", kind.clone());
                params.insert("config", data_path(|paths| paths.config_file()));
                params.insert("agents", data_path(|paths| paths.agents()));
            }
            Self::UnknownAction { kind } | Self::ActionNeedsApproval { kind } | Self::AgentNotRemovable { kind } => {
                params.insert("kind", kind.clone());
            }
            Self::AgentLocationWrong { file, command } | Self::AgentLocationFailed { file, command } => {
                params.insert("file", file.clone());
                params.insert("command", command.clone());
            }
            Self::VoiceNotConfigured | Self::LinkNotConfigured | Self::ReviewNotConfigured => {
                params.insert("config", data_path(|paths| paths.config_file()));
            }
            Self::AgentFilesFailed { path, detail } | Self::AccountNotMoved { path, detail } => {
                params.insert("path", path.clone());
                params.insert("detail", detail.clone());
            }
            Self::McpVerificationFailed { servers } if !servers.is_empty() => {
                params.insert("servers", servers.clone());
            }
            Self::ActionInvalid { kind, detail } => {
                params.insert("kind", kind.clone());
                params.insert("detail", detail.clone());
            }
            Self::PluginSourceInvalid { location, detail } | Self::PluginFetchFailed { location, detail } => {
                params.insert("location", location.clone());
                params.insert("detail", detail.clone());
            }
            Self::WouldStartOver { task } => {
                params.insert("task", task.clone());
            }
            Self::AcpNoBuild { agent } | Self::AcpNotListed { agent } | Self::ChooseAccount { agent } => {
                params.insert("agent", agent.clone());
            }
            Self::AcpBadBuild { agent, detail } => {
                params.insert("agent", agent.clone());
                params.insert("detail", detail.clone());
            }
            Self::PluginNotInCatalog { plugin } | Self::PluginNotInstalled { plugin } => {
                params.insert("plugin", plugin.clone());
            }
            Self::CatalogUnavailable { detail } => {
                params.insert("detail", detail.clone());
            }
            Self::InvalidTime { text } => {
                params.insert("text", text.clone());
            }
            Self::WakeNotFound { wake } => {
                params.insert("wake", wake.to_string());
            }
            Self::TooManyWakes { limit } => {
                params.insert("limit", limit.to_string());
            }
            Self::PathExists { path }
            | Self::NestedRepo { path }
            | Self::StillChanging { path }
            | Self::FolderInUse { path }
            | Self::WorktreeLocked { path }
            | Self::StateRestored { path }
            | Self::StateReset { path } => {
                params.insert("path", path.clone());
            }
            Self::NotGitHubRepo { path } => {
                params.insert("path", path.clone());
            }
            Self::SaveChangesFailed { detail }
            | Self::CannotStart { detail }
            | Self::GhFailed { detail }
            | Self::GlabFailed { detail } => {
                params.insert("detail", detail.clone());
            }
            Self::GhTimedOut { seconds } | Self::GlabTimedOut { seconds } => {
                params.insert("seconds", seconds.to_string());
            }
            Self::GlabSignedOut { host } | Self::NoCodeHost { host } => {
                params.insert("host", host.clone());
            }
            Self::NoPullRequest { branch } => {
                params.insert("branch", branch.clone());
            }
            Self::ConfigInvalid { path, detail }
            | Self::AgentPluginInvalid { path, detail }
            | Self::CannotSaveFile { path, detail } => {
                params.insert("path", path.clone());
                params.insert("detail", detail.clone());
            }
            Self::CannotListen { address, detail } => {
                params.insert("address", address.clone());
                params.insert("detail", detail.clone());
            }
            Self::InvalidSchedule { expr } => {
                params.insert("expr", expr.clone());
            }
            Self::InvalidCloneUrl { url } => {
                params.insert("url", url.clone());
            }
            Self::NotAFolder { path }
            | Self::FolderGone { path }
            | Self::StorageUnavailable { path }
            | Self::CannotOpenFile { path }
            | Self::FileChanged { path }
            | Self::FileExists { path }
            | Self::CannotTrashFile { path }
            | Self::ProjectAccessDenied { path }
            | Self::ProjectTooBroad { path }
            | Self::OrcaChanged { path } => {
                params.insert("path", path.clone());
            }
            Self::BranchBesideBase { name, base } => {
                params.insert("name", name.clone());
                params.insert("base", base.clone());
            }
            Self::BranchInUse { name, path } => {
                params.insert("name", name.clone());
                params.insert("path", path.clone());
            }
            Self::InvalidFileName { name }
            | Self::InvalidBranch { name }
            | Self::BranchExists { name }
            | Self::BaseNotUsable { name }
            | Self::NoMergeTarget { name } => {
                params.insert("name", name.clone());
            }
            Self::NothingToMerge { base }
            | Self::MergeBaseMissing { base }
            | Self::BaseChanged { base }
            | Self::MergeNotFastForward { base }
            | Self::PrBaseMissing { base }
            | Self::PrNoCommits { base } => {
                params.insert("base", base.clone());
            }
            Self::MergeConflict { base, files } => {
                params.insert("base", base.clone());
                params.insert("files", files.clone());
            }
            Self::PushBehind { base, remote } => {
                params.insert("base", base.clone());
                params.insert("remote", remote.clone());
            }
            Self::BranchDiverged { branch, remote } => {
                params.insert("branch", branch.clone());
                params.insert("remote", remote.clone());
            }
            Self::MergedNotPushed { base, remote, detail } => {
                params.insert("base", base.clone());
                params.insert("remote", remote.clone());
                params.insert("detail", detail.clone());
            }
            Self::MergeBaseDirty { path } | Self::MergeBaseBusy { path } => {
                params.insert("path", path.clone());
            }
            Self::MergeWouldOverwrite { path, files } => {
                params.insert("path", path.clone());
                params.insert("files", files.clone());
            }
            Self::PluginUnavailable { plugin } | Self::PluginNeedsNode { plugin } | Self::PluginChanged { plugin } => {
                params.insert("plugin", plugin.clone());
            }
            Self::PluginFailed { plugin, detail } => {
                params.insert("plugin", plugin.clone());
                params.insert("detail", detail.clone());
            }
            Self::HostNotConnected { host }
            | Self::HostDisconnected { host }
            | Self::HostNotResponding { host }
            | Self::HostTooOld { host } => {
                params.insert("host", host.clone());
            }
            Self::HostOtherBuild { host, theirs, ours } => {
                params.insert("host", host.clone());
                params.insert("theirs", theirs.clone());
                params.insert("ours", ours.clone());
            }
            Self::HostIsNewer { host, theirs, ours } => {
                params.insert("host", host.clone());
                params.insert("theirs", theirs.clone());
                params.insert("ours", ours.clone());
            }
            Self::HostUpdateWaiting { host, count, theirs, ours } => {
                params.insert("host", host.clone());
                params.insert("count", count.to_string());
                params.insert("theirs", theirs.clone());
                params.insert("ours", ours.clone());
            }
            Self::HostOnOtherMachine { host, other } => {
                params.insert("host", host.clone());
                params.insert("other", other.clone());
            }
            Self::HostReplaced { host }
            | Self::SshDisconnected { host }
            | Self::SshMissing { host }
            | Self::SshSignInNeeded { host } => {
                params.insert("host", host.clone());
            }
            Self::HostUnsupported { host, os, arch } => {
                params.insert("host", host.clone());
                params.insert("os", os.clone());
                params.insert("arch", arch.clone());
            }
            Self::SshBadTarget { target } => {
                params.insert("target", target.clone());
            }
            Self::SshUnreachable { host, detail }
            | Self::SshRefused { host, detail }
            | Self::SshFailed { host, detail } => {
                params.insert("host", host.clone());
                params.insert("detail", detail.clone());
            }
            Self::SshHostKeyChanged { host, detail, command } => {
                params.insert("host", host.clone());
                params.insert("detail", detail.clone());
                params.insert("command", command.clone());
            }
            Self::WslMissing { command } => {
                params.insert("command", command.clone());
            }
            Self::FileTooLarge { file, limit } => {
                params.insert("file", file.clone());
                params.insert("limit", limit.clone());
            }
            Self::WslUnsupportedMachine { distro, arch } => {
                params.insert("distro", distro.clone());
                params.insert("arch", arch.clone());
            }
            Self::WslInstallFailed { distro, detail } => {
                params.insert("distro", distro.clone());
                params.insert("detail", detail.clone());
            }
            Self::WslGlibcTooOld { distro, version, needed } => {
                params.insert("distro", distro.clone());
                params.insert("version", version.clone());
                params.insert("needed", needed.clone());
            }
            Self::WslNoGlibc { distro } => {
                params.insert("distro", distro.clone());
            }
            Self::DownloadFailed { url, detail } => {
                params.insert("url", url.clone());
                params.insert("detail", detail.clone());
            }
            Self::ChecksumMismatch { file } => {
                params.insert("file", file.clone());
            }
            Self::ToolNotFound { tool } => {
                params.insert("tool", tool.clone());
            }
            Self::RewindFailed { reason } | Self::RewindFilesFailed { reason } => {
                params.insert("reason", reason.clone());
            }
            Self::LanPeerNotFound { peer } | Self::LanPeerRevoked { peer } | Self::LanPeerUnreachable { peer } => {
                params.insert("peer", peer.clone());
            }
            Self::LanInvalidAddress { detail }
            | Self::LanInvalidInvite { detail }
            | Self::LanTriageFailed { detail }
            | Self::LanBotInvalid { detail } => {
                params.insert("detail", detail.clone());
            }
            Self::LanBotNotFound { bot }
            | Self::LanBotDisabled { bot }
            | Self::LanBotNoProjects { bot }
            | Self::LanBotAmbiguous { bot } => {
                params.insert("bot", bot.clone());
            }
            Self::LanPairRequestNotFound { request } => {
                params.insert("request", request.clone());
            }
            Self::LanFileTooLarge { size, max } | Self::LanTextTooLarge { size, max } => {
                params.insert("size", size.to_string());
                params.insert("max", max.to_string());
            }
            Self::LanExchangeNotFound { exchange }
            | Self::LanExchangeResolved { exchange }
            | Self::LanExchangeStaleGeneration { exchange } => {
                params.insert("exchange", exchange.clone());
            }
            Self::LanInvalidExchangeKind { kind } => {
                params.insert("kind", kind.clone());
            }
            Self::LanProjectNotAllowed { project } => {
                params.insert("project", project.clone());
            }
            Self::LanTriageTimedOut { seconds } => {
                params.insert("seconds", seconds.to_string());
            }
            _ => {}
        }
        params
    }
}

/// 给用户看的错误说明（命令行和终端界面使用）：用户能处理的错误按当前语言显示，
/// 其他内部错误套上通用文案，附英文详情。
pub fn describe(err: &anyhow::Error) -> String {
    match err.chain().find_map(|e| e.downcast_ref::<UserError>()) {
        Some(user) => user.localized(),
        None => crate::i18n::tf("error.internal", &[("message", &format!("{err:#}"))]),
    }
}

/// Where a file of this machine's data folder is (`config.toml` sits in `~/.duolo` on macOS and Linux,
/// `%USERPROFILE%\.duolo` on Windows, or wherever `DUOLO_HOME` points), for the messages that tell you to edit it.
fn data_path(file: impl Fn(&crate::paths::Paths) -> std::path::PathBuf) -> String {
    match crate::paths::Paths::discover() {
        Ok(paths) => file(&paths).display().to_string(),
        Err(_) => file(&crate::paths::Paths::at("~/.duolo")).display().to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_code_has_text_in_every_language() {
        let all = [
            UserError::NotGitRepo { path: "/x".into() },
            UserError::GitMissing,
            UserError::GitFailed { command: "c".into(), detail: "d".into() },
            UserError::CommandNotFound { program: "p".into() },
            UserError::VoiceNotConfigured,
            UserError::VoicePermission,
            UserError::NothingRecognized,
            UserError::VoiceFailed,
            UserError::VoiceUnavailable,
            UserError::VoiceQuotaExceeded,
            UserError::VoiceOffline,
            UserError::NotRecording,
            UserError::SystemSettingsUnavailable,
            UserError::LinkNotConfigured,
            UserError::LinkOffline,
            UserError::LinkRefused,
            UserError::LinkSignedOut,
            UserError::ReviewNotConfigured,
            UserError::NoReview,
            UserError::FindingNotFound { item: 1 },
            UserError::PlanNotFound { plan: 1 },
            UserError::PlanDecided { plan: 1 },
            UserError::PlanNotYours { plan: 1 },
            UserError::PlanItemIncomplete { item: 1 },
            UserError::BotTask,
            UserError::AgentNotRunning,
            UserError::AgentOutOfReach,
            UserError::ImageUnavailable,
            UserError::CannotRewind,
            UserError::RewindFailed { reason: "x".into() },
            UserError::RewindFilesFailed { reason: "x".into() },
            UserError::TooManyImages,
            UserError::ServerUnreachable,
            UserError::TooManyBundles,
            UserError::ChatUnsupported,
            UserError::ChatCannotContinue,
            UserError::TerminalCannotContinue,
            UserError::ChatOnly,
            UserError::TerminalInChat,
            UserError::CustomAgentIncomplete,
            UserError::AgentNotRemovable { kind: "k".into() },
            UserError::AgentLocationWrong { file: "f".into(), command: "c".into() },
            UserError::AgentLocationFailed { file: "f".into(), command: "c".into() },
            UserError::AcpNoBuild { agent: "a".into() },
            UserError::AcpNotListed { agent: "a".into() },
            UserError::AcpBadBuild { agent: "a".into(), detail: "d".into() },
            UserError::SessionNotKnownYet,
            UserError::SessionUnknown,
            UserError::HistoryUnavailable,
            UserError::SessionUnavailable,
            UserError::OrcaUnreadable,
            UserError::OrcaChanged { path: "/x".into() },
            UserError::AgentFilesFailed { path: "p".into(), detail: "d".into() },
            UserError::McpVerificationFailed { servers: String::new() },
            UserError::McpVerificationFailed { servers: "example".into() },
            UserError::AccountNotFound,
            UserError::AccountNotMoved { path: "/x".into(), detail: "busy".into() },
            UserError::ChooseAccount { agent: "a".into() },
            UserError::UnsupportedEffort,
            UserError::ModelInvalid,
            UserError::ModelRestartUnsafe,
            UserError::ModelSwitchWait,
            UserError::ModelDefaultUnknown,
            UserError::UsageResetNotOffered,
            UserError::UsageResetSignedOut,
            UserError::UsageResetFailed,
            UserError::UsageResetNothing,
            UserError::UsageResetNoCredit,
            UserError::CredentialStoreFailed { detail: "x".into() },
            UserError::EarlierSessionGone,
            UserError::TaskNotFound,
            UserError::TaskClosing,
            UserError::Quitting,
            UserError::ProjectNotFound,
            UserError::ProjectHasTasks,
            UserError::Cancelled,
            UserError::AutomationNotFound,
            UserError::NotAutomationRun,
            UserError::BotProposesAutomations,
            UserError::UnknownAction { kind: "k".into() },
            UserError::ActionInvalid { kind: "k".into(), detail: "d".into() },
            UserError::ActionNeedsApproval { kind: "k".into() },
            UserError::TaskBusy,
            UserError::PluginSourceInvalid { location: "l".into(), detail: "d".into() },
            UserError::PluginFetchFailed { location: "l".into(), detail: "d".into() },
            UserError::PluginNotInCatalog { plugin: "p".into() },
            UserError::PluginNotInstalled { plugin: "p".into() },
            UserError::CatalogUnavailable { detail: "d".into() },
            UserError::InvalidTime { text: "t".into() },
            UserError::WakeNotFound { wake: 1 },
            UserError::TooManyWakes { limit: 1 },
            UserError::InvalidSchedule { expr: "e".into() },
            UserError::UnknownAgent { kind: "k".into() },
            UserError::PathExists { path: "/x".into() },
            UserError::InvalidCloneUrl { url: "u".into() },
            UserError::NotAFolder { path: "/x".into() },
            UserError::FolderGone { path: "/x".into() },
            UserError::StorageUnavailable { path: "/x".into() },
            UserError::CannotOpenFile { path: "/x".into() },
            UserError::FileChanged { path: "/x".into() },
            UserError::FileExists { path: "/x".into() },
            UserError::InvalidFileName { name: "n".into() },
            UserError::CannotSaveFile { path: "/x".into(), detail: "d".into() },
            UserError::CannotListen { address: "127.0.0.1:1".into(), detail: "d".into() },
            UserError::CannotTrashFile { path: "/x".into() },
            UserError::ProjectAccessDenied { path: "/x".into() },
            UserError::ProjectTooBroad { path: "/x".into() },
            UserError::NoRepository,
            UserError::NeedsGit,
            UserError::InvalidBranch { name: "n".into() },
            UserError::BranchExists { name: "n".into() },
            UserError::NoMergeTarget { name: "n".into() },
            UserError::BranchInUse { name: "n".into(), path: "p".into() },
            UserError::BaseNotUsable { name: "n".into() },
            UserError::BranchBesideBase { name: "n".into(), base: "b".into() },
            UserError::NestedRepo { path: "/x".into() },
            UserError::StillChanging { path: "/x".into() },
            UserError::FolderInUse { path: "/x".into() },
            UserError::WorktreeLocked { path: "/x".into() },
            UserError::SaveChangesFailed { detail: "d".into() },
            UserError::StateRestored { path: "/x".into() },
            UserError::StateReset { path: "/x".into() },
            UserError::ConfigInvalid { path: "/x".into(), detail: "d".into() },
            UserError::AgentPluginInvalid { path: "/x".into(), detail: "d".into() },
            UserError::CannotStart { detail: "d".into() },
            UserError::GhMissing,
            UserError::GhSignedOut,
            UserError::NotGitHubRepo { path: "/x".into() },
            UserError::GhFailed { detail: "d".into() },
            UserError::GhTimedOut { seconds: 20 },
            UserError::GlabMissing,
            UserError::GlabSignedOut { host: "h".into() },
            UserError::GlabFailed { detail: "d".into() },
            UserError::GlabTimedOut { seconds: 20 },
            UserError::NoCodeHost { host: "h".into() },
            UserError::NoPullRequest { branch: "b".into() },
            UserError::NothingToFix,
            UserError::RefreshPr,
            UserError::ReviewNotMergeable,
            UserError::NothingToMerge { base: "b".into() },
            UserError::MergedPartly { merged: "api".into(), repo: "web".into(), detail: "d".into() },
            UserError::PrOpenedPartly { opened: "u".into(), repo: "web".into(), detail: "d".into() },
            UserError::PrBaseMissing { base: "b".into() },
            UserError::PrNoCommits { base: "b".into() },
            UserError::MergeUncommitted,
            UserError::MergeBaseMissing { base: "b".into() },
            UserError::BaseChanged { base: "b".into() },
            UserError::MergeNotFastForward { base: "b".into() },
            UserError::MergeConflict { base: "b".into(), files: "f".into() },
            UserError::MergeBaseDirty { path: "/x".into() },
            UserError::MergeBaseBusy { path: "/x".into() },
            UserError::MergeWouldOverwrite { path: "/x".into(), files: "f".into() },
            UserError::NoRemote,
            UserError::PushBehind { base: "b".into(), remote: "r".into() },
            UserError::BranchDiverged { branch: "b".into(), remote: "r".into() },
            UserError::MergedNotPushed { base: "b".into(), remote: "r".into(), detail: "d".into() },
            UserError::NotOnBranch,
            UserError::PluginUnavailable { plugin: "a.b".into() },
            UserError::PluginFailed { plugin: "a.b".into(), detail: "d".into() },
            UserError::PluginNeedsNode { plugin: "a.b".into() },
            UserError::PluginChanged { plugin: "a.b".into() },
            UserError::NoTaskSource,
            UserError::VoiceOff,
            UserError::VoiceNotBuilt,
            UserError::ToolAccess,
            UserError::ContextWait,
            UserError::ContextExpired,
            UserError::ContextSize,
            UserError::DispatchOff,
            UserError::ToolNotFound { tool: "t".into() },
            UserError::HostNotConnected { host: "h".into() },
            UserError::HostTooOld { host: "h".into() },
            UserError::ReviewChanged,
            UserError::TaskChanged,
            UserError::AccountChanged,
            UserError::WouldStartOver { task: "a".into() },
            UserError::HostDisconnected { host: "h".into() },
            UserError::HostNotResponding { host: "h".into() },
            UserError::HostOtherBuild { host: "h".into(), theirs: "1".into(), ours: "2".into() },
            UserError::HostIsNewer { host: "h".into(), theirs: "2".into(), ours: "1".into() },
            UserError::HostUpdateWaiting { host: "h".into(), count: 2, theirs: "1".into(), ours: "2".into() },
            UserError::HostOnOtherMachine { host: "h".into(), other: "o".into() },
            UserError::HostReplaced { host: "h".into() },
            UserError::HostUnsupported { host: "h".into(), os: "FreeBSD".into(), arch: "a".into() },
            UserError::SshDisconnected { host: "h".into() },
            UserError::SshMissing { host: "h".into() },
            UserError::VscodeMissing,
            UserError::SshBadTarget { target: "t".into() },
            UserError::SshUnreachable { host: "h".into(), detail: "x".into() },
            UserError::SshRefused { host: "h".into(), detail: "x".into() },
            UserError::SshSignInNeeded { host: "h".into() },
            UserError::SshHostKeyChanged { host: "h".into(), detail: "x".into(), command: "c".into() },
            UserError::SshFailed { host: "h".into(), detail: "x".into() },
            UserError::WslMissing { command: "c".into() },
            UserError::FileTooLarge { file: "f".into(), limit: "1 MB".into() },
            UserError::PluginOnHost,
            UserError::WslUnsupportedMachine { distro: "d".into(), arch: "a".into() },
            UserError::WslInstallFailed { distro: "d".into(), detail: "x".into() },
            UserError::WslGlibcTooOld { distro: "d".into(), version: "2.27".into(), needed: "2.31".into() },
            UserError::WslNoGlibc { distro: "d".into() },
            UserError::DownloadFailed { url: "u".into(), detail: "x".into() },
            UserError::ChecksumMismatch { file: "f".into() },
            UserError::LanDisabled,
            UserError::LanPeerNotFound { peer: "p".into() },
            UserError::LanPeerRevoked { peer: "p".into() },
            UserError::LanPeerUnreachable { peer: "p".into() },
            UserError::LanInvalidAddress { detail: "d".into() },
            UserError::LanInvalidInvite { detail: "d".into() },
            UserError::LanInviteExpired,
            UserError::LanInviteLocked,
            UserError::LanInvalidCode,
            UserError::LanPairRequestNotFound { request: "r".into() },
            UserError::LanSignatureInvalid,
            UserError::LanChecksumMismatch,
            UserError::LanFileTooLarge { size: 10, max: 5 },
            UserError::LanTextTooLarge { size: 10, max: 5 },
            UserError::LanExchangeNotFound { exchange: "e".into() },
            UserError::LanExchangeResolved { exchange: "e".into() },
            UserError::LanExchangeStaleGeneration { exchange: "e".into() },
            UserError::LanHostRequired,
            UserError::LanAlreadyRunning,
            UserError::LanInvalidExchangeKind { kind: "k".into() },
            UserError::LanNoAllowedProjects,
            UserError::LanProjectNotAllowed { project: "p".into() },
            UserError::LanAllowedProjectsMissing,
            UserError::LanNoReadOnlyAgent,
            UserError::LanTriageTimedOut { seconds: 30 },
            UserError::LanTriageFailed { detail: "d".into() },
            UserError::LanBotNotFound { bot: "b".into() },
            UserError::LanBotDisabled { bot: "b".into() },
            UserError::LanBotNoProjects { bot: "b".into() },
            UserError::LanBotAmbiguous { bot: "b".into() },
            UserError::LanBotInvalid { detail: "d".into() },
        ];
        for err in all {
            let key = format!("error.{}", err.code());
            for locale in crate::i18n::locales() {
                let text = crate::i18n::translate(locale, &key);
                assert_ne!(text, key, "{locale} has no text for {key}");
                let mut rest = text.to_string();
                for name in err.params().keys() {
                    assert!(text.contains(&format!("{{{name}}}")), "{locale} {key} lacks {{{name}}}");
                    rest = rest.replace(&format!("{{{name}}}"), "");
                }
                assert!(!rest.contains('{'), "{locale} {key} names what the error does not give: {rest}");
            }
        }
    }

    #[test]
    fn code_and_params() {
        let err = UserError::NotGitRepo { path: "/tmp/x".into() };
        assert_eq!(err.code(), "notGitRepo");
        assert_eq!(err.params()["path"], "/tmp/x");
        assert_eq!(err.to_string(), "/tmp/x is not inside a git repository");
        // Messages about the config file name this machine's file, not a Unix-only `~/.duolo/config.toml`.
        let config = UserError::LinkNotConfigured.params()["config"].clone();
        assert!(config.ends_with("config.toml") && !config.starts_with('~'), "{config}");
    }
}
