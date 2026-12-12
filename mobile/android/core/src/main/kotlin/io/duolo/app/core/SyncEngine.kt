package io.duolo.app.core

import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancelAndJoin
import kotlinx.coroutines.channels.BufferOverflow
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableSharedFlow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.SharedFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import kotlinx.coroutines.withTimeoutOrNull
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.boolean
import kotlinx.serialization.json.contentOrNull
import kotlinx.serialization.json.jsonArray
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import java.util.Base64
import java.util.UUID
import kotlin.coroutines.coroutineContext

/** Less than the server keeps an image the computer hasn't taken (a week). */
private const val UPLOAD_KEPT_MS = 6L * 24 * 3600 * 1000

private val uncertainCreationErrors = setOf("commandUnconfirmed", "hostNotConnected", "hostDisconnected", "hostNotResponding", "noReply")

/** How many recent tasks have their conversation fetched ahead ([SyncEngine]'s warmUp). The same as iOS. */
const val WARM_TASKS = 3

/** How long the server keeps a request for a computer that is away: by then the phone has asked again. */
private const val REQUEST_TTL_MS = 30_000L
/** The most tasks outside the window a `sync` says it keeps, rows and states together: as many as the computer keeps track
 *  of, and a message the server takes. */
private const val OLDER_SAID = 2048

/** How long an intent may still run, from when it was queued: the computer's `COMMAND_TTL_MS`. */
private const val COMMAND_TTL_MS = 7L * 24 * 3600 * 1000

/** The same gap in a watched task is asked for again only after this long: the answer may still be on its way. */
private const val MISSING_AGAIN_MS = 10_000L

/** Acknowledgements wait for this many to go together (or [SyncEngine.Timing.ackDelay]). */
private const val ACK_BATCH = 50

/**
 * 和一台电脑的同步。一台电脑一个，全部状态只在自己的单线程上改。和 iOS 的 SyncEngine 行为一致。
 *
 * 稳定性靠这几条（详见 docs/mobile.md）：
 * - 收到的消息先存进数据库再确认，没存成就不确认，服务器下次补发；
 * - 重复、乱序、缺了中间的都能处理：总览看版本号，事件看编号，缺了就重新要；
 * - 命令先存再发，同一个编号重发不会执行两次；回答和打断只在电脑在线时发，不排队；
 * - 断线按退避重连，半死的连接靠心跳发现。
 */
