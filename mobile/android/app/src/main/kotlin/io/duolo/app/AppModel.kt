package io.duolo.app

import io.duolo.app.core.ModelOverview
import io.duolo.app.core.Account
import io.duolo.app.core.AccountOverview
import io.duolo.app.core.AgentOption
import io.duolo.app.core.BrowserSignIn
import io.duolo.app.core.SignInOptions
import io.duolo.app.core.WireJson
import kotlinx.serialization.decodeFromString
import kotlinx.serialization.encodeToString
import io.duolo.app.core.AccountsOverview
import io.duolo.app.core.TokenReport
import io.duolo.app.core.AppError
import io.duolo.app.core.AppUpdate
import io.duolo.app.core.ChangesOverview
import io.duolo.app.core.FileChangeOverview
import io.duolo.app.core.DiffOverview
import io.duolo.app.core.FileDiffOverview
import io.duolo.app.core.HandoffMode
import io.duolo.app.core.HandoffSeen
import io.duolo.app.core.UsageWindowOverview
import io.duolo.app.core.Availability
import io.duolo.app.core.Feature
import io.duolo.app.core.FolderEntry
import io.duolo.app.core.FindingOverview
import io.duolo.app.core.FindingRevision
import io.duolo.app.core.ReviewOverview
import io.duolo.app.core.StoredReview
import io.duolo.app.core.StoredRound
import io.duolo.app.core.availability
import io.duolo.app.core.Pending
import io.duolo.app.core.PlanOverview
import io.duolo.app.core.PlanTaskState
import io.duolo.app.core.UnreadMessage
import io.duolo.app.core.VoiceHints
import io.duolo.app.core.VoiceOverview
import io.duolo.app.core.VoiceWarmer
import io.duolo.app.core.wireName
import io.duolo.app.core.Command
import io.duolo.app.core.Computer
import io.duolo.app.core.EmptyConversation
import io.duolo.app.core.LiveTimeline
import io.duolo.app.core.LocalStore
import io.duolo.app.core.Localizer
import io.duolo.app.core.Notice
import io.duolo.app.core.PushEnvelope
import io.duolo.app.core.SecureChannel
import io.duolo.app.core.ServerApi
import io.duolo.app.core.ErrorReport
import io.duolo.app.core.ErrorReportQueue
import io.duolo.app.core.OkHttpTransport
import io.duolo.app.core.OutboxItem
import io.duolo.app.core.Overview
import io.duolo.app.core.Pairing
import io.duolo.app.core.PairingLink
import io.duolo.app.core.ProjectOverview
import io.duolo.app.core.SyncEngine
import io.duolo.app.core.TaskOverview
import io.duolo.app.core.TaskRow
import io.duolo.app.core.Timeline
import io.duolo.app.core.ImageStore
import io.duolo.app.core.MessageImage
import io.duolo.app.core.defaultHttp
import android.app.Application
import android.content.Context
import android.content.Intent
import android.net.Uri
import android.net.ConnectivityManager
import android.net.Network
import android.os.Build
import android.os.SystemClock
import android.util.Log
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.core.app.NotificationManagerCompat
import androidx.core.content.edit
import androidx.core.os.ConfigurationCompat
import androidx.lifecycle.DefaultLifecycleObserver
import androidx.lifecycle.LifecycleOwner
import androidx.lifecycle.ProcessLifecycleOwner
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Deferred
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.async
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import kotlinx.coroutines.withTimeoutOrNull
import java.util.Base64

class DuoloApplication : Application() {
    lateinit var model: AppModel
        private set

    override fun onCreate() {
        super.onCreate()
        val reports = Crashes.queue(this)
        Crashes.watch(reports)
        Push.start(this)
        model = AppModel(this, reports)
        model.refreshPush()
    }
}

/** How long a delivered message is shown at most while the conversation doesn't have it (ms): past that, the
 *  computer won't put it there (one too old to record it for an agent whose record it doesn't read). As on iOS. */
private const val ECHO_MILLIS = 30 * 60_000L

/** 界面用的全部状态。数据都从 `LocalStore` 读，`SyncEngine` 说变了就重新读一遍，界面不直接碰网络。只在主线程上改。 */
class AppModel(private val app: Application, private val reports: ErrorReportQueue) : DefaultLifecycleObserver {
    /** [rounds]: the earlier rounds of its review fetched so far. */
    /** [unavailable]: rounds the host the task is on couldn't be asked for, tried again on request. */
    data class OpenedTask(
        val id: Long,
        val timeline: Timeline,
        val review: StoredReview?,
        val rounds: Map<Int, StoredRound> = emptyMap(),
        val unavailable: Set<Int> = emptySet(),
        /** [LiveTimeline.last]. */
        val stored: Long = 0,
    )

    /** 一句送到了电脑的话：`after` 是那时手机上这个任务最后一条事件的编号，之后的对话里出现了同样的话就不再单独显示。 */
    data class Echo(val id: String, val computer: String, val task: Long, val text: String, val after: Long, val at: Long, val images: List<MessageImage> = emptyList())

    // ---- 数据 ----

    var computers by mutableStateOf<List<Computer>>(emptyList())
        private set
    var current by mutableStateOf<Computer?>(null)
        private set
    var overview by mutableStateOf<Overview?>(null)
        private set
    var rows by mutableStateOf<List<TaskRow>>(emptyList())
        private set

    /** 调度 bot 那一行，不在 [rows] 里。 */
    var botRow by mutableStateOf<TaskRow?>(null)
        private set
    var link by mutableStateOf<SyncEngine.Link>(SyncEngine.Link.Connecting)
        private set
    var outbox by mutableStateOf<List<OutboxItem>>(emptyList())
        private set
    var opened by mutableStateOf<OpenedTask?>(null)
        private set

    /** The open task's timeline as read so far, and the computer it is on. */
    private var live: Pair<String, LiveTimeline>? = null

    /** Where each conversation was read up to when it was left, by computer and task: coming back to it (switching between
     *  Duolo Bot and a task) shows that spot again instead of the latest lines. Not kept for one left at its end. Lives as long
     *  as the app. */
    private val readingAt = mutableMapOf<Pair<String, Long>, ReadingAt>()

    fun readingAt(task: Long): ReadingAt? = current?.let { readingAt[it.id to task] }

    /** [at] null: read to its end, nothing to keep. */
    fun keepReadingAt(task: Long, at: ReadingAt?) {
        val key = (current ?: return).id to task
        if (at == null) readingAt.remove(key) else readingAt[key] = at
    }

    /** What was typed for each task and not sent, by computer and task: opening another one doesn't lose it. Lives as long as
     *  the app. */
    private val drafts = mutableMapOf<Pair<String, Long>, Draft>()

    fun draft(task: Long): Draft = current?.let { drafts[it.id to task] } ?: Draft()

    fun keepDraft(task: Long, draft: Draft) {
        val key = (current ?: return).id to task
        if (draft == Draft()) drafts.remove(key) else drafts[key] = draft
    }

    data class Draft(val text: String = "", val images: List<MessageImage> = emptyList())

    /** [seq]: the event at the top of the screen; [offset]: how far it was scrolled past (px); [shown]: how many lines were loaded. */
    data class ReadingAt(val seq: Long, val offset: Int, val shown: Int)

    /** 刚送到电脑、对话里还没出现的话（见 [sent]）。 */
    var echoes by mutableStateOf<List<Echo>>(emptyList())
    /** The unread messages of each task that were echoes ([UnreadMessage.listed]). */
    private val unreadCounted = mutableMapOf<Long, MutableSet<Long>>()

    /** 发件箱里每句话放进去时，对话到了第几条（见 [reloadOutbox]）。在用它的 init 之前初始化。 */
    private val queuedAfter = mutableMapOf<String, Long>()

    /** 点了还没建好的 Duolo Bot，等电脑建好推过来后打开（见 [openBot]）。 */
    private var openingBot = false
        private set

    /** Queued messages whose images are going up now, and how many are up ([SyncEngine.uploading]). */
    var uploading by mutableStateOf<Map<String, Int>>(emptyMap())
        private set

    /** The images this phone sent to the current computer (docs/design/attachments.md). */
    var images by mutableStateOf(imageStore(null))
        private set

    /** Photos picked and still being made ready to send: the message waits for them. */
    var preparingImages by mutableStateOf(0)

    /** Each computer's images in a folder of its own, right in `attachments/` whatever the computer's id is. */
    private fun imageStore(computer: String?) = ImageStore(java.io.File(java.io.File(app.filesDir, "attachments"), ImageStore.folderName(computer)))

    /** 要告诉用户的错误，显示几秒。 */
    var problem by mutableStateOf<AppError?>(null)

    /** 等用户确认的配对链接。 */
    var pendingPairing by mutableStateOf<PairingLink?>(null)

    // Declared before `init`, which reads them (see "Duolo account" below).
    /** This phone's Duolo accounts, by server (not [accounts], the computer's AI accounts). */
    var signIns by mutableStateOf<Map<String, Account>>(emptyMap())
        private set

    /** What each server asks of a phone before it pairs, as last heard (kept across launches). */
    var signInOptions by mutableStateOf<Map<String, SignInOptions>>(emptyMap())
        private set

    /** Asking the server whether to sign in, with no answer kept from before: nothing to show yet. */
    var checkingSignIn by mutableStateOf(false)
        private set

    /** A sign-in in the browser on its way back, and why the last one failed. */
    var browserSigningIn by mutableStateOf(false)
        private set
    var browserSignInFailure by mutableStateOf<AppError?>(null)

    // ---- 设置 ----

    private val prefs = app.getSharedPreferences("settings", Context.MODE_PRIVATE)

    /** 界面语言：`auto` 跟随系统，和桌面端一样。 */
    var language by mutableStateOf(prefs.getString("language", "auto") ?: "auto")
        private set

    /** `auto` (follow the system), `light` or `dark`; dark until the user picks. */
    var appearance by mutableStateOf(prefs.getString("appearance", "dark") ?: "dark")
        private set

