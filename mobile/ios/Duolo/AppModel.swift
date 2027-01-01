import DuoloKit
import Network
import Observation
import os
import SwiftUI
import UIKit
import UserNotifications

/// What the app did with the computer, in the system log (`log show --predicate 'subsystem == "io.duolo.app"'`):
/// commands by name and their results, and the connection's state; never what was said.
private let log = Logger(subsystem: "io.duolo.app", category: "sync")

/// 界面用的全部状态。数据都从 `LocalStore` 读，`SyncEngine` 说变了就重新读一遍，界面不直接碰网络。
@MainActor @Observable
final class AppModel {
    // MARK: 数据

    private(set) var computers: [Computer] = []
    private(set) var current: Computer?
    private(set) var overview: Overview?
    private(set) var rows: [TaskRow] = []
    /// 调度 bot 那一行，不在 `rows` 里。
    private(set) var botRow: TaskRow?
    private(set) var link: SyncEngine.Link = .connecting
    private(set) var outbox: [OutboxItem] = []
    /// The task pages open, the one on top last. The page under the top one stays here: a swipe back starts showing it
    /// (its `onAppear` opens it) while the top page is still on screen, and it must keep its conversation until it's gone.
    private var openStack: [OpenedTask] = []
    /// The last task told to the engine as open: each waits for the one before, so the engine ends on the page on top.
    /// Two started at once (the bot's home page and a tapped notification's task, at launch) could otherwise reach the
    /// engine in the other order, and the task on screen was never fetched: it spun until opened again.
    private var focusing: Task<Void, Never>?
    /// The task on top: the one kept up to date and told to the computer.
    private(set) var opened: OpenedTask? {
        get { openStack.last }
        set {
            if let newValue { if openStack.isEmpty { openStack = [newValue] } else { openStack[openStack.count - 1] = newValue } }
            else { openStack = [] }
        }
    }
    /// 刚送到电脑、对话里还没出现的话（见 `sent(for:)`）。
    private(set) var echoes: [Echo] = []
    /// The unread messages of each task that were echoes (`UnreadMessage.listed`).
    @ObservationIgnored private var unreadCounted: [Int64: Set<Int64>] = [:]
    /// Where each conversation was read up to when it was left, by computer and task: coming back to it (switching between
    /// Duolo Bot and a task) shows that spot again instead of the latest lines. Not kept for one left at its end. Lives as
    /// long as the app.
    @ObservationIgnored private var readingAtByTask: [String: ReadingAt] = [:]
    /// `entry`: the line at the top of the screen (`TaskView.Entry.id`), `offset` past its top (≤ 0), its `height` and the
    /// screen's `viewport` height then; `shown`: how many lines were loaded.
    struct ReadingAt {
        let entry: String
        let offset: CGFloat
        let height: CGFloat
        let viewport: CGFloat
        let shown: Int
    }

    func readingAt(_ task: Int64) -> ReadingAt? { current.flatMap { readingAtByTask["\($0.id)/\(task)"] } }

    /// `at` nil: read to its end, nothing to keep.
    func keepReadingAt(_ task: Int64, _ at: ReadingAt?) {
        guard let current else { return }
        readingAtByTask["\(current.id)/\(task)"] = at
    }

    /// What was typed for each task and not sent, by computer and task: opening another one, a tap away beside the sidebar,
    /// doesn't lose it. Lives as long as the app.
    @ObservationIgnored private var drafts: [String: Draft] = [:]
    struct Draft {
        var text = ""
        var images: [MessageImage] = []
    }

    func draft(_ task: Int64) -> Draft { current.flatMap { drafts["\($0.id)/\(task)"] } ?? Draft() }

    func keepDraft(_ task: Int64, _ draft: Draft) {
        guard let current else { return }
        drafts["\(current.id)/\(task)"] = draft.text.isEmpty && draft.images.isEmpty ? nil : draft
    }

    /// Queued messages whose images are going up now, and how many are up (`SyncEngine.uploading`).
    private(set) var uploading: [String: Int] = [:]
    /// 要告诉用户的错误，显示几秒。
    var problem: AppError?
    /// 等用户确认的配对链接。
    var pendingPairing: PairingLink?

    // MARK: Account (AppModel+Account.swift)

    /// This phone's Duolo accounts, by server (not `accounts`, the computer's AI accounts).
    var signIns: [URL: Account] = [:]
    /// What each server (by its address) asks of a phone before it pairs, as last heard (kept across launches).
    var signInOptions: [String: SignInOptions] = [:]
    /// Asking the server whether to sign in, with no answer kept from before: nothing to show yet.
    var checkingSignIn = false
    @ObservationIgnored let accountStore: any AccountStore = AccountKeychain()

    // MARK: Error reports (AppModel+Reports.swift)

    var errorReportsOn = true
    var errorReportsAgreed = false
    @ObservationIgnored let errorReports = ErrorReportQueue(file: .applicationSupportDirectory.appending(path: "reports.json"))
    @ObservationIgnored let crashes = CrashReceiver()

    struct OpenedTask {
        let id: Int64
        /// Its timeline, read from the store a little at a time.
        var live: LiveTimeline
        var timeline: Timeline { live.timeline }
        var review: (finishedAt: Int64, output: String)?
        /// Earlier rounds of its review fetched so far: the review (nil when the computer no longer kept it) and its text.
        var rounds: [Int: (review: ReviewOverview?, output: String)] = [:]
        /// Rounds the host the task is on couldn't be asked for: tried again on request.
        var unavailable: Set<Int> = []
    }

    /// 一句送到了电脑的话：`after` 是那时手机上这个任务最后一条事件的编号，之后的对话里出现了同样的话就不再单独显示。
    struct Echo: Identifiable {
        let id: String
        let computer: String
        let task: Int64
        let text: String
        var images: [MessageImage] = []
        let after: Int64
        let at: Date
    }

    // MARK: 设置

    /// 界面语言：`auto` 跟随系统，和桌面端一样。
    var language: String {
        didSet {
            defaults.set(language, forKey: "language")
            t = Self.localizer(language)
            refreshPush()
        }
    }
    /// `auto` (follow the system), `light` or `dark`; dark until the user picks.
    var appearance: String { didSet { defaults.set(appearance, forKey: "appearance") } }
    private(set) var t: Localizer
    /// 首页只看这个项目；为空时看全部项目。
    private(set) var project: String? { didSet { defaults.set(project, forKey: "scope.\(current?.id ?? "")") } }

    /// 正在进行的语音输入，面板由最上层的界面画。
    let voice = VoiceSession()
    /// A voice connection made before the user speaks; see `warmVoice`.
    let voiceWarmer = VoiceWarmer()
    /// Microphone buttons on screen.
    @ObservationIgnored private var voiceButtons = 0
    @ObservationIgnored private var foreground = true
    /// The computer whose server a voice connection is kept ready for.
    @ObservationIgnored private var voiceWarmFor: String?

    private let defaults = UserDefaults.standard
    private let store: LocalStore
    /// The images this phone sent to the current computer (docs/design/attachments.md).
    private(set) var images = AppModel.imageStore(for: nil)
    /// Photos picked and still being made ready to send: the message waits for them.
    var preparingImages = 0
    let secrets: any SecretStore = Keychain()
    /// 和通知扩展共用的钥匙串：扩展用它解开推送。
    private let pushKeys = PushKeychain(group: Bundle.main.object(forInfoDictionaryKey: "DuoloKeychainGroup") as? String)
    /// What waits on each computer, for the app icon, shared with the extension the same way.
    private let pushBadges = PushBadges(group: Bundle.main.object(forInfoDictionaryKey: "DuoloKeychainGroup") as? String)
    /// 点了通知要打开的任务，任务列表看到就打开。
    var notificationTask: Int64?
    /// The newest apps the home server last named (`AppModel+Update.swift`), kept across launches.
    var latestApps: AppUpdate.Latest?
    /// The newer version whose reminder was closed: Settings still offers it.
    var dismissedAppUpdate: String?
    @ObservationIgnored var appUpdateCheck: Task<Void, Never>?
    private var engine: SyncEngine?
    private var listener: Task<Void, Never>?
    private let network = NWPathMonitor()
    /// 上次首选的网络接口：变了说明换了网络。
    @ObservationIgnored private var interfaces: String?

    init() {
        store = Self.openStore()
        language = UserDefaults.standard.string(forKey: "language") ?? "auto"
        appearance = UserDefaults.standard.string(forKey: "appearance") ?? "dark"
        t = Self.localizer(UserDefaults.standard.string(forKey: "language") ?? "auto")
        loadAppUpdate()
        loadErrorReports()
        reloadComputers()
        pushKeys.removeLegacyCredentials()
        for computer in computers {
            if let secret = try? secrets.load(computer.id) {
                saveNotificationKey(computer, secret)
            }
        }
        select(computers.first { $0.id == defaults.string(forKey: "computer") } ?? computers.first)
        loadAccounts()
        Self.watch(network, self)
    }

    /// 网络恢复时马上要最新的，换了网络时断开重连。回调在后台线程，所以在不带主线程隔离的地方建（理由同 `VoiceInput.allowed`）。
    private nonisolated static func watch(_ monitor: NWPathMonitor, _ model: AppModel) {
        monitor.pathUpdateHandler = { [weak model] path in
            guard path.status == .satisfied else { return }
            // 只看首选的那个：连着 Wi-Fi 时蜂窝网络时有时无，不算换了网络。
            let primary = path.availableInterfaces.first?.name ?? ""
            Task { @MainActor in await model?.networkChanged(primary) }
        }
        monitor.start(queue: .global(qos: .utility))
    }