class SyncEngine(
    val computer: Computer,
    secrets: Secrets,
    private val store: LocalStore,
    private val transport: RelayTransport,
    private val timing: Timing = Timing(),
    dispatcher: CoroutineDispatcher = Dispatchers.IO,
    private val now: () -> Long = System::currentTimeMillis,
    /** The images this phone sends; none in tests that send no images. */
    private val images: ImageStore? = null,
    private val imageServer: ImageServer = ServerApi(computer.server, defaultHttp()),
) {
    sealed interface Link {
        data object Connecting : Link

        /** 连上服务器了；电脑不一定在线。 */
        data class Connected(val computerOnline: Boolean) : Link

        /** 断了，等一会儿重连。 */
        data object Waiting : Link

        /** 这台手机被解除了，要重新配对。 */
        data object Unlinked : Link
    }

    sealed interface Change {
        data object Overview : Change
        data class Task(val id: Long) : Change
        data object Outbox : Change
        data class Failure(val error: AppError) : Change

        /** The computer's accounts and usage ([PhoneMessage.Accounts]); a newer one may follow once it has checked. */
        data class Accounts(val accounts: AccountsOverview) : Change

        /** A handoff made task [to] from task [from] ([HandoffMode.FORK]). */
        data class Forked(val from: Long, val to: Long) : Change
        /** An earlier review round asked for couldn't be had now: the host the task is on wasn't reachable. */
        data class RoundUnavailable(val task: Long, val round: Int) : Change
        /** The files a task changed, or why they couldn't be read ([requestChanges]). */
        data class Changes(val task: Long, val changes: ChangesOverview?, val error: String?) : Change
        /** A file's diff, or why it couldn't be read ([requestFileDiff]). */
        data class FileDiff(val task: Long, val path: String, val to: String, val diff: FileDiffOverview?, val error: String?) : Change
        /** A page of tasks older than the window came ([loadOlderTasks]); [more] when there are older ones still. */
        data class OlderTasks(val project: String?, val more: Boolean) : Change
        /** A whole window came: the older tasks read before are gone and read again from its end. */
        data object OlderReset : Change
        /** Plans left out of the window ([requestPlanHistory]). */
        data class PlanHistory(val plans: List<PlanOverview>, val more: Boolean) : Change

        /** How far the plan history's tasks it gave no rows for got, all of them ([PlanProgress.of]'s `states`): kept as
         *  patches have them, a task gone dropped. */
        data class PlanStates(val states: Map<Long, PlanTaskState>) : Change
        /** A project's branches ([requestBranches]). */
        data class Branches(val project: String, val branch: String, val branches: List<String>) : Change
    }

    /** `ping`、`silence`：心跳间隔，和多久没收到任何消息就算断了。网络悄悄断掉时（换网络、进电梯）半分钟左右发现，不让列表停在旧状态。 */
    data class Timing(
        val ping: Long = 15_000,
        val silence: Long = 35_000,
        val reply: Long = 15_000,
        val backoff: (Int) -> Long = Backoff::jittered,
        /** The server answers a ping at once: no word in this long after one means the connection is gone
         *  (docs/design/realtime-sync.md, D5). */
        val pong: Long = 5_000,
        /** Acknowledgements wait this long, or for [ACK_BATCH] of them, and go together (D3). */
        val ackDelay: Long = 100,
    )

    private val confined = dispatcher.limitedParallelism(1)
    private val scope = CoroutineScope(SupervisorJob() + confined)
    private val token = secrets.token
    private val channel = SecureChannel(secrets.privateKeyBytes(), Base64.getDecoder().decode(computer.desktopKey), secrets.secretBytes())

    private val linkState = MutableStateFlow<Link>(Link.Connecting)
    val link: StateFlow<Link> get() = linkState

    /** Why the last connection to the server ended (the error, or the code it was closed with), for the log. Set before
     *  [link] turns to [Link.Waiting]. */
    @Volatile var lastDrop: String? = null
        private set
    private val changeFlow = MutableSharedFlow<Change>(extraBufferCapacity = 256, onBufferOverflow = BufferOverflow.DROP_OLDEST)
    val changes: SharedFlow<Change> get() = changeFlow

    private var connection: RelayConnection? = null
    /** Counts connections, so a check meant for one doesn't close the next. */
    private var generation = 0
    private var lastHeard = 0L
    /** Messages applied and not acknowledged yet ([ack]). */
    private val acks = mutableListOf<String>()
    private var acking: Job? = null
    /** Waiting for the whole overview after a patch that didn't fit what is stored. */
    private var resyncing = false
    private var attempt = 0
    private var runner: Job? = null
    private var wake = CompletableDeferred<Unit>()

    /** 打开着的任务，电脑上线后接着补它的事件。 */
    private var focus: Long? = null

    /**
     * 第一次打开、还没有事件的任务：要的是从哪条之后（见 [fetch]）。回来之前电脑推来的新事件不存，
     * 否则手机以为已经有到最新的了，随后回来的前面的事件会被当成旧的丢掉。
     */
    private val opening = mutableMapOf<Long, Long>()

    /** 预先取过对话的任务（见 [warmUp]）。 */
    private val warmed = mutableSetOf<Long>()

    /** Watched tasks found behind the overview: asked for after the seq they had then, and when ([fetchMissing]). */
    private val missing = mutableMapOf<Long, Pair<Long, Long>>()

    /** 在等结果的实时命令（回答、打断）。 */
    private val live = mutableMapOf<String, CompletableDeferred<Unit>>()
    /** The decisions waiting for their result (they aren't in the outbox). */
    private val liveSent = mutableMapOf<String, Command>()
    /** Those of them handed to the server: cut off before the result, the computer may have done them ([AppError.noReply]). */
    private val liveTransmitted = mutableSetOf<String>()
    /** Earlier review rounds asked for and not answered yet, by task and round: asked again once the computer is back. */
    private val wantedRounds = mutableSetOf<Pair<Long, Int>>()
    /** Findings a window left out, asked for: the round and the version they are for ([hydrate]). */
    private val hydrating = mutableMapOf<Long, Pair<Int, String>>()
    /** What the computer can do, as its last overview said ([Feature.OVERVIEW_ACK], [Feature.SYNC_AGAIN]); read from the
     *  store the first time. */
    private var computerFeatures: List<String>? = null
    /** What the store keeps of them, read once ([hydrate] runs on every patch). */
    private var readFindings: MutableMap<Long, Pair<Int, String>>? = null
    /** Where the next page of older tasks starts, by project ("" for all of them). */
    private val pageCursors = mutableMapOf<String, TaskCursor>()
    /** The overview's rev when a patch last had a task outside the window, and its row there (none when gone, or out of
     *  the window and kept already): a page read before has it older ([fresh]). Only kept while pages are asked for. */
    private val olderAt = mutableMapOf<Long, Pair<Long, TaskOverview?>>()
    /** The states of tasks the plan history gave no rows for ([Change.PlanStates]). */
    private val planStates = mutableMapOf<Long, PlanTaskState>()
    /** The pages and plan histories asked for and not answered, by their `request`: an answer to none other is from
     *  before the pages started over. */
    private val pagesAsked = mutableSetOf<String>()
    private var pagesCount = 0

    /** Images sealed onto the server already (their ids) and when, so a message sent again doesn't send them again while
     *  the server still keeps them ([UPLOAD_KEPT_MS]). */
    private val uploaded = mutableMapOf<String, Long>()
    private val uploadState = MutableStateFlow<Map<String, Int>>(emptyMap())

    /** Queued messages whose images are going up now, and how many of them are up. */
    val uploading: StateFlow<Map<String, Int>> get() = uploadState

    /** 打开电脑本机网页时在等的请求（见 [load]）。 */
    private val localhost = LocalhostTunnel()

    /** The outbox going out ([pump]): one pass at a time, in the order queued. */
    private var pumping: Job? = null
    private var pumpAgain = false
    /** The next pass sends everything again: a new connection, or the computer back. */
    private var pumpAll = false
    /** Sent on this connection already (passes after [submit] send only what is new). */
    private val pumped = mutableSetOf<String>()
    /** Queued messages whose images are going up now, by id ([startUpload]). */
    private val uploads = mutableMapOf<String, Job>()
    /** Images that couldn't go up for now (offline, the server busy): tried again after a wait that grows. */
    private var uploadRetry: Job? = null
    private var uploadAttempt = 0

    private fun emit(change: Change) {
        changeFlow.tryEmit(change)
    }

    // ---- 生命周期 ----

    suspend fun start() = withContext(confined) {
        if (runner == null && linkState.value != Link.Unlinked) runner = scope.launch { loop() }
    }

    /** 应用进后台、换了电脑：断开，不再重连。 */
    suspend fun stop() = withContext(confined) {
        connection?.close()
        runner?.cancelAndJoin()
        runner = null
        connection = null
        failLive(AppError.network)
        localhost.failAll(AppError.network)
    }

    /** 网络恢复、回到前台：不等退避，马上重连。 */
    suspend fun nudge() = withContext(confined) {
        attempt = 0
        wake.complete(Unit)
        Unit
    }

    /** 换了网络（Wi-Fi 和移动网络之间）：旧连接多半已经不通但系统还没发现，断开马上重连。 */
    suspend fun reconnect() = withContext(confined) {
        attempt = 0
        val current = connection
        if (current != null) current.close() else wake.complete(Unit)
        Unit
    }

    private suspend fun loop() {
        while (coroutineContext.isActive) {
            linkState.value = Link.Connecting
            val closed = connectOnce()
            connection?.close()
            connection = null
            failLive(AppError.network)
            localhost.failAll(AppError.network)
            if (closed == 4401) {
                linkState.value = Link.Unlinked
                runner = null
                return
            }
            linkState.value = Link.Waiting
            wake = CompletableDeferred()
            withTimeoutOrNull(timing.backoff(attempt)) { wake.await() }
            attempt += 1
        }
    }

    /** 连一次，直到断开。返回关闭码。 */
    private suspend fun connectOnce(): Int = try {
        coroutineScope {
            val connection = transport.open(computer.server, token)
            this@SyncEngine.connection = connection
            generation += 1
            acks.clear()
            lastHeard = System.nanoTime()
            val heartbeat = launch {
                while (isActive) {
                    delay(timing.ping)
                    // 太久没有任何消息，说明连接已经断了但系统还没发现。
                    if ((System.nanoTime() - lastHeard) / 1_000_000 > timing.silence) {
                        connection.close()
                    } else {
                        probe()
                        if (linkState.value == Link.Connected(true)) sync(beat = true)
                    }
                }
            }
            try {
                while (true) {
                    val text = connection.receive()
                    lastHeard = System.nanoTime()
                    handle(text)
                }
                @Suppress("UNREACHABLE_CODE")
                0
            } finally {
                heartbeat.cancel()
            }
        }
    } catch (e: CancellationException) {
        throw e
    } catch (e: RelayClosed) {
        lastDrop = "closed ${e.code}"
        e.code
    } catch (e: Exception) {
        lastDrop = e.toString()
        0
    }

    // ---- 收 ----

    private suspend fun handle(text: String) {
        val m = runCatching { WireJson.parseToJsonElement(text).jsonObject }.getOrNull() ?: return
        fun field(key: String) = m[key]?.jsonPrimitive?.contentOrNull
        when (field("type")) {
            "hello" -> {
                attempt = 0
                val peers = runCatching { WireJson.decodeFromString<List<PeerInfo>>(m.getValue("peers").jsonArray.toString()) }.getOrDefault(emptyList())
                val peer = peers.firstOrNull { it.id == computer.id }
                if (peer != null && peer.name != computer.name) runCatching { store.rename(computer.id, peer.name) }
                linkState.value = Link.Connected(peer?.online ?: false)
                pump(all = true)
                if (peer?.online == true) catchUp()
            }
            "presence" -> {
                if (field("device") != computer.id) return
                val online = m["online"]?.jsonPrimitive?.boolean ?: return
                linkState.value = Link.Connected(online)
                if (online) {
                    pump(all = true)
                    catchUp()
                }
            }
            "message" -> onMessage(field("id") ?: return, field("from"), field("body").orEmpty())
            "sent" -> {
                val id = field("id") ?: return
                if (store.outbox(computer.id).any { it.id == id && it.state == OutboxItem.State.queued }) {
                    store.mark(id, OutboxItem.State.sent)
                    emit(Change.Outbox)
                }
            }
            "error" -> {
                val id = field("id") ?: return
                if (localhost.fail(id, if (field("code") == "offline") AppError.computerOffline else AppError.network)) return
                // A full mailbox passes, and the server may have taken it before without saying so (cut off before `sent`),
                // as it did if it is marked sent: the computer may have run it. It stays and goes again with its own id, not
                // failed for a retry with a new one (rule 2).
                val code = field("code")
                val kept = store.outbox(computer.id).firstOrNull { it.id == id }
                if (kept != null && code != "unknownDevice" && (code == "mailboxFull" || kept.state == OutboxItem.State.sent)) return
                val error = when (field("code")) {
                    "offline" -> AppError.computerOffline
                    "unknownDevice" -> AppError.unauthorized
                    else -> AppError.server
                }
                live.remove(id)?.completeExceptionally(error)
                store.mark(id, OutboxItem.State.failed, error.code)
                emit(Change.Outbox)
            }
        }
    }

    private suspend fun onMessage(id: String, from: String?, body: String) {
        // 同一账号的其他设备发来的不归这里管，但要确认掉，不然会一直补发。
        val plaintext = if (from == computer.id) runCatching { channel.open(body, id, from, computer.deviceId) }.getOrNull() else null
        if (plaintext != null) {
            try {
                apply(plaintext)
            } catch (e: CancellationException) {
                throw e
            } catch (_: Exception) {
                // 没存成（例如手机满了）：不确认，以后补发。
                emit(Change.Failure(AppError.storage))
                return
            }
        }
        ack(id)
    }

    /** Pings the server; no word back within [Timing.pong] closes the connection, to connect again at once. */
    private fun probe() {
        val connection = connection ?: return
        val sent = System.nanoTime()
        val current = generation
        connection.send(RelayFrames.ping())
        scope.launch {
            delay(timing.pong)
            if (current == generation && lastHeard < sent) connection.close()
        }
    }

    /** Tells the computer the overview this phone has, what it reads, the tasks it watches and, but for the heartbeat's
     *  ([beat]), what it keeps outside the window. */
    private fun sync(rev: Long? = store.overviewRevision(computer.id), beat: Boolean = false) {
        // With the rows it has, a computer that doesn't know what it sent sends only what differs; with those it keeps
        // outside the window, the computer patches them by what it has, not by what it took it to have been given.
        // Neither changes on its own: the heartbeat's says only the rev to a computer that asks for them when it isn't
        // the one last sent ([DesktopMessage.SyncAgain], docs/design/push-pacing.md, P6), and the rows to one that doesn't.
        val light = beat && computerReads(Feature.SYNC_AGAIN)
        val rows = if (rev == null || light) emptyList() else store.windowRows(computer.id)
        val kept = if (beat) null else if (rev == null) emptyList() else store.olderRows(computer.id, OLDER_SAID)
        // The states of the tasks it has no row of, with the rows as many as the computer keeps track of (the newest first).
        val said = if (kept == null || rev == null) {
            emptyList()
        } else {
            val withRows = kept.mapTo(HashSet()) { it.id }
            planStates.entries.filter { it.key !in withRows }.sortedByDescending { it.key }.take(OLDER_SAID - kept.size)
        }
        val states = said.associate { (task, state) -> task.toString() to state.state }
        val issues = said.filter { it.value.issues > 0 }.associate { (task, state) -> task.toString() to state.issues }
        val message = PhoneMessage.Sync(rev, PhoneFeature.ALL, watching(), rows, kept, states, issues)
        // The heartbeat's is of no use late: a computer back online is synced anew.
        if (beat) sendPlain(message.toJson(), UUID.randomUUID().toString(), transient = true) else request(message)
    }

    /** Keeps the plan history's states as [patch] has their tasks: gone, or a new row (kept as a row read in a page). */
    private fun keepPlanStates(patch: OverviewPatch) {
        if (planStates.isEmpty()) return
        val before = planStates.toMap()
        patch.deleted.forEach { planStates.remove(it) }
        val rows = patch.olderTasks.filter { it.id in planStates }
        store.saveOlder(rows, computer.id)
        rows.forEach { planStates.remove(it.id) }
        if (planStates != before) emit(Change.PlanStates(planStates.toMap()))
    }

    /** Names a page or plan history asked for. */
    private fun askPages(): String = "p${++pagesCount}".also { pagesAsked += it }

    /** Takes an answer to a page or plan history off what is asked for; false when it was asked before the pages started
     *  over (none of it holds). An older computer doesn't name them: it answers in turn, all of them so far. Saved, an
     *  answer then [settle]s. */
    private fun answered(request: String?): Boolean {
        if (request == null) {
            pagesAsked.clear()
            return true
        }
        return pagesAsked.remove(request)
    }

    /** Nothing asked for still: no page to come is older than a patch had. */
    private fun settle() {
        if (pagesAsked.isEmpty()) olderAt.clear()
    }

    /** The tasks of a page read at [rev], as a patch since had them (gone, or a newer row); all of them as they are from a
     *  computer that doesn't say when it read them. */
    private fun fresh(tasks: List<TaskOverview>, rev: Long): List<TaskOverview> =
        if (rev == 0L) {
            tasks
        } else {
            tasks.mapNotNull { task ->
                val later = olderAt[task.id]
                if (later == null || later.first <= rev) task else later.second
            }
        }

    /** Asks for the findings a window left out, for the tasks that show them: those with findings waiting for a decision
     *  (the pending sheet shows them) and the one open. Again when they change. */
    private fun hydrate() {
        if (linkState.value != Link.Connected(true)) return
        val overview = store.overview(computer.id)?.takeIf { it.older != null } ?: return
        val have = readFindings ?: store.fullReviewVersions(computer.id).toMutableMap().also { readFindings = it }
        for (task in overview.tasks) {
            val review = task.review ?: continue
            if ((review.brief?.findings ?: 0) == 0 || (review.waitingCount == 0 && task.id != focus)) continue
            val want = review.round to review.findingsVersion(task)
            if (have[task.id] == want || hydrating[task.id] == want) continue
            hydrating[task.id] = want
            request(PhoneMessage.ReviewRound(task.id, review.round))
        }
    }

    /** A watched task the overview says has events this phone hasn't: the push of the last ones went missing (dropped as
     *  too late on the computer, docs/design/realtime-sync.md A5), and nothing after them would show the gap. Asked for
     *  what follows what is kept, once a while for the same gap: the overview says where a task is, the events are pulled
     *  (as Orca's phone does). */
    private fun fetchMissing() {
        val tasks = store.overview(computer.id)?.tasks ?: return
        for (task in watching()) {
            val seq = tasks.firstOrNull { it.id == task }?.seq ?: continue
            val last = store.lastSeq(computer.id, task)
            if (task in opening || last == 0L || seq <= last) continue
            val asked = missing[task]
            if (asked != null && asked.first == last && now() - asked.second < MISSING_AGAIN_MS) continue
            missing[task] = last to now()
            request(PhoneMessage.Fetch(task, last))
        }
    }

    /** The tasks whose new events this phone wants pushed: the one open, and Duolo Bot's. */
    private fun watching(): List<Long> = setOfNotNull(focus, store.overview(computer.id)?.bot).sorted()

    /** Acknowledges a message applied; they go together, a few at a time (D3). */
    private fun ack(id: String) {
        acks += id
        if (acks.size >= ACK_BATCH) return flushAcks()
        if (acking != null) return
        acking = scope.launch {
            delay(timing.ackDelay)
            acking = null
            flushAcks()
        }
    }

    private fun flushAcks() {
        acking?.cancel()
        acking = null
        if (acks.isEmpty()) return
        val ids = acks.toList()
        acks.clear()
        connection?.send(RelayFrames.ack(ids))
    }

    private fun apply(plaintext: ByteArray) {
        val json = runCatching { WireJson.parseToJsonElement(plaintext.decodeToString()).jsonObject }.getOrNull() ?: return
        LocalhostFrame.parse(json)?.let { return localhost.receive(it) }
        // 读不懂的（更新的格式）当作没有，不能卡住后面的消息。
        val message = runCatching { DesktopMessage.parse(json) }.getOrNull() ?: return
        when (message) {
            is DesktopMessage.OverviewChanged -> {
                resyncing = false
                val saved = store.save(message.overview, computer.id)
                if (saved && message.overview.older != null) {
                    // The pages read before go on from where this window ends now: read them again.
                    store.clearOlder(computer.id)
                    pageCursors.clear()
                    pagesAsked.clear()
                    olderAt.clear()
                    planStates.clear()
                    emit(Change.OlderReset)
                }
                computerFeatures = message.overview.features
                ackOverview(message.overview.rev)
                if (saved) {
                    emit(Change.Overview)
                    warmUp()
                    fetchMissing()
                    hydrate()
                }
            }
            is DesktopMessage.OverviewPatched -> when (val patched = store.apply(message.patch, computer.id)) {
                LocalStore.Patched.Applied -> {
                    val patch = message.patch
                    store.forget(patch.deleted, computer.id)
                    keepPlanStates(patch)
                    if (pagesAsked.isNotEmpty()) {
                        for (task in patch.deleted + patch.removed) olderAt[task] = patch.rev to null
                        for (row in patch.olderTasks) olderAt[row.id] = patch.rev to row
                    }
                    if (patch.whole && !patch.keepOlder) {
                        // From a computer that doesn't know what it sent: what was read in pages may be stale.
                        store.clearOlder(computer.id)
                        pageCursors.clear()
                        pagesAsked.clear()
                        olderAt.clear()
                        planStates.clear()
                        emit(Change.OlderReset)
                    }
                    (patch.set["features"] as? JsonArray)?.let { features ->
                        computerFeatures = features.mapNotNull { (it as? JsonPrimitive)?.contentOrNull }
                    }
                    ackOverview(patch.rev)
                    emit(Change.Overview)
                    warmUp()
                    fetchMissing()
                    hydrate()
                }
                LocalStore.Patched.Stale -> ackOverview(message.patch.rev)
                // A patch went missing: the computer sends the whole overview for the one this phone has.
                is LocalStore.Patched.Missing -> if (!resyncing) {
                    resyncing = true
                    sync(patched.rev)
                }
            }
            is DesktopMessage.Events -> {
                // 没打开过、也没在预先取的任务不存事件，列表用总览就够了。
                val task = message.task
                val known = store.lastSeq(computer.id, task)
                if (task != focus && known == 0L && task !in opening) return
                if (known == 0L) {
                    // 还没有这个任务的事件：只认刚才要的那一段（从 after 的下一条开始），推来的新事件等它回来再补。
                    val after = opening[task] ?: return
                    if (message.events.minOfOrNull { it.seq } != after + 1) return
                    opening.remove(task)
                }
                when (val result = store.append(message.events, task, message.latest, computer.id)) {
                    is LocalStore.Append.Applied -> {
                        emit(Change.Task(task))
                        if (result.more && message.events.isNotEmpty()) fetch(task)
                    }
                    is LocalStore.Append.Gap -> {
                        emit(Change.Task(task))
                        // From the start again: only the answer to this counts, as on a first open.
                        if (result.after == 0L) opening[task] = 0
                        request(PhoneMessage.Fetch(task, result.after))
                    }
                }
            }
            is DesktopMessage.Review -> {
                store.saveReview(message.output, message.finishedAt, message.task, computer.id)
                emit(Change.Task(message.task))
            }
            is DesktopMessage.Result -> {
                val queued = store.outbox(computer.id).firstOrNull { it.id == message.id }
                val sent = liveSent.remove(message.id) ?: queued?.command
                val result = message.result
                val to = result.task
                if (sent is Command.Handoff && sent.mode == HandoffMode.FORK && to != null) emit(Change.Forked(sent.task, to))
                // A computer that no longer remembers a command it got (rule 2) can't tell whether it ran it.
                val expired = result.error == "commandExpired" && queued?.state == OutboxItem.State.sent
                val error = if (expired) AppError.noReply else AppError(result.error ?: "internal")
                // Gone from the server meanwhile (the computer was away too long): they go up again with a retry.
                if (result.error == "imageUnavailable") sent?.images?.forEach { uploaded.remove(it.id) }
                when {
                    result.ok -> {
                        store.dequeue(message.id)
                        live.remove(message.id)?.complete(Unit)
                    }
                    // Made, but not all the way (its agent didn't start): it isn't made again.
                    to != null -> {
                        store.dequeue(message.id)
                        if (live.remove(message.id)?.completeExceptionally(error) != true) emit(Change.Failure(error))
                    }
                    else -> {
                        store.mark(message.id, OutboxItem.State.failed, error.code)
                        live.remove(message.id)?.completeExceptionally(error)
                    }
                }
                emit(Change.Outbox)
            }
            is DesktopMessage.ReviewRound -> {
                wantedRounds.remove(message.task to message.round)
                val asked = hydrating[message.task]
                if (asked != null && asked.first == message.round) {
                    hydrating.remove(message.task)
                    if (message.review != null && !message.unavailable) {
                        store.saveFullReview(message.review, asked.second, message.task, computer.id)
                        readFindings?.set(message.task, asked)
                        emit(Change.Overview)
                    }
                }
                if (message.unavailable) {
                    emit(Change.RoundUnavailable(message.task, message.round))
                } else {
                    store.saveReviewRound(message.review, message.output, message.round, message.task, computer.id)
                    emit(Change.Task(message.task))
                }
            }
            is DesktopMessage.Accounts -> emit(Change.Accounts(message.accounts))
            is DesktopMessage.Changes -> emit(Change.Changes(message.task, message.changes, message.error))
            is DesktopMessage.FileDiff -> emit(Change.FileDiff(message.task, message.path, message.to, message.diff, message.error))
            // The pages start over from the new window's end: there are more to read.
            is DesktopMessage.TaskPage -> if (!answered(message.request)) {
                emit(Change.OlderTasks(message.project, true))
            } else {
                store.saveOlder(fresh(message.tasks, message.rev), computer.id)
                settle()
                message.tasks.lastOrNull()?.let { pageCursors[message.project ?: ""] = TaskCursor(it.updatedAt, it.id) }
                emit(Change.OlderTasks(message.project, message.more))
                emit(Change.Overview)
            }
            // Asked for again, as the history is once the pages start over (Change.OlderReset).
            is DesktopMessage.PlanHistory -> if (answered(message.request)) {
                // Their tasks, for how far each plan got: kept as rows read in pages; those it had no room for as their
                // states, or as a patch since had them.
                val newer = mutableListOf<TaskOverview>()
                for ((task, state) in message.states) {
                    val later = olderAt[task]
                    if (message.rev != 0L && later != null && later.first > message.rev) {
                        later.second?.let { newer += it }
                    } else {
                        planStates[task] = state
                    }
                }
                store.saveOlder(fresh(message.tasks, message.rev) + newer, computer.id)
                settle()
                emit(Change.PlanHistory(message.plans, message.more))
                if (message.states.isNotEmpty()) emit(Change.PlanStates(planStates.toMap()))
                if (message.tasks.isNotEmpty() || newer.isNotEmpty()) emit(Change.Overview)
            }
            is DesktopMessage.Branches -> emit(Change.Branches(message.project, message.branch, message.branches))
            // The heartbeat said a rev other than the one last sent: the rows it has, for what it missed.
            DesktopMessage.SyncAgain -> sync()
            // 通知只走推送；连接上收到的忽略（开着应用时界面已经显示了）。
            is DesktopMessage.Notify, DesktopMessage.Unknown -> Unit
        }
    }

    // ---- 要 ----

    /** 电脑在线了：要最新的总览，接着补打开着的任务。 */
    private fun catchUp() {
        resyncing = false
        // Asked before and maybe lost with the connection: asked again as needed.
        hydrating.clear()
        sync()
        focus?.let(::fetch)
        for ((task, round) in wantedRounds) request(PhoneMessage.ReviewRound(task, round))
    }

    private fun fetch(task: Long) {
        val last = store.lastSeq(computer.id, task)
        // 第一次打开：只要最近的一段，很长的任务不从头拉。
        val after = if (last > 0) last else store.overview(computer.id)?.tasks?.firstOrNull { it.id == task }?.let { maxOf(0, it.seq - 400) } ?: 0
        if (last == 0L) opening[task] = after
        request(PhoneMessage.Fetch(task, after))
    }

    /**
     * 最近有动静的几个任务先把最近的对话取回来（之后电脑推来的新事件也存着），点进去马上有内容，不用等网络。
     * 每个任务只取一次；已经存着的靠电脑推来的新事件跟上。
     */
    private fun warmUp() {
        if (linkState.value != Link.Connected(true)) return
        val tasks = store.overview(computer.id)?.tasks ?: return
        for (task in tasks.sortedByDescending { it.updatedAt }.take(WARM_TASKS)) {
            if (task.seq <= 0 || task.id == focus || task.id in opening || task.id in warmed) continue
            if (store.lastSeq(computer.id, task.id) != 0L) continue
            warmed += task.id
            fetch(task.id)
        }
    }

    /** A task opened, or left (null). The computer hears which task is open, to push only its new events. */
    suspend fun open(task: Long?) = withContext(confined) {
        val changed = focus != task
        focus = task
        if (linkState.value != Link.Connected(true)) return@withContext
        if (changed) sync()
        if (task != null) fetch(task)
        if (changed) hydrate()
    }

    /** Asks for the next page of tasks older than the window, [project]'s only when given (they arrive as
     *  [Change.OlderTasks] and in the overview). False while the computer is away. */
    suspend fun loadOlderTasks(project: String?): Boolean = withContext(confined) {
        if (linkState.value != Link.Connected(true)) return@withContext false
        request(PhoneMessage.TaskPage(project, pageCursors[project ?: ""], request = askPages()))
        true
    }

    /** Asks for plans left out of the window, older than [before] (the oldest this phone has: by createdAt, then id); they
     *  arrive as [Change.PlanHistory]. False while the computer is away. */
    suspend fun requestPlanHistory(before: PlanOverview?): Boolean = withContext(confined) {
        if (linkState.value != Link.Connected(true)) return@withContext false
        request(PhoneMessage.PlanHistory(before?.createdAt, before?.id, request = askPages()))
        true
    }

    /** Asks for a project's branches (they arrive as [Change.Branches]). False while the computer is away. */
    suspend fun requestBranches(project: String): Boolean = withContext(confined) {
        if (linkState.value != Link.Connected(true)) return@withContext false
        request(PhoneMessage.Branches(project))
        true
    }

    /** Asks for an earlier round of a task's review (it arrives as a [Change.Task]); nothing while the computer is away. */
    suspend fun requestReviewRound(task: Long, round: Int) = withContext(confined) {
        wantedRounds += task to round
        if (linkState.value == Link.Connected(true)) request(PhoneMessage.ReviewRound(task, round))
    }

    /**
     * Asks for the agents' accounts and usage (they arrive as [Change.Accounts], twice: at once, then once checked);
     * [force] asks the providers again. False while the computer is away.
     */
    suspend fun requestAccounts(force: Boolean = false, request: String? = null): Boolean = withContext(confined) {
        if (linkState.value != Link.Connected(true)) return@withContext false
        request(PhoneMessage.Accounts(force, request))
        true
    }

    /** Asks for the files a task changed (they arrive as [Change.Changes]). False while the computer is away. */
    suspend fun requestChanges(task: Long): Boolean = withContext(confined) {
        if (linkState.value != Link.Connected(true)) return@withContext false
        request(PhoneMessage.Changes(task))
        true
    }

    /**
     * Asks for a file's diff, [from] and [to] as the changes gave them (it arrives as [Change.FileDiff]). False while the
     * computer is away.
     */
    suspend fun requestFileDiff(task: Long, from: String, to: String, path: String, oldPath: String?): Boolean = withContext(confined) {
        if (linkState.value != Link.Connected(true)) return@withContext false
        request(PhoneMessage.FileDiff(task, from, to, path, oldPath))
        true
    }

    /** Pull to refresh, and back in the foreground: a connection that went quiet meanwhile is found within [Timing.pong]. */
    suspend fun refresh() = withContext(confined) {
        if (linkState.value is Link.Connected) probe()
        if (linkState.value == Link.Connected(true)) catchUp() else nudge()
    }

    // ---- 发 ----

    /**
     * Has the computer do something. Decisions ([Command.isLive]) wait for the computer's result and throw when it is offline, refuses or
     * doesn't answer in time ([AppError.noReply]: it may have been done); intents are stored first and reach it once online.
     */
    suspend fun submit(command: Command) = withContext(confined) {
        val item = OutboxItem(UUID.randomUUID().toString(), command, now(), OutboxItem.State.queued)
        if (command.isLive) {
            if (linkState.value != Link.Connected(true)) throw AppError.computerOffline
            val reply = CompletableDeferred<Unit>()
            live[item.id] = reply
            liveSent[item.id] = command
            if (transmit(item)) liveTransmitted += item.id else reply.completeExceptionally(AppError.network)
            try {
                withTimeoutOrNull(timing.reply) { reply.await() } ?: run {
                    // Whatever it did shows in the overview.
                    catchUp()
                    throw AppError.noReply
                }
            } finally {
                live.remove(item.id)
                liveSent.remove(item.id)
                liveTransmitted.remove(item.id)
            }
        } else {
            // Tapped again before its result: the one waiting is enough.
            if (command.isOnce && store.outbox(computer.id).any { it.command == command && it.state != OutboxItem.State.failed }) return@withContext
            try {
                store.enqueue(item, computer.id)
            } catch (_: Exception) {
                throw AppError.storage
            }
            emit(Change.Outbox)
            pump()
        }
        Unit
    }

    /** A new task whose answer didn't say whether it was made goes again with the same id, so the computer finds it
     *  rather than making a second one (docs/design/mobile-architecture-rules.md, rule 2). */
    suspend fun retry(id: String) = withContext(confined) {
        val item = store.outbox(computer.id).firstOrNull { it.id == id && it.state == OutboxItem.State.failed } ?: return@withContext
        // The server may no longer have its images: they go up again (one still there is taken as it is).
        item.command.images.forEach { uploaded.remove(it.id) }
        if (item.command is Command.CreateTask && item.error in uncertainCreationErrors) {
            store.mark(id, OutboxItem.State.sent)
            emit(Change.Outbox)
            pumped -= id
            pump()
            return@withContext
        }
        store.dequeue(id)
        submit(item.command)
    }

    suspend fun discard(id: String) = withContext(confined) {
        store.dequeue(id)
        emit(Change.Outbox)
    }

    /** Sends the outbox in the background, so receiving goes on meanwhile (an image may take a while to go up). [all]
     *  sends every intent without a result again (see [sendOutbox]); otherwise only those not sent on this connection. */
    private fun pump(all: Boolean = false) {
        if (all) pumpAll = true
        pumpAgain = true
        if (pumping != null) return
        pumping = scope.launch {
            try {
                while (pumpAgain) {
                    pumpAgain = false
                    if (pumpAll) {
                        pumpAll = false
                        pumped.clear()
                    }
                    sendOutbox()
                }
            } finally {
                pumping = null
            }
        }
    }

    /** Every intent without a result goes again with its own id (rule 2), not only those the server hadn't taken: the
     *  computer may have taken one from its mailbox and quit before answering. It runs each id once. A task's messages go
     *  in the order they were written: one whose images aren't up yet holds back those after it for the same task (and
     *  new tasks behind a new task). Its images go up on their own ([startUpload]), so the pass doesn't wait for them:
     *  other tasks' messages, and ones written while they go up, go meanwhile (docs/design/realtime-sync.md, D4). */
    private suspend fun sendOutbox() {
        if (linkState.value !is Link.Connected) return
        val held = mutableSetOf<Long?>()
        for (item in store.outbox(computer.id)) {
            if (item.state == OutboxItem.State.failed || item.id in pumped) continue
            // A decision an older version of the app queued: not sent late (rule 1).
            if (item.command.isLive) {
                store.mark(item.id, OutboxItem.State.failed, "commandUnconfirmed")
                emit(Change.Outbox)
                continue
            }
            val lane = item.command.task
            if (lane in held) continue
            if (imagesToUpload(item).isNotEmpty()) {
                held += lane
                startUpload(item)
                continue
            }
            if (!transmitQueued(item)) return
        }
    }

    /** Puts a queued message's images up on the side. Once they are up, or it failed for good, the outbox goes again: it
     *  goes, or what waited behind it does. */
    private fun startUpload(item: OutboxItem) {
        if (item.id in uploads) return
        uploads[item.id] = scope.launch {
            val result = try {
                upload(item)
            } finally {
                uploads.remove(item.id)
            }
            if (result == Upload.Later) retryUploadsLater() else pump()
        }
    }

    private fun transmitQueued(item: OutboxItem): Boolean {
        if (!sendPlain(PhoneMessage.Run(item.id, item.at, item.command).toJson(), item.id, ttl = remaining(item))) return false
        pumped += item.id
        return true
    }

    /** What is left of an intent's time to run (at least a second: the computer answers one too late itself). */
    private fun remaining(item: OutboxItem): Long = maxOf(1000, item.at + COMMAND_TTL_MS - now())

    /** The images of a queued message not on the server yet. */
    private fun imagesToUpload(item: OutboxItem): List<MessageImage> = item.command.images.filter { image ->
        image.key != null && uploaded[image.id].let { it == null || now() - it >= UPLOAD_KEPT_MS }
    }

    /** Tries the images again after a wait that grows with each try in a row that couldn't, with the same ids. */
    private fun retryUploadsLater() {
        if (uploadRetry != null) return
        val delay = timing.backoff(uploadAttempt++)
        uploadRetry = scope.launch {
            delay(delay)
            uploadRetry = null
            pump()
        }
    }

    private fun transmit(item: OutboxItem): Boolean =
        sendPlain(PhoneMessage.Run(item.id, item.at, item.command).toJson(), item.id, item.command.isLive, remaining(item))

    private enum class Upload { Ready, Later, Failed }

    /**
     * Seals the images of a queued message onto the server, one after another, before the message goes: the computer
     * fetches them when it runs it. [Upload.Later] while they can't all go yet (offline, the server busy); when the server
     * won't keep one, or this phone no longer has it, the message fails with why.
     */
    private suspend fun upload(item: OutboxItem): Upload {
        val waiting = imagesToUpload(item)
        if (waiting.isEmpty()) return Upload.Ready
        val total = item.command.images.size
        fun progress(done: Int?) {
            uploadState.value = if (done == null) uploadState.value - item.id else uploadState.value + (item.id to done)
            emit(Change.Outbox)
        }
        progress(total - waiting.size)
        try {
            for (image in waiting) {
                val data = images?.data(image)
                val key = image.key?.let { runCatching { Base64.getDecoder().decode(it) }.getOrNull() }
                if (data == null || key == null) throw AppError("imageUnavailable")
                imageServer.putImage(image.id, ImageSeal.seal(data, key, image.id), computer.id, token)
                uploaded[image.id] = now()
                uploadAttempt = 0
                progress((uploadState.value[item.id] ?: 0) + 1)
            }
            return Upload.Ready
        } catch (error: AppError) {
            if (error == AppError.network) return Upload.Later
            store.mark(item.id, OutboxItem.State.failed, error.code)
            emit(Change.Outbox)
            return Upload.Failed
        } finally {
            progress(null)
        }
    }

    /** Tells the computer this phone has the overview at [rev], when it waits for that (docs/design/push-pacing.md, P2):
     *  not kept on the server, as one late is no use. */
    private fun ackOverview(rev: Long) {
        if (computerReads(Feature.OVERVIEW_ACK)) {
            sendPlain(PhoneMessage.OverviewAck(rev).toJson(), UUID.randomUUID().toString(), transient = true)
        }
    }

    /** Whether the computer can do [feature], as its last overview said. */
    private fun computerReads(feature: String): Boolean {
        val features = computerFeatures ?: store.overview(computer.id)?.features.orEmpty().also { computerFeatures = it }
        return feature in features
    }

    private fun request(message: PhoneMessage) {
        sendPlain(message.toJson(), UUID.randomUUID().toString(), ttl = REQUEST_TTL_MS)
    }

    /** [ttl]: how long the server may keep it for a computer that is away. */
    private fun sendPlain(json: JsonObject, id: String, transient: Boolean = false, ttl: Long? = null): Boolean {
        val connection = connection ?: return false
        val body = channel.seal(json.toString().toByteArray(), id, computer.deviceId, computer.id)
        val sent = connection.send(RelayFrames.send(computer.id, id, body, transient, ttl))
        // 发不出去就是断了，接收那边会发现并重连。
        if (!sent) connection.close()
        return sent
    }

    /**
     * 经电脑请求它本机的网页。电脑不在线时抛 `computerOffline`，出错抛错误码（`error.localhost*`）。
     * `followRedirects`：跟着本机地址之间的重定向走（网页视图没法处理应用给的重定向），跳出本机的原样返回。
     */
    suspend fun load(
        target: LocalhostTarget,
        method: String = "GET",
        headers: List<Pair<String, String>> = emptyList(),
        body: ByteArray = ByteArray(0),
        followRedirects: Boolean = true,
    ): LocalhostResponse {
        if (body.size > Localhost.MAX_REQUEST_BODY) throw AppError("localhostTooLarge")
        var current = target
        var verb = method.uppercase()
        var payload = body
        repeat(Localhost.MAX_REDIRECTS + 1) {
            val request = LocalhostRequest(current, verb, headers, payload)
            val reply = localhost.register(request.id)
            val sent = withContext(confined) {
                if (linkState.value != Link.Connected(true)) throw AppError.computerOffline.also { localhost.forget(request.id) }
                sendPlain(request.toJson(), request.id, transient = true)
            }
            if (!sent) {
                localhost.forget(request.id)
                throw AppError.network
            }
            val done = withTimeoutOrNull(Localhost.TIMEOUT_MS) { reply.await() } ?: run {
                localhost.forget(request.id)
                throw AppError.network
            }
            val response = LocalhostResponse(done.status, done.headers, done.body, current)
            val next = if (followRedirects && response.isRedirect) current.redirect(response.header("location").orEmpty()) else null
            if (next == null) return response
            // 303，以及 301、302 的 POST，浏览器都改成不带正文的 GET。
            if (done.status == 303 || (done.status <= 302 && verb == "POST")) {
                verb = "GET"
                payload = ByteArray(0)
            }
            current = next
        }
        throw AppError("localhostBadRequest")
    }

    private fun failLive(error: AppError) {
        val waiting = live.toList()
        live.clear()
        waiting.forEach { (id, reply) -> reply.completeExceptionally(if (id in liveTransmitted) AppError.noReply else error) }
    }
}

