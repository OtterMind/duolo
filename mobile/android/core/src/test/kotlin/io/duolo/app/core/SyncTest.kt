package io.duolo.app.core

import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.async
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.runBlocking
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.contentOrNull
import kotlinx.serialization.json.int
import kotlinx.serialization.json.jsonArray
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import kotlinx.serialization.json.long
import kotlinx.serialization.json.longOrNull
import org.bouncycastle.crypto.agreement.X25519Agreement
import org.bouncycastle.crypto.digests.SHA256Digest
import org.bouncycastle.crypto.generators.HKDFBytesGenerator
import org.bouncycastle.crypto.modes.ChaCha20Poly1305
import org.bouncycastle.crypto.params.AEADParameters
import org.bouncycastle.crypto.params.HKDFParameters
import org.bouncycastle.crypto.params.KeyParameter
import org.bouncycastle.crypto.params.X25519PrivateKeyParameters
import org.bouncycastle.crypto.params.X25519PublicKeyParameters
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Assert.fail
import org.junit.Test
import java.io.File
import java.util.Base64
import java.util.UUID
import java.util.concurrent.CopyOnWriteArrayList
import java.util.concurrent.atomic.AtomicInteger

private fun JsonObject.text(key: String) = this[key]?.jsonPrimitive?.contentOrNull

/** 假的服务器：手机发来的记下来，想让手机收到什么就 `push`。 */
private class FakeRelay : RelayTransport {
    val opens = AtomicInteger()
    private var greeted = 0

    @Volatile
    var refuse = false

    /** Answers pings as the server does; off for a connection that went dead. */
    @Volatile
    var answersPings = true

    @Volatile
    private var inbox = Channel<String>(Channel.UNLIMITED)
    val sent = CopyOnWriteArrayList<JsonObject>()

    override suspend fun open(server: String, token: String): RelayConnection {
        val mine = Channel<String>(Channel.UNLIMITED)
        inbox = mine
        opens.incrementAndGet()
        if (refuse) throw RelayClosed(0)
        return object : RelayConnection {
            override fun send(text: String): Boolean {
                val frame = WireJson.parseToJsonElement(text).jsonObject
                sent += frame
                // As the server does.
                if (frame.text("type") == "ping" && answersPings) mine.trySend("""{"type":"pong"}""")
                return true
            }

            override suspend fun receive() = mine.receive()
            override fun close() {
                mine.close(RelayClosed(1001))
            }
        }
    }

    /** 等手机连上（上次打过招呼之后新的一条连接）。 */
    suspend fun waitForConnection() {
        until("a new connection") { opens.get() > greeted }
        greeted = opens.get()
    }

    fun push(frame: String) {
        inbox.trySend(frame)
    }

    fun drop(code: Int) {
        inbox.close(RelayClosed(code))
    }
}

/** 手机和假电脑的一整套。 */
/** A request whose answer the test may never give: it waits on its own, not holding the test up. */
private fun background(body: suspend () -> Unit) = CoroutineScope(Dispatchers.Default).async { body() }

private class Rig(
    timing: SyncEngine.Timing = SyncEngine.Timing(backoff = { 5L }),
    val store: LocalStore = LocalStore(JdbcDb()),
    images: ImageStore? = null,
    imageServer: ImageServer = ImageServer { _, _, _, _ -> error("no images expected") },
) {
    val relay = FakeRelay()
    val engine: SyncEngine
    private val toPhone: ByteArray
    private val fromPhone: ByteArray

    init {
        val desktop = DeviceKey()
        val phone = DeviceKey()
        val secret = ByteArray(32) { it.toByte() }
        val b64 = Base64.getEncoder()
        val computer = Computer("mac", "MacBook Pro", "mac", "https://relay.test", "phone", b64.encodeToString(desktop.publicKey))
        store.add(computer, 0)
        engine = SyncEngine(
            computer, Secrets("t", b64.encodeToString(phone.privateKey), b64.encodeToString(secret)), store, relay, timing.copy(), now = { 1000 },
            images = images, imageServer = imageServer,
        )
        val shared = ByteArray(32)
        X25519Agreement().apply { init(X25519PrivateKeyParameters(desktop.privateKey, 0)) }
            .calculateAgreement(X25519PublicKeyParameters(phone.publicKey, 0), shared, 0)
        fun key(d: String) = ByteArray(32).also {
            HKDFBytesGenerator(SHA256Digest()).apply {
                init(HKDFParameters(shared, secret, "duolo/v1 $d".toByteArray() + desktop.publicKey + phone.publicKey))
                generateBytes(it, 0, 32)
            }
        }
        toPhone = key("desktop->phone")
        fromPhone = key("phone->desktop")
    }

    private fun chacha(encrypt: Boolean, key: ByteArray, nonce: ByteArray, input: ByteArray, aad: String): ByteArray {
        val c = ChaCha20Poly1305()
        c.init(encrypt, AEADParameters(KeyParameter(key), 128, nonce, aad.toByteArray()))
        val out = ByteArray(c.getOutputSize(input.size))
        c.doFinal(out, c.processBytes(input, 0, input.size, out, 0))
        return out
    }

    suspend fun hello(online: Boolean) {
        relay.waitForConnection()
        relay.push("""{"type":"hello","peers":[{"id":"mac","name":"MacBook Pro","platform":"mac","online":$online}]}""")
    }

    /** 电脑发来一条消息。 */
    fun desktop(json: String, id: String = UUID.randomUUID().toString()) {
        val nonce = ByteArray(12) { 7 }
        val sealed = chacha(true, toPhone, nonce, json.toByteArray(), "duolo/v1\n$id\nmac\nphone")
        raw(id, Base64.getEncoder().encodeToString(byteArrayOf(1) + nonce + sealed))
    }

    fun raw(id: String, body: String) = relay.push("""{"type":"message","id":"$id","from":"mac","body":"$body","at":""}""")

    /** 手机发给电脑的，解开之后的内容。 */
    val received: List<JsonObject>
        get() = relay.sent.filter { it.text("type") == "send" }.map { f ->
            val data = Base64.getDecoder().decode(f.text("body"))
            val plain = chacha(false, fromPhone, data.copyOfRange(1, 13), data.copyOfRange(13, data.size), "duolo/v1\n${f.text("id")}\nphone\nmac")
            WireJson.parseToJsonElement(plain.decodeToString()).jsonObject
        }

    val acked: List<String> get() = relay.sent.filter { it.text("type") == "ack" }.flatMap { f -> f.getValue("ids").jsonArray.map { it.jsonPrimitive.content } }

    fun asked(type: String, after: Long? = null) =
        received.any { it.text("type") == type && (after == null || it["after"]?.jsonPrimitive?.longOrNull == after) }

    suspend fun online() {
        engine.start()
        hello(true)
        until("online") { engine.link.value == SyncEngine.Link.Connected(true) }
    }
}

private fun overview(rev: Int, vararg tasks: Pair<Int, Int>, state: String = "writing") = """{"v":1,"type":"overview","rev":$rev,"tasks":[${
    tasks.joinToString(",") { (id, seq) ->
        """{"id":$id,"project":"shop","title":"T","status":"${if (state == "written") "idle" else "running"}","state":"$state","writer":{"kind":"claude","name":"Claude"},"reviewer":{"kind":"codex","name":"Codex"},"updatedAt":1,"seq":$seq}"""
    }
}]}"""

private fun events(range: IntRange, latest: Int, request: String? = null) = """{"v":1,"type":"events","task":3,"events":[${
    range.joinToString(",") { """{"task":3,"seq":$it,"at":1,"type":"message","speaker":"agent","agent":0,"text":"m$it"}""" }
}],"latest":$latest${request?.let { ""","request":"$it"""" } ?: ""}}"""

private suspend fun errorOf(body: suspend () -> Unit): AppError? = try {
    body()
    null
} catch (e: AppError) {
    e
}

class SyncTest {
    private fun test(body: suspend kotlinx.coroutines.CoroutineScope.() -> Unit) = runBlocking { body() }

    @Test
    fun imagesGoUpBeforeTheirMessage() = test {
        val images = ImageStore(kotlin.io.path.createTempDirectory("duolo-images").toFile())
        val image = images.add(byteArrayOf(-1, -40, -1, 1, 2, 3), 4, 3)!!
        val kept = java.util.concurrent.ConcurrentHashMap<String, Pair<String, ByteArray>>()
        val rig = Rig(images = images, imageServer = { id, sealed, to, _ -> kept[id] = to to sealed })
        rig.engine.submit(Command.SendMessage(3, "", listOf(image)))
        rig.online()
        until("sent") { rig.received.any { it["command"]?.jsonObject?.get("images")?.jsonArray?.firstOrNull()?.jsonObject?.text("id") == image.id } }
        val (to, sealed) = kept.getValue(image.id)
        assertEquals("mac", to)
        assertArrayEquals(images.data(image), ImageSeal.open(sealed, Base64.getDecoder().decode(image.key), image.id))
        rig.engine.stop()
    }

    @Test
    fun imagesAreKeptOnlyInTheirFolder() {
        val images = ImageStore(kotlin.io.path.createTempDirectory("duolo-images").toFile())
        val image = images.add(byteArrayOf(-1, -40, -1, 1, 2, 3), 4, 3)!!
        assertTrue(images.file(image) != null)
        assertEquals(null, images.file(image.copy(id = "../../../shared_prefs/x")))
        assertEquals(null, images.file(image.copy(mime = "text/html")))
    }

    @Test
    fun aComputersFolderIsAPlainName() {
        assertEquals("mac-01_A", ImageStore.folderName("mac-01_A"))
        assertEquals(64, ImageStore.folderName("../..").length)
        assertTrue(!ImageStore.folderName("a/b").contains('/'))
        assertEquals("none", ImageStore.folderName(null))
    }

    @Test
    fun theOutboxKeepsTheOrderQueuedWithinAMillisecond() {
        val store = LocalStore(JdbcDb())
        store.add(Computer("mac", "Mac", "mac", "https://relay.test", "phone", ""), 0)
        store.enqueue(OutboxItem("zzz", Command.SendMessage(3, "look"), 5, OutboxItem.State.queued), "mac")
        store.enqueue(OutboxItem("aaa", Command.SendMessage(3, "and this"), 5, OutboxItem.State.queued), "mac")
        assertEquals(listOf("zzz", "aaa"), store.outbox("mac").map { it.id })
    }