    private func networkChanged(_ now: String) async {
        defer { interfaces = now }
        if let interfaces, interfaces != now {
            await engine?.reconnect()
        } else {
            await engine?.refresh()
        }
    }

    /// 打开数据库。坏了就挪到一边重新建：里面只是缓存，配对信息丢了重新扫码即可，不能让应用打不开。
    private static func openStore() -> LocalStore {
        let fm = FileManager.default
        let dir = URL.applicationSupportDirectory
        // This sandbox directory contains the chat store, its sidecars and attachment cache.
        do {
            try LocalStore.preparePrivateDirectory(dir)
        } catch {
            // Preserve existing data. Do not create a new on-disk store without backup exclusion.
            return try! LocalStore(path: nil)
        }
        let file = dir.appending(path: "duolo.sqlite")
        if let store = try? LocalStore(path: file.path) {
            try? fm.setAttributes([.protectionKey: FileProtectionType.completeUntilFirstUserAuthentication], ofItemAtPath: file.path)
            return store
        }
        let damaged = "duolo.sqlite.damaged-\(Int(Date().timeIntervalSince1970))"
        for suffix in ["", "-wal", "-shm"] {
            try? fm.moveItem(at: dir.appending(path: "duolo.sqlite\(suffix)"), to: dir.appending(path: damaged + suffix))
        }
        // 内存数据库一定能打开：手机满了也能看到界面和错误。
        return (try? LocalStore(path: file.path)) ?? (try! LocalStore(path: nil))
    }

    private static func localizer(_ language: String) -> Localizer {
        let code = language == "auto" ? Localizer.match(Locale.preferredLanguages) : Localizer.match([language])
        return Localizer(code: code, directory: Bundle.main.bundleURL.appending(path: "locales"))
    }

    var colorScheme: ColorScheme? {
        switch appearance {
        case "light": .light
        case "dark": .dark
        default: nil
        }
    }

    // MARK: 电脑

    private func reloadComputers() {
        computers = (try? store.computers()) ?? []
        if let current { self.current = computers.first { $0.id == current.id } ?? current }
    }

    func select(_ computer: Computer?) {
        guard computer?.id != current?.id || engine == nil else { return }
        listener?.cancel()
        if let engine { Task { await engine.stop() } }
        engine = nil
        current = computer
        opened = nil
        // Another computer's messages aren't this one's, even to a task with the same number.
        echoes = []
        unreadCounted = [:]
        queuedAfter = [:]
        // What's read next is compared with this computer's outbox, not the last one's.
        outbox = []
        accounts = nil
        accountsRefresh = nil
        changes = [:]
        diffs = [:]
        // The last computer's tokens aren't this one's, offline or not.
        tokenReports = [:]
        tokenLoading = []
        tokenFailed = [:]
        olderMore = [:]
        historyPlans = []
        historyStates = [:]
        historyAsked = false
        branchLists = [:]
        modelLists = [:]
        // What the last computer was asked for ends without it: its answers (or failures) aren't this one's.
        loadingOlder = false
        olderAsked += 1
        folderListing = nil
        folderAsked = nil
        browses += 1
        link = .connecting
        defaults.set(computer?.id, forKey: "computer")
        // Paired again or another computer: the kept voice connection may have the old server or token.
        voiceWarmer.release()
        voiceWarmFor = nil
        project = computer.flatMap { defaults.string(forKey: "scope.\($0.id)") }
        reloadOverview()
        reloadOutbox()
        images = Self.imageStore(for: computer?.id)
        guard let computer else { return }
        guard let secret = try? secrets.load(computer.id),
            let engine = try? SyncEngine(computer: computer, secrets: secret, store: store, images: images)
        else {
            // 钥匙串里没有（例如从备份恢复到新手机）：要重新配对。
            link = .unlinked
            return
        }
        self.engine = engine
        listener = Task { [weak self] in
            let changes = await engine.changes()
            await engine.start()
            for await change in changes { self?.apply(change) }
        }
    }

    private func apply(_ change: SyncEngine.Change) {
        switch change {
        case .link(let next):
            if next != link { log.notice("link \(String(describing: next), privacy: .public)") }
            // Back with the computer: the icons that didn't come are asked for again.
            if next != link, next == .connected(computerOnline: true), !missingIcons.isEmpty {
                missingIcons.removeAll()
                iconsCame += 1
            }
            link = next
            reloadComputers()
        case .dropped(let why): log.notice("link dropped: \(why, privacy: .public)")
        case .overview: reloadOverview(fresh: true)
        case .task(let id): if opened?.id == id { reloadTask() }
        case .outbox:
            reloadOutbox()
            if let engine { Task { uploading = await engine.uploading } }
        case .failure(let error): problem = error
        case .accounts(let next):
            // Answers may cross: the one put together last wins.
            if next.at >= accounts?.at ?? 0 { accounts = next }
            settleAccountsRefresh(next)
        case .tokenUsage(let report):
            if report.at >= tokenReports[report.days]?.at ?? 0 { tokenReports[report.days] = report }
            tokenLoading.remove(report.days)
            tokenFailed[report.days] = nil
        case .forked(let from, let to):
            if opened?.id == from { forkedTask = to }
        case .roundUnavailable(let task, let round):
            if opened?.id == task { opened?.unavailable.insert(round) }
        case .changes(let task, let found, let error):
            changes[task] = found.map(Loaded.loaded) ?? .failed(error ?? "internal")
        case .fileDiff(let task, let path, let to, let found, let error):
            diffs[DiffKey(task: task, path: path, to: to)] = found.map(Loaded.loaded) ?? .failed(error ?? "internal")
        case .olderTasks(let project, let more):
            olderMore[project ?? ""] = more
            loadingOlder = false
        case .olderReset:
            olderMore = [:]
            // Their tasks went with the pages (and an answer on its way is dropped): read again.
            if historyAsked {
                historyPlans = []
                historyStates = [:]
                Task { await loadPlanHistory() }
            }
        case .planHistory(let plans, let more):
            for plan in plans where !historyPlans.contains(where: { $0.id == plan.id }) { historyPlans.append(plan) }
            // A few pages at most (the computer keeps a page within bounds): the rest come right after.
            if more, let oldest = Self.oldest(plans), let engine { Task { await engine.requestPlanHistory(before: oldest) } }
        case .planStates(let states):
            historyStates = states
        case .branches(let project, let repo, _, let list):
            branchLists[Self.branchKey(project, repo)] = list
        case .models(let agent, let models):
            modelLists[agent] = models
        case .folders(let path, let parent, let folders, let error):
            // Only the folder asked for last: an answer overtaken by another browse is dropped.
            if path == folderAsked || folderAsked == nil && folderListing == nil {
                folderListing = FolderListing(path: path, parent: parent, folders: folders, error: error)
            }
        case .agentIcon(let hash):
            missingIcons.remove(hash)
            iconsCame += 1
        }
    }

    // MARK: Icons of agents added in the computer's Settings

    /// Their drawings by hash, read from the store once each (nil for one that can't be drawn).
    @ObservationIgnored private var drawings: [String: IconDrawing?] = [:]
    /// Not kept: asked of the computer (or it was away), not asked again until it is back.
    @ObservationIgnored private var missingIcons: Set<String> = []
    /// Counts the icons that came: the marks waiting for one draw again.
    private var iconsCame = 0

    /// An agent's icon, when the app has none built in but the computer has one (`AgentOption.icon`): as kept, else asked
    /// for (nil meanwhile, and when it can't be drawn).
    func drawing(for agent: AgentOption) -> IconDrawing? {
        guard let hash = agent.icon else { return nil }
        _ = iconsCame
        if let drawing = drawings[hash] { return drawing }
        if missingIcons.contains(hash) { return nil }
        if let icon = try? store.agentIcon(hash) {
            let drawing = IconDrawing(icon)
            drawings[hash] = drawing
            return drawing
        }
        missingIcons.insert(hash)
        if let engine { Task { await engine.requestAgentIcon(kind: agent.kind, icon: hash) } }
        return nil
    }

    // MARK: Older tasks, plans and branches (left out of the overview's window)

    /// Whether tasks older than the window may still be read, by project ("" for all); unknown until a page says.
    private(set) var olderMore: [String: Bool] = [:]
    private(set) var loadingOlder = false
    /// Counts the pages asked for, so the wait for one doesn't end another's.
    private var olderAsked = 0
    /// Plans left out of the window, read for the request history.
    private(set) var historyPlans: [PlanOverview] = []
    /// How far their tasks that didn't fit the history's pages got (`PlanProgress`'s `states`).
    private(set) var historyStates: [Int64: PlanTaskState] = [:]
    /// The request history was read for this computer: read again when the pages start over.
    private var historyAsked = false
    /// Each project's branches, read for a new task's base (a repository's under `branchKey`).
    private(set) var branchLists: [String: [String]] = [:]
    /// The models each agent offers, read for a new task's.
    private(set) var modelLists: [String: [ModelOverview]] = [:]

