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
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.boolean
import kotlinx.serialization.json.contentOrNull
import kotlinx.serialization.json.jsonArray
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import java.util.Base64
import java.util.UUID
import kotlin.coroutines.coroutineContext

private val uncertainCreationErrors = setOf("commandUnconfirmed", "hostNotConnected", "hostDisconnected", "hostNotResponding", "noReply")

/** 预先取对话的任务数（见 [SyncEngine] 的 warmUp）。和 iOS 一样。 */
const val WARM_TASKS = 6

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
    }

    /** `ping`、`silence`：心跳间隔，和多久没收到任何消息就算断了。网络悄悄断掉时（换网络、进电梯）半分钟左右发现，不让列表停在旧状态。 */
    data class Timing(
        val ping: Long = 15_000,
        val silence: Long = 35_000,
        val reply: Long = 15_000,
        val backoff: (Int) -> Long = Backoff::jittered,
    )

    private val confined = dispatcher.limitedParallelism(1)
    private val scope = CoroutineScope(SupervisorJob() + confined)
    private val token = secrets.token
    private val channel = SecureChannel(secrets.privateKeyBytes(), Base64.getDecoder().decode(computer.desktopKey), secrets.secretBytes())

    private val linkState = MutableStateFlow<Link>(Link.Connecting)
    val link: StateFlow<Link> get() = linkState
    private val changeFlow = MutableSharedFlow<Change>(extraBufferCapacity = 256, onBufferOverflow = BufferOverflow.DROP_OLDEST)
    val changes: SharedFlow<Change> get() = changeFlow

    private var connection: RelayConnection? = null
    private var lastHeard = 0L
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

    /** 在等结果的实时命令（回答、打断）。 */
    private val live = mutableMapOf<String, CompletableDeferred<Unit>>()
    /** The decisions waiting for their result (they aren't in the outbox). */
    private val liveSent = mutableMapOf<String, Command>()
    /** Those of them handed to the server: cut off before the result, the computer may have done them ([AppError.noReply]). */
    private val liveTransmitted = mutableSetOf<String>()
    /** Earlier review rounds asked for and not answered yet, by task and round: asked again once the computer is back. */
    private val wantedRounds = mutableSetOf<Pair<Long, Int>>()

    /** Images sealed onto the server already (their ids), so a message sent again doesn't send them again. */
    private val uploaded = mutableSetOf<String>()
    private val uploadState = MutableStateFlow<Map<String, Int>>(emptyMap())

    /** Queued messages whose images are going up now, and how many of them are up. */
    val uploading: StateFlow<Map<String, Int>> get() = uploadState

    /** 打开电脑本机网页时在等的请求（见 [load]）。 */
    private val localhost = LocalhostTunnel()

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
            lastHeard = System.nanoTime()
            val heartbeat = launch {
                while (isActive) {
                    delay(timing.ping)
                    // 太久没有任何消息，说明连接已经断了但系统还没发现。
                    if ((System.nanoTime() - lastHeard) / 1_000_000 > timing.silence) {
                        connection.close()
                    } else {
                        connection.send(RelayFrames.ping())
                        if (linkState.value == Link.Connected(true)) request(PhoneMessage.Sync(store.overviewRevision(computer.id), PhoneFeature.ALL))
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
        e.code
    } catch (_: Exception) {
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
                flushOutbox()
                if (peer?.online == true) catchUp()
            }
            "presence" -> {
                if (field("device") != computer.id) return
                val online = m["online"]?.jsonPrimitive?.boolean ?: return
                linkState.value = Link.Connected(online)
                if (online) {
                    flushOutbox()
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
        connection?.send(RelayFrames.ack(id))
    }

    private fun apply(plaintext: ByteArray) {
        val json = runCatching { WireJson.parseToJsonElement(plaintext.decodeToString()).jsonObject }.getOrNull() ?: return
        LocalhostFrame.parse(json)?.let { return localhost.receive(it) }
        // 读不懂的（更新的格式）当作没有，不能卡住后面的消息。
        val message = runCatching { DesktopMessage.parse(json) }.getOrNull() ?: return
        when (message) {
            is DesktopMessage.OverviewChanged -> if (store.save(message.overview, computer.id)) {
                emit(Change.Overview)
                warmUp()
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
            // 通知只走推送；连接上收到的忽略（开着应用时界面已经显示了）。
            is DesktopMessage.Notify, DesktopMessage.Unknown -> Unit
        }
    }

    // ---- 要 ----

    /** 电脑在线了：要最新的总览，接着补打开着的任务。 */
    private fun catchUp() {
        request(PhoneMessage.Sync(features = PhoneFeature.ALL))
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

    /** 打开、离开任务。 */
    suspend fun open(task: Long?) = withContext(confined) {
        focus = task
        if (task != null && linkState.value == Link.Connected(true)) fetch(task)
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
    suspend fun requestAccounts(force: Boolean = false): Boolean = withContext(confined) {
        if (linkState.value != Link.Connected(true)) return@withContext false
        request(PhoneMessage.Accounts(force))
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

    /** 下拉刷新。 */
    suspend fun refresh() = withContext(confined) { if (linkState.value == Link.Connected(true)) catchUp() else nudge() }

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
            try {
                store.enqueue(item, computer.id)
            } catch (_: Exception) {
                throw AppError.storage
            }
            emit(Change.Outbox)
            if (linkState.value is Link.Connected) transmit(item)
        }
        Unit
    }

    /** A new task whose answer didn't say whether it was made goes again with the same id, so the computer finds it
     *  rather than making a second one (docs/design/mobile-architecture-rules.md, rule 2). */
    suspend fun retry(id: String) = withContext(confined) {
        val item = store.outbox(computer.id).firstOrNull { it.id == id && it.state == OutboxItem.State.failed } ?: return@withContext
        if (item.command is Command.CreateTask && item.error in uncertainCreationErrors) {
            store.mark(id, OutboxItem.State.sent)
            emit(Change.Outbox)
            if (linkState.value is Link.Connected) transmit(item)
            return@withContext
        }
        store.dequeue(id)
        submit(item.command)
    }

    suspend fun discard(id: String) = withContext(confined) {
        store.dequeue(id)
        emit(Change.Outbox)
    }

    /** Every intent without a result goes again with its own id (rule 2), not only those the server hadn't taken: the
     *  computer may have taken one from its mailbox and quit before answering. It runs each id once. */
    private fun flushOutbox() {
        for (item in store.outbox(computer.id).filter { it.state != OutboxItem.State.failed }) {
            // A decision an older version of the app queued: not sent late (rule 1).
            if (item.command.isLive) {
                store.mark(item.id, OutboxItem.State.failed, "commandUnconfirmed")
                emit(Change.Outbox)
            } else transmit(item)
        }
    }

    private fun transmit(item: OutboxItem): Boolean {
        if (!imagesUp(item)) return false
        return sendPlain(PhoneMessage.Run(item.id, item.at, item.command).toJson(), item.id, item.command.isLive)
    }

    /**
     * Whether the images of a queued message are on the server. When not, seals them onto it one after another and sends
     * the message once they're up: the computer fetches them when it runs it. When the server won't keep one, or this
     * phone no longer has it, the message fails with why.
     */
    private fun imagesUp(item: OutboxItem): Boolean {
        val waiting = item.command.images.filter { it.key != null && it.id !in uploaded }
        if (waiting.isEmpty()) return true
        // Already going up (sent again while reconnecting): that one sends the message.
        if (item.id in uploadState.value) return false
        val total = item.command.images.size
        fun progress(done: Int?) {
            uploadState.value = if (done == null) uploadState.value - item.id else uploadState.value + (item.id to done)
            emit(Change.Outbox)
        }
        progress(total - waiting.size)
        scope.launch {
            try {
                for (image in waiting) {
                    val data = images?.data(image)
                    val key = image.key?.let { runCatching { Base64.getDecoder().decode(it) }.getOrNull() }
                    if (data == null || key == null) throw AppError("imageUnavailable")
                    imageServer.putImage(image.id, ImageSeal.seal(data, key, image.id), computer.id, token)
                    uploaded += image.id
                    progress((uploadState.value[item.id] ?: 0) + 1)
                }
                progress(null)
                if (linkState.value is Link.Connected) transmit(item)
            } catch (error: AppError) {
                progress(null)
                if (error != AppError.network) {
                    store.mark(item.id, OutboxItem.State.failed, error.code)
                    emit(Change.Outbox)
                }
            }
        }
        return false
    }

    private fun request(message: PhoneMessage) {
        send(message, UUID.randomUUID().toString())
    }

    private fun send(message: PhoneMessage, id: String): Boolean = sendPlain(message.toJson(), id)

    private fun sendPlain(json: JsonObject, id: String, transient: Boolean = false): Boolean {
        val connection = connection ?: return false
        val body = channel.seal(json.toString().toByteArray(), id, computer.deviceId, computer.id)
        val sent = connection.send(RelayFrames.send(computer.id, id, body, transient))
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