    @Test
    fun imagesWaitingToGoAreNotTakenOutToMakeRoom() {
        val images = ImageStore(kotlin.io.path.createTempDirectory("duolo-images").toFile(), limit = 1)
        val old = System.currentTimeMillis() - 2 * ImageStore.DRAFT_AGE_MS
        val waiting = images.add(byteArrayOf(-1, -40, -1, 1), 1, 1)!!
        val draft = images.add(byteArrayOf(-1, -40, -1, 2), 1, 1)!!
        images.location(waiting)!!.setLastModified(old)
        images.add(byteArrayOf(-1, -40, -1, 3), 1, 1, keeping = setOf(waiting.id))
        assertTrue("its message is still to go", images.location(waiting)!!.isFile)
        assertTrue("just added: in the message being written", images.location(draft)!!.isFile)
        images.add(byteArrayOf(-1, -40, -1, 4), 1, 1)
        assertTrue("gone once sent", !images.location(waiting)!!.isFile)
    }

    @Test
    fun aBusyServerIsTriedAgainAndLaterMessagesKeepTheirPlace() = test {
        val images = ImageStore(kotlin.io.path.createTempDirectory("duolo-images").toFile())
        val image = images.add(byteArrayOf(-1, -40, -1, 1, 2, 3), 4, 3)!!
        val puts = java.util.concurrent.atomic.AtomicInteger()
        val rig = Rig(images = images, imageServer = { _, _, _, _ -> if (puts.incrementAndGet() <= 2) throw AppError.network })
        rig.engine.submit(Command.SendMessage(3, "look", listOf(image)))
        rig.engine.submit(Command.SendMessage(3, "and this"))
        rig.engine.submit(Command.SendMessage(4, "elsewhere"))
        rig.online()
        until("all sent") { rig.received.count { it.text("type") == "command" } == 3 }
        val texts = rig.received.filter { it.text("type") == "command" }.map { it["command"]!!.jsonObject.text("text") }
        assertTrue("$texts", texts.indexOf("look") < texts.indexOf("and this"))
        assertEquals("another task's doesn't wait: $texts", "elsewhere", texts.first())
        assertEquals(3, puts.get())
        rig.engine.stop()
    }

    @Test
    fun imagesGoUpAgainWhenTheComputerCouldNotGetThem() = test {
        val images = ImageStore(kotlin.io.path.createTempDirectory("duolo-images").toFile())
        val image = images.add(byteArrayOf(-1, -40, -1, 1, 2, 3), 4, 3)!!
        val puts = java.util.concurrent.atomic.AtomicInteger()
        val rig = Rig(images = images, imageServer = { _, _, _, _ -> puts.incrementAndGet() })
        rig.online()
        rig.engine.submit(Command.SendMessage(3, "look", listOf(image)))
        until("sent") { rig.received.any { it.text("type") == "command" } }
        val id = rig.store.outbox("mac").first().id
        rig.desktop("""{"v":1,"type":"result","id":"$id","result":{"ok":false,"error":"imageUnavailable"}}""")
        until("failed") { rig.store.outbox("mac").firstOrNull()?.state == OutboxItem.State.failed }
        rig.engine.retry(id)
        until("up again") { puts.get() == 2 }
        rig.engine.stop()
    }

    @Test
    fun aMessageFailsWhenTheServerWontKeepItsImage() = test {
        val images = ImageStore(kotlin.io.path.createTempDirectory("duolo-images").toFile())
        val image = images.add(byteArrayOf(-1, -40, -1, 1, 2, 3), 4, 3)!!
        val rig = Rig(images = images, imageServer = { _, _, _, _ -> throw AppError("blobQuotaExceeded") })
        rig.engine.submit(Command.SendMessage(3, "look", listOf(image)))
        rig.online()
        until("failed") { rig.store.outbox("mac").firstOrNull()?.error == "blobQuotaExceeded" }
        assertTrue("the message waits for its images", rig.received.none { it.text("type") == "command" })
        rig.engine.stop()
    }

    @Test
    fun whatWaitedBehindAMessageWhoseImagesFailedGoesOn() = test {
        val images = ImageStore(kotlin.io.path.createTempDirectory("duolo-images").toFile())
        val image = images.add(byteArrayOf(-1, -40, -1, 1, 2, 3), 4, 3)!!
        val rig = Rig(images = images, imageServer = { _, _, _, _ -> throw AppError("blobQuotaExceeded") })
        rig.engine.submit(Command.SendMessage(3, "look", listOf(image)))
        rig.engine.submit(Command.SendMessage(3, "and this"))
        rig.online()
        until("the text after it went") { rig.received.any { it["command"]?.jsonObject?.text("text") == "and this" } }
        assertEquals("blobQuotaExceeded", rig.store.outbox("mac").first { it.command.images.isNotEmpty() }.error)
        rig.engine.stop()
    }

    @Test
    fun anotherTasksMessageGoesWhileImagesGoUp() = test {
        val images = ImageStore(kotlin.io.path.createTempDirectory("duolo-images").toFile())
        val image = images.add(byteArrayOf(-1, -40, -1, 1, 2, 3), 4, 3)!!
        val going = CompletableDeferred<Unit>()
        val rig = Rig(images = images, imageServer = { _, _, _, _ -> going.await() })
        rig.online()
        rig.engine.submit(Command.SendMessage(3, "look", listOf(image)))
        rig.engine.submit(Command.SendMessage(4, "meanwhile"))
        fun texts() = rig.received.mapNotNull { it["command"]?.jsonObject?.text("text") }
        until("the other task's went") { "meanwhile" in texts() }
        assertTrue("the photo's waits for it", "look" !in texts())
        going.complete(Unit)
        until("the photo's went") { "look" in texts() }
        rig.engine.stop()
    }

    @Test
    fun heartbeatChecksTheStoredRevision() = test {
        val rig = Rig(SyncEngine.Timing(ping = 25))
        rig.online()
        rig.desktop(overview(5, 3 to 0))
        until("check stored revision") {
            rig.received.any { it.text("type") == "sync" && it["rev"]?.jsonPrimitive?.longOrNull == 5L }
        }
        // What it keeps outside the window goes with the other syncs, not the heartbeat's (docs/design/push-pacing.md, P5).
        assertEquals(JsonArray(emptyList()), rig.received.first { it.text("type") == "sync" }["older"])
        assertTrue(rig.received.filter { it.text("type") == "sync" && it["rev"]?.jsonPrimitive?.longOrNull == 5L }.all { "older" !in it })
        rig.desktop(overview(7, 3 to 0, state = "written"), "done")
        rig.desktop(overview(6, 3 to 0), "delayed")
        until("delayed snapshot handled") { "delayed" in rig.acked }
        assertEquals("written", rig.store.overview("mac")?.tasks?.first()?.state)
        rig.desktop(overview(8, 3 to 0), "resumed")
        until("resumed") { "resumed" in rig.acked }
        assertEquals("writing", rig.store.overview("mac")?.tasks?.first()?.state)
        rig.engine.stop()
    }

    /** To a computer that asks again (docs/design/push-pacing.md, P6), the heartbeat's sync says only the rev and isn't
     *  kept on the server; told to sync again, the phone says the rows it has and what it keeps. To one that doesn't,
     *  the heartbeat's has the window's rows. The same as on iOS. */
    @Test
    fun heartbeatSaysOnlyTheRevToAComputerThatAsksAgain() = test {
        val rig = Rig(SyncEngine.Timing(ping = 25))
        rig.online()
        fun rev(it: JsonObject) = it["rev"]?.jsonPrimitive?.longOrNull
        fun rows(it: JsonObject) = (it["rows"] as? JsonArray)?.size ?: 0
        rig.desktop("""{"v":1,"type":"overview","rev":4,"older":{},"tasks":[${task(3, "a")}]}""", "w")
        until("a heartbeat's sync with the rows") {
            rig.received.any { it.text("type") == "sync" && rev(it) == 4L && "older" !in it && rows(it) == 1 }
        }
        val asks = """{"v":1,"type":"overview","rev":5,"older":{},"features":["overview_ack","sync_again"],"tasks":[${task(3, "a")}]}"""
        rig.desktop(asks, "o")
        until("a heartbeat's sync") { rig.received.any { it.text("type") == "sync" && rev(it) == 5L && "older" !in it } }
        val frames = rig.relay.sent.filter { it.text("type") == "send" }
        for ((frame, message) in frames.zip(rig.received)) {
            if (message.text("type") != "sync" || "older" in message) continue
            assertTrue(frame.text("transient") == "true" && "ttl" !in frame)
            if (rev(message) == 5L) assertTrue("rows" !in message)
        }
        val before = rig.received.size
        rig.desktop("""{"v":1,"type":"sync_again"}""", "again")
        until("a sync in full") { rig.received.drop(before).any { it.text("type") == "sync" && "older" in it } }
        val full = rig.received.drop(before).first { it.text("type") == "sync" && "older" in it }
        assertEquals(listOf("a"), (full["rows"] as JsonArray).map { it.jsonObject.text("v") })
        rig.engine.stop()
    }

    /** A window's row. */
    private fun task(id: Int, v: String, state: String = "written", review: String = "") =
        """{"id":$id,"project":"shop","title":"T$id","status":"idle","state":"$state","writer":{"kind":"claude","name":"Claude"},""" +
            """"reviewer":{"kind":"codex","name":"Codex"},"updatedAt":$id,"seq":2,"v":"$v"$review}"""