    /// The folder of the computer being browsed to add one as a project, as it came; nil before it does.
    private(set) var folderListing: FolderListing?
    /// The folder asked for last (nil: the home folder, whatever its path).
    private var folderAsked: String?

    private static func branchKey(_ project: String, _ repo: String?) -> String {
        repo.map { "\(project)\u{1f}\($0)" } ?? project
    }

    /// The list can go further back: the computer left tasks of the project picked (or of all) out of the window.
    var hasOlderTasks: Bool {
        guard let older = overview?.older else { return false }
        let scope = currentProject?.id
        let left = scope.map { older[$0] ?? 0 } ?? older.values.reduce(0, +)
        return left > 0 && olderMore[scope ?? ""] != false
    }

    /// Reads the next page of older tasks of the project picked (or of all).
    func loadOlderTasks() async {
        guard let engine, !loadingOlder else { return }
        // Before asking: the page may come before the ask returns.
        loadingOlder = true
        olderAsked += 1
        let asked = olderAsked
        // Back once the page came, or the computer couldn't give it (`SyncEngine.ask`).
        await engine.loadOlderTasks(project: currentProject?.id)
        if olderAsked == asked, self.engine === engine { loadingOlder = false }
    }

    /// Reads the plans left out of the window (the request history), all pages.
    func loadPlanHistory() async {
        guard let engine, overview?.olderPlans ?? 0 > historyPlans.count else { return }
        historyAsked = true
        await engine.requestPlanHistory(before: Self.oldest(historyPlans))
    }

    /// The oldest of `plans`, by when they were made and then their ids, as the computer pages them.
    private static func oldest(_ plans: [PlanOverview]) -> PlanOverview? {
        plans.min { ($0.createdAt, $0.id) < ($1.createdAt, $1.id) }
    }

    /// Reads a project's branches (its repository `repo`'s when given); the overview of a window doesn't carry them.
    func loadBranches(_ project: String, repo: String? = nil) async {
        guard repo == nil || availability(Feature.multiRepo).isAvailable else { return }
        await engine?.requestBranches(project: project, repo: repo)
    }

    /// A project's branches: as read, else as the overview has them (a whole one does). A repository's: as read.
    func branches(of project: ProjectOverview, repo: String? = nil) -> [String] {
        guard let repo else { return branchLists[project.id] ?? project.branches }
        return branchLists[Self.branchKey(project.id, repo)] ?? []
    }

    /// Reads the models an agent offers, when the computer can say.
    func loadModels(_ agent: String) async {
        guard !agent.isEmpty, availability(Feature.taskModel).isAvailable else { return }
        await engine?.requestModels(agent: agent)
    }

    /// The models an agent offers, as read; nil before they are.
    func models(of agent: String) -> [ModelOverview]? { modelLists[agent] }

    /// Browses the computer's folder `path` (its home folder when nil) to add one as a project.
    func browseFolders(_ path: String? = nil) async {
        guard let engine, availability(Feature.projectSources).isAvailable else { return }
        folderAsked = path
        if path == nil { folderListing = nil }
        browses += 1
        let mine = browses
        let before = folderListing
        // Not had (the computer away, or no answer): said in place of the folders. Up from it is the folder it was opened
        // from when that was a step down; otherwise not known.
        guard let error = await engine.requestFolders(path: path), browses == mine, folderListing == before else { return }
        let parent = before.flatMap { from in from.folders.contains { $0.path == path } ? from.path : nil }
        folderListing = FolderListing(path: path ?? before?.path ?? "", parent: parent, folders: [], error: error.code)
    }
    private var browses = 0

    /// The repositories the last task in `project` changed, the first one first (as the desktop remembers them): a
    /// multi-repo project's tasks often change the same ones. Nil when none was started there from this phone.
    func lastRepos(_ project: String) -> [String]? {
        guard let id = current?.id else { return nil }
        return (defaults.dictionary(forKey: "lastRepos") as? [String: [String]])?["\(id)/\(project)"]
    }

    func rememberRepos(_ project: String, _ repos: [String]) {
        guard let id = current?.id, !repos.isEmpty else { return }
        var all = defaults.dictionary(forKey: "lastRepos") as? [String: [String]] ?? [:]
        all["\(id)/\(project)"] = repos
        defaults.set(all, forKey: "lastRepos")
    }

    /// Throws `signInRequired` when the link's server wants this phone signed in first.
    func pair(_ link: PairingLink) async throws {
        let account = try await accountToPair(link.server)
        let computer: Computer
        do {
            computer = try await Pairing(store: store, secrets: secrets).connect(
                link, deviceName: UIDevice.current.name, platform: "ios", now: Int64(Date().timeIntervalSince1970 * 1000), account: account?.token)
        } catch let error as AppError where error == .signInRequired {
            // The sign-in ended (signed out elsewhere, or too long unused).
            forgetAccount(link.server)
            throw error
        }
        if account != nil { markAdopted(computer) }
        reloadComputers()
        // 重新配对同一台时也要换上新的密钥。
        if let engine { Task { await engine.stop() } }
        engine = nil
        current = nil
        select(computer)
        // Pairing is the next opportunity if the initial guide was skipped.
        await refreshNotificationStatus()
        if notificationStatus == .notAsked && defaults.bool(forKey: "seenAccessGuide") {
            await requestNotifications()
            await refreshNotificationStatus()
        } else if notificationStatus == .on || notificationStatus == .onWithoutTimeSensitive {
            // A token received before pairing now needs to reach this computer.
            refreshPush()
            UIApplication.shared.registerForRemoteNotifications()
        }
    }

    func disconnect(_ computer: Computer) async {
        if computer.id == current?.id { await engine?.stop() }
        pushKeys.remove(computer.id)
        pushBadges.remove(computer.id)
        // Its count leaves the icon now: no overview from it will come to count again.
        try? await UNUserNotificationCenter.current().setBadgeCount(pushBadges.total())
        do {
            try await Pairing(store: store, secrets: secrets).disconnect(computer)
        } catch {
            problem = .storage
        }
        // The photos sent to it go with it.
        Self.imageStore(for: computer.id).delete()
        computers = (try? store.computers()) ?? []
        if computer.id == current?.id {
            engine = nil
            current = nil
            select(computers.first)
        }
        // Nor does what was typed for its tasks stay, now that their pages are gone.
        drafts = drafts.filter { !$0.key.hasPrefix("\(computer.id)/") }
    }

    // MARK: 前后台

    func becameActive() {
        foreground = true
        warmVoice()
        checkForAppUpdate()
        sendErrorReports()
        Task { await refreshAccount() }
        Task {
            await engine?.start()
            await engine?.refresh()
        }
        // 已经允许过通知的，每次回到前台重新登记一次（令牌可能换了）。
        Task {
            let settings = await UNUserNotificationCenter.current().notificationSettings()
            if settings.authorizationStatus == .authorized || settings.authorizationStatus == .provisional {
                UIApplication.shared.registerForRemoteNotifications()
            }
            await refreshNotificationStatus()
            // Notifications are withdrawn once the computer's overview comes (`reloadOverview(fresh:)`): the one
            // stored here may be older than them.
        }
    }

    // MARK: 推送通知

    /// 问用户能不能发通知，允许了就向苹果要推送令牌（拿到后由 `registered(deviceToken:)` 上报）。
    func requestNotifications() async {
        #if DEBUG
        // 模拟器里截图走查：不弹通知授权框挡住界面。
        if DebugLaunch.value("duoloNoPush") != nil { return }
        #endif
        let granted = (try? await UNUserNotificationCenter.current().requestAuthorization(options: [.alert, .sound, .badge])) ?? false
        if granted { UIApplication.shared.registerForRemoteNotifications() }
    }

    /// 拿到了推送令牌：交给每台电脑的服务器，解开推送要用的密钥写进和通知扩展共用的钥匙串。
    func registered(deviceToken: Data) {
        let token = deviceToken.map { String(format: "%02x", $0) }.joined()
        defaults.set(token, forKey: "pushToken")
        refreshPush()
    }

    /// Whether Apple gives this build's push tokens for its sandbox: signed for development (a build put on the phone from
    /// Xcode or by USB, Release or not), as its provisioning profile says. One from the App Store or TestFlight has no
    /// profile in it, and uses the production service.
    static let pushSandbox: Bool = {
        guard let url = Bundle.main.url(forResource: "embedded", withExtension: "mobileprovision"),
            let data = try? Data(contentsOf: url),
            let start = data.range(of: Data("<?xml".utf8)), let end = data.range(of: Data("</plist>".utf8), in: start.lowerBound..<data.endIndex),
            let plist = try? PropertyListSerialization.propertyList(from: data[start.lowerBound..<end.upperBound], format: nil) as? [String: Any],
            let entitlements = plist["Entitlements"] as? [String: Any]
        else { return false }
        return entitlements["aps-environment"] as? String == "development"
    }()

    private func saveNotificationKey(_ computer: Computer, _ secret: Secrets) {
        guard let channel = try? SecureChannel(privateKey: secret.privateKey, desktopKey: computer.desktopKey, secret: secret.secret)
        else { return }
        pushKeys.save(PushKeys(computer: computer.id, device: computer.deviceId, channel: channel, language: t.code))
    }