    var t by mutableStateOf(localizer())
        private set
    private var project by mutableStateOf<String?>(null)


    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
    private val store = LocalStore(AndroidDb.open(app))
    private val secrets = KeystoreSecrets(app)
    private val accountStore = KeystoreAccounts(app)
    private val http = defaultHttp()

    /** Google Play installed this app: Play updates it, and its policy forbids offering another way. */
    private val fromPlay: Boolean = runCatching {
        val installer = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
            app.packageManager.getInstallSourceInfo(app.packageName).installingPackageName
        } else {
            @Suppress("DEPRECATION")
            app.packageManager.getInstallerPackageName(app.packageName)
        }
        installer == "com.android.vending"
    }.getOrDefault(false)

    /** The newest apps the home server last named, kept across launches. */
    private var latestApps by mutableStateOf(
        prefs.getString("appUpdate.latest", null)?.let { runCatching { WireJson.decodeFromString(AppUpdate.Latest.serializer(), it) }.getOrNull() },
    )

    /** The newer version whose reminder was closed: Settings still offers it. */
    private var dismissedAppUpdate by mutableStateOf(prefs.getString("appUpdate.dismissed", null))
    private var appUpdateCheck: Job? = null

    /** A voice connection made before the user speaks; see [warmVoice]. */
    private val voiceWarmer = VoiceWarmer(http, scope)

    /** 正在进行的语音输入，面板由最上层的界面画。 */
    val voice = VoiceSession(app, http, voiceWarmer)

    /** Microphone buttons on screen. */
    private var voiceButtons = 0
    private var foreground = false

    /** The computer whose server a voice connection is kept ready for. */
    private var voiceWarmFor: String? = null
    private val transport = OkHttpTransport(http)
    private val pairing = Pairing(store, secrets, http)
    private var engine: SyncEngine? = null
    private var listener: Job? = null
    private var background: Job? = null

    // Declared before `init`: `select` clears them there, and properties start in the order they're written.
    /** The computer's agents' accounts and usage, the latest it sent; null until asked. */
    var accounts by mutableStateOf<AccountsOverview?>(null)
        private set

    /** The latest refresh of the accounts' usage ([AccountsRefresh]). */
    var accountsRefresh by mutableStateOf<AccountsRefresh?>(null)
        private set

    /** The files each task changed, as the computer last said; asked again each time they're shown. */
    var changes by mutableStateOf<Map<Long, Loaded<ChangesOverview>>>(emptyMap())
        private set

    /** The diffs read so far. A new `to` (the task changed again) is another key, so an old diff isn't shown as new. */
    var diffs by mutableStateOf<Map<DiffKey, Loaded<FileDiffOverview>>>(emptyMap())
        private set

    /** The tokens the computer's agents used, by the period asked (in days), the latest the computer sent. */
    var tokenReports by mutableStateOf<Map<Int, TokenReport>>(emptyMap())
        private set

    /** The periods asked and not answered yet. */
    var tokenLoading by mutableStateOf<Set<Int>>(emptySet())
        private set

    /** The periods last asked without an answer, and why (an error code: `offlineToView`, `noAnswer`). */
    var tokenFailed by mutableStateOf<Map<Int, String>>(emptyMap())
        private set

    /** The wait for each period's answer, ended when it comes ([loadTokenUsage]). */
    private val tokenWaits = mutableMapOf<Int, Job>()

    /** Whether tasks older than the window may still be read, by project ("" for all); unknown until a page says. */
    var olderMore by mutableStateOf<Map<String, Boolean>>(emptyMap())
        private set
    var loadingOlder by mutableStateOf(false)
        private set

    /** Plans left out of the window, read for the request history. */
    var historyPlans by mutableStateOf<List<PlanOverview>>(emptyList())
        private set
    /** How far their tasks that didn't fit the history's pages got ([PlanProgress.of]'s `states`). */
    var historyStates by mutableStateOf<Map<Long, PlanTaskState>>(emptyMap())
        private set
    /** The request history was read for this computer: read again when the pages start over. */
    private var historyAsked = false

    /** Each project's branches, read for a new task's base (a repository's under [branchKey]). */
    var branchLists by mutableStateOf<Map<String, List<String>>>(emptyMap())
        private set

    /** The models each agent offers, read for a new task's. */
    var modelLists by mutableStateOf<Map<String, List<ModelOverview>>>(emptyMap())
        private set

    /** A folder of the computer and the folders in it ([io.duolo.app.core.DesktopMessage.Folders]); [error] the error
     *  code it couldn't be read with. */
    data class FolderListing(val path: String, val parent: String?, val folders: List<FolderEntry>, val error: String?)

    /** The folder of the computer being browsed to add one as a project, as it came; null before it does. */
    var folderListing by mutableStateOf<FolderListing?>(null)
        private set

    /** The folder asked for last (null: the home folder, whatever its path). */
    private var folderAsked: String? = null

    private fun branchKey(project: String, repo: String?) = if (repo == null) project else "$project\u001f$repo"

    init {
        computers = store.computers()
        select(computers.firstOrNull { it.id == prefs.getString("computer", null) } ?: computers.firstOrNull())
        loadAccounts()
        ProcessLifecycleOwner.get().lifecycle.addObserver(this)
        // 网络恢复时马上要最新的；换了网络时旧连接多半不通了，断开重连。
        app.getSystemService(ConnectivityManager::class.java)?.registerDefaultNetworkCallback(object : ConnectivityManager.NetworkCallback() {
            private var last: Network? = null

            override fun onAvailable(network: Network) {
                val changed = last != null && last != network
                last = network
                scope.launch { if (changed) engine?.reconnect() else engine?.refresh() }
            }
        })
    }

    fun setLanguagePreference(code: String) {
        language = code
        prefs.edit { putString("language", code) }
        t = localizer()
        refreshPush()
    }

    fun setAppearancePreference(value: String) {
        appearance = value
        prefs.edit { putString("appearance", value) }
    }

    /** 系统语言变了（应用重新建界面时调用）。 */
    fun systemLocaleChanged() {
        if (language == "auto") t = localizer()
    }

    private fun localizer(): Localizer {
        val tags = if (language == "auto") {
            val locales = ConfigurationCompat.getLocales(app.resources.configuration)
            (0 until locales.size()).mapNotNull { locales[it]?.toLanguageTag() }
        } else {
            listOf(language)
        }
        return Localizer(Localizer.match(tags)) { app.assets.open("locales/$it") }
    }

    // ---- 电脑 ----

    fun select(computer: Computer?) {
        if (computer?.id == current?.id && engine != null) return
        listener?.cancel()
        engine?.let { old -> scope.launch { old.stop() } }
        engine = null
        current = computer
        opened = null
        // Another computer's messages aren't this one's, even to a task with the same number.
        echoes = emptyList()
        unreadCounted.clear()
        queuedAfter.clear()
        // What's read next is compared with this computer's outbox, not the last one's.
        outbox = emptyList()
        accounts = null
        accountsRefresh = null
        changes = emptyMap()
        diffs = emptyMap()
        // The last computer's tokens aren't this one's, offline or not.
        tokenWaits.values.forEach { it.cancel() }
        tokenWaits.clear()
        tokenReports = emptyMap()
        tokenLoading = emptySet()
        tokenFailed = emptyMap()
        olderMore = emptyMap()
        historyPlans = emptyList()
        historyStates = emptyMap()
        historyAsked = false
        branchLists = emptyMap()
        modelLists = emptyMap()
        // What the last computer was asked for ends without it: its answers (or failures) aren't this one's.
        loadingOlder = false
        olderAsked++
        folderListing = null
        folderAsked = null
        browses++
        link = SyncEngine.Link.Connecting
        prefs.edit { putString("computer", computer?.id) }
        // Paired again or another computer: the kept voice connection may have the old server or token.
        voiceWarmer.release()
        voiceWarmFor = null
        project = computer?.let { prefs.getString("scope.${it.id}", null) }
        reloadOverview()
        reloadOutbox()
        images = imageStore(computer?.id)
        if (computer == null) return
        val secret = secrets.load(computer.id)
        val next = secret?.let { runCatching { SyncEngine(computer, it, store, transport, images = images) }.getOrNull() }
        if (next == null) {
            // 密钥库里没有（例如换了手机）：要重新配对。
            link = SyncEngine.Link.Unlinked
            return
        }
        engine = next
        listener = scope.launch {
            launch {
                next.link.collect {
                    if (it != link) Log.i(LOG, "link $it" + if (it == SyncEngine.Link.Waiting) ": ${next.lastDrop}" else "")
                    // Back with the computer: the icons that didn't come are asked for again.
                    if (it != link && it == SyncEngine.Link.Connected(true) && missingIcons.isNotEmpty()) {
                        missingIcons.clear()
                        iconsCame += 1
                    }
                    link = it
                    computers = store.computers()
                    current = computers.firstOrNull { c -> c.id == computer.id } ?: current
                }
            }
            launch { next.changes.collect(::apply) }
            launch { next.uploading.collect { uploading = it } }
            next.start()
        }
    }

    private fun apply(change: SyncEngine.Change) {
        when (change) {
            SyncEngine.Change.Overview -> reloadOverview(fresh = true)
            is SyncEngine.Change.Task -> if (opened?.id == change.id) reloadTask()
            SyncEngine.Change.Outbox -> reloadOutbox()
            is SyncEngine.Change.Failure -> problem = change.error
            is SyncEngine.Change.Accounts -> {
                // Answers may cross: the one put together last wins.
                if (change.accounts.at >= (accounts?.at ?: 0)) accounts = change.accounts
                settleAccountsRefresh(change.accounts)
            }
            is SyncEngine.Change.TokenUsage -> {
                val report = change.report
                if (report.at >= (tokenReports[report.days]?.at ?: 0)) tokenReports = tokenReports + (report.days to report)
                tokenLoading = tokenLoading - report.days
                tokenFailed = tokenFailed - report.days
                tokenWaits.remove(report.days)?.cancel()
            }
            is SyncEngine.Change.Forked -> if (opened?.id == change.from) forkedTask = change.to
            is SyncEngine.Change.RoundUnavailable ->
                opened?.takeIf { it.id == change.task }?.let { opened = it.copy(unavailable = it.unavailable + change.round) }
            is SyncEngine.Change.Changes ->
                changes = changes + (change.task to (change.changes?.let { Loaded.Ready(it) } ?: Loaded.Failed(change.error ?: "internal")))
            is SyncEngine.Change.FileDiff ->
                diffs = diffs + (DiffKey(change.task, change.path, change.to) to (change.diff?.let { Loaded.Ready(it) } ?: Loaded.Failed(change.error ?: "internal")))
            is SyncEngine.Change.OlderTasks -> {
                olderMore = olderMore + ((change.project ?: "") to change.more)
                loadingOlder = false
            }
            SyncEngine.Change.OlderReset -> {
                olderMore = emptyMap()
                // Their tasks went with the pages (and an answer on its way is dropped): read again.
                if (historyAsked) {
                    historyPlans = emptyList()
                    historyStates = emptyMap()
                    loadPlanHistory()
                }
            }
            is SyncEngine.Change.PlanHistory -> {
                val known = historyPlans.map { it.id }.toSet()
                historyPlans = historyPlans + change.plans.filter { it.id !in known }
                // A few pages at most (the computer keeps a page within bounds): the rest come right after.
                val oldest = oldest(change.plans)
                if (change.more && oldest != null) engine?.let { scope.launch { it.requestPlanHistory(oldest) } }
            }
            is SyncEngine.Change.PlanStates -> historyStates = change.states
            is SyncEngine.Change.Branches -> branchLists = branchLists + (branchKey(change.project, change.repo) to change.branches)
            is SyncEngine.Change.Models -> modelLists = modelLists + (change.agent to change.models)
            // Only the folder asked for last: an answer overtaken by another browse is dropped.
            is SyncEngine.Change.Folders -> if (change.path == folderAsked || folderAsked == null && folderListing == null) {
                folderListing = FolderListing(change.path, change.parent, change.folders, change.error)
            }
            is SyncEngine.Change.AgentIconCame -> {
                missingIcons.remove(change.icon)
                iconsCame += 1
            }
        }
    }

    // ---- Icons of agents added in the computer's Settings ----

    /** Their drawings by hash, read from the store once each (null for one that can't be drawn). */
    private val drawings = HashMap<String, IconDrawing?>()
    /** Not kept: asked of the computer (or it was away), not asked again until it is back. */
    private val missingIcons = HashSet<String>()
    /** Counts the icons that came: the marks waiting for one draw again. */
    private var iconsCame by mutableStateOf(0)

    /** An agent's icon, when the app has none built in but the computer has one ([AgentOption.icon]): as kept, else asked
     *  for (null meanwhile, and when it can't be drawn). */
    fun drawing(agent: AgentOption): IconDrawing? {
        val hash = agent.icon ?: return null
        @Suppress("UNUSED_VARIABLE") val came = iconsCame
        if (hash in drawings) return drawings[hash]
        if (hash in missingIcons) return null
        store.agentIcon(hash)?.let { icon -> return IconDrawing.of(icon).also { drawings[hash] = it } }
        missingIcons.add(hash)
        engine?.let { scope.launch { it.requestAgentIcon(agent.kind, hash) } }
        return null
    }

    /** The list can go further back: the computer left tasks of the project picked (or of all) out of the window. */
    val hasOlderTasks: Boolean
        get() {
            val older = overview?.older ?: return false
            val scope = currentProject?.id
            val left = if (scope != null) older[scope] ?: 0 else older.values.sum()
            return left > 0 && olderMore[scope ?: ""] != false
        }

    /** Reads the next page of older tasks of the project picked (or of all). */
    fun loadOlderTasks() {
        val engine = engine ?: return
        if (loadingOlder) return
        val project = currentProject?.id
        // Before asking: the page may come before the ask returns.
        loadingOlder = true
        val asked = ++olderAsked
        scope.launch {
            // Back once the page came, or the computer couldn't give it ([SyncEngine.ask]).
            engine.loadOlderTasks(project)
            if (olderAsked == asked && this@AppModel.engine === engine) loadingOlder = false
        }
    }

    /** Counts the pages asked for, so the wait for one doesn't end another's. */
    private var olderAsked = 0

    /** Reads the plans left out of the window (the request history), all pages. */
    fun loadPlanHistory() {
        val engine = engine ?: return
        if ((overview?.olderPlans ?: 0) <= historyPlans.size) return
        historyAsked = true
        scope.launch { engine.requestPlanHistory(oldest(historyPlans)) }
    }

    /** The oldest of [plans], by when they were made and then their ids, as the computer pages them. */
    private fun oldest(plans: List<PlanOverview>): PlanOverview? = plans.minWithOrNull(compareBy({ it.createdAt }, { it.id }))

    /** Reads a project's branches (its repository [repo]'s when given); the overview of a window doesn't carry them. */
    fun loadBranches(project: String, repo: String? = null) {
        val engine = engine ?: return
        if (repo != null && !availability(Feature.MULTI_REPO).isAvailable) return
        scope.launch { engine.requestBranches(project, repo) }
    }

    /** A project's branches: as read, else as the overview has them (a whole one does). A repository's: as read. */
    fun branches(of: ProjectOverview, repo: String? = null): List<String> =
        if (repo == null) branchLists[of.id] ?: of.branches else branchLists[branchKey(of.id, repo)].orEmpty()

    /** Reads the models an agent offers, when the computer can say. */
    fun loadModels(agent: String) {
        val engine = engine ?: return
        if (agent.isEmpty() || !availability(Feature.TASK_MODEL).isAvailable) return
        scope.launch { engine.requestModels(agent) }
    }

    /** The models an agent offers, as read; null before they are. */
    fun models(of: String): List<ModelOverview>? = modelLists[of]

    /** Browses the computer's folder [path] (its home folder when null) to add one as a project. */
    /**
     * The repositories the last task in [project] changed, the first one first (as the desktop remembers them): a
     * multi-repo project's tasks often change the same ones. Null when none was started there from this phone.
     */
    fun lastRepos(project: String): List<String>? {
        val id = current?.id ?: return null
        return prefs.getString("lastRepos/$id/$project", null)?.split('\n')?.filter { it.isNotEmpty() }
    }

    fun rememberRepos(project: String, repos: List<String>) {
        val id = current?.id ?: return
        if (repos.isNotEmpty()) prefs.edit { putString("lastRepos/$id/$project", repos.joinToString("\n")) }
    }

    fun browseFolders(path: String? = null) {
        val engine = engine ?: return
        if (!availability(Feature.PROJECT_SOURCES).isAvailable) return
        folderAsked = path
        if (path == null) folderListing = null
        val mine = ++browses
        val before = folderListing
        scope.launch {
            // Not had (the computer away, or no answer): said in place of the folders. Up from it is the folder it was
            // opened from when that was a step down; otherwise not known.
            val error = engine.requestFolders(path) ?: return@launch
            if (browses != mine || folderListing != before) return@launch
            val parent = before?.takeIf { from -> from.folders.any { it.path == path } }?.path
            folderListing = FolderListing(path ?: before?.path ?: "", parent, emptyList(), error.code)
        }
    }

    private var browses = 0

    /** A project's name as the lists show it: quick tasks' in the phone's language, a remote one's with its host. */
    fun label(project: ProjectOverview): String = when {
        !project.quick -> project.label
        // A host's quick tasks too: told apart by the host, as its other projects are.
        else -> project.host?.let { "${t("quick.project")} · $it" } ?: t("quick.project")
    }

    /** Throws `signInRequired` when the link's server wants this phone signed in first. */
    suspend fun pair(link: PairingLink) {
        val name = "${Build.MANUFACTURER.replaceFirstChar { it.uppercase() }} ${Build.MODEL}"
        val account = accountToPair(link.server)
        val computer = try {
            withContext(Dispatchers.IO) { pairing.connect(link, name, "android", System.currentTimeMillis(), account?.token) }
        } catch (e: AppError) {
            // The sign-in ended (signed out elsewhere, or too long unused).
            if (e == AppError.signInRequired) forgetAccount(link.server)
            throw e
        }
        if (account != null) adopted = adopted + computer.id
        computers = store.computers()
        // 重新配对同一台时也要换上新的密钥。
        engine?.stop()
        engine = null
        current = null
        select(computer)
        refreshPush()
    }

    suspend fun disconnect(computer: Computer) {
        if (computer.id == current?.id) engine?.stop()
        try {
            withContext(Dispatchers.IO) { pairing.disconnect(computer) }
        } catch (e: AppError) {
            problem = e
        }
        // The photos sent to it go with it.
        withContext(Dispatchers.IO) { imageStore(computer.id).delete() }
        computers = store.computers()
        if (computer.id == current?.id) {
            engine = null
            current = null
            select(computers.firstOrNull())
        }
        // Nor does what was typed for its tasks stay.
        drafts.keys.removeAll { it.first == computer.id }
    }

    // ---- 推送通知 ----

    /** 点了通知要打开的任务，界面看到就打开。 */
    var notificationTask by mutableStateOf<Long?>(null)

    /** 要推送令牌，交给每台电脑的服务器（启动、配好对、换了语言时）。 */
    fun refreshPush() {
        if (computers.isNotEmpty()) Push.token(::pushTokenChanged)
    }

    /** 拿到（或换了）推送令牌：上报给每台电脑的服务器。 */
    fun pushTokenChanged(token: String) {
        prefs.edit { putString("pushToken", token) }
        val locale = t.code
        for (computer in computers) {
            val secret = secrets.load(computer.id) ?: continue
            scope.launch(Dispatchers.IO) {
                runCatching { ServerApi(computer.server, http).registerPush(token, locale, secret.token) }
            }
        }
    }

    /** 收到推送：用那台电脑的密钥解开再显示；解不开时只说有任务更新了，不显示内容。 */
    fun showNotification(context: Context, envelope: PushEnvelope) {
        val computer = computers.firstOrNull { it.id == envelope.from }
        val notice = computer?.let { c ->
            secrets.load(c.id)?.let { secret ->
                runCatching { SecureChannel(secret.privateKeyBytes(), Base64.getDecoder().decode(c.desktopKey), secret.secretBytes()) }.getOrNull()
                    ?.let { envelope.open(it, c.deviceId) }
            }
        }
        if (notice == null) {
            val fallback = Notice(task = 0)
            Push.show(context, envelope.from, fallback, "Duolo", t("mobile.push.fallback"), t)
            return
        }
        val (title, body) = notice.display(t)
        Push.show(context, envelope.from, notice, title, body, t)
    }

    /** A notification tapped: switch to its computer and open its task. Duolo Bot's reminders open what waits for you too (a plan's opens that plan). */
    fun openNotification(computer: String, task: Long, plan: Long? = null) {
        computers.firstOrNull { it.id == computer }?.let(::select)
        if (task > 0 && task == overview?.bot) botIntent = BotIntent(pending = plan?.let { "plan-$it" } ?: BotIntent.ANY_PENDING)
        if (task > 0) notificationTask = task
    }

    /** Whether notifications reach this phone (the system's switch for the app); shown in the settings. */
    var notificationsOn by mutableStateOf(true)
        private set

    fun refreshNotificationStatus() {
        notificationsOn = NotificationManagerCompat.from(app).areNotificationsEnabled()
    }

    /** The notifications of the current computer that no longer say what's true: those of the task opened, and, by an
     *  overview the computer just sent ([fresh]; the one stored here may be older than them), those [Notice.isStale] says. */
    private fun clearNotifications(opened: Long? = null, fresh: Boolean = false) {
        val computer = current ?: return
        if (!ProcessLifecycleOwner.get().lifecycle.currentState.isAtLeast(androidx.lifecycle.Lifecycle.State.STARTED)) return
        val tasks = if (fresh) overview?.tasks.orEmpty().associateBy { it.id } else null
        Push.clear(app, computer.id, tasks, opened, overview?.noticeAt ?: 0)
    }

    // ---- 前后台 ----

    override fun onStart(owner: LifecycleOwner) {
        foreground = true
        warmVoice()
        checkForAppUpdate()
        sendErrorReports()
        scope.launch { refreshAccount() }
        background?.cancel()
        refreshNotificationStatus()
        // Notifications are withdrawn once the computer's overview comes (`reloadOverview(fresh = true)`).
        scope.launch {
            engine?.start()
            engine?.refresh()
        }
    }

    override fun onStop(owner: LifecycleOwner) {
        foreground = false
        warmVoice()
        // 留一点时间把刚发的送出去，再断开。
        background = scope.launch {
            delay(5_000)
            engine?.stop()
        }
    }

    // ---- 任务 ----

    /** [fresh]: the computer just sent it, newer than any notification it delivered before. */
    private fun reloadOverview(fresh: Boolean = false) {
        overview = current?.let { store.overview(it.id) }
        dropListedEchoes()
        if (overview?.voice?.disabled == true) voice.disable()
        warmVoice()
        // 调度 bot 置顶，不放进任务列表。
        val all = TaskRow.rows(overview?.tasks.orEmpty())
        rows = all.filter { it.id != overview?.bot }
        botRow = all.firstOrNull { it.id == overview?.bot }
        // 点了还没建好的 bot：电脑建好推过来了，打开它。
        if (openingBot) botRow?.let {
            openingBot = false
            notificationTask = it.id
        }
        // 选的项目没了就回到全部。
        project?.let { id -> if (overview?.projects?.none { it.id == id } == true) choose(null) }
        if (opened != null) reloadTask()
        if (fresh) clearNotifications(opened?.id, fresh = true)
    }

    /** What the computer lists as unread it shows itself: gone from there, it was read or taken back, and must not show
     *  again from here. */
    private fun dropListedEchoes() {
        val computer = current ?: return
        val tasks = overview?.tasks ?: return
        unreadCounted.keys.retainAll(tasks.map { it.id }.toSet())
        for (task in tasks) {
            if (task.unread.isEmpty() && task.id !in unreadCounted) continue
            val mine = echoes.filter { it.computer == computer.id && it.task == task.id }
            val listed = UnreadMessage.listed(mine.map { it.text }, task.unread, unreadCounted.getOrPut(task.id) { mutableSetOf() })
            val gone = listed.map { mine[it].id }.toSet()
            if (gone.isNotEmpty()) echoes = echoes.filterNot { it.id in gone }
        }
    }

    private fun reloadOutbox() {
        val before = outbox
        outbox = current?.let { store.outbox(it.id) }.orEmpty()
        // 送到了（不在发件箱里了，也不是失败后被用户取消的）：电脑把它记成对话推回来之前照样显示，免得一闪不见。
        val now = System.currentTimeMillis()
        val computer = current ?: return
        // 放进发件箱时对话到了第几条：电脑可能先把这句话推回来、再回"送到了"，到那时再记就晚了。
        for (item in outbox) {
            val command = item.command as? Command.SendMessage ?: continue
            if (item.id !in queuedAfter) queuedAfter[item.id] = store.lastSeq(computer.id, command.task)
        }
        val answered = before.filter { old -> old.state != OutboxItem.State.failed && outbox.none { it.id == old.id } }
        // How long the computer took to answer, from when it was queued: the time a phone waits on "sending".
        for (item in answered) Log.i(LOG, "command ${item.command.wireName} answered ${now - item.at}ms after it was queued")
        val delivered = answered.mapNotNull { item ->
            val command = item.command as? Command.SendMessage ?: return@mapNotNull null
            Echo(item.id, computer.id, command.task, command.text, queuedAfter.remove(item.id) ?: store.lastSeq(computer.id, command.task), now, command.images)
        }
        queuedAfter.keys.retainAll(outbox.map { it.id }.toSet())
        echoes = echoes.filter { now - it.at <= ECHO_MILLIS } + delivered
        dropListedEchoes()
        // A message or a new task that didn't go through stays where it was written, to retry. Anything else has no place on
        // screen: say why at the top when it just failed (the computer may be too old for it, `computerTooOld`), and let it go.
        for (item in outbox.filter { it.state == OutboxItem.State.failed }) {
            val newlyFailed = before.any { it.id == item.id && it.state != OutboxItem.State.failed }
            val failure = AppError(item.error ?: "internal")
            if (newlyFailed) recordDeliveryFailure(item.command, failure, queued = true)
            if (item.command is Command.SendMessage || item.command is Command.CreateTask) continue
            if (newlyFailed) problem = failure
            discard(item)
        }
    }

    /** Messages to this task that were delivered but aren't in the conversation yet: shown until they are (or
     *  [ECHO_MILLIS] has passed); an agent busy with a turn takes one only once the turn ends. */
    fun sent(task: Long, timeline: Timeline): List<Echo> {
        val now = System.currentTimeMillis()
        val mine = echoes.filter { echo -> echo.computer == current?.id && echo.task == task && now - echo.at <= ECHO_MILLIS }
        val arrived = arrived(mine, timeline)
        return mine.filter { it.id !in arrived }
    }

    /** The echoes (of one task) the conversation has, here or in an earlier conversation of Duolo Bot's: each to a
     *  message of its own, in the order they were sent, the first after it with its words and its images (when the
     *  computer gave them back) not taken by an earlier one. */
    private fun arrived(echoes: List<Echo>, timeline: Timeline): Set<String> {
        val said = (timeline.earlier + timeline.items).filterIsInstance<Timeline.Item.User>()
        val taken = mutableSetOf<Long>()
        val found = mutableSetOf<String>()
        for (echo in echoes) {
            val match = said.firstOrNull { message ->
                val images = timeline.images[message.seq].orEmpty().map { it.id }.toSet()
                message.seq !in taken && message.seq > echo.after && message.text.trim() == echo.text.trim() &&
                    (images.isEmpty() || images == echo.images.map { it.id }.toSet())
            } ?: continue
            taken += match.seq
            found += echo.id
        }
        return found
    }

    // ---- Images ----

    /** Whether images can go with a message to [task], or with a new task when null: the computer must know how. */
    fun takesImages(task: TaskOverview?): Boolean {
        val overview = overview ?: return false
        return if (task != null) overview.availability(Feature.IMAGES, task).isAvailable else Feature.IMAGES in overview.features
    }

    /** Keeps a picked or taken photo for a message; null (and says why) when it can't be read. */
    suspend fun addImage(uri: android.net.Uri, draft: Set<String> = emptySet()): MessageImage? {
        val images = images
        // Those of messages still waiting to go, and of the ones being written ([drafts] too), aren't taken out to make room.
        val waiting = outbox.flatMap { item -> item.command.images.map { it.id } }.toSet() + draft +
            drafts.values.flatMap { kept -> kept.images.map { it.id } }
        val image = withContext(Dispatchers.IO) { Photos.prepare(app, uri)?.let { (jpeg, w, h) -> images.add(jpeg, w, h, waiting) } }
        if (image == null) problem = AppError("imageUnreadable")
        return image
    }

    /** The file of an image this phone sent; null for one sent from the computer. */
    fun imageFile(image: MessageImage): java.io.File? = images.file(image)

    /** 首页正在看的项目；看全部时为空。 */
    val currentProject: ProjectOverview?
        get() = project?.let { id -> overview?.projects?.firstOrNull { it.id == id } }

    /** 新任务默认建在哪：正在看的项目，看全部时是最近有动静的任务所在的项目。 */
    val defaultProject: ProjectOverview?
        get() = currentProject
            ?: overview?.tasks?.maxByOrNull { it.updatedAt }?.let { project(it.project) }
            ?: projects.firstOrNull()

    /** 所有项目，和电脑侧边栏的顺序一样（电脑上排好了发过来）。 */
    val projects: List<ProjectOverview> get() = overview?.projects.orEmpty()

    fun project(id: String): ProjectOverview? = overview?.projects?.firstOrNull { it.id == id }

    /** 首页看哪个项目；为空时看全部。 */
    fun choose(project: String?) {
        this.project = project
        current?.let { prefs.edit { putString("scope.${it.id}", project) } }
    }

    /** 某个项目的任务；为空时是全部。 */
    fun rowsIn(project: String?): List<TaskRow> = if (project == null) rows else rows.filter { it.task.project == project }

    fun row(id: Long): TaskRow? = rows.firstOrNull { it.id == id } ?: botRow?.takeIf { it.id == id }

    /** The row of avatars under the home screen's title: the tasks at work (contract `crew`). */
    val crew: List<TaskRow>
        get() = TaskRow.crew(rows, System.currentTimeMillis())

    /**
     * 打开 Duolo Bot 时顺带要做的：输入框里先写好的话、要不要弹出键盘、打开哪件待你确认的事（[Pending.key]），
     * and what to say to it once it's there (said before the computer had made it).
     */
    data class BotIntent(val draft: String = "", val focus: Boolean = false, val pending: String? = null, val say: String = "") {
        companion object {
            /** Open what waits for you: the one item straight away, the list when there are several. */
            const val ANY_PENDING = ""
        }
    }

    /** 还没被对话页取走的 [BotIntent]。 */
    var botIntent by mutableStateOf<BotIntent?>(null)

    /** 打开 Duolo Bot，并且做 [intent] 里的事。 */
    fun openBot(intent: BotIntent) {
        botIntent = intent
        openBot()
    }

    /**
     * Say something to Duolo Bot; before the computer has made it, ask for it and say it once it's there. [edit] puts the
     * words in its input instead.
     */
    fun tellBot(text: String, edit: Boolean) {
        val bot = botRow
        when {
            edit -> openBot(BotIntent(draft = text, focus = true))
            // Said again while the computer is still making the bot: it's all said together, nothing is dropped.
            bot == null -> openBot(BotIntent(say = listOfNotNull(botIntent?.say, text).filter { it.isNotEmpty() }.joinToString("\n\n")))
            else -> submit(Command.SendMessage(bot.id, text)) { ok -> if (ok) notificationTask = bot.id }
        }
    }

    /** bot 的方案，按提出的先后；在对话里按时间插进去。 */
    val botPlans: List<PlanOverview>
        get() = overview?.plans.orEmpty()

    /** Every plan for the request history: the window's and those read for it. */
    val allBotPlans: List<PlanOverview>
        get() {
            val shown = botPlans.map { it.id }.toSet()
            return (botPlans + historyPlans.filter { it.id !in shown }).sortedBy { it.createdAt }
        }

    /** 你所有项目里的任务（不含 bot 自己），方案的进度按它们算。 */
    val botTasks: List<TaskOverview>
        get() = rows.map { it.task }

    /** 打开 Duolo Bot：电脑上还没有时让电脑建好，建好后自动打开。 */
    fun openBot() {
        botRow?.let {
            notificationTask = it.id
            return
        }
        openingBot = true
        submit(Command.OpenBot) { ok ->
            if (!ok) {
                openingBot = false
                // Not lost: what was to be said goes back to the input (BotStartScreen takes it).
                botIntent?.say?.takeIf { it.isNotEmpty() }?.let { botIntent = BotIntent(draft = it) }
            }
        }
    }

    /** What waits for you in Duolo Bot, the same rule as the computer's ([Pending]): the entry above its input. */
    val botPending: List<Pending>
        get() = Pending.of(botPlans, botTasks, overview?.botAsk).filter { item ->
            val at = handledAt[handledKey(item)] ?: return@filter true
            SystemClock.elapsedRealtime() - at > HANDLED_FOR_MS
        }

    /** Pending items handled here, kept out of the list until the computer's overview drops them, for at most a minute. */
    private var handledAt by mutableStateOf(mapOf<String, Long>())

    /** Handled here: the form goes back to the list straight away instead of waiting for the computer. */
    fun markHandled(item: Pending) {
        val now = SystemClock.elapsedRealtime()
        handledAt = handledAt.filterValues { now - it <= HANDLED_FOR_MS } + (handledKey(item) to now)
    }

    /** A task's next question is another item. */
    private fun handledKey(item: Pending) = if (item is Pending.Choice) "${item.key}-${item.task.prompt?.seq ?: 0}" else item.key

    /** A task to open on its review's page ([ReviewPage]), taken by its task screen once open. */
    var reviewIntent by mutableStateOf<Long?>(null)

    fun openReview(task: Long) {
        reviewIntent = task
        notificationTask = task
    }

    fun title(task: TaskOverview): String = when {
        task.id == overview?.bot -> t("bot.name")
        task.untitled -> t("task.untitled")
        else -> task.title
    }

    /** What a message or new task not answered yet says: sending, waiting for the computer, and the network slow past a
     *  while; waiting to be delivered while the computer is away ([OutboxItem.status]). */
    fun waiting(item: OutboxItem, now: Long = System.currentTimeMillis()): String =
        item.status(link == SyncEngine.Link.Connected(true), now).joinToString(" · ") { t(it) }

    fun agentName(kind: String): String =
        overview?.agents?.firstOrNull { it.kind == kind }?.name ?: kind.replaceFirstChar { it.uppercase() }

    fun open(id: Long) {
        live = null
        opened = OpenedTask(id, Timeline(), null)
        reloadTask()
        scope.launch { engine?.open(id) }
    }

    fun leave(id: Long) {
        if (opened?.id != id) return
        opened = null
        scope.launch { engine?.open(null) }
    }

    /** The open task's conversation didn't come ([EmptyConversation.WAIT_MS]). */
    fun conversationLate(id: Long) {
        Log.i(LOG, "conversation of task $id didn't come, link $link")
    }

    /** Asks for the open task's conversation again. */
    fun reloadConversation(id: Long) {
        if (opened?.id != id) return
        Log.i(LOG, "conversation of task $id asked for again")
        scope.launch { engine?.open(id) }
    }

    /** Reads only the events stored since the last time, and changes [opened] only when something in it did: a new overview
     *  that leaves the conversation alone doesn't redraw it (docs/design/realtime-sync.md, D1). */
    private fun reloadTask() {
        val computer = current ?: return
        val id = opened?.id ?: return
        val timeline = live?.takeIf { (on, it) -> on == computer.id && it.task == id }?.second
            ?: LiveTimeline(id).also { live = computer.id to it }
        val earlier = row(id)?.task?.review?.earlier.orEmpty()
        scope.launch {
            val review = withContext(Dispatchers.IO) {
                timeline.refresh(store, computer.id)
                store.review(computer.id, id)
            }
            val rounds = withContext(Dispatchers.IO) { earlier.mapNotNull { round -> store.reviewRound(computer.id, id, round)?.let { round to it } }.toMap() }
            val before = opened?.takeIf { it.id == id } ?: return@launch
            val next = before.copy(timeline = timeline.timeline, review = review, rounds = rounds, unavailable = before.unavailable - rounds.keys, stored = timeline.last)
            if (next.stored > 0 && before.stored == 0L) Log.i(LOG, "conversation of task $id read up to ${next.stored}: ${next.timeline.items.size} items")
            if (next != before) opened = next
            // In the conversation now: no longer shown on its own.
            val arrived = arrived(echoes.filter { it.computer == computer.id && it.task == id }, next.timeline)
            if (arrived.isNotEmpty()) echoes = echoes.filterNot { it.id in arrived }
        }
        clearNotifications(id)
    }

    // ---- Review ----

    /** Whether the computer (and the host the task is on) can do [feature]. */
    fun availability(feature: String, task: TaskOverview? = null): Availability =
        overview?.availability(feature, task) ?: Availability.ComputerTooOld

    /** Reviews the task, or reviews it again: with [reviewer] and what it should look at ([focus]) where the computer can; an
     *  older one reviews with the task's own reviewer. */
    fun review(task: TaskOverview, reviewer: String, focus: String, done: (Boolean) -> Unit = {}) {
        if (!availability(Feature.REVIEW_WITH, task).isAvailable) {
            // An older computer: the reviewer is set first, as on its own screen; it can't take a focus.
            if (reviewer == task.reviewer.kind) return submit(Command.StartReview(task.id), done)
            return submit(Command.SetReviewer(task.id, reviewer)) { ok -> if (ok) submit(Command.StartReview(task.id), done) else done(false) }
        }
        submit(Command.ReviewWith(task.id, reviewer, focus.trim().ifEmpty { null }), done)
    }

    /** Stops the review running now (a stop that arrives late doesn't stop the next one). */
    fun cancelReview(task: TaskOverview) {
        val run = task.reviewRun ?: return
        submit(Command.CancelReview(task.id, run))
    }

    fun reviewOutput(task: TaskOverview, review: ReviewOverview): String? =
        opened?.takeIf { it.id == task.id }?.review?.takeIf { it.finishedAt == review.finishedAt }?.output

    /** Sends the writer the open findings of [review] (only [items] when given), or the whole review when it has none; with
     *  a [fixer], that agent takes the task over to fix them. The computer words it; an older one gets the words from
     *  here, and only while it is online: a message waiting offline could reach the writer after the next round, with
     *  findings it no longer has. */
    fun sendFindings(task: TaskOverview, review: ReviewOverview, items: List<Int>?, fixer: String? = null) {
        if (availability(Feature.SEND_FINDINGS, task).isAvailable) return submit(Command.SendFindings(task.id, review.round, items, fixer))
        if (!computerOnline) {
            problem = AppError.computerOffline
            return
        }
        val reviewer = review.reviewer?.let { kind -> overview?.agents?.firstOrNull { it.kind == kind }?.name } ?: task.reviewer.name
        val text = if (review.findings.isEmpty()) {
            val output = reviewOutput(task, review) ?: return
            t("review.handoff", "agent" to reviewer) + "\n\n" + output
        } else {
            val lines = review.findings.filter { it.toSend && items?.contains(it.id) != false }
                .map { f -> "${f.id}. [${f.severity}] ${f.location?.let { "$it — " } ?: ""}${f.text}" }
            t("review.handoffItems", "agent" to reviewer) + "\n\n" + lines.joinToString("\n")
        }
        submit(Command.SendMessage(task.id, text))
    }

    /** Decides on a finding the writer declined (`accepted` or `must_fix`), as the user sees it now; an older computer
     *  (or host) only takes the decision itself. */
    fun decideFinding(task: TaskOverview, review: ReviewOverview, finding: FindingOverview, decision: String) {
        if (availability(Feature.DECIDE_SEEN, task).isAvailable) {
            submit(Command.DecideFindingSeen(task.id, finding.id, decision, review.round, finding.revision))
        } else {
            submit(Command.DecideFinding(task.id, finding.id, decision))
        }
    }

    /** The review of [task] was looked at and closed: its findings waiting for a decision leave Duolo Bot's list until they
     *  change. The computer keeps it, for every device; nothing is said on one that can't, or while it is away. */
    fun lookedAt(task: Long) {
        val overview = row(task)?.task ?: return
        val review = overview.review ?: return
        if (!availability(Feature.FINDINGS_LOOKED, overview).isAvailable || !computerOnline) return
        val items = review.findings.filter { it.awaitsYou && !it.looked }.map { FindingRevision(it.id, it.revision) }
        if (items.isEmpty()) return
        submit(Command.FindingsLooked(task, review.round, items)) { ok -> if (ok) markHandled(Pending.Review(overview)) }
    }

    /** Asks the computer for an earlier round of the open task's review; it shows up in [OpenedTask.rounds]. Not had in
     *  time, it is offered to ask again, as when the host it is on couldn't be reached. */
    fun fetchRound(task: Long, round: Int) {
        val engine = engine ?: return
        opened?.takeIf { it.id == task }?.let { opened = it.copy(unavailable = it.unavailable - round) }
        scope.launch {
            engine.requestReviewRound(task, round) ?: return@launch
            if (this@AppModel.engine !== engine) return@launch
            opened?.takeIf { it.id == task && round !in it.rounds }?.let { opened = it.copy(unavailable = it.unavailable + round) }
        }
    }

    // ---- Handoff ----

    /** A fork from the open task made this task: open it (back returns to the first). */
    var forkedTask by mutableStateOf<Long?>(null)

    /** Hands [task] to agent [to] ([Command.Handoff]). A relay says which writer and status the user saw, so a late one
     *  doesn't stop a turn the user never saw (`taskChanged`). */
    fun handoff(task: TaskOverview, to: String, mode: HandoffMode, request: String, done: (Boolean) -> Unit = {}) {
        val seen = if (mode == HandoffMode.RELAY) HandoffSeen(task) else null
        submit(Command.Handoff(task.id, to, mode, request.trim(), seen), done)
    }

    // ---- Delivering ----

    /** How merging from the phone went. */
    sealed interface MergeOutcome {
        data object Merged : MergeOutcome

        /** The base moved on: merging needs a merge commit, asked for with the error's `base`. */
        data class NeedsMergeCommit(val error: AppError) : MergeOutcome

        data object Failed : MergeOutcome
    }

    /** Why the task's changes can't be put in a pull request or merged from here now, null when they can: the computer
     *  must know how, and the task needs a branch with changes. */
    fun deliverUnavailable(task: TaskOverview): String? = availability(Feature.DELIVER, task).explanation(t)
        ?: if (task.inPlace) t("mobile.changes.inPlace") else if ((task.diff?.files ?: 0) == 0) t("mobile.deliver.nothing") else null

    /** Commits, pushes the task's branch and opens a pull request ([Command.CreatePr]); [done] gets its address, null
     *  when it couldn't (the problem says why). */
    fun createPr(task: TaskOverview, draft: Boolean, done: (String?) -> Unit) {
        val engine = engine ?: return done(null).also { problem = AppError.unauthorized }
        Log.i(LOG, "command create_pr sent")
        scope.launch {
            val url = try {
                engine.submit(Command.CreatePr(task.id, draft)).url.orEmpty().also { delivered(task) }
            } catch (e: AppError) {
                recordDeliveryFailure(Command.CreatePr(task.id, draft), e)
                problem = e
                null
            }
            done(url)
        }
    }

    /** Commits and merges the task's branch into its base ([Command.MergeTask]). */
    fun mergeTask(task: TaskOverview, mergeCommit: Boolean, push: Boolean, done: (MergeOutcome) -> Unit) {
        val engine = engine ?: return done(MergeOutcome.Failed).also { problem = AppError.unauthorized }
        Log.i(LOG, "command merge_task sent")
        scope.launch {
            val outcome = try {
                engine.submit(Command.MergeTask(task.id, mergeCommit, push))
                delivered(task)
                MergeOutcome.Merged
            } catch (e: AppError) {
                recordDeliveryFailure(Command.MergeTask(task.id, mergeCommit, push), e)
                if (e.code == "mergeNotFastForward") {
                    MergeOutcome.NeedsMergeCommit(e)
                } else {
                    problem = e
                    MergeOutcome.Failed
                }
            }
            done(outcome)
        }
    }

    /** The task's changes as they were when the next-step line was closed, or when they were delivered from here: it
     *  stays away until they change ([io.duolo.app.core.NextStep]). */
    private val nextStepClosed = mutableStateMapOf<Long, DiffOverview?>()
    private val deliveredChanges = mutableStateMapOf<Long, DiffOverview?>()

    fun closeNextStep(task: TaskOverview) {
        nextStepClosed[task.id] = task.diff
    }

    private fun delivered(task: TaskOverview) {
        deliveredChanges[task.id] = task.diff
    }

    fun nextStepDismissed(task: TaskOverview): Boolean =
        task.diff != null && (nextStepClosed[task.id] == task.diff || deliveredChanges[task.id] == task.diff)

    /** Closed by the user, not delivered: the apps button keeps a dot for what waits in its panel. */
    fun nextStepWaiting(task: TaskOverview): Boolean = task.diff != null && nextStepClosed[task.id] == task.diff &&
        deliveredChanges[task.id] != task.diff && deliverUnavailable(task) == null

    // ---- Accounts ----

    /** An account just switched to, to undo: the agent, the account chosen before, and the new one's name. */
    data class AccountSwitch(val version: String, val selected: String, val agent: String, val previous: String, val name: String)

    var accountSwitch by mutableStateOf<AccountSwitch?>(null)

    /** A switch (or its undo) is on its way: they go one at a time, each after the computer said the last was done. */
    var choosingAccount by mutableStateOf(false)
        private set

    /** What refreshing the accounts' usage is doing or did, said on the accounts page. */
    sealed interface AccountsRefresh {
        /** Asked at [since] as [request]: every account's provider is being asked again. */
        data class Checking(val since: Long, val request: String) : AccountsRefresh

        /** All answered at [at]; [failed] of them couldn't be checked. */
        data class Done(val at: Long, val failed: Int) : AccountsRefresh

        /** No answer for all of them in time. */
        data object TimedOut : AccountsRefresh

        /** A usage limit was reset. */
        data object Reset : AccountsRefresh
    }

    /** Asks every account's provider now (pull to refresh); [accountsRefresh] says how it went, 20 s at most. */
    fun refreshAccounts() {
        if (engine == null || !availability(Feature.ACCOUNTS).isAvailable) return
        val asked = AccountsRefresh.Checking(System.currentTimeMillis(), java.util.UUID.randomUUID().toString())
        accountsRefresh = asked
        val first = loadAccounts(force = true, request = asked.request) ?: return
        scope.launch {
            // Both answers within the same 20 s; not even the first (the computer away, or silent): no use waiting for
            // the checked one.
            val failed = withTimeoutOrNull(20_000) { first.await() != null }
            if (failed == false) delay((asked.since + 20_000 - System.currentTimeMillis()).coerceAtLeast(0))
            first.cancel()
            if (accountsRefresh == asked) accountsRefresh = AccountsRefresh.TimedOut
        }
    }

    /**
     * Refreshing is done with the computer's checked answer to its request ([next]), whatever came before: an answer from
     * what it knew at once may still have an old problem. A computer that doesn't name answers: once each account it reads
     * usage of was checked since it was asked, or said why not.
     */
    private fun settleAccountsRefresh(next: AccountsOverview) {
        val checking = accountsRefresh as? AccountsRefresh.Checking ?: return
        if (next.request != null) {
            if (next.request != checking.request || !next.checked) return
            val rows = next.agents.filter { it.usage }.flatMap { it.accounts }
            accountsRefresh = AccountsRefresh.Done(System.currentTimeMillis(), rows.count { it.signedIn == false || it.problem != null })
            return
        }
        val rows = accounts?.agents.orEmpty().filter { it.usage }.flatMap { it.accounts }
        val failed = rows.count { it.signedIn == false || it.problem != null }
        val checked = rows.all { (it.checkedAt ?: 0) >= checking.since - 1000 || it.signedIn == false || it.problem != null }
        if (checked) accountsRefresh = AccountsRefresh.Done(System.currentTimeMillis(), failed)
    }

    /** Spends one of the account's usage-limit resets; nothing to reset and none left are said as problems. */
    fun resetUsageLimit(agent: String, account: AccountOverview) {
        val computer = current?.id
        submit(Command.ResetUsageLimit(agent, account.id)) { ok ->
            if (!ok || current?.id != computer) return@submit
            accountsRefresh = AccountsRefresh.Reset
            loadAccounts(force = true)
        }
    }

    /** Asks the computer for its accounts (they come twice: at once, then once checked). [force] asks the providers again. */
    /** Asks the computer for the files [task] changed. What was read before stays shown while the new list comes. */
    fun loadChanges(task: Long) {
        val engine = engine ?: return
        if (changes[task] !is Loaded.Ready) changes = changes + (task to Loaded.Loading)
        scope.launch {
            val error = engine.requestChanges(task) ?: return@launch
            // Another computer chosen meanwhile: its task of that number isn't this one.
            if (this@AppModel.engine === engine && changes[task] == Loaded.Loading) changes = changes + (task to Loaded.Failed(error.code))
        }
    }

    /** Asks for a file's diff, unless it's here already (or on its way) for the same `to`. */
    fun loadDiff(task: Long, changes: ChangesOverview, file: FileChangeOverview) {
        val key = DiffKey(task, file.path, changes.to)
        val engine = engine ?: return
        if (diffs[key] is Loaded.Ready || diffs[key] == Loaded.Loading) return
        diffs = diffs + (key to Loaded.Loading)
        scope.launch {
            val error = engine.requestFileDiff(task, changes.from, changes.to, file.path, file.oldPath) ?: return@launch
            if (this@AppModel.engine === engine && diffs[key] == Loaded.Loading) diffs = diffs + (key to Loaded.Failed(error.code))
        }
    }

    fun diff(task: Long, changes: ChangesOverview, file: FileChangeOverview): Loaded<FileDiffOverview>? = diffs[DiffKey(task, file.path, changes.to)]

    /** The computer can say how many tokens its agents used (its token usage plugin is on): the token tab is there. */
    val tokenUsageOn: Boolean get() = overview?.features?.contains(Feature.TOKEN_USAGE) == true

    /**
     * Asks the computer for the tokens used in the last [days] days (1: the last 24 hours, by the hour). Waits for the
     * answer until the computer couldn't give one (it was away, or its plugin turned off: none comes), as on iOS.
     */
    fun loadTokenUsage(days: Int) {
        val engine = engine ?: return
        if (!tokenUsageOn) return
        tokenLoading = tokenLoading + days
        tokenFailed = tokenFailed - days
        tokenWaits.remove(days)?.cancel()
        tokenWaits[days] = scope.launch {
            val error = engine.requestTokenUsage(days, java.util.UUID.randomUUID().toString()) ?: return@launch
            if (this@AppModel.engine !== engine) return@launch
            tokenLoading = tokenLoading - days
            tokenFailed = tokenFailed + (days to error.code)
        }
    }

    /** Its first answer's wait: null once it came, else why it didn't. */
    fun loadAccounts(force: Boolean = false, request: String? = null): Deferred<AppError?>? {
        val engine = engine ?: return null
        if (!availability(Feature.ACCOUNTS).isAvailable) return null
        // Every request is named: an answer without a name is from a computer too old to give it back.
        val named = request ?: java.util.UUID.randomUUID().toString()
        return scope.async { engine.requestAccounts(force, named) }
    }

    suspend fun checkedAccounts(): AccountsOverview {
        val source = engine ?: throw AppError.unauthorized
        val reply = source.checkedAccounts()
        if (source !== engine) throw AppError.unauthorized
        return reply
    }

    /** The name an account goes by, like the desktop: the one the user gave it, its email, or by where it came from
     *  ([index] in the agent's list, for a computer that doesn't number them). */
    fun accountName(account: AccountOverview, index: Int): String = when {
        account.name.isNotEmpty() -> account.name
        account.email.isNotEmpty() -> account.email
        account.source == "default" -> t("account.default")
        else -> t("account.unnamed", "n" to (account.number ?: index))
    }

    /** Agents of [agent] started from now on use [account]; the switch can be undone for a while. A decision: shown once the
     *  computer has made it. */
    fun chooseAccount(agent: String, account: AccountOverview) {
        if (choosingAccount) return
        val list = accounts?.agents?.firstOrNull { it.agent.kind == agent }?.accounts ?: return
        val previous = list.firstOrNull { it.chosen }?.id ?: ""
        choosingAccount = true
        val version = java.util.UUID.randomUUID().toString()
        submit(Command.ChangeAccount(agent, account.id, previous, version)) { ok ->
            choosingAccount = false
            if (!ok) return@submit
            markChosen(agent, account.id)
            accountSwitch = AccountSwitch(version, account.id, agent, previous, accountName(account, list.indexOfFirst { it.id == account.id }.coerceAtLeast(0)))
        }
    }

    fun undoAccountSwitch() {
        if (choosingAccount) return
        val last = accountSwitch ?: return
        accountSwitch = null
        choosingAccount = true
        submit(Command.ChangeAccount(last.agent, last.previous, last.selected, java.util.UUID.randomUUID().toString(), last.version)) { ok ->
            choosingAccount = false
            if (ok) markChosen(last.agent, last.previous)
        }
    }

    fun setAutoSwitch(on: Boolean) {
        submit(Command.SetAutoSwitchAccount(on)) { ok -> if (ok) accounts = accounts?.copy(autoSwitch = on) }
    }

    /** Shows the choice the computer made before its next list of accounts says so. */
    private fun markChosen(agent: String, id: String) {
        accounts = accounts?.let { all ->
            all.copy(agents = all.agents.map { a ->
                if (a.agent.kind != agent) a else a.copy(accounts = a.accounts.map { it.copy(chosen = it.id == id) })
            })
        }
    }

    suspend fun refresh() {
        engine?.refresh()
        delay(600)
    }

    private fun recordDeliveryFailure(command: Command, error: AppError, queued: Boolean = false) {
        if (!errorReportsOn || !errorReportsAgreed || !errorReportsPossible) return
        val state = link
        scope.launch(Dispatchers.IO) {
            val record = ErrorReport.delivery(command, error, state, BuildConfig.VERSION_NAME,
                android.os.Build.VERSION.RELEASE, android.os.Build.SUPPORTED_ABIS.firstOrNull() ?: "unknown", queued) ?: return@launch
            reports.add(record, Crashes.day())
        }
    }

    /** 让电脑做一件事，出错时告诉用户。`done` 的参数是有没有成功交出去。 */
    fun submit(command: Command, done: (Boolean) -> Unit = {}) {
        val engine = engine
        if (engine == null) {
            problem = AppError.unauthorized
            done(false)
            return
        }
        val name = command.wireName
        Log.i(LOG, "command $name sent")
        val started = System.currentTimeMillis()
        scope.launch {
            val ok = try {
                engine.submit(command)
                Log.i(LOG, "command $name ok in ${System.currentTimeMillis() - started}ms")
                true
            } catch (e: AppError) {
                recordDeliveryFailure(command, e)
                Log.w(LOG, "command $name failed: ${e.code}")
                problem = e
                false
            }
            done(ok)
        }
    }

    fun retry(item: OutboxItem) {
        scope.launch {
            try {
                engine?.retry(item.id)
            } catch (e: AppError) {
                problem = e
            }
        }
    }

    fun discard(item: OutboxItem) {
        scope.launch { engine?.discard(item.id) }
    }

    /** 给这个任务的、还没送到或没成功的。 */
    fun pending(task: Long): List<OutboxItem> = outbox.filter { it.command.task == task }

    val computerOnline: Boolean get() = link == SyncEngine.Link.Connected(true)

    fun voiceButton(shown: Boolean) {
        voiceButtons += if (shown) 1 else -1
        warmVoice()
    }

    /**
     * Keeps a voice connection ready while a microphone button is on screen and the app is in front, so speaking
     * doesn't wait for a new connection, which mobile networks sometimes refuse for a while ([VoiceWarmer]).
     */
    private fun warmVoice() {
        val wanted = current?.id?.takeIf { foreground && voiceButtons > 0 && overview?.voice?.disabled != true }
        if (wanted == voiceWarmFor) return
        voiceWarmFor = wanted
        val route = if (wanted != null) voiceRoute() else null
        if (route != null) voiceWarmer.keep(route.first, route.second) else voiceWarmer.release()
    }

    /** 语音识别用当前电脑配对的服务器和登录凭据；没配对时为空。 */
    fun voiceRoute(): Pair<String, String>? {
        val computer = current ?: return null
        val secret = runCatching { secrets.load(computer.id) }.getOrNull() ?: return null
        return computer.server to secret.token
    }

    /** 给识别服务的提示：打开着的任务的文件名、代码名字和最近的对话；没打开任务时只有项目名。 */
    fun voiceHints(): VoiceHints {
        val computer = current
        val task = opened?.id?.let { id -> rows.firstOrNull { it.id == id }?.task }
        val voice = overview?.voice ?: VoiceOverview()
        if (computer == null || task == null) return VoiceHints.of(defaultProject?.name, null, null, emptyList(), voice)
        val events = runCatching { store.events(computer.id, task.id) }.getOrDefault(emptyList())
        val name = overview?.projects?.firstOrNull { it.id == task.project }?.name ?: defaultProject?.name
        return VoiceHints.of(name, task.title.takeUnless { task.untitled }, task.branch, events, voice)
    }

    /** 经电脑请求它本机的网页（[LocalhostScreen] 的网页视图用，在后台线程上调用）。 */
    suspend fun loadLocalhost(
        target: io.duolo.app.core.LocalhostTarget,
        method: String,
        headers: List<Pair<String, String>>,
        followRedirects: Boolean,
    ): io.duolo.app.core.LocalhostResponse {
        val engine = engine ?: throw AppError.computerOffline
        return engine.load(target, method, headers, followRedirects = followRedirects)
    }

    /** Mirrors [task]'s terminal ([TerminalScreen]); null while there is no connection to the computer. */
    suspend fun openTerminal(task: Long): io.duolo.app.core.TerminalSession? = engine?.openTerminal(task)

    // ---- Duolo account (docs/design/mobile-sign-in.md) ----
    //
    // A server may want phones signed in before they pair. The phone keeps one account a server; each computer still has
    // its own token, as before.

    /** The server of the computer shown, or with none the app's own. */
    val homeServer: String get() = current?.server ?: BuildConfig.PUBLIC_URL

    /** The server this phone must sign in to before going on: the home server, when it wants phones signed in and this
     *  one isn't. */
    val signInServer: String? get() = homeServer.takeIf { signIns[it] == null && signInOptions[it]?.required == true }

    /** The account on the home server, for Settings. */
    val homeAccount: Account? get() = signIns[homeServer]

    /** The ways to sign in to [server], as it last said (email until it has). Apple signs in on iPhones only. */
    fun signInMethods(server: String): List<String> = (signInOptions[server]?.methods ?: listOf("email")) - "apple"

    /** Computers already in this phone's account on their server: paired while signed in, or taken in since. */
    private var adopted: Set<String>
        get() = prefs.getStringSet("adoptedComputers", emptySet()).orEmpty()
        set(value) = prefs.edit { putStringSet("adoptedComputers", value) }

    private fun loadAccounts() {
        signInOptions = runCatching {
            WireJson.decodeFromString<Map<String, SignInOptions>>(prefs.getString("signInOptions", null) ?: "{}")
        }.getOrDefault(emptyMap())
        signIns = (computers.map { it.server } + BuildConfig.PUBLIC_URL).toSet()
            .mapNotNull { server -> accountStore.load(server)?.let { server to it } }.toMap()
        // Nothing to go by until the server answers (`refreshAccount`, when the app comes to the front).
        checkingSignIn = signInOptions[homeServer] == null
    }

    /** Asks the home server what it wants of phones, and whether this phone's sign-in there still holds; takes computers
     *  paired before signing in into the account. Each time the app comes to the front. */
    private suspend fun refreshAccount() {
        val server = homeServer
        val api = ServerApi(server, http)
        try {
            runCatching { api.signInOptions() }.getOrNull()?.let { remember(it, server) }
            val account = signIns[server] ?: return
            try {
                keep(account.copy(email = api.accountEmail(account.token)))
                adoptComputers(signIns[server] ?: return)
            } catch (e: AppError) {
                if (e == AppError.unauthorized) forgetAccount(server)
                // Offline: asked again next time.
            }
        } finally {
            checkingSignIn = false
        }
    }

    private fun remember(options: SignInOptions, server: String) {
        if (signInOptions[server] == options) return
        signInOptions = signInOptions + (server to options)
        prefs.edit { putString("signInOptions", WireJson.encodeToString(signInOptions)) }
    }

    /** The account to pair on [server] with; null where the server doesn't want one. Throws `signInRequired` when it does
     *  and this phone isn't signed in there. */
    private suspend fun accountToPair(server: String): Account? {
        (signIns[server] ?: withContext(Dispatchers.IO) { accountStore.load(server) })?.let {
            signIns = signIns + (server to it)
            return it
        }
        val options = ServerApi(server, http).signInOptions()
        remember(options, server)
        if (options.required) throw AppError.signInRequired
        return null
    }

    suspend fun sendCode(email: String, server: String) = ServerApi(server, http).sendCode(email, t.code)

    suspend fun signIn(email: String, code: String, server: String) {
        val token = ServerApi(server, http).signIn(email, code)
        signedIn(Account(server, token, email))
    }

    /** Where the browser starts signing in with [provider]; the verifier waits for the link back ([browserSignedIn]),
     *  kept in case the app is closed meanwhile. */
    fun startBrowserSignIn(provider: String, server: String): String {
        val verifier = BrowserSignIn.verifier()
        prefs.edit {
            putString("signIn.server", server)
            putString("signIn.verifier", verifier)
        }
        browserSignInFailure = null
        return BrowserSignIn.start(server, provider, BrowserSignIn.challenge(verifier))
    }

    /** The browser came back (`duolo://signed-in…`). */
    fun browserSignedIn(link: String) {
        val callback = BrowserSignIn.callback(link) ?: return
        val server = prefs.getString("signIn.server", null)
        val verifier = prefs.getString("signIn.verifier", null)
        prefs.edit {
            remove("signIn.server")
            remove("signIn.verifier")
        }
        if (server == null || verifier == null) return
        scope.launch {
            browserSigningIn = true
            try {
                when (callback) {
                    is BrowserSignIn.Callback.Failed -> throw AppError(callback.code)
                    is BrowserSignIn.Callback.SignedIn -> {
                        val api = ServerApi(server, http)
                        val token = api.exchange(callback.flow, verifier)
                        signedIn(Account(server, token, api.accountEmail(token)))
                    }
                }
            } catch (e: AppError) {
                browserSignInFailure = e
            }
            browserSigningIn = false
        }
    }

    private suspend fun signedIn(account: Account) {
        if (ErrorReport.isOfficial(account.server)) agreeToErrorReports()
        keep(account)
        adoptComputers(account)
    }

    private fun keep(account: Account) {
        if (signIns[account.server] == account) return
        signIns = signIns + (account.server to account)
        try {
            accountStore.save(account)
        } catch (_: Exception) {
            // Signed in for now; next launch asks again.
            problem = AppError.storage
        }
    }

    private fun forgetAccount(server: String) {
        signIns = signIns - server
        accountStore.remove(server)
    }

    /** Computers paired before signing in join the account, once each. */
    private suspend fun adoptComputers(account: Account) {
        val api = ServerApi(account.server, http)
        for (computer in computers.filter { it.server == account.server && it.id !in adopted }) {
            val token = secrets.load(computer.id)?.token ?: continue
            try {
                api.adopt(token, account.token)
                adopted = adopted + computer.id
            } catch (e: AppError) {
                // In another account, it goes on working as it is; offline or busy, tried again next time.
                if (e.code == "pairingOtherAccount") adopted = adopted + computer.id
            }
        }
    }

    /** Signs out of the home server's account. The computers on that server are the account's: this phone disconnects
     *  from them too. */
    suspend fun signOut() {
        val account = homeAccount ?: return
        computers.filter { it.server == account.server }.forEach { disconnect(it) }
        runCatching { ServerApi(account.server, http).signOut(account.token) }
        forgetAccount(account.server)
    }

    /** Deletes the home server's account, and with it every phone's and computer's place in it. */
    suspend fun deleteAccount() {
        val account = homeAccount ?: return
        ServerApi(account.server, http).deleteAccount(account.token)
        computers.filter { it.server == account.server }.forEach { disconnect(it) }
        forgetAccount(account.server)
    }

    /** 错误给用户看的说明。 */
    fun message(problem: AppError): String = when (problem.code) {
        "voicePermission" -> t("mobile.voice.permission")
        else -> t.error(problem)
    }

    /** 扫到、粘贴的内容，或者点开的链接。 */
    fun handlePairing(text: String) {
        val link = PairingLink.parse(text)
        if (link != null) {
            pendingPairing = link
        } else {
            problem = if (AppUpdate.isInstallLink(text)) AppError.installCode else AppError.badPairingLink
        }
    }

    // ---- Updates (`appUpdate` in mobile/contract/behavior.json) ----

    /** A newer .apk to offer in Settings, dismissed or not; never for an install from Google Play. */
    val appUpdate: AppUpdate.Offer?
        get() = latestApps?.let { AppUpdate.offer("android", fromPlay, BuildConfig.VERSION_NAME, it, null) }

    /** A newer .apk to remind of over the tab bar: not one whose reminder was closed. */
    val appUpdateReminder: AppUpdate.Offer?
        get() = latestApps?.let { AppUpdate.offer("android", fromPlay, BuildConfig.VERSION_NAME, it, dismissedAppUpdate) }

    /** Asks the home server for the newest apps when it is time to (not for an install from Google Play). */
    private fun checkForAppUpdate() {
        if (fromPlay || appUpdateCheck?.isActive == true) return
        val now = System.currentTimeMillis()
        val asked = prefs.getLong("appUpdate.askedAt", -1).takeIf { it >= 0 }
        if (!AppUpdate.isDue(asked, prefs.getBoolean("appUpdate.answered", false), now)) return
        val server = homeServer
        appUpdateCheck = scope.launch {
            val answer = runCatching { ServerApi(server, http).latestApps() }
            prefs.edit {
                putLong("appUpdate.askedAt", now)
                putBoolean("appUpdate.answered", answer.isSuccess)
            }
            // A server without the route answered with nothing: keep what an earlier answer said.
            val latest = answer.getOrNull() ?: return@launch
            latestApps = latest
            prefs.edit { putString("appUpdate.latest", WireJson.encodeToString(AppUpdate.Latest.serializer(), latest)) }
        }
    }

    /** Opens the .apk in the browser, which downloads it; opening the file installs it over this one. */
    fun openAppUpdate(offer: AppUpdate.Offer) {
        runCatching {
            app.startActivity(Intent(Intent.ACTION_VIEW, Uri.parse(offer.url)).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
        }.onFailure { problem = AppError("cantOpenUrl") }
    }

    /** Closes the reminder for this version; Settings still offers it. */
    fun dismissAppUpdate(offer: AppUpdate.Offer) {
        dismissedAppUpdate = offer.version
        prefs.edit { putString("appUpdate.dismissed", offer.version) }
    }

    // ---- Error reports (docs/error-reporting.md) ----

    var errorReportsOn by mutableStateOf(prefs.getBoolean("errorReports", true))
        private set

    /** Nothing is sent before: the user agrees by signing in, where it says so (`SignInAgreement`), or by turning it on
     *  in Settings. Kept under the name of 0.2.53, where they agreed by answering a notice. */
    var errorReportsAgreed by mutableStateOf(prefs.getBoolean("errorReportsTold", false))
        private set

    /** Whether reports go anywhere: not with a server of the user's own. */
    val errorReportsPossible: Boolean get() = ErrorReport.isOfficial(homeServer)

    /** Either way what waited is forgotten: what happened while it was off is not sent once it is on again. */
    fun setErrorReports(on: Boolean) {
        errorReportsOn = on
        prefs.edit { putBoolean("errorReports", on) }
        agreeToErrorReports()
        scope.launch(Dispatchers.IO) { reports.clear() }
    }

    /** Whether they are sent once agreed to is [errorReportsOn]: turned off before, they stay off. */
    private fun agreeToErrorReports() {
        errorReportsAgreed = true
        prefs.edit { putBoolean("errorReportsTold", true) }
    }

    suspend fun sentErrorReports(): List<ErrorReport> = withContext(Dispatchers.IO) { reports.sent }

    /** When the app comes to the front. */
    private fun sendErrorReports() {
        val server = homeServer
        val send = !BuildConfig.DEBUG && errorReportsOn && errorReportsAgreed && errorReportsPossible
        scope.launch(Dispatchers.IO) {
            Crashes.collect(app, reports)
            if (send) reports.send(Crashes.day()) { ServerApi(server, http).sendReports(it) }
        }
    }
}

/** Something asked of the computer: on its way, here, or the error code saying why it couldn't be had. */
sealed interface Loaded<out T> {
    data object Loading : Loaded<Nothing>
    data class Ready<T>(val value: T) : Loaded<T>
    data class Failed(val code: String) : Loaded<Nothing>
}

/** A file's diff, by the task, the file and what it's counted to ([ChangesOverview.to]). */
data class DiffKey(val task: Long, val path: String, val to: String)

/** How long to wait for an answer before saying the computer didn't give one (ms). */

/** The tag of what the app did with the computer in logcat: commands by name and their results, and the connection's state; never what was said. */
private const val LOG = "Duolo"

private const val HANDLED_FOR_MS = 60_000L