    /** A window of the overview (docs/design/overview-size.md): a task that only left it keeps its conversation, a deleted
     *  one doesn't; findings waiting for a decision are read and filled in; older tasks come in pages; a sync says which
     *  rows the phone has. The same as on iOS. */
    @Test
    fun keepsAWindowOfTheOverview() = test {
        val rig = Rig()
        val brief = ""","review":{"finishedAt":1,"ok":false,"verdict":"issues","round":2,"brief":{"findings":2,"waiting":1,"unlooked":1,"v":"f1"}}"""
        val window = """{"v":1,"type":"overview","rev":1,"older":{"shop":1},"tasks":[${task(5, "a")},${task(6, "b")},${task(7, "c", "issues", brief)}]}"""
        for (id in listOf(5L, 6L)) {
            val event = TaskEvent.parse(WireJson.parseToJsonElement("""{"task":$id,"seq":1,"at":1,"type":"message","speaker":"agent","agent":0,"text":"m"}""").jsonObject)
            rig.store.append(listOf(event), id, 1, "mac")
        }
        rig.online()
        rig.desktop(window, "w1")
        // Findings waiting for a decision are read for the round the window counted them in.
        until("findings asked") { rig.received.any { it.text("type") == "review_round" && it["task"]?.jsonPrimitive?.longOrNull == 7L && it["round"]?.jsonPrimitive?.longOrNull == 2L } }
        val finding = """{"id":1,"severity":"critical","text":"Amounts use floats","fixed":false,"open":true}"""
        rig.desktop("""{"v":1,"type":"review_round","task":7,"round":2,"review":{"finishedAt":1,"ok":false,"verdict":"issues","round":2,"findings":[$finding]},"output":"x"}""")
        until("filled in") { rig.store.overview("mac")?.tasks?.firstOrNull { it.id == 7L }?.review?.findings?.size == 1 }
        assertEquals(1, rig.store.overview("mac")?.tasks?.firstOrNull { it.id == 7L }?.review?.waitingCount)
        // The task changes, its findings don't: they stay, and aren't asked for again.
        rig.desktop("""{"v":1,"type":"overview_patch","rev":2,"base":1,"tasks":[${task(7, "c2", "issues", brief)}]}""")
        until("task changed") { rig.store.overview("mac")?.rev == 2L }
        rig.engine.refresh()
        assertEquals(1, rig.store.overview("mac")?.tasks?.firstOrNull { it.id == 7L }?.review?.findings?.size)
        assertEquals(1, rig.received.count { it.text("type") == "review_round" })

        // 5 is older now, 6 is gone from the computer.
        rig.desktop("""{"v":1,"type":"overview_patch","rev":3,"base":2,"removed":[5,6],"deleted":[6]}""", "p2")
        // The engine saves the revision before it forgets the deleted task's events.
        until("patched and deleted") { rig.store.overview("mac")?.rev == 3L && rig.store.lastSeq("mac", 6) == 0L }
        assertTrue(rig.store.lastSeq("mac", 5) == 1L && rig.store.lastSeq("mac", 6) == 0L)
        // The one that left is still listed, as a page's row: the pages go on from older ones.
        assertEquals(listOf(7L, 5L), rig.store.overview("mac")?.tasks?.map { it.id })

        // Older tasks in pages, after the window's.
        background { rig.engine.loadOlderTasks(null) }
        until("page asked") { rig.asked("task_page") }
        rig.desktop("""{"v":1,"type":"task_page","tasks":[${task(2, "d")}],"more":true}""")
        until("page kept") { rig.store.overview("mac")?.tasks?.any { it.id == 2L } == true }
        background { rig.engine.loadOlderTasks(null) }
        until("next page") { rig.received.lastOrNull { it.text("type") == "task_page" }?.get("before")?.jsonObject?.get("id")?.jsonPrimitive?.longOrNull == 2L }

        // Tasks outside the window: 2 renamed, 5 gone from the computer; 9 was never read, and stays out.
        val renamed = task(2, "d2").replace("\"T2\"", "\"Renamed\"")
        rig.desktop("""{"v":1,"type":"overview_patch","rev":4,"base":3,"deleted":[5],"olderTasks":[$renamed,${task(9, "e")}]}""")
        // Waited for as a whole: the engine applies the patch, then forgets what went.
        until("older patched") { rig.store.overview("mac")?.let { it.rev == 4L && it.tasks.map { t -> t.id } == listOf(7L, 2L) } == true }
        assertEquals("Renamed", rig.store.overview("mac")?.tasks?.last()?.title)

        // Back again: the phone says which rows it has, in the window and outside it (docs/design/push-pacing.md, P5).
        rig.engine.refresh()
        until("rows") {
            rig.received.lastOrNull { it.text("type") == "sync" }?.get("rows")?.jsonArray?.map { it.jsonObject.getValue("id").jsonPrimitive.long } == listOf(7L)
        }
        val older = rig.received.last { it.text("type") == "sync" }.getValue("older").jsonArray.map {
            "${it.jsonObject.getValue("id").jsonPrimitive.long} ${it.jsonObject.getValue("v").jsonPrimitive.content}"
        }
        assertEquals(listOf("2 d2"), older)

        // A computer that doesn't know what it sent: the pages read before may be stale, and are read again.
        rig.desktop("""{"v":1,"type":"overview_patch","rev":5,"base":4,"set":{"older":{"shop":2}},"whole":true}""")
        until("whole patch") { rig.store.overview("mac")?.let { it.rev == 5L && it.tasks.map { t -> t.id } == listOf(7L) } == true }
        background { rig.engine.loadOlderTasks(null) }
        until("from the window's end") { rig.received.lastOrNull { it.text("type") == "task_page" }?.let { it["before"] == null } == true }

        // So does a whole window: they go on from where it ends now.
        rig.desktop("""{"v":1,"type":"task_page","tasks":[${task(2, "d2")}],"more":true}""")
        until("page kept again") { rig.store.overview("mac")?.tasks?.any { it.id == 2L } == true }
        rig.desktop("""{"v":1,"type":"overview","rev":6,"older":{"shop":2},"tasks":[${task(7, "c")}]}""")
        until("window") { rig.store.overview("mac")?.let { it.rev == 6L && it.tasks.map { t -> t.id } == listOf(7L) } == true }
        rig.engine.stop()
    }

    /** The states the plan history gave of tasks it had no rows for follow the patches: one gone is dropped (closed), one
     *  with a new row is kept as that row. The same as on iOS. */
    @Test
    fun planStatesFollowPatches() = test {
        val rig = Rig()
        val changes = mutableListOf<SyncEngine.Change>()
        // Subscribe before the relay can reply. The flow does not replay earlier changes.
        val watching = launch(start = CoroutineStart.UNDISPATCHED) { rig.engine.changes.collect { changes += it } }
        fun last() = changes.filterIsInstance<SyncEngine.Change.PlanStates>().lastOrNull()?.states
        rig.online()
        rig.desktop("""{"v":1,"type":"overview","rev":10,"older":{"shop":3},"tasks":[${task(7, "a")}]}""")
        until("window") { rig.store.overview("mac")?.rev == 10L }
        background { rig.engine.requestPlanHistory(null) }
        until("asked") { rig.asked("plan_history") }
        val request = rig.received.last { it.text("type") == "plan_history" }.text("request")
        val agent = """{"kind":"claude","name":"Claude"}"""
        val plan = """{"id":1,"title":"P","createdAt":1,"items":[{"title":"x","writer":$agent,"reviewer":$agent,"created":5},""" +
            """{"title":"y","writer":$agent,"reviewer":$agent,"created":6}],"status":"approved"}"""
        rig.desktop("""{"v":1,"type":"plan_history","plans":[$plan],"states":{"5":"issues","6":"writing"},"issues":{"5":3},"more":false,"rev":10,"request":"$request"}""")
        until("states") { last() == mapOf(5L to PlanTaskState("issues", 3), 6L to PlanTaskState("writing")) }
        // Said with each sync, for the computer to tell it when they change or go.
        rig.engine.refresh()
        until("said") { rig.received.lastOrNull { it.text("type") == "sync" }?.get("olderStates")?.jsonObject?.get("5")?.jsonPrimitive?.content == "issues" }
        assertEquals("writing", rig.received.last { it.text("type") == "sync" }.getValue("olderStates").jsonObject.getValue("6").jsonPrimitive.content)
        // With how many issues: a review again with as many found but other ones still says issues.
        assertEquals("""{"5":3}""", rig.received.last { it.text("type") == "sync" }["olderIssues"].toString())
        // A page gives 6's row: the sync says the row and not the state as well, so each task counts once.
        background { rig.engine.loadOlderTasks(null) }
        until("page asked") { rig.asked("task_page") }
        rig.desktop("""{"v":1,"type":"task_page","tasks":[${task(6, "w")}],"more":true}""")
        until("page kept") { rig.store.overview("mac")?.tasks?.any { it.id == 6L } == true }
        rig.engine.refresh()
        until("row said") { rig.received.lastOrNull { it.text("type") == "sync" }?.get("older")?.jsonArray?.any { it.jsonObject["id"]?.jsonPrimitive?.longOrNull == 6L } == true }
        assertEquals(setOf("5"), rig.received.last { it.text("type") == "sync" }.getValue("olderStates").jsonObject.keys)
        rig.desktop("""{"v":1,"type":"overview_patch","rev":11,"base":10,"deleted":[5],"olderTasks":[${task(6, "b", "passed")}]}""")
        until("followed") { last() == emptyMap<Long, PlanTaskState>() }
        assertEquals("passed", rig.store.overview("mac")?.tasks?.firstOrNull { it.id == 6L }?.state)
        watching.cancel()
        rig.engine.stop()
    }

    /** To a computer that waits for it, the phone says it has each overview and patch (docs/design/push-pacing.md, P2);
     *  to one that doesn't, it says nothing. The same as on iOS. */
    @Test
    fun saysItHasEachOverview() = test {
        val rig = Rig()
        fun acks() = rig.received.filter { it.text("type") == "overview_ack" }.map { it["rev"]?.jsonPrimitive?.longOrNull }
        rig.online()
        rig.desktop("""{"v":1,"type":"overview","rev":1,"features":["overview_ack"],"tasks":[${task(7, "a")}]}""")
        until("acked") { acks() == listOf(1L) }
        rig.desktop("""{"v":1,"type":"overview_patch","rev":2,"base":1,"tasks":[${task(7, "b")}]}""")
        until("patch acked") { acks() == listOf(1L, 2L) }
        rig.desktop("""{"v":1,"type":"overview_patch","rev":3,"base":2,"set":{"features":[]}}""")
        until("patched") { rig.store.overview("mac")?.rev == 3L }
        rig.desktop("""{"v":1,"type":"overview","rev":4,"tasks":[${task(7, "c")}]}""")
        until("saved") { rig.store.overview("mac")?.rev == 4L }
        assertEquals("a computer that doesn't wait for them", listOf(1L, 2L), acks())
        rig.engine.stop()
    }

    /** A round that finds what the last one did has findings of the same version: they are read for it all the same. The
     *  same as on iOS. */
    @Test
    fun aRoundThatFindsTheSameIsReadForItself() = test {
        val rig = Rig()
        fun brief(round: Int) =
            ""","review":{"finishedAt":1,"ok":false,"verdict":"issues","round":$round,"brief":{"findings":1,"waiting":1,"unlooked":1,"v":"f1"}}"""
        fun answer(round: Int): String {
            val finding = """{"id":1,"severity":"critical","text":"Amounts use floats","fixed":false,"open":true}"""
            return """{"v":1,"type":"review_round","task":7,"round":$round,"review":{"finishedAt":1,"ok":false,"verdict":"issues","round":$round,"findings":[$finding]},"output":"x"}"""
        }
        fun asked(round: Int) = rig.received.any { it.text("type") == "review_round" && it["round"]?.jsonPrimitive?.longOrNull == round.toLong() }
        fun findings() = rig.store.overview("mac")?.tasks?.firstOrNull { it.id == 7L }?.review?.findings?.size
        rig.online()
        rig.desktop("""{"v":1,"type":"overview","rev":1,"older":{},"tasks":[${task(7, "a", "issues", brief(1))}]}""")
        until("round 1 asked") { asked(1) }
        rig.desktop(answer(1))
        until("round 1 filled in") { findings() == 1 }
        rig.desktop("""{"v":1,"type":"overview_patch","rev":2,"base":1,"tasks":[${task(7, "b", "issues", brief(2))}]}""")
        until("round 2 asked") { asked(2) }
        rig.desktop(answer(2))
        until("round 2 filled in") { findings() == 1 }
        rig.engine.stop()
    }