    /// Refresh the notification keys before reporting the token.
    private func refreshPush() {
        let token = defaults.string(forKey: "pushToken")
        let sandbox = Self.pushSandbox
        for computer in computers {
            guard let secret = try? secrets.load(computer.id) else { continue }
            saveNotificationKey(computer, secret)
            guard let token else { continue }
            let api = ServerAPI(server: computer.server)
            let locale = t.code
            Task {
                do {
                    try await api.registerPush(token: token, sandbox: sandbox, locale: locale, auth: secret.token)
                    log.notice("push token given to the server (sandbox: \(sandbox, privacy: .public))")
                } catch {
                    log.error("push token not given to the server: \(String(describing: error), privacy: .public)")
                }
            }
        }
    }

    /// A notification tapped: switch to its computer and open its task. Duolo Bot's reminders open what waits for you too.
    /// A plan's reminder opens that plan; a summary of several (task 0) just switches to the computer.
    func openNotification(computer: String, task: Int64, plan: Int64? = nil) {
        if let target = computers.first(where: { $0.id == computer }) { select(target) }
        guard task != 0 else { return }
        if task == overview?.bot { botIntent = BotIntent(pending: plan.map { "plan-\($0)" } ?? BotIntent.anyPending) }
        notificationTask = task
    }

    func wentToBackground() {
        foreground = false
        warmVoice()
        // 留一点时间把刚发的送出去，再断开。
        let app = UIApplication.shared
        let id = app.beginBackgroundTask()
        Task { [engine] in
            try? await Task.sleep(for: .seconds(5))
            if app.applicationState == .background { await engine?.stop() }
            app.endBackgroundTask(id)
        }
    }

    // MARK: 任务

    /// `fresh`: the computer just sent it, newer than any notification it delivered before.
    private func reloadOverview(fresh: Bool = false) {
        overview = current.flatMap { try? store.overview($0.id) }
        dropListedEchoes()
        if overview?.voice.disabled == true { voice.disable() }
        warmVoice()
        // 调度 bot 置顶，不放进任务列表。
        let all = TaskRow.rows(overview?.tasks ?? [])
        rows = all.filter { $0.id != overview?.bot }
        botRow = all.first { $0.id == overview?.bot }
        // 点了还没建好的 bot：电脑建好推过来了，打开它。
        if openingBot, let bot = botRow {
            openingBot = false
            notificationTask = bot.id
        }
        // 选的项目没了就回到全部。
        if let project, overview?.projects.contains(where: { $0.id == project }) == false { self.project = nil }
        if opened != nil { reloadTask() }
        if fresh { clearNotifications(task: opened?.id, fresh: true) }
    }

    /// What the computer lists as unread it shows itself: gone from there, it was read or taken back, and must not show
    /// again from here.
    private func dropListedEchoes() {
        guard let current, let overview else { return }
        let ids = Set(overview.tasks.map(\.id))
        unreadCounted = unreadCounted.filter { ids.contains($0.key) }
        for task in overview.tasks where !task.unread.isEmpty || unreadCounted[task.id] != nil {
            let mine = echoes.filter { $0.computer == current.id && $0.task == task.id }
            let listed = UnreadMessage.listed(mine.map(\.text), in: task.unread, counted: &unreadCounted[task.id, default: []])
            let gone = Set(listed.map { mine[$0].id })
            if !gone.isEmpty { echoes.removeAll { gone.contains($0.id) } }
        }
    }

    /// 发件箱里每句话放进去时，对话到了第几条（见 `reloadOutbox`）。
    @ObservationIgnored private var queuedAfter: [String: Int64] = [:]

    private func reloadOutbox() {
        let before = outbox
        outbox = current.flatMap { try? store.outbox($0.id) } ?? []
        // Delivered (out of the outbox, and not a failed one the user discarded): shown until the computer has it in
        // the conversation, so it doesn't flash away; an agent busy with a turn takes it only once the turn ends.
        echoes.removeAll { Date.now.timeIntervalSince($0.at) > Self.echoKept }
        guard let current else { return }
        // 放进发件箱时对话到了第几条：电脑可能先把这句话推回来、再回"送到了"，到那时再记就晚了。
        for item in outbox where queuedAfter[item.id] == nil {
            if case .sendMessage(let task, _, _) = item.command { queuedAfter[item.id] = (try? store.lastSeq(current.id, task)) ?? 0 }
        }
        for item in before where item.state != .failed && !outbox.contains(where: { $0.id == item.id }) {
            // How long the computer took to answer, from when it was queued: the time a phone waits on "sending".
            let waited = Int64(Date.now.timeIntervalSince1970 * 1000) - item.at
            log.notice("command \(item.command.name, privacy: .public) answered \(waited, privacy: .public)ms after it was queued")
            if case .sendMessage(let task, let text, let images) = item.command {
                let after = queuedAfter.removeValue(forKey: item.id) ?? (try? store.lastSeq(current.id, task)) ?? 0
                echoes.append(Echo(id: item.id, computer: current.id, task: task, text: text, images: images, after: after, at: .now))
            }
        }
        dropListedEchoes()
        let waiting = Set(outbox.map(\.id))
        queuedAfter = queuedAfter.filter { waiting.contains($0.key) }
        // A message or a new task that didn't go through stays where it was written, to retry. Anything else has no place on
        // screen: say why at the top when it just failed (the computer may be too old for it, `computerTooOld`), and let it go.
        for item in outbox where item.state == .failed {
            let newlyFailed = before.contains { $0.id == item.id && $0.state != .failed }
            let failure = AppError(item.error ?? "internal")
            if newlyFailed { recordDeliveryFailure(item.command, error: failure, queued: true) }
            switch item.command {
            case .sendMessage, .createTask: continue
            default:
                if newlyFailed { problem = failure }
                discard(item)
            }
        }
    }

    /// How long a delivered message is shown at most while the conversation doesn't have it: past that, the
    /// computer won't put it there (one too old to record it for an agent whose record it doesn't read).
    static let echoKept: TimeInterval = 30 * 60

    /// Messages to this task that were delivered but aren't in the conversation yet: shown until they are (or
    /// `echoKept` has passed).
    func sent(for task: Int64, in timeline: Timeline) -> [Echo] {
        let mine = echoes.filter { $0.computer == current?.id && $0.task == task && Date.now.timeIntervalSince($0.at) <= Self.echoKept }
        let arrived = Self.arrived(mine, in: timeline)
        return mine.filter { !arrived.contains($0.id) }
    }

    /// The echoes (of one task) the conversation has, here or in an earlier conversation of Duolo Bot's: each to a
    /// message of its own, in the order they were sent, the first after it with its words and its images (when the
    /// computer gave them back) not taken by an earlier one.
    private static func arrived(_ echoes: [Echo], in timeline: Timeline) -> Set<String> {
        let said: [(seq: Int64, text: String)] = (timeline.earlier + timeline.items).compactMap { item in
            if case .user(let seq, let text) = item { return (seq, text.trimmingCharacters(in: .whitespacesAndNewlines)) }
            return nil
        }
        var taken = Set<Int64>()
        var found = Set<String>()
        for echo in echoes {
            let text = echo.text.trimmingCharacters(in: .whitespacesAndNewlines)
            let match = said.first { message in
                let images = Set((timeline.images[message.seq] ?? []).map(\.id))
                return !taken.contains(message.seq) && message.seq > echo.after && message.text == text
                    && (images.isEmpty || images == Set(echo.images.map(\.id)))
            }
            if let match {
                taken.insert(match.seq)
                found.insert(echo.id)
            }
        }
        return found
    }

    /// What a message or new task not answered yet says: sending, waiting for the computer, and the network slow past a
    /// while; waiting to be delivered while the computer is away (`OutboxItem.status`).
    func waiting(_ item: OutboxItem, at date: Date = .now) -> String {
        let now = Int64(date.timeIntervalSince1970 * 1000)
        return item.status(computerOnline: link == .connected(computerOnline: true), now: now).map { t($0) }.joined(separator: " · ")
    }

    /// A project's name as the lists show it: quick tasks' in the phone's language, a remote one's with its host.
    func label(_ project: ProjectOverview) -> String {
        guard project.quick else { return project.label }
        // A host's quick tasks too: told apart by the host, as its other projects are.
        return project.host.map { "\(t("quick.project")) · \($0)" } ?? t("quick.project")
    }

    /// 首页正在看的项目；看全部时为空。
    var currentProject: ProjectOverview? { project.flatMap { id in overview?.projects.first { $0.id == id } } }

    /// 新任务默认建在哪：正在看的项目，看全部时是最近有动静的任务所在的项目。
    var defaultProject: ProjectOverview? {
        currentProject ?? overview?.tasks.max { $0.updatedAt < $1.updatedAt }.flatMap { project($0.project) } ?? projects.first
    }

    /// 所有项目，和电脑侧边栏的顺序一样（电脑上排好了发过来）。
    var projects: [ProjectOverview] { overview?.projects ?? [] }

    func project(_ id: String) -> ProjectOverview? { overview?.projects.first { $0.id == id } }

    /// 首页看哪个项目；为空时看全部。
    func choose(project: String?) { self.project = project }

    /// 某个项目的任务；为空时是全部。
    func rows(in project: String?) -> [TaskRow] { project.map { id in rows.filter { $0.task.project == id } } ?? rows }

    func row(_ id: Int64) -> TaskRow? { rows.first { $0.id == id } ?? botRow.flatMap { $0.id == id ? $0 : nil } }