/** 配对和解除。 */
class Pairing(private val store: LocalStore, private val secrets: SecretStore, private val http: okhttp3.OkHttpClient) {
    /** 用二维码里的内容连接电脑。 */
    suspend fun connect(link: PairingLink, deviceName: String, platform: String, now: Long): Computer {
        val key = DeviceKey()
        val api = ServerApi(link.server, http)
        val claim = api.claim(link.code, deviceName, platform, key.publicKey)
        val base64 = Base64.getEncoder()
        // 公钥以二维码里的为准：服务器给的不一样，说明它换了一把。
        if (claim.desktop.publicKey != base64.encodeToString(link.desktopKey)) {
            runCatching { api.unlink(claim.device.id, claim.token) }
            throw AppError.badPairingLink
        }
        val computer = Computer(
            claim.desktop.id, claim.desktop.name, claim.desktop.platform, link.server, claim.device.id, base64.encodeToString(link.desktopKey),
        )
        try {
            // 先存机密：只有电脑没有机密的话，界面上会有一台连不上的电脑。
            secrets.save(Secrets(claim.token, base64.encodeToString(key.privateKey), base64.encodeToString(link.secret)), computer.id)
            store.add(computer, now)
        } catch (_: Exception) {
            throw AppError.storage
        }
        return computer
    }

    /** 断开一台电脑。服务器连不上也照样清掉手机上的。 */
    suspend fun disconnect(computer: Computer) {
        runCatching { secrets.load(computer.id) }.getOrNull()?.let { saved ->
            runCatching { ServerApi(computer.server, http).unlink(computer.deviceId, saved.token) }
        }
        try {
            store.remove(computer.id)
            secrets.remove(computer.id)
        } catch (_: Exception) {
            throw AppError.storage
        }
    }
}