    /** A page read before a patch doesn't undo it: a task the patch had gone stays gone, one it changed is as it had it
     *  (read before or not). One read after is kept; ones asked for before a whole window aren't, whenever read. The same
     *  as on iOS. */
    @Test
    fun aPageReadBeforeAPatchDoesNotUndoIt() = test {
        val rig = Rig()
        var asked = 0
        /** The name of the next page or plan history the phone asks for. */
        suspend fun ask(type: String): String {
            until("asked") { rig.received.count { it.text("type") == "task_page" || it.text("type") == "plan_history" } > asked }
            asked += 1
            val request = rig.received.lastOrNull { it.text("type") == type }?.text("request")
            assertNotNull(request)
            return request.orEmpty()
        }
        rig.online()
        rig.desktop("""{"v":1,"type":"overview","rev":10,"older":{"shop":3},"tasks":[${task(7, "a")}]}""")
        until("window") { rig.store.overview("mac")?.rev == 10L }
        background { rig.engine.loadOlderTasks(null) }
        var request = ask("task_page")
        rig.desktop("""{"v":1,"type":"task_page","tasks":[${task(5, "b")},${task(4, "c")}],"more":true,"rev":10,"request":"$request"}""")
        until("page") { rig.store.overview("mac")?.tasks?.size == 3 }
        // Plans asked for; meanwhile 5 is gone, 4 and 6 (not read yet) renamed; then the plans, read before that.
        background { rig.engine.requestPlanHistory(null) }
        request = ask("plan_history")
        val renamed = task(4, "c2").replace("\"T4\"", "\"Renamed\"")
        val six = task(6, "f2").replace("\"T6\"", "\"Six\"")
        rig.desktop("""{"v":1,"type":"overview_patch","rev":12,"base":10,"deleted":[5],"olderTasks":[$renamed,$six]}""")
        until("patched") { rig.store.overview("mac")?.rev == 12L }
        val agent = """{"kind":"claude","name":"Claude"}"""
        val plan = """{"id":1,"title":"P","createdAt":1,"items":[{"title":"x","writer":$agent,"reviewer":$agent,"created":5},""" +
            """{"title":"y","writer":$agent,"reviewer":$agent,"created":4}],"status":"approved"}"""
        rig.desktop("""{"v":1,"type":"plan_history","plans":[$plan],"tasks":[${task(5, "b")},${task(4, "c")},${task(6, "f")}],"more":false,"rev":11,"request":"$request"}""")
        background { rig.engine.loadOlderTasks(null) }
        request = ask("task_page")
        rig.desktop("""{"v":1,"type":"task_page","tasks":[${task(3, "d")}],"more":false,"rev":12,"request":"$request"}""")
        until("later page") { rig.store.overview("mac")?.tasks?.any { it.id == 3L } == true }
        assertEquals(setOf(7L, 4L, 6L, 3L), rig.store.overview("mac")?.tasks?.map { it.id }?.toSet())
        assertEquals("Renamed", rig.store.overview("mac")?.tasks?.firstOrNull { it.id == 4L }?.title)
        assertEquals("Six", rig.store.overview("mac")?.tasks?.firstOrNull { it.id == 6L }?.title)

        // Asked for, then a whole window: those answers are dropped, though read after it, and the pages go on from its end.
        background { rig.engine.loadOlderTasks(null) }
        val page = ask("task_page")
        background { rig.engine.requestPlanHistory(null) }
        val plans = ask("plan_history")
        rig.desktop("""{"v":1,"type":"overview","rev":20,"older":{"shop":3},"tasks":[${task(7, "a")}]}""")
        until("whole window") { rig.store.overview("mac")?.rev == 20L }
        rig.desktop("""{"v":1,"type":"task_page","tasks":[${task(2, "g")}],"more":false,"rev":21,"request":"$page"}""")
        rig.desktop("""{"v":1,"type":"plan_history","plans":[$plan],"tasks":[${task(8, "h")}],"more":false,"rev":21,"request":"$plans"}""")
        background { rig.engine.loadOlderTasks(null) }
        request = ask("task_page")
        assertNull(rig.received.lastOrNull { it.text("type") == "task_page" }?.get("before"))
        rig.desktop("""{"v":1,"type":"task_page","tasks":[${task(1, "i")}],"more":true,"rev":21,"request":"$request"}""")
        until("page after it") { rig.store.overview("mac")?.tasks?.any { it.id == 1L } == true }
        assertEquals(setOf(7L, 1L), rig.store.overview("mac")?.tasks?.map { it.id }?.toSet())
        background { rig.engine.loadOlderTasks(null) }
        until("from the page after it") {
            rig.received.lastOrNull { it.text("type") == "task_page" }?.get("before")?.jsonObject?.get("id")?.jsonPrimitive?.longOrNull == 1L
        }
        rig.engine.stop()
    }

    @Test
    fun asksForAnOverviewWhenTheComputerIsOnline() = test {
        val rig = Rig()
        rig.online()
        until("sync") { rig.asked("sync") }
        rig.desktop(overview(1, 3 to 0), "o1")
        until("ack") { "o1" in rig.acked }
        assertEquals(listOf(3L), rig.store.overview("mac")?.tasks?.map { it.id })
        rig.engine.stop()
    }

    @Test
    fun doesNotQueueRequestsForAComputerThatIsOffline() = test {
        val rig = Rig()
        rig.engine.start()
        rig.hello(false)
        until("connected") { rig.engine.link.value == SyncEngine.Link.Connected(false) }
        delay(50)
        assertTrue(rig.received.isEmpty())
        rig.relay.push("""{"type":"presence","device":"mac","online":true}""")
        until("sync") { rig.asked("sync") }
        rig.engine.stop()
    }

    @Test
    fun olderOverviewsAreIgnored() = test {
        val rig = Rig()
        rig.online()
        rig.desktop(overview(5, 3 to 0), "new")
        rig.desktop(overview(4, 9 to 0), "old")
        until("acks") { rig.acked.containsAll(listOf("new", "old")) }
        assertEquals(listOf(3L), rig.store.overview("mac")?.tasks?.map { it.id })
        rig.engine.stop()
    }

    @Test
    fun eventsSurviveDuplicatesGapsAndPaging() = test {
        val rig = Rig()
        rig.online()
        rig.desktop(overview(1, 3 to 6), "o")
        until("overview") { "o" in rig.acked }
        rig.engine.open(3)
        until("fetch") { rig.asked("fetch", 0) }
        rig.desktop(events(1..2, 6), "a")
        until("next page") { rig.asked("fetch", 2) }
        rig.desktop(events(1..3, 6), "dup")
        rig.desktop(events(6..6, 6), "gap")
        until("refetch") { rig.asked("fetch", 3) && "gap" in rig.acked }
        assertEquals("跳号的不能存", 3L, rig.store.lastSeq("mac", 3))
        rig.desktop(events(4..6, 6), "rest")
        until("all") { rig.store.lastSeq("mac", 3) == 6L }
        assertEquals((1L..6L).toList(), rig.store.events("mac", 3).map { it.seq })
        rig.engine.stop()
    }

    @Test
    fun aNewEventPushedBeforeTheFirstPageDoesNotHideTheHistory() = test {
        val rig = Rig()
        rig.online()
        rig.desktop(overview(1, 3 to 6), "o")
        until("overview") { "o" in rig.acked }
        rig.engine.open(3)
        until("fetch") { rig.asked("fetch", 0) }
        // Agent 正在写：要的那一段回来之前，电脑先推来一条新的。
        rig.desktop(events(7..7, 7), "push")
        until("push acked") { "push" in rig.acked }
        assertEquals("先不存，免得把前面的当成旧的丢掉", 0L, rig.store.lastSeq("mac", 3))
        rig.desktop(events(1..6, 7), "page")
        until("the rest") { rig.asked("fetch", 6) }
        rig.desktop(events(7..7, 7), "rest")
        until("all") { rig.store.lastSeq("mac", 3) == 7L }
        assertEquals((1L..7L).toList(), rig.store.events("mac", 3).map { it.seq })
        rig.engine.stop()
    }

    /** The first page of the open task can be lost on the way (the computer drops what it can't send at once): with
     *  nothing stored there is no gap to find, so it is asked for again until it comes, and no more after. */
    @Test
    fun aLostFirstPageIsAskedForAgain() = test {
        val rig = Rig(SyncEngine.Timing(backoff = { 5L }, fetchAgain = 50))
        rig.online()
        rig.desktop(overview(1, 3 to 6), "o")
        until("overview") { "o" in rig.acked }
        fun asked() = rig.received.count { it.text("type") == "fetch" && it["task"]?.jsonPrimitive?.longOrNull == 3L }
        rig.engine.open(3)
        until("fetch") { asked() >= 1 }
        until("asked again") { asked() >= 2 }
        rig.desktop(events(1..6, 6), "page")
        until("stored") { rig.store.lastSeq("mac", 3) == 6L }
        val after = asked()
        delay(200)
        assertEquals("answered: not asked again", after, asked())
        rig.engine.stop()
    }

    /** A first page names the fetch it answers: the answer to an earlier ask for the task is taken too, events pushed
     *  meanwhile aren't, nor a page named for an ask this phone didn't make. */
    @Test
    fun aFirstPageIsKnownByTheNameOfItsFetch() = test {
        val rig = Rig(SyncEngine.Timing(backoff = { 5L }, fetchAgain = 50))
        rig.online()
        rig.desktop(overview(1, 3 to 6), "o")
        until("overview") { "o" in rig.acked }
        fun names() = rig.received.filter { it.text("type") == "fetch" && it["task"]?.jsonPrimitive?.longOrNull == 3L }.map { it.text("request") }
        rig.engine.open(3)
        until("asked twice") { names().size >= 2 }
        val first = names()[0]
        assertTrue("each ask has its own name", first != null && names()[1] != first)
        rig.desktop(events(6..6, 6), "push")
        rig.desktop(events(1..6, 6, "x9"), "stranger")
        until("both acked") { "push" in rig.acked && "stranger" in rig.acked }
        assertEquals(0L, rig.store.lastSeq("mac", 3))
        rig.desktop(events(1..6, 6, first), "page")
        until("stored") { rig.store.lastSeq("mac", 3) == 6L }
        val asked = names().size
        delay(200)
        assertEquals("answered: not asked again", asked, names().size)
        rig.engine.stop()
    }