    func title(_ task: TaskOverview) -> String {
        if task.id == overview?.bot { return t("bot.name") }
        return task.untitled ? t("task.untitled") : task.title
    }

    /// The conversation of an open task page, also one that isn't on top any more (see `openStack`).
    func opened(_ id: Int64) -> OpenedTask? { openStack.last { $0.id == id } }

    func open(_ id: Int64) {
        openStack.removeAll { $0.id == id }
        openStack.append(OpenedTask(id: id, live: LiveTimeline(task: id)))
        reloadTask()
        focus(id)
    }

    /// The open task's conversation didn't come (`EmptyConversation.wait`).
    func conversationLate(_ id: Int64) {
        log.notice("conversation of task \(id, privacy: .public) didn't come, link \(String(describing: self.link), privacy: .public)")
    }

    /// Asks for the open task's conversation again.
    func reloadConversation(_ id: Int64) {
        guard opened?.id == id else { return }
        log.notice("conversation of task \(id, privacy: .public) asked for again")
        focus(id)
    }

    /// Tells the engine which task is open, after what it was told before.
    private func focus(_ id: Int64?) {
        let before = focusing
        focusing = Task { [engine] in
            await before?.value
            await engine?.open(id)
        }
    }

    /// `computer`: the one the page was opened on. Another one's page for the same number may be open by now: not that one.
    func leave(_ id: Int64, on computer: String?) {
        guard computer == current?.id, let at = openStack.lastIndex(where: { $0.id == id }) else { return }
        openStack.remove(at: at)
        guard at == openStack.count else { return }
        // The page on top went (a swipe back given up puts the one under it away again): the one now on top goes on.
        if let top = openStack.last {
            reloadTask()
            focus(top.id)
        } else {
            focus(nil)
        }
    }

    /// Reads only the events stored since the last time, and changes `opened` only when something in it did: a new overview
    /// that leaves the conversation alone doesn't redraw it (docs/design/realtime-sync.md, D1).
    private func reloadTask() {
        guard let current, let before = opened else { return }
        let id = before.id
        var next = before
        let grew = (try? next.live.refresh(from: store, computer: current.id)) ?? false
        if next.live.last > 0, before.live.last == 0 {
            log.notice("conversation of task \(id, privacy: .public) read up to \(next.live.last, privacy: .public): \(next.timeline.items.count, privacy: .public) items")
        }
        var rounds: [Int: (review: ReviewOverview?, output: String)] = [:]
        for round in row(id)?.task.review?.earlier ?? [] {
            if let stored = try? store.reviewRound(current.id, id, round) { rounds[round] = stored }
        }
        next.review = try? store.review(current.id, id)
        next.rounds = rounds
        next.unavailable = before.unavailable.subtracting(rounds.keys)
        let same = !grew && next.review?.finishedAt == before.review?.finishedAt && next.review?.output == before.review?.output
            && next.unavailable == before.unavailable
            && rounds.mapValues(\.output) == before.rounds.mapValues(\.output)
        if !same { opened = next }
        // In the conversation now: no longer shown on its own.
        if grew {
            let arrived = Self.arrived(echoes.filter { $0.computer == current.id && $0.task == id }, in: next.timeline)
            echoes.removeAll { arrived.contains($0.id) }
        }
        clearNotifications(task: id)
    }

    /// What waits for the user on a computer, counted as the computer counts it for the icon: tasks that need you, and Duolo
    /// Bot while a plan or its question waits.
    private static func waitingCount(_ overview: Overview?) -> Int {
        guard let overview else { return 0 }
        let tasks = overview.tasks.count { $0.state == "needs_you" }
        let bot = overview.tasks.first { $0.id == overview.bot }
        let botWaits = bot != nil && bot?.state != "needs_you" && !Pending.items(plans: overview.plans, tasks: [], ask: overview.botAsk).isEmpty
        return tasks + (botWaits ? 1 : 0)
    }

    // MARK: Review

    /// Whether the computer (and the host the task is on) can do `feature`.
    func availability(_ feature: String, task: TaskOverview? = nil) -> Availability {
        overview?.availability(feature, task: task) ?? .computerTooOld
    }

    /// Reviews the task, or reviews it again: with `reviewer` and what it should look at (`focus`) where the computer can;
    /// an older one reviews with the task's own reviewer.
    @discardableResult
    func review(_ task: TaskOverview, reviewer: String, focus: String) async -> Bool {
        guard availability(Feature.reviewWith, task: task).isAvailable else {
            // An older computer: the reviewer is set first, as on its own screen; it can't take a focus.
            if reviewer != task.reviewer.kind, !(await submit(.setReviewer(task: task.id, agent: reviewer))) { return false }
            return await submit(.startReview(task: task.id))
        }
        let focus = focus.trimmingCharacters(in: .whitespacesAndNewlines)
        return await submit(.reviewWith(task: task.id, reviewer: reviewer, focus: focus.isEmpty ? nil : focus))
    }

    /// Stops the review running now (a stop that arrives late doesn't stop the next one).
    func cancelReview(_ task: TaskOverview) async {
        guard let run = task.reviewRun else { return }
        await submit(.cancelReview(task: task.id, run: run))
    }

    func reviewOutput(_ task: TaskOverview, _ review: ReviewOverview) -> String? {
        guard let opened, opened.id == task.id, let body = opened.review, body.finishedAt == review.finishedAt else { return nil }
        return body.output
    }

    /// Sends the writer the open findings of `review` (only `items` when given), or the whole review when it has none; with
    /// a `fixer`, that agent takes the task over to fix them. The computer words it; an older one gets the words from
    /// here, and only while it is online: a message waiting offline could reach the writer after the next round, with
    /// findings it no longer has.
    func sendFindings(_ task: TaskOverview, review: ReviewOverview, items: [Int]?, fixer: String? = nil) async {
        if availability(Feature.sendFindings, task: task).isAvailable {
            await submit(.sendFindings(task: task.id, round: review.round, items: items, fixer: fixer))
            return
        }
        guard computerOnline else {
            problem = .computerOffline
            return
        }
        let reviewer = review.reviewer.flatMap { kind in overview?.agents.first { $0.kind == kind } }?.name ?? task.reviewer.name
        let text: String
        if review.findings.isEmpty {
            guard let output = reviewOutput(task, review) else { return }
            text = t("review.handoff", ["agent": reviewer]) + "\n\n" + output
        } else {
            let lines = review.findings.filter { $0.toSend && items?.contains($0.id) != false }.map { f in
                "\(f.id). [\(f.severity)] \(f.location.map { "\($0) — " } ?? "")\(f.text)"
            }
            text = t("review.handoffItems", ["agent": reviewer]) + "\n\n" + lines.joined(separator: "\n")
        }
        await submit(.sendMessage(task: task.id, text: text))
    }

    /// Decides on a finding the writer declined (`accepted` or `must_fix`), as the user sees it now; an older computer
    /// (or host) only takes the decision itself.
    func decideFinding(_ task: TaskOverview, review: ReviewOverview, finding: FindingOverview, decision: String) async {
        if availability(Feature.decideSeen, task: task).isAvailable {
            await submit(.decideFindingSeen(task: task.id, item: finding.id, decision: decision, round: review.round, revision: finding.revision ?? 0))
        } else {
            await submit(.decideFinding(task: task.id, item: finding.id, decision: decision))
        }
    }

    /// The review was looked at and closed: its findings waiting for a decision leave Duolo Bot's list until they change.
    /// The computer keeps it, for every device; nothing is said on one that can't, or while it is away.
    func lookedAt(_ task: TaskOverview) async {
        guard let review = task.review, availability(Feature.findingsLooked, task: task).isAvailable,
            link == .connected(computerOnline: true)
        else { return }
        let items = review.findings.filter { $0.awaitsYou && !$0.looked }.map { FindingRevision(item: $0.id, revision: $0.revision ?? 0) }
        guard !items.isEmpty else { return }
        if await submit(.findingsLooked(task: task.id, round: review.round, items: items)) { markHandled(.review(task)) }
    }

    /// Asks the computer for an earlier round of the open task's review; it shows up in `opened.rounds`. Not had in time,
    /// it is offered to ask again, as when the host it is on couldn't be reached.
    func fetchRound(task: Int64, round: Int) async {
        guard let engine else { return }
        if opened?.id == task { opened?.unavailable.remove(round) }
        guard await engine.requestReviewRound(task: task, round: round) != nil, self.engine === engine, opened?.id == task else { return }
        if opened?.rounds[round] == nil { opened?.unavailable.insert(round) }
    }

    // MARK: Handoff

    /// A fork from the open task made this task: open it (back returns to the first).
    var forkedTask: Int64?

    /// Hands `task` to agent `to` (`Command.handoff`). A relay says which writer and status the user saw, so a late one
    /// doesn't stop a turn the user never saw (`taskChanged`).
    @discardableResult
    func handoff(_ task: TaskOverview, to: String, mode: HandoffMode, request: String) async -> Bool {
        let request = request.trimmingCharacters(in: .whitespacesAndNewlines)
        let seen = mode == .relay ? HandoffSeen(task) : nil
        return await submit(.handoff(task: task.id, to: to, mode: mode, request: request, seen: seen))
    }

    // MARK: Delivering