    @Test
    fun recentTasksAreFetchedBeforeTheyAreOpened() = test {
        val rig = Rig()
        rig.online()
        rig.desktop(overview(1, 3 to 6, 4 to 0), "o")
        // 没打开也先取回来，点进去马上有内容；还没有事件的不要。
        fun fetched(task: Long) = rig.received.any { it.text("type") == "fetch" && it["task"]?.jsonPrimitive?.longOrNull == task }
        until("warm fetch") { fetched(3) }
        rig.desktop(events(1..6, 6), "page")
        until("stored") { rig.store.lastSeq("mac", 3) == 6L }
        assertTrue(!fetched(4))
        // 之后推来的新事件接着存。
        rig.desktop(events(7..7, 7), "push")
        until("kept up") { rig.store.lastSeq("mac", 3) == 7L }
        rig.engine.stop()
    }

    @Test
    fun startsOverWhenTheComputerLostItsHistory() = test {
        val rig = Rig()
        rig.online()
        rig.engine.open(3)
        rig.desktop(events(1..9, 9))
        until("first") { rig.store.lastSeq("mac", 3) == 9L }
        rig.desktop(events(1..2, 2))
        until("reset") { rig.store.lastSeq("mac", 3) == 2L }
        rig.desktop(events(3..9, 9))
        until("grew") { rig.store.lastSeq("mac", 3) == 9L }
        // Started over again, and the phone missed the start: it asks from the first, and takes the answer.
        rig.desktop(events(4..4, 4))
        until("asked from the start") { rig.asked("fetch", after = 0) }
        rig.desktop(events(1..4, 4))
        until("filled") { rig.store.lastSeq("mac", 3) == 4L }
        rig.engine.stop()
    }

    @Test
    fun closedTasksAreForgotten() = test {
        val rig = Rig()
        rig.online()
        rig.engine.open(3)
        rig.desktop(overview(1, 3 to 2))
        rig.desktop(events(1..2, 2))
        until("events") { rig.store.lastSeq("mac", 3) == 2L }
        rig.desktop(overview(2))
        until("gone") { rig.store.lastSeq("mac", 3) == 0L }
        rig.engine.stop()
    }

    @Test
    fun badAndUnknownMessagesDoNotStopTheStream() = test {
        val rig = Rig()
        rig.online()
        rig.raw("bad", "AQAAAA==")
        rig.desktop("""{"v":1,"type":"hologram"}""", "x")
        rig.desktop("not json", "y")
        rig.desktop(overview(1, 3 to 0), "good")
        until("all acked") { rig.acked.containsAll(listOf("bad", "x", "y", "good")) }
        assertTrue(rig.store.overview("mac") != null)
        rig.engine.stop()
    }

    @Test
    fun intentsGoOutWithTheSameIdUntilAnswered() = test {
        val rig = Rig()
        rig.engine.submit(Command.SendMessage(3, "hi"))
        val id = rig.store.outbox("mac")[0].id
        fun times() = rig.relay.sent.count { it.text("id") == id }
        rig.engine.start()
        rig.hello(false)
        until("sent") { times() == 1 }
        // 还没收到 sent 就断了：重连后用同一个编号再发。
        rig.relay.drop(1006)
        until("reconnect") { rig.relay.opens.get() == 2 }
        rig.hello(false)
        until("resent") { times() == 2 }
        rig.relay.push("""{"type":"sent","id":"$id"}""")
        until("marked") { rig.store.outbox("mac")[0].state == OutboxItem.State.sent }
        // The server took it but no result came: the computer may have quit after taking it from its mailbox. Sent
        // again with the same id on the next connection (it runs each id once), until the result comes.
        rig.relay.push("""{"type":"presence","device":"mac","online":true}""")
        until("resent once more") { times() == 3 }
        // The mailbox is full this time: the first one may still have been run, so it isn't failed but goes again.
        rig.relay.push("""{"type":"error","code":"mailboxFull","id":"$id"}""")
        rig.relay.push("""{"type":"presence","device":"mac","online":true}""")
        until("still sent") { times() == 4 }
        assertEquals(OutboxItem.State.sent, rig.store.outbox("mac")[0].state)
        rig.desktop("""{"v":1,"type":"result","id":"$id","result":{"ok":true}}""")
        until("done") { rig.store.outbox("mac").isEmpty() }
        assertEquals(4, times())
        rig.engine.stop()
    }

    /** A full mailbox on a task to make, with no word whether an earlier sending got through: kept with its id, never
     *  failed for a retry that would make a second one. Same as iOS. */
    @Test
    fun aFullMailboxDoesNotFailATaskToMake() = test {
        val rig = Rig()
        rig.online()
        rig.engine.submit(Command.CreateTask("p", "go"))
        val id = rig.store.outbox("mac")[0].id
        fun times() = rig.relay.sent.count { it.text("id") == id }
        until("sent") { times() == 1 }
        rig.relay.push("""{"type":"error","code":"mailboxFull","id":"$id"}""")
        rig.relay.push("""{"type":"presence","device":"mac","online":true}""")
        until("sent again") { times() == 2 }
        assertTrue(rig.store.outbox("mac")[0].state != OutboxItem.State.failed)
        rig.engine.stop()
    }

    @Test
    fun rejectedCommandsStayVisibleAndCanBeRetried() = test {
        val rig = Rig()
        rig.online()
        rig.engine.submit(Command.CloseTask(3))
        val id = rig.store.outbox("mac")[0].id
        rig.desktop("""{"v":1,"type":"result","id":"$id","result":{"ok":false,"error":"taskNotFound"}}""")
        until("failed") { rig.store.outbox("mac").firstOrNull()?.state == OutboxItem.State.failed }
        assertEquals("taskNotFound", rig.store.outbox("mac")[0].error)
        rig.engine.retry(id)
        val again = rig.store.outbox("mac")
        assertTrue(again.size == 1 && again[0].id != id && again[0].state == OutboxItem.State.queued)
        rig.engine.stop()
    }

    /** A task made whose agent didn't start isn't made again; a command the computer took and then forgot can't be
     *  called done or expired. */
    @Test
    fun madeButNotStartedIsKeptAndForgottenIsUnsure() = test {
        val rig = Rig()
        rig.online()
        rig.engine.submit(Command.CreateTask("p", "go"))
        val made = rig.store.outbox("mac")[0].id
        rig.desktop("""{"v":1,"type":"result","id":"$made","result":{"ok":false,"task":9,"error":"internal"}}""")
        until("kept") { rig.store.outbox("mac").isEmpty() }

        rig.engine.submit(Command.CloseTask(3))
        val id = rig.store.outbox("mac")[0].id
        rig.relay.push("""{"type":"sent","id":"$id"}""")
        until("marked") { rig.store.outbox("mac")[0].state == OutboxItem.State.sent }
        rig.desktop("""{"v":1,"type":"result","id":"$id","result":{"ok":false,"error":"commandExpired"}}""")
        until("unsure") { rig.store.outbox("mac").firstOrNull()?.state == OutboxItem.State.failed }
        assertEquals("noReply", rig.store.outbox("mac")[0].error)
        rig.engine.stop()
    }

    /** A round asked for while the computer is away is asked for once it is back; a host that couldn't be asked keeps
     *  nothing and says so. */
    /** A task with nothing yet answers its first fetch with no events: not asked again, and what is pushed next is its
     *  first page. */
    @Test
    fun anEmptyFirstPageIsNotAskedForAgain() = test {
        val rig = Rig(SyncEngine.Timing(backoff = { 5L }, fetchAgain = 50))
        rig.online()
        rig.desktop(overview(1, 3 to 0), "o")
        until("overview") { "o" in rig.acked }
        fun names() = rig.received.filter { it.text("type") == "fetch" && it["task"]?.jsonPrimitive?.longOrNull == 3L }.map { it.text("request") }
        rig.engine.open(3)
        until("fetch") { names().size == 1 }
        rig.desktop("""{"v":1,"type":"events","task":3,"events":[],"latest":0,"request":"${names()[0]}"}""", "empty")
        until("acked") { "empty" in rig.acked }
        delay(200)
        assertEquals("answered: not asked again", 1, names().size)
        rig.desktop(events(1..1, 1), "push")
        until("stored") { rig.store.lastSeq("mac", 3) == 1L }
        rig.engine.stop()
    }

    /** So does one from a computer that doesn't name its answers: nothing is pushed empty. */
    @Test
    fun anUnnamedEmptyFirstPageIsNotAskedForAgain() = test {
        val rig = Rig(SyncEngine.Timing(backoff = { 5L }, fetchAgain = 50))
        rig.online()
        rig.desktop(overview(1, 3 to 0), "o")
        until("overview") { "o" in rig.acked }
        fun asked() = rig.received.count { it.text("type") == "fetch" && it["task"]?.jsonPrimitive?.longOrNull == 3L }
        rig.engine.open(3)
        until("fetch") { asked() == 1 }
        rig.desktop("""{"v":1,"type":"events","task":3,"events":[],"latest":0}""", "empty")
        until("acked") { "empty" in rig.acked }
        delay(200)
        assertEquals("answered: not asked again", 1, asked())
        rig.engine.stop()
    }

    /** A request whose asker stopped waiting isn't sent again on the next connection. */
    @Test
    fun aCancelledRequestIsNotSentAgain() = test {
        val rig = Rig()
        rig.online()
        val waiting = background { rig.engine.requestTokenUsage(7, "t-1") }
        until("asked") { rig.received.any { it.text("type") == "token_usage" } }
        waiting.cancel()
        delay(50)
        rig.relay.drop(1006)
        until("reconnect") { rig.relay.opens.get() == 2 }
        rig.hello(true)
        until("synced again") { rig.received.count { it.text("type") == "sync" } >= 2 }
        delay(100)
        assertEquals(1, rig.received.count { it.text("type") == "token_usage" })
        rig.engine.stop()
    }

    /** An empty first page from a computer that has more by then (pushed while it read) asks for those. */
    @Test
    fun anEmptyFirstPageBehindTheComputerAsksAgain() = test {
        val rig = Rig()
        rig.online()
        rig.desktop(overview(1, 3 to 0), "o")
        until("overview") { "o" in rig.acked }
        fun names() = rig.received.filter { it.text("type") == "fetch" && it["task"]?.jsonPrimitive?.longOrNull == 3L }.map { it.text("request") }
        rig.engine.open(3)
        until("fetch") { names().size == 1 }
        rig.desktop("""{"v":1,"type":"events","task":3,"events":[],"latest":1,"request":"${names()[0]}"}""")
        until("asked again") { names().size == 2 }
        rig.desktop(events(1..1, 1, names()[1]))
        until("stored") { rig.store.lastSeq("mac", 3) == 1L }
        rig.engine.stop()
    }

    /** After an empty first page, a push past what comes next (the one before it lost) asks for the ones between. */
    @Test
    fun aPushPastAnEmptyFirstPageAsksForTheGap() = test {
        val rig = Rig()
        rig.online()
        rig.desktop(overview(1, 3 to 0), "o")
        until("overview") { "o" in rig.acked }
        fun names() = rig.received.filter { it.text("type") == "fetch" && it["task"]?.jsonPrimitive?.longOrNull == 3L }.map { it.text("request") }
        rig.engine.open(3)
        until("fetch") { names().size == 1 }
        rig.desktop("""{"v":1,"type":"events","task":3,"events":[],"latest":0,"request":"${names()[0]}"}""")
        rig.desktop(events(2..2, 2))
        until("asked again") { names().size == 2 }
        rig.desktop(events(1..2, 2, names()[1]))
        until("stored") { rig.store.lastSeq("mac", 3) == 2L }
        rig.engine.stop()
    }

    /** Unlinked, what waits is told at once. */
    @Test
    fun unlinkingEndsWhatWaits() = test {
        val rig = Rig()
        rig.online()
        val waiting = background { assertEquals(AppError.offlineToView, rig.engine.requestChanges(4)) }
        until("asked") { rig.received.any { it.text("type") == "changes" } }
        rig.relay.drop(4401)
        waiting.await()
    }

    /** A first page that comes once the task was left isn't kept: the task wasn't fetched ahead. */
    @Test
    fun aFirstPageAfterLeavingIsNotKept() = test {
        val rig = Rig()
        rig.online()
        // Opened before an overview came: not one of the recent tasks fetched ahead.
        rig.engine.open(3)
        until("fetch") { rig.received.any { it.text("type") == "fetch" } }
        val name = rig.received.last { it.text("type") == "fetch" }.text("request")
        rig.engine.open(null)
        rig.desktop(events(1..6, 6, name), "late")
        until("acked") { "late" in rig.acked }
        assertEquals(0L, rig.store.lastSeq("mac", 3))
        rig.engine.stop()
    }

    /** A round waiting when the connection comes back is asked for once, not again as a wanted round too. */
    @Test
    fun aWaitingRoundIsAskedForOnceOnReconnect() = test {
        val rig = Rig()
        background { rig.engine.requestReviewRound(4, 1) }
        delay(50)
        rig.online()
        until("asked") { rig.received.any { it.text("type") == "review_round" } }
        delay(100)
        assertEquals(1, rig.received.count { it.text("type") == "review_round" })
        rig.engine.stop()
    }

    /** Accounts from a computer that doesn't name its answers answer every accounts request waiting. */
    @Test
    fun unnamedAccountsAnswerAllThatWait() = test {
        val rig = Rig()
        rig.online()
        val first = background { assertNull(rig.engine.requestAccounts()) }
        val second = background { assertNull(rig.engine.requestAccounts(force = true)) }
        until("asked") { rig.received.count { it.text("type") == "accounts" } == 2 }
        rig.desktop("""{"v":1,"type":"accounts","at":1,"autoSwitch":false,"agents":[]}""")
        first.await()
        second.await()
        rig.engine.stop()
    }

    /** A request made before the connection is up waits for it and goes then; it returns once its answer came, known by
     *  its name. */
    @Test
    fun aRequestWaitsForTheConnectionAndItsAnswer() = test {
        val rig = Rig()
        val answered = background { assertNull(rig.engine.requestChanges(4)) }
        delay(50)
        assertTrue("not sent before the connection is up", rig.received.isEmpty())
        rig.online()
        until("asked") { rig.received.any { it.text("type") == "changes" } }
        val name = rig.received.last { it.text("type") == "changes" }.text("request")
        assertTrue(!name.isNullOrEmpty())
        rig.desktop("""{"v":1,"type":"changes","task":4,"error":"needsGit","request":"$name"}""")
        answered.await()
        rig.engine.stop()
    }

    /** An answer from a computer that doesn't give names back answers the oldest request of its kind; one named for
     *  another request doesn't. */
    @Test
    fun anUnnamedAnswerAnswersTheOldestOfItsKind() = test {
        val rig = Rig(SyncEngine.Timing(backoff = { 5L }, answer = 300))
        rig.online()
        var first: AppError? = AppError.network
        var other: AppError? = null
        val a = background { first = rig.engine.requestModels("claude") }
        val b = background { other = rig.engine.requestModels("codex") }
        until("asked") { rig.received.count { it.text("type") == "models" } == 2 }
        rig.desktop("""{"v":1,"type":"models","agent":"claude","models":[],"request":"someone-else"}""")
        rig.desktop("""{"v":1,"type":"models","agent":"claude","models":[]}""")
        a.await()
        b.await()
        assertNull(first)
        assertEquals("codex's wasn't answered", AppError.noAnswer, other)
        rig.engine.stop()
    }

    /** Unanswered, a request gives up and says why: no answer, or the computer away all along. */
    @Test
    fun aRequestGivesUpAndSaysWhy() = test {
        val rig = Rig(SyncEngine.Timing(backoff = { 5L }, answer = 100))
        assertEquals(AppError.offlineToView, rig.engine.requestFileDiff(4, "a", "b", "x", null))
        rig.online()
        assertEquals(AppError.noAnswer, rig.engine.requestFileDiff(4, "a", "b", "x", null))
        rig.relay.push("""{"type":"presence","device":"mac","online":false}""")
        until("away") { rig.engine.link.value == SyncEngine.Link.Connected(false) }
        assertEquals("said at once", AppError.offlineToView, rig.engine.requestFileDiff(4, "a", "b", "x", null))
        rig.engine.stop()
    }

    /** The connection drops before the answer: the request goes again on the next one. */
    @Test
    fun aRequestCutOffGoesAgain() = test {
        val rig = Rig()
        rig.online()
        val answered = background { assertNull(rig.engine.requestBranches("shop")) }
        fun asked() = rig.received.filter { it.text("type") == "branches" }.map { it.text("request") }
        until("asked") { asked().size == 1 }
        rig.relay.drop(1006)
        until("reconnect") { rig.relay.opens.get() == 2 }
        rig.hello(true)
        until("asked again") { asked().size == 2 }
        assertEquals("under the same name", asked()[0], asked()[1])
        rig.desktop("""{"v":1,"type":"branches","project":"shop","branch":"main","branches":["main"],"request":"${asked()[0]}"}""")
        answered.await()
        rig.engine.stop()
    }

    @Test
    fun roundsAskedOfflineAreAskedOnceBack() = test {
        val rig = Rig()
        val changes = mutableListOf<SyncEngine.Change>()
        val watching = launch(start = CoroutineStart.UNDISPATCHED) { rig.engine.changes.collect { changes += it } }
        background { rig.engine.requestReviewRound(4, 1) }
        rig.online()
        until("asked") { rig.received.any { it.text("type") == "review_round" && it["round"]?.jsonPrimitive?.int == 1 } }
        rig.desktop("""{"v":1,"type":"review_round","task":4,"round":1,"unavailable":true}""")
        until("unavailable") { SyncEngine.Change.RoundUnavailable(4, 1) in changes }
        assertNull(rig.store.reviewRound("mac", 4, 1))
        watching.cancel()
        rig.engine.stop()
    }

    /** A folder listing asked for before the last one is dropped when it comes later: it would show the wrong folder. */
    @Test
    fun anEarlierFolderListingIsDropped() = test {
        val rig = Rig()
        val changes = mutableListOf<SyncEngine.Change>()
        val watching = launch(start = CoroutineStart.UNDISPATCHED) { rig.engine.changes.collect { changes += it } }
        rig.online()
        background { rig.engine.requestFolders("/slow") }
        until("asked first") { rig.received.any { it.text("type") == "folders" } }
        background { rig.engine.requestFolders() }
        until("asked") { rig.received.count { it.text("type") == "folders" } == 2 }
        val asked = rig.received.filter { it.text("type") == "folders" }.map { it.text("request") }
        assertTrue(asked[0] != null && asked[1] != null && asked[0] != asked[1])
        rig.desktop("""{"v":1,"type":"folders","path":"/slow","folders":[],"request":"${asked[0]}"}""")
        rig.desktop("""{"v":1,"type":"folders","path":"/home","folders":[],"request":"${asked[1]}"}""")
        until("listed") { changes.any { it is SyncEngine.Change.Folders } }
        assertEquals(listOf("/home"), changes.filterIsInstance<SyncEngine.Change.Folders>().map { it.path })
        watching.cancel()
        rig.engine.stop()
    }

    @Test
    fun answersAreNeverQueued() = test {
        val rig = Rig()
        assertEquals(AppError.computerOffline, errorOf { rig.engine.submit(Command.Answer(3, 0, 7)) })
        assertTrue(rig.store.outbox("mac").isEmpty())
        rig.online()
        val answer = async { errorOf { rig.engine.submit(Command.Answer(3, 0, 7)) } }
        until("sent") { rig.asked("command") }
        val command = rig.received.first { it.text("type") == "command" }
        assertTrue(rig.relay.sent.any { it.text("id") == command.text("id") && it.text("transient") == "true" })
        assertEquals(7L, command.getValue("command").jsonObject.getValue("prompt").jsonPrimitive.long)
        rig.desktop("""{"v":1,"type":"result","id":"${command.text("id")}","result":{"ok":false,"error":"promptChanged"}}""")
        assertEquals(AppError("promptChanged"), answer.await())
        assertTrue(rig.store.outbox("mac").isEmpty())
        rig.engine.stop()
    }

    /** A fork is a decision like the rest: one that times out says so and stays out of the outbox; the overview shows
     *  whether it was made. Same as iOS. */
    @Test
    fun aTimedOutForkIsUnsureAndNotQueued() = test {
        val rig = Rig(SyncEngine.Timing(reply = 80, backoff = { 5L }))
        rig.online()
        assertEquals(AppError.noReply, errorOf { rig.engine.submit(Command.Handoff(3, "test", HandoffMode.FORK)) })
        assertTrue(rig.store.outbox("mac").isEmpty())
        rig.engine.stop()
    }

    @Test
    fun answersFailWhenTheConnectionDropsOrNobodyReplies() = test {
        val rig = Rig(SyncEngine.Timing(reply = 80, backoff = { 5L }))
        rig.online()
        assertEquals(AppError.noReply, errorOf { rig.engine.submit(Command.Interrupt(3)) })
        rig.engine.stop()

        val slow = Rig()
        slow.online()
        val answer = async { errorOf { slow.engine.submit(Command.Interrupt(3)) } }
        until("sent") { slow.asked("command") }
        // Cut off after it was sent: it may have been done too, not something to just try again.
        slow.relay.drop(1006)
        assertEquals(AppError.noReply, answer.await())
        slow.engine.stop()
    }