    /// How merging from the phone went.
    enum MergeOutcome: Equatable {
        case merged
        /// The base moved on: merging needs a merge commit, asked for with the error's `base`.
        case needsMergeCommit(AppError)
        case failed
    }

    /// Why the task's changes can't be put in a pull request or merged from here now, nil when they can: the computer
    /// must know how, and the task needs a branch with changes.
    func deliverUnavailable(_ task: TaskOverview) -> String? {
        if let why = availability(Feature.deliver, task: task).explanation(t) { return why }
        if task.inPlace { return t("mobile.changes.inPlace") }
        if (task.diff?.files ?? 0) == 0 { return t("mobile.deliver.nothing") }
        return nil
    }

    /// Commits, pushes the task's branch and opens a pull request (`Command.createPr`); its address, nil when it couldn't
    /// (the problem says why).
    func createPr(_ task: TaskOverview, draft: Bool) async -> String? {
        guard let result = await deliver(.createPr(task: task.id, draft: draft)) else { return nil }
        delivered(task)
        return result.url ?? ""
    }

    /// Commits and merges the task's branch into its base (`Command.mergeTask`).
    func mergeTask(_ task: TaskOverview, mergeCommit: Bool, push: Bool) async -> MergeOutcome {
        do {
            _ = try await deliverOrThrow(.mergeTask(task: task.id, mergeCommit: mergeCommit, push: push))
            delivered(task)
            return .merged
        } catch let error as AppError where error.code == "mergeNotFastForward" {
            return .needsMergeCommit(error)
        } catch {
            problem = error as? AppError ?? .server
            return .failed
        }
    }

    private func deliver(_ command: Command) async -> CommandResult? {
        do { return try await deliverOrThrow(command) } catch {
            problem = error as? AppError ?? .server
            return nil
        }
    }

    private func deliverOrThrow(_ command: Command) async throws -> CommandResult {
        guard let engine else { throw AppError.unauthorized }
        log.notice("command \(command.name, privacy: .public) sent")
        do {
            return try await engine.submit(command)
        } catch {
            if let failure = error as? AppError { recordDeliveryFailure(command, error: failure) }
            throw error
        }
    }

    /// The task's changes as they were when the next-step line was closed, or when they were delivered from here: it
    /// stays away until they change (`NextStep`).
    private var nextStepClosed: [Int64: DiffOverview] = [:]
    private var deliveredChanges: [Int64: DiffOverview] = [:]

    func closeNextStep(_ task: TaskOverview) { nextStepClosed[task.id] = task.diff }

    private func delivered(_ task: TaskOverview) { deliveredChanges[task.id] = task.diff }

    func nextStepDismissed(_ task: TaskOverview) -> Bool {
        task.diff != nil && (nextStepClosed[task.id] == task.diff || deliveredChanges[task.id] == task.diff)
    }

    /// Closed by the user, not delivered: the apps button keeps a dot for what waits in its panel.
    func nextStepWaiting(_ task: TaskOverview) -> Bool {
        task.diff != nil && nextStepClosed[task.id] == task.diff && deliveredChanges[task.id] != task.diff
            && deliverUnavailable(task) == nil
    }

    // MARK: Changes

    /// Something asked of the computer: on its way, here, or the error code saying why it couldn't be had.
    enum Loaded<T: Equatable>: Equatable {
        case loading
        case loaded(T)
        case failed(String)

        var value: T? { if case .loaded(let value) = self { value } else { nil } }
    }

    /// A folder of the computer and the folders in it (`DesktopMessage.folders`).
    struct FolderListing: Equatable {
        let path: String
        let parent: String?
        let folders: [FolderEntry]
        /// The error code it couldn't be read with.
        let error: String?
    }

    /// A file's diff, by the task, the file and what it's counted to (`ChangesOverview.to`).
    struct DiffKey: Hashable {
        let task: Int64
        let path: String
        let to: String
    }

    /// The files each task changed, as the computer last said; asked again each time they're shown.
    private(set) var changes: [Int64: Loaded<ChangesOverview>] = [:]
    /// The diffs read so far. A new `to` (the task changed again) is another key, so an old diff isn't shown as new.
    private(set) var diffs: [DiffKey: Loaded<FileDiffOverview>] = [:]

    /// Asks the computer for the files `task` changed. What was read before stays shown while the new list comes.
    func loadChanges(_ task: Int64) async {
        guard let engine else { return }
        if changes[task]?.value == nil { changes[task] = .loading }
        let error = await engine.requestChanges(task: task)
        // Another computer chosen meanwhile: its task of that number isn't this one.
        if let error, self.engine === engine, changes[task] == .loading { changes[task] = .failed(error.code) }
    }

    /// Asks for a file's diff, unless it's here already for the same `to`.
    func loadDiff(_ task: Int64, _ changes: ChangesOverview, _ file: FileChangeOverview) async {
        let key = DiffKey(task: task, path: file.path, to: changes.to)
        guard let engine, diffs[key]?.value == nil, diffs[key] != .loading else { return }
        diffs[key] = .loading
        let error = await engine.requestFileDiff(task: task, from: changes.from, to: changes.to, path: file.path, oldPath: file.oldPath)
        if let error, self.engine === engine, diffs[key] == .loading { diffs[key] = .failed(error.code) }
    }

    func diff(_ task: Int64, _ changes: ChangesOverview, _ file: FileChangeOverview) -> Loaded<FileDiffOverview>? {
        diffs[DiffKey(task: task, path: file.path, to: changes.to)]
    }

    // MARK: Token usage

    /// The tokens the computer's agents used, by the period asked (in days), the latest the computer sent.
    private(set) var tokenReports: [Int: TokenReport] = [:]
    /// The periods asked and not answered yet.
    private(set) var tokenLoading: Set<Int> = []
    /// The periods last asked without an answer, and why (an error code: `offlineToView`, `noAnswer`).
    private(set) var tokenFailed: [Int: String] = [:]
    /// The computer can say how many tokens its agents used (its token usage plugin is on): the token tab is there.
    var tokenUsageOn: Bool { overview?.features.contains(Feature.tokenUsage) == true }

    /// Asks the computer for the tokens used in the last `days` days (1: the last 24 hours, by the hour). Returns once
    /// the answer is here, or the computer couldn't give one (it was away, or its plugin turned off: none comes), as on
    /// Android: pulled to refresh, the page spins until then.
    func loadTokenUsage(days: Int) async {
        guard let engine, tokenUsageOn else { return }
        tokenLoading.insert(days)
        tokenFailed[days] = nil
        // Back once the report came (`.tokenUsage` took it off `tokenLoading`), or the computer couldn't give it.
        let error = await engine.requestTokenUsage(days: days, request: UUID().uuidString)
        // Asked again meanwhile (this wait cancelled), or another computer chosen: the state is the later ask's.
        if let error, !Task.isCancelled, self.engine === engine, tokenLoading.remove(days) != nil { tokenFailed[days] = error.code }
    }

    // MARK: Accounts

    /// The computer's agents' accounts and usage, the latest it sent; nil until asked.
    private(set) var accounts: AccountsOverview?
    /// An account just switched to, to undo: the agent, the account chosen before, and the new one's name.
    struct AccountSwitch: Equatable {
        let version: String
        let selected: String
        let agent: String
        let previous: String
        let name: String
    }
    var accountSwitch: AccountSwitch?
    /// A switch (or its undo) is on its way: they go one at a time, each after the computer said the last was done.
    private(set) var choosingAccount = false

    /// What refreshing the accounts' usage is doing or did, said on the accounts page.
    enum AccountsRefresh: Equatable {
        /// Asked at `since` as `request`: every account's provider is being asked again.
        case checking(since: Date, request: String)
        /// All answered at `at`; `failed` of them couldn't be checked.
        case done(at: Date, failed: Int)
        /// No answer for all of them in time.
        case timedOut
        /// A usage limit was reset.
        case reset
    }

    private(set) var accountsRefresh: AccountsRefresh?

    /// Asks every account's provider now (pull to refresh); returns once all have answered, 20 s at most, saying how it
    /// went (`accountsRefresh`).
    func refreshAccounts() async {
        guard engine != nil, availability(Feature.accounts).isAvailable else { return }
        let request = UUID().uuidString
        accountsRefresh = .checking(since: .now, request: request)
        // Only this refresh's own: a later one, or another computer chosen meanwhile, is not ended by it.
        let mine = { if case .checking(_, request) = self.accountsRefresh { true } else { false } }
        // Not even the first answer (the computer away, or silent): no use waiting for the checked one.
        let first = Task {
            if await self.loadAccounts(force: true, request: request) != nil, !Task.isCancelled, mine() { self.accountsRefresh = .timedOut }
        }
        defer { first.cancel() }
        // Both answers within the same 20 s.
        let until = ContinuousClock.now + .seconds(20)
        while ContinuousClock.now < until {
            guard mine(), !Task.isCancelled else { return }
            try? await Task.sleep(for: .milliseconds(200))
        }
        if mine() { accountsRefresh = .timedOut }
    }