    /** Stopped (in the background), the link isn't said to be up: a request made then waits, and goes out once started
     *  again. */
    @Test
    fun aStoppedLinkIsNotConnected() = test {
        val rig = Rig()
        rig.online()
        rig.engine.stop()
        assertEquals(SyncEngine.Link.Connecting, rig.engine.link.value)
        val answered = background { assertNull(rig.engine.requestChanges(4)) }
        delay(50)
        assertTrue("nothing sent while stopped", rig.received.none { it.text("type") == "changes" })
        rig.engine.start()
        until("reconnect") { rig.relay.opens.get() == 2 }
        rig.hello(true)
        until("asked") { rig.received.any { it.text("type") == "changes" } }
        val name = rig.received.last { it.text("type") == "changes" }.text("request")
        rig.desktop("""{"v":1,"type":"changes","task":4,"error":"needsGit","request":"$name"}""")
        answered.await()
        rig.engine.stop()
    }

    @Test
    fun stopsWhenUnlinked() = test {
        val rig = Rig()
        rig.online()
        rig.relay.drop(4401)
        until("unlinked") { rig.engine.link.value == SyncEngine.Link.Unlinked }
        delay(50)
        assertEquals("登录失效后不再重连", 1, rig.relay.opens.get())
    }

    @Test
    fun keepsReconnectingAndStops() = test {
        val rig = Rig()
        rig.relay.refuse = true
        rig.engine.start()
        until("several attempts") { rig.relay.opens.get() >= 4 }
        rig.relay.refuse = false
        rig.relay.waitForConnection()
        until("online") {
            rig.relay.push("""{"type":"hello","peers":[{"id":"mac","name":"MacBook Pro","platform":"mac","online":true}]}""")
            rig.engine.link.value == SyncEngine.Link.Connected(true)
        }
        rig.engine.stop()
        val before = rig.relay.opens.get()
        delay(60)
        assertEquals("停了就不再重连", before, rig.relay.opens.get())
        rig.engine.start()
        until("restarted") { rig.relay.opens.get() > before }
        rig.engine.stop()
    }

    @Test
    fun noticesADeadConnection() = test {
        val rig = Rig(SyncEngine.Timing(ping = 20, silence = 60, backoff = { 5L }))
        rig.relay.answersPings = false
        rig.online()
        until("ping") { rig.relay.sent.any { it.text("type") == "ping" } }
        until("reconnect") { rig.relay.opens.get() >= 2 }
        rig.engine.stop()
    }

    @Test
    fun aNewReviewNeedsItsBodyEvenWhenTheEventsAreCurrent() = test {
        val rig = Rig()
        rig.online()
        rig.engine.open(3)
        rig.store.saveReview("Old", 10, 3, "mac")
        rig.desktop(events(1..2, 2), "e")
        until("events") { rig.store.lastSeq("mac", 3) == 2L }
        val review = ""","review":{"finishedAt":20,"ok":true,"verdict":"pass","issues":0,"summary":"New","round":2}"""
        val row = task(3, "b", "passed", review)
        fun push(rev: Int) = rig.desktop("""{"v":1,"type":"overview","rev":$rev,"tasks":[$row]}""", "o$rev")
        fun requests() = rig.received.count { it.text("type") == "fetch" && it["after"]?.jsonPrimitive?.longOrNull == 2L }
        push(1)
        until("new review body requested") { requests() == 1 }
        push(2)
        until("o2") { "o2" in rig.acked }
        assertEquals(1, requests())
        rig.desktop("""{"v":1,"type":"review","task":3,"finishedAt":20,"output":"New"}""", "r")
        until("new review") { rig.store.review("mac", 3) == StoredReview(20, "New") }
        rig.engine.stop()
    }

    @Test
    fun aWatchedTaskBehindTheOverviewAsksForWhatItMissed() = test {
        val rig = Rig()
        rig.online()
        rig.engine.open(3)
        rig.desktop(events(1..2, 2), "e")
        until("events") { rig.store.lastSeq("mac", 3) == 2L }
        // The push of the third was dropped on the computer: the overview says there is one.
        val before = rig.received.count { it.text("type") == "fetch" && it["after"]?.jsonPrimitive?.longOrNull == 2L }
        rig.desktop(overview(1, 3 to 3), "o1")
        until("asked") { rig.received.count { it.text("type") == "fetch" && it["after"]?.jsonPrimitive?.longOrNull == 2L } == before + 1 }
        // Asked once for the same gap while the answer may be on its way.
        rig.desktop(overview(2, 3 to 3, state = "written"), "o2")
        until("o2") { "o2" in rig.acked }
        assertEquals(before + 1, rig.received.count { it.text("type") == "fetch" && it["after"]?.jsonPrimitive?.longOrNull == 2L })
        rig.engine.stop()
    }

    @Test
    fun aPingNotAnsweredSoonReconnects() = test {
        val rig = Rig(SyncEngine.Timing(ping = 60_000, silence = 60_000, pong = 50, backoff = { 5L }))
        rig.online()
        // Back in the foreground on a connection that went dead meanwhile: found long before the silence runs out.
        rig.relay.answersPings = false
        rig.engine.refresh()
        until("reconnect") { rig.relay.opens.get() >= 2 }
        rig.engine.stop()
    }

    @Test
    fun appliesWhatChangedInTheOverviewAndAsksForAllOfItWhenOneWentMissing() = test {
        val rig = Rig()
        rig.online()
        rig.desktop(overview(1, 3 to 6, 4 to 2), "o")
        until("overview") { "o" in rig.acked }
        rig.desktop(
            """{"v":1,"type":"overview_patch","rev":2,"base":1,"tasks":[{"id":4,"project":"shop","title":"Renamed","status":"idle","state":"written","writer":{"kind":"claude","name":"Claude"},"reviewer":{"kind":"codex","name":"Codex"},"updatedAt":2,"seq":3}],"removed":[3]}""",
            "p",
        )
        until("patched") { rig.store.overviewRevision("mac") == 2L }
        val tasks = rig.store.overview("mac")!!.tasks
        assertEquals(listOf(4L), tasks.map { it.id })
        assertEquals("Renamed", tasks[0].title)
        // One went missing: the next doesn't fit, and the phone asks once for all of it, saying what it has.
        fun asked() = rig.received.count { it.text("type") == "sync" && it["rev"]?.jsonPrimitive?.longOrNull == 2L }
        val before = asked()
        rig.desktop("""{"v":1,"type":"overview_patch","rev":5,"base":4,"set":{"writer":"codex"}}""", "p5")
        rig.desktop("""{"v":1,"type":"overview_patch","rev":6,"base":5,"set":{"writer":"aider"}}""", "p6")
        until("asked") { "p6" in rig.acked && asked() > before }
        assertEquals(before + 1, asked())
        assertEquals(2L, rig.store.overviewRevision("mac"))
        rig.desktop(overview(6, 4 to 3), "whole")
        until("whole") { rig.store.overviewRevision("mac") == 6L }
        rig.engine.stop()
    }

    @Test
    fun tellsTheComputerWhichTaskIsOpenAndAcknowledgesTogether() = test {
        val rig = Rig(SyncEngine.Timing(backoff = { 5L }, ackDelay = 50))
        rig.online()
        until("sync") { rig.received.any { it.text("type") == "sync" && it["features"].toString().contains("overview_patch") } }
        rig.engine.open(3)
        until("watching") { rig.received.any { it.text("type") == "sync" && it["watching"].toString() == "[3]" } }
        rig.engine.open(null)
        until("left") { rig.received.any { it.text("type") == "sync" && it["watching"].toString() == "[]" } }
        for (id in listOf("a", "b", "c")) rig.desktop(overview(1, 3 to 6), id)
        until("acked") { rig.acked.size == 3 }
        assertEquals("one acknowledgement for the three", 1, rig.relay.sent.count { it.text("type") == "ack" })
        // Requests wait for an absent computer only a little; intents as long as they may run.
        assertTrue(rig.relay.sent.any { it.text("type") == "send" && it["ttl"]?.jsonPrimitive?.longOrNull == 30_000L })
        rig.engine.stop()
    }

    @Test
    fun anIntentTappedAgainBeforeItsResultGoesOnce() = test {
        val rig = Rig()
        rig.engine.submit(Command.NewBotConversation)
        rig.engine.submit(Command.NewBotConversation)
        rig.engine.submit(Command.SendMessage(3, "yes"))
        rig.engine.submit(Command.SendMessage(3, "yes"))
        assertEquals(
            listOf("new_bot_conversation", "send_message", "send_message"),
            rig.store.outbox("mac").map { it.command.wireName },
        )
    }

    @Test
    fun reconnectsRightAwayWhenTheNetworkChanges() = test {
        val rig = Rig(SyncEngine.Timing(backoff = { 5L }))
        rig.online()
        rig.engine.reconnect()
        until("reconnect") { rig.relay.opens.get() >= 2 }
        rig.engine.stop()
    }

    @Test
    fun dataSurvivesARestart() = test {
        val file = File.createTempFile("duolo", ".sqlite")
        val db = JdbcDb(file.path)
        val rig = Rig(store = LocalStore(db))
        rig.engine.submit(Command.SendMessage(3, "hi"))
        rig.online()
        rig.engine.open(3)
        rig.desktop(events(1..2, 2))
        until("events") { rig.store.lastSeq("mac", 3) == 2L }
        rig.engine.stop()
        db.close()
        val again = LocalStore(JdbcDb(file.path))
        assertEquals(listOf("mac"), again.computers().map { it.id })
        assertEquals(2, again.events("mac", 3).size)
        assertEquals(1, again.outbox("mac").size)
        again.remove("mac")
        assertTrue("断开后全部清掉", again.events("mac", 3).isEmpty() && again.outbox("mac").isEmpty())
        file.delete()
    }

    /** 和联调沙箱（server/dev/mobile-sandbox.ts）里真的服务端、真的加密走一遍。没设 DUOLO_SANDBOX 就跳过。 */
    @Test
    fun sandbox() {
        val sandbox = System.getenv("DUOLO_SANDBOX") ?: return
        test {
            val http = defaultHttp()
            fun control(path: String) = java.net.URI("$sandbox/$path").toURL().readText()
            val store = LocalStore(JdbcDb())
            val secrets = MemorySecrets()
            val pairing = Pairing(store, secrets, http)
            val link = PairingLink.parse(control("link"))!!
            // The sandbox wants phones signed in, with its own address and code.
            val api = ServerApi(link.server, http)
            assertEquals(SignInOptions(true, listOf("email")), api.signInOptions())
            assertEquals(AppError.signInRequired, errorOf { pairing.connect(link, "Test Android", "android", 1) })
            assertEquals(AppError("invalidEmail"), errorOf { api.sendCode("not-an-address", "en") })
            api.sendCode("sandbox@example.com", "en")
            assertEquals(AppError("invalidSignInCode"), errorOf { api.signIn("sandbox@example.com", "000000") })
            val account = api.signIn("sandbox@example.com", "123456")
            assertEquals("sandbox@example.com", api.accountEmail(account))
            // Signing in again later still works: the client keeps no cookies, so nothing from the first sign-in is sent
            // back (with it and no Origin, the server refuses).
            assertEquals(okhttp3.CookieJar.NO_COOKIES, http.cookieJar)
            api.sendCode("sandbox@example.com", "en")
            val computer = pairing.connect(link, "Test Android", "android", 1, account)
            assertEquals(AppError("invalidPairingCode"), errorOf { pairing.connect(link, "Again", "android", 2, account) })

            val engine = SyncEngine(computer, secrets.load(computer.id)!!, store, OkHttpTransport(http))
            engine.start()
            until("overview", 10_000) { (store.overview(computer.id)?.tasks?.size ?: 0) >= 8 }
            val rows = TaskRow.rows(store.overview(computer.id)!!.tasks)
            val done = rows.first { it.state == TaskRow.State.Passed }
            engine.open(done.id)
            until("events", 10_000) { store.lastSeq(computer.id, done.id) == done.task.seq }
            until("review", 10_000) { store.review(computer.id, done.id)?.output?.startsWith("[PASS]") == true }

            // 新建一个任务，问它话；电脑离线时排队，上线后送达。
            engine.submit(Command.CreateTask("docs", "Kotlin was here"))
            until("new task", 10_000) { store.overview(computer.id)!!.tasks.any { it.title == "Kotlin was here" } }
            control("offline")
            until("offline", 10_000) { engine.link.value == SyncEngine.Link.Connected(false) }
            assertEquals(AppError.computerOffline, errorOf { engine.submit(Command.Interrupt(done.id)) })
            val mine = store.overview(computer.id)!!.tasks.first { it.title == "Kotlin was here" }.id
            engine.submit(Command.SendMessage(mine, "多字节 👋"))
            until("relayed", 10_000) { store.outbox(computer.id).firstOrNull()?.state == OutboxItem.State.sent }
            control("online")
            until("delivered", 10_000) { store.outbox(computer.id).isEmpty() }
            engine.open(mine)
            until("message event", 10_000) { store.events(computer.id, mine).any { it.kind == TaskEvent.Kind.Message(true, "多字节 👋") } }
            assertEquals(AppError("promptChanged"), errorOf { engine.submit(Command.Answer(mine, 0, 999)) })

            ServerApi(computer.server, http).unlink(computer.deviceId, secrets.load(computer.id)!!.token)
            until("unlinked", 10_000) { engine.link.value == SyncEngine.Link.Unlinked }
            pairing.disconnect(computer)
            if (store.computers().isNotEmpty()) fail("should be gone")
        }
    }
}

/** 打开电脑本机的网页：请求不进离线信箱，响应分段拼起来，本机之间的重定向自己跟。 */
class LocalhostSyncTest {
    private fun test(body: suspend kotlinx.coroutines.CoroutineScope.() -> Unit) = runBlocking { body() }

    private fun Rig.requests() = received.filter { it.text("type") == "http_request" }

    @Test
    fun loadsAPageThroughTheComputerAndFollowsLocalRedirects() = test {
        val rig = Rig()
        rig.online()
        val load = async { rig.engine.load(LocalhostTarget(3000, "/")) }
        until("request") { rig.requests().isNotEmpty() }
        assertTrue(rig.relay.sent.any { it.text("type") == "send" && it.text("transient") == "true" })
        val first = rig.requests()[0]
        assertEquals("GET", first.text("method"))
        rig.desktop("""{"v":1,"type":"http_response","id":"${first.text("id")}","part":0,"last":0,"status":302,"headers":[["location","/login"]],"body":""}""")
        until("redirected request") { rig.requests().size == 2 }
        val second = rig.requests()[1]
        assertEquals("/login", second.text("path"))
        val id = second.text("id")
        rig.desktop("""{"v":1,"type":"http_response","id":"$id","part":1,"last":1,"body":"SGk8L2gxPg=="}""")
        rig.desktop("""{"v":1,"type":"http_response","id":"$id","part":0,"last":1,"status":200,"headers":[["content-type","text/html; charset=utf-8"]],"body":"PGgxPg=="}""")
        val response = load.await()
        assertEquals(200, response.status)
        assertEquals("<h1>Hi</h1>", response.body.decodeToString())
        assertEquals("/login", response.target.path)
        assertEquals("text/html", response.mimeType)
        assertEquals("utf-8", response.charset)
    }

    @Test
    fun reportsErrorsFromTheComputerAndTheServer() = test {
        val rig = Rig()
        rig.online()
        val off = async { errorOf { rig.engine.load(LocalhostTarget(3000, "/")) } }
        until("request") { rig.requests().isNotEmpty() }
        rig.desktop("""{"v":1,"type":"http_response","id":"${rig.requests()[0].text("id")}","part":0,"last":0,"error":"localhostOff","body":""}""")
        assertEquals(AppError("localhostOff"), off.await())

        val offline = async { errorOf { rig.engine.load(LocalhostTarget(3000, "/")) } }
        until("second request") { rig.requests().size == 2 }
        val id = rig.relay.sent.last { it.text("type") == "send" }.text("id")
        rig.relay.push("""{"type":"error","code":"offline","id":"$id"}""")
        assertEquals(AppError.computerOffline, offline.await())
    }

    @Test
    fun refusesWhenTheComputerIsOffline() = test {
        val rig = Rig()
        rig.engine.start()
        rig.hello(false)
        until("connected") { rig.engine.link.value == SyncEngine.Link.Connected(false) }
        assertEquals(AppError.computerOffline, errorOf { rig.engine.load(LocalhostTarget(3000, "/")) })
    }
}

/** The terminal on the phone: opened without a mailbox, drawn frames acknowledged, typing numbered, reopened after a reconnect. */
class TerminalSyncTest {
    private fun test(body: suspend kotlinx.coroutines.CoroutineScope.() -> Unit) = runBlocking { body() }

    private fun Rig.sent(type: String) = received.filter { it.text("type") == type }

    @Test
    fun mirrorsTheTerminalAndTypesIntoIt() = test {
        val rig = Rig()
        rig.online()
        val session = rig.engine.openTerminal(7)
        val seen = CopyOnWriteArrayList<TerminalEvent>()
        val reader = launch { session.events.collect { seen += it } }
        until("open") { rig.sent("terminal_open").isNotEmpty() }
        val open = rig.sent("terminal_open")[0]
        assertEquals(7L, open.getValue("task").jsonPrimitive.long)
        assertEquals(1000L, open.getValue("at").jsonPrimitive.long)
        val id = open.text("id")
        assertTrue(rig.relay.sent.any { it.text("type") == "send" && it["transient"]?.jsonPrimitive?.contentOrNull == "true" })

        rig.desktop("""{"v":1,"type":"terminal_output","id":"$id","seq":1,"reset":true,"cols":80,"rows":24,"data":"JCA=","input":0}""")
        until("snapshot") { TerminalEvent.Step(TerminalStep.Reset(80, 24, "$ ".toByteArray()), 1) in seen }
        assertTrue(TerminalEvent.State(TerminalSession.State.Live) in seen)
        session.drawn(1)
        until("ack") { rig.sent("terminal_ack").any { it.getValue("seq").jsonPrimitive.long == 1L } }

        session.type("ls")
        session.key("enter")
        session.type("\u001b[?1;2c") // the phone's own answer: not typed
        until("input") { rig.sent("terminal_input").size == 2 }
        assertEquals(listOf("ls", "\r"), rig.sent("terminal_input").map { it.text("data") })
        assertEquals(listOf(1L, 2L), rig.sent("terminal_input").map { it.getValue("seq").jsonPrimitive.long })

        // A gap asks for a fresh snapshot.
        rig.desktop("""{"v":1,"type":"terminal_output","id":"$id","seq":3,"data":"","input":2}""")
        until("resync") { rig.sent("terminal_ack").any { it["resync"]?.jsonPrimitive?.contentOrNull == "true" } }

        rig.desktop("""{"v":1,"type":"terminal_end","id":"$id","error":"terminalEnded"}""")
        until("ended") { TerminalEvent.Ended(AppError("terminalEnded")) in seen }
        session.close()
        reader.cancel()
    }

    /** Opened while the computer is away: offline, not connecting, until it is back; live only once it has a snapshot. */
    @Test
    fun openedWhileTheComputerIsAwayItWaitsOffline() = test {
        val rig = Rig()
        rig.online()
        rig.relay.push("""{"type":"presence","device":"mac","online":false}""")
        until("away") { rig.engine.link.value == SyncEngine.Link.Connected(false) }
        val session = rig.engine.openTerminal(7)
        val seen = CopyOnWriteArrayList<TerminalEvent>()
        val reader = launch { session.events.collect { seen += it } }
        until("offline") { TerminalEvent.State(TerminalSession.State.Offline) in seen }
        assertTrue(rig.sent("terminal_open").isEmpty())
        rig.relay.push("""{"type":"presence","device":"mac","online":true}""")
        until("opened") { rig.sent("terminal_open").size == 1 }
        val id = rig.sent("terminal_open")[0].text("id")

        rig.desktop("""{"v":1,"type":"terminal_output","id":"$id","seq":2,"data":"bHM="}""")
        kotlinx.coroutines.delay(200)
        assertTrue("nothing to show yet", TerminalEvent.State(TerminalSession.State.Live) !in seen)
        rig.desktop("""{"v":1,"type":"terminal_output","id":"$id","seq":3,"reset":true,"cols":80,"rows":24,"data":"JCA="}""")
        until("live") { TerminalEvent.State(TerminalSession.State.Live) in seen }
        session.close()
        reader.cancel()
    }

    @Test
    fun aReconnectOpensANewStream() = test {
        val rig = Rig()
        rig.online()
        val session = rig.engine.openTerminal(7)
        until("open") { rig.sent("terminal_open").size == 1 }
        val first = rig.sent("terminal_open")[0].text("id")
        rig.relay.push("""{"type":"presence","device":"mac","online":false}""")
        until("offline") { rig.engine.link.value == SyncEngine.Link.Connected(false) }
        rig.relay.push("""{"type":"presence","device":"mac","online":true}""")
        until("reopened") { rig.sent("terminal_open").size == 2 }
        assertTrue(rig.sent("terminal_open")[1].text("id") != first)
        session.close()
        until("closed") { rig.sent("terminal_close").isNotEmpty() }
    }
}