    /// Refreshing is done with the computer's checked answer to its request (`next`), whatever came before: an
    /// answer from what it knew at once may still have an old problem. A computer that doesn't name answers: once each
    /// account it reads usage of was checked since it was asked, or said why not.
    private func settleAccountsRefresh(_ next: AccountsOverview) {
        guard case .checking(let since, let request) = accountsRefresh else { return }
        if next.request != nil {
            guard next.request == request, next.checked else { return }
            let rows = next.agents.filter(\.usage).flatMap(\.accounts)
            accountsRefresh = .done(at: .now, failed: rows.count { $0.signedIn == false || $0.problem != nil })
            return
        }
        guard let accounts else { return }
        let asked = Int64(since.timeIntervalSince1970 * 1000) - 1000
        let rows = accounts.agents.filter(\.usage).flatMap(\.accounts)
        let failed = rows.filter { $0.signedIn == false || $0.problem != nil }
        guard rows.allSatisfy({ ($0.checkedAt ?? 0) >= asked || $0.signedIn == false || $0.problem != nil }) else { return }
        accountsRefresh = .done(at: .now, failed: failed.count)
    }

    /// Spends one of the account's usage-limit resets; nothing to reset and none left are said as problems.
    func resetUsageLimit(_ agent: String, _ account: AccountOverview) async {
        let computer = current?.id
        guard await submit(.resetUsageLimit(agent: agent, account: account.id)), current?.id == computer else { return }
        accountsRefresh = .reset
        await loadAccounts(force: true)
    }

    /// Asks the computer for its accounts (they come twice: at once, then once checked). `force` asks the providers again.
    /// Returns once the first answer came, or why it didn't.
    @discardableResult
    func loadAccounts(force: Bool = false, request: String? = nil) async -> AppError? {
        guard let engine, availability(Feature.accounts).isAvailable else { return nil }
        // Every request is named: an answer without a name is from a computer too old to give it back.
        return await engine.requestAccounts(force: force, request: request ?? UUID().uuidString)
    }

    func checkedAccounts() async throws -> AccountsOverview {
        guard let engine else { throw AppError.unauthorized }
        let reply = try await engine.checkedAccounts()
        guard self.engine === engine else { throw AppError.unauthorized }
        return reply
    }

    /// The name an account goes by, like the desktop: the one the user gave it, its email, or by where it came from
    /// (`index` in the agent's list, for a computer that doesn't number them).
    func accountName(_ account: AccountOverview, index: Int) -> String {
        if !account.name.isEmpty { return account.name }
        if !account.email.isEmpty { return account.email }
        return account.source == "default" ? t("account.default") : t("account.unnamed", ["n": "\(account.number ?? index)"])
    }

    /// Agents of `agent` started from now on use `account`; the switch can be undone for a while. A decision: shown once
    /// the computer has made it.
    func chooseAccount(_ agent: String, _ account: AccountOverview) async {
        guard !choosingAccount, let list = accounts?.agents.first(where: { $0.agent.kind == agent })?.accounts else { return }
        let previous = list.first(where: \.chosen)?.id ?? ""
        choosingAccount = true
        defer { choosingAccount = false }
        let version = UUID().uuidString
        guard await submit(.changeAccount(agent: agent, account: account.id, previous: previous, version: version, expected: nil)) else { return }
        markChosen(agent, account.id)
        let index = list.firstIndex { $0.id == account.id } ?? 0
        accountSwitch = AccountSwitch(version: version, selected: account.id, agent: agent, previous: previous, name: accountName(account, index: index))
    }

    func undoAccountSwitch() async {
        guard !choosingAccount, let last = accountSwitch else { return }
        accountSwitch = nil
        choosingAccount = true
        defer { choosingAccount = false }
        if await submit(.changeAccount(agent: last.agent, account: last.previous, previous: last.selected, version: UUID().uuidString, expected: last.version)) { markChosen(last.agent, last.previous) }
    }

    func setAutoSwitch(_ on: Bool) async {
        if await submit(.setAutoSwitchAccount(on: on)) { accounts?.autoSwitch = on }
    }

    /// Shows the choice the computer made before its next list of accounts says so.
    private func markChosen(_ agent: String, _ id: String) {
        guard let i = accounts?.agents.firstIndex(where: { $0.agent.kind == agent }) else { return }
        for j in accounts!.agents[i].accounts.indices { accounts!.agents[i].accounts[j].chosen = accounts!.agents[i].accounts[j].id == id }
    }

    // MARK: Notifications

    /// Whether this phone may show notifications, as the settings show it.
    enum NotificationStatus {
        case unknown, notAsked, on, off
        /// On, but Time Sensitive is off: a Focus may hold back the ones that need you.
        case onWithoutTimeSensitive
    }

    private(set) var notificationStatus: NotificationStatus = .unknown

    func refreshNotificationStatus() async {
        let settings = await UNUserNotificationCenter.current().notificationSettings()
        notificationStatus =
            switch settings.authorizationStatus {
            case .notDetermined: .notAsked
            case .denied: .off
            default: settings.timeSensitiveSetting == .disabled ? .onWithoutTimeSensitive : .on
            }
    }

    /// Asks for notifications when never asked; otherwise the system settings, where they are turned on.
    func turnOnNotifications() async {
        if notificationStatus == .notAsked {
            await requestNotifications()
            await refreshNotificationStatus()
        } else if let url = URL(string: UIApplication.openNotificationSettingsURLString) {
            await UIApplication.shared.open(url)
        }
    }

    /// The notifications of the current computer that no longer say what's true (`Notice.isStale`): judged only by an
    /// overview it just sent (`fresh`); until then only those of the task the user opened go. The app icon then
    /// shows what waits on every paired computer.
    private func clearNotifications(task opened: Int64? = nil, fresh: Bool = false) {
        guard let current, let overview, UIApplication.shared.applicationState == .active else { return }
        let tasks = Dictionary(overview.tasks.map { ($0.id, (state: $0.state, waiting: $0.waiting)) }) { a, _ in a }
        Task {
            let center = UNUserNotificationCenter.current()
            let stale = await center.deliveredNotifications().filter { note in
                let info = note.request.content.userInfo
                guard info["computer"] as? String == current.id, let task = (info["task"] as? NSNumber)?.int64Value, task != 0 else { return false }
                let keys = info["keys"] as? [String] ?? []
                let at = (info["at"] as? NSNumber)?.int64Value ?? 0
                return task == opened || (fresh && overview.noticeAt > 0 && at > 0 && overview.noticeAt >= at && Notice.isStale(state: info["state"] as? String, keys: keys, now: tasks[task]))
            }
            center.removeDeliveredNotifications(withIdentifiers: stale.map(\.request.identifier))
            if fresh { await updateBadge(current.id, overview) }
        }
    }

    /// The number on the app icon: what waits for the user on every paired computer. Only the computer that just sent
    /// its overview is counted again, by its own count and time when it sends them; the others keep what their pushes
    /// said (`PushBadges`).
    private func updateBadge(_ computer: String, _ overview: Overview) async {
        let now = Int64(Date().timeIntervalSince1970 * 1000)
        let at = overview.badgeAt > 0 ? overview.badgeAt : now
        pushBadges.save(computer, count: overview.badge ?? Self.waitingCount(overview), at: at)
        try? await UNUserNotificationCenter.current().setBadgeCount(pushBadges.total())
    }

    func refresh() async { await engine?.refresh() }

    /// 调度 bot 的任务，电脑上打开过调度才有。
    var botTask: TaskOverview? { overview?.bot.flatMap { id in overview?.tasks.first { $0.id == id } } }

    /// The row of avatars under the home screen's title: the tasks at work (contract `crew`).
    var crew: [TaskRow] { TaskRow.crew(rows, now: Int64(Date.now.timeIntervalSince1970 * 1000)) }

    /// 打开 Duolo Bot 时顺带要做的：输入框里先写好的话、要不要弹出键盘、打开哪件待你确认的事（`Pending.id`），
    /// and what to say to it once it's there (said before the computer had made it).
    struct BotIntent: Equatable {
        var draft = ""
        var focus = false
        var pending: String?
        var say = ""

        /// Open what waits for you: the one item straight away, the list when there are several.
        static let anyPending = ""
    }

    /// 还没被对话页取走的 `BotIntent`。
    var botIntent: BotIntent?

    /// 打开 Duolo Bot，并且做 `intent` 里的事。
    func openBot(_ intent: BotIntent) async {
        botIntent = intent
        await openBot()
    }

    /// Say something to Duolo Bot; before the computer has made it, ask for it and say it once it's there. `edit` puts the
    /// words in its input instead.
    func tellBot(_ text: String, edit: Bool) async {
        guard let bot = botRow else {
            // Said again while the computer is still making the bot: it's all said together, nothing is dropped.
            let said = [botIntent?.say ?? "", text].filter { !$0.isEmpty }.joined(separator: "\n\n")
            await openBot(edit ? BotIntent(draft: text, focus: true) : BotIntent(say: said))
            return
        }
        if edit {
            await openBot(BotIntent(draft: text, focus: true))
        } else if await submit(.sendMessage(task: bot.id, text: text)) {
            notificationTask = bot.id
        }
    }

    /// 方案卡片上点建好的任务：和点通知一样打开它。
    func openFromPlan(_ task: Int64) { notificationTask = task }

    /// A task to open on its review's page (`ReviewPage`), taken by its `TaskView` once open.
    var reviewIntent: Int64?

    func openReview(_ task: Int64) {
        reviewIntent = task
        notificationTask = task
    }

    /// bot 的方案，按提出的先后；在对话里按时间插进去。
    var botPlans: [PlanOverview] { (overview?.plans ?? []).sorted { $0.createdAt < $1.createdAt } }
    /// Every plan for the request history: the window's and those read for it.
    var allBotPlans: [PlanOverview] {
        let shown = Set(botPlans.map(\.id))
        return (botPlans + historyPlans.filter { !shown.contains($0.id) }).sorted { $0.createdAt < $1.createdAt }
    }

    /// 你所有项目里的任务（不含 bot 自己），方案的进度按它们算。
    var botTasks: [TaskOverview] { rows.map(\.task) }

    private var openingBot = false

    /// 打开 Duolo Bot：电脑上还没有时让电脑建好，建好后自动打开。
    func openBot() async {
        if let bot = botRow {
            notificationTask = bot.id
            return
        }
        openingBot = true
        if await !submit(.openBot) {
            openingBot = false
            // Not lost: what was to be said goes back to the input (`BotStartView` takes it).
            if let say = botIntent?.say, !say.isEmpty { botIntent = BotIntent(draft: say) }
        }
    }

    /// What waits for you in Duolo Bot, the same rule as the computer's (`Pending`): the entry above its input.
    var botPending: [Pending] {
        Pending.items(plans: botPlans, tasks: botTasks, ask: overview?.botAsk).filter { item in
            guard let at = handledAt[Self.handledKey(item)] else { return true }
            return Date.now.timeIntervalSince(at) > Self.handledFor
        }
    }

    /// Pending items handled here, kept out of the list until the computer's overview drops them, for at most a minute.
    private var handledAt: [String: Date] = [:]
    private static let handledFor: TimeInterval = 60

    /// Handled here: the form goes back to the list straight away instead of waiting for the computer.
    func markHandled(_ item: Pending) {
        handledAt = handledAt.filter { Date.now.timeIntervalSince($0.value) <= Self.handledFor }
        handledAt[Self.handledKey(item)] = .now
    }

    /// A task's next question is another item.
    private static func handledKey(_ item: Pending) -> String {
        if case .choice(let task) = item { return "\(item.id)-\(task.prompt?.seq ?? 0)" }
        return item.id
    }

    /// 让电脑做一件事，出错时告诉用户。返回有没有成功交出去。
    @discardableResult
    func submit(_ command: Command) async -> Bool {
        guard let engine else {
            problem = .unauthorized
            return false
        }
        let name = command.name
        log.notice("command \(name, privacy: .public) sent")
        let started = Date.now
        do {
            try await engine.submit(command)
            let ms = Int(Date.now.timeIntervalSince(started) * 1000)
            log.notice("command \(name, privacy: .public) ok in \(ms, privacy: .public)ms")
            return true
        } catch {
            let failure = error as? AppError ?? .server
            recordDeliveryFailure(command, error: failure)
            log.error("command \(name, privacy: .public) failed: \(failure.code, privacy: .public)")
            problem = failure
            return false
        }
    }

    func retry(_ item: OutboxItem) {
        Task {
            do { try await engine?.retry(item.id) } catch { problem = error as? AppError ?? .storage }
        }
    }

    func discard(_ item: OutboxItem) { Task { try? await engine?.discard(item.id) } }

    // MARK: Images

    /// Whether images can go with a message to `task`, or with a new task when nil: the computer must know how.
    func takesImages(_ task: TaskOverview?) -> Bool {
        guard let overview else { return false }
        return task.map { overview.availability(Feature.images, task: $0).isAvailable } ?? overview.features.contains(Feature.images)
    }

    /// Each computer's images in a folder of its own, right in `attachments/` whatever the computer's id is.
    private static func imageStore(for computer: String?) -> ImageStore {
        ImageStore(directory: URL.applicationSupportDirectory.appending(path: "attachments").appending(path: ImageStore.folderName(computer)))
    }

    /// Keeps a picked or taken photo for a message; nil (and says why) when it can't be read.
    func addImage(_ data: Data, draft: [MessageImage] = []) async -> MessageImage? {
        let images = images
        // Those of messages still waiting to go, and of the ones being written (`drafts` too), aren't taken out to make room.
        let waiting = Set(
            outbox.flatMap { $0.command.images.map(\.id) } + draft.map(\.id) + drafts.values.flatMap { $0.images.map(\.id) })
        let image = await Task.detached(priority: .userInitiated) { images.add(data, keeping: waiting) }.value
        if image == nil { problem = AppError("imageUnreadable") }
        return image
    }

    /// The file of an image this phone sent; nil for one sent from the computer.
    func imageFile(_ image: MessageImage) -> URL? { images.file(image) }

    /// 给这个任务的、还没送到或没成功的话。
    func pending(for task: Int64) -> [OutboxItem] { outbox.filter { $0.command.task == task } }

    var computerOnline: Bool { link == .connected(computerOnline: true) }

    // MARK: 语音

    func voiceButton(shown: Bool) {
        voiceButtons += shown ? 1 : -1
        warmVoice()
    }

    /// Keeps a voice connection ready while a microphone button is on screen and the app is in front, so speaking
    /// doesn't wait for a new connection, which mobile networks sometimes refuse for a while (`VoiceWarmer`).
    private func warmVoice() {
        let wanted = foreground && voiceButtons > 0 && overview?.voice.disabled != true ? current?.id : nil
        guard wanted != voiceWarmFor else { return }
        voiceWarmFor = wanted
        if wanted != nil, let route = voiceRoute() {
            voiceWarmer.keep(server: route.server, token: route.token)
        } else {
            voiceWarmer.release()
        }
    }

    /// 语音识别用当前电脑配对的服务器和登录凭据；没配对时为空。
    func voiceRoute() -> (server: URL, token: String)? {
        guard let current, let secret = try? secrets.load(current.id) else { return nil }
        return (current.server, secret.token)
    }

    /// 给识别服务的提示：打开着的任务的文件名、代码名字和最近的对话；没打开任务时只有项目名。
    func voiceHints() -> VoiceHints {
        let projectName = defaultProject?.name
        guard let current, let id = opened?.id, let task = rows.first(where: { $0.id == id })?.task else {
            return VoiceHints(project: projectName, title: nil, branch: nil, events: [], voice: overview?.voice ?? VoiceOverview())
        }
        let events = (try? store.events(current.id, id)) ?? []
        let name = overview?.projects.first { $0.id == task.project }?.name ?? projectName
        return VoiceHints(
            project: name, title: task.untitled ? nil : task.title, branch: task.branch, events: events,
            voice: overview?.voice ?? VoiceOverview())
    }

    // MARK: 电脑本机的网页

    /// 经电脑请求它本机的网页（`LocalhostView` 的网页视图用）。
    func loadLocalhost(
        _ target: LocalhostTarget, method: String, headers: [(String, String)], body: Data, followRedirects: Bool
    ) async throws -> LocalhostResponse {
        guard let engine else { throw AppError.computerOffline }
        return try await engine.load(target, method: method, headers: headers, body: body, followRedirects: followRedirects)
    }

    // MARK: Terminal on the phone

    /// Mirrors `task`'s terminal (`TerminalView`); nil while there is no connection to the computer.
    func openTerminal(_ task: Int64) async -> TerminalSession? {
        guard let engine else { return nil }
        return await engine.openTerminal(task: task)
    }

    /// 错误给用户看的说明。
    func message(_ problem: AppError) -> String {
        switch problem.code {
        case "voicePermission": t("mobile.voice.permission")
        default: t.error(problem)
        }
    }

    // MARK: 配对链接

    func handle(url: URL) {
        if let link = PairingLink(url.absoluteString) { pendingPairing = link } else { problem = .badPairingLink }
    }

    // MARK: 时间

    func ago(_ ms: Int64) -> String {
        let f = RelativeDateTimeFormatter()
        f.locale = t.locale
        f.unitsStyle = .short
        let date = Date(timeIntervalSince1970: Double(ms) / 1000)
        let now = Date.now
        // Under a minute is "now", like Android (`Times.ago`); a moment later than the clock here isn't "in 0 seconds".
        if now.timeIntervalSince(date) < 60 {
            f.dateTimeStyle = .named
            return f.localizedString(from: DateComponents(second: 0))
        }
        return f.localizedString(for: date, relativeTo: now)
    }

    /// "12月4日 周四 09:00"：定时任务接下来运行的时间。
    func when(_ ms: Int64) -> String {
        Date(timeIntervalSince1970: Double(ms) / 1000)
            .formatted(.dateTime.month(.abbreviated).day().weekday(.abbreviated).hour().minute().locale(t.locale))
    }

    /// A time: "15:20" today, with the day otherwise (when usage resets or runs out).
    func clock(_ ms: Int64) -> String {
        let date = Date(timeIntervalSince1970: Double(ms) / 1000)
        let style: Date.FormatStyle =
            Calendar.current.isDateInToday(date) ? .dateTime.hour().minute() : .dateTime.weekday(.abbreviated).month(.abbreviated).day().hour().minute()
        return date.formatted(style.locale(t.locale))
    }

    func lasting(since ms: Int64) -> String {
        let f = DateComponentsFormatter()
        var calendar = Calendar.current
        calendar.locale = t.locale
        f.calendar = calendar
        f.unitsStyle = .abbreviated
        f.maximumUnitCount = 1
        f.allowedUnits = [.day, .hour, .minute]
        return f.string(from: max(60, Date.now.timeIntervalSince1970 - Double(ms) / 1000)) ?? ""
    }
}
