package io.duolo.app.core

import kotlinx.serialization.Serializable
import kotlinx.serialization.encodeToString
import kotlinx.serialization.json.decodeFromJsonElement
import kotlinx.serialization.json.jsonObject
import java.util.Base64

/** SQLite。应用里是系统自带的，测试里是 JDBC；SQL 只用 Android 8 的 SQLite（3.18）就有的写法。 */
interface Db {
    interface Row {
        fun long(i: Int): Long
        fun text(i: Int): String
        fun textOrNull(i: Int): String?
    }

    /** 参数只有 Long、String、null。 */
    fun run(sql: String, vararg args: Any?)
    fun <T> query(sql: String, vararg args: Any?, map: (Row) -> T): List<T>

    /** 全部成功才算，中途失败就当没做过。 */
    fun <T> transaction(body: () -> T): T

    /** Whether reads may run on another thread while a write is going on (WAL); otherwise they wait their turn. */
    val concurrentReads: Boolean get() = false
}

/** 配对过的一台电脑。令牌和密钥在 `SecretStore` 里，不在数据库里。 */
data class Computer(
    val id: String,
    val name: String,
    val platform: String,
    val server: String,
    /** 这台手机在服务器上的设备编号。 */
    val deviceId: String,
    /** 电脑的公钥，base64。 */
    val desktopKey: String,
)

/** An earlier round of a review as stored: null [review] when the computer no longer kept it. */
data class StoredRound(val review: ReviewOverview?, val output: String)

/** 还没有结果的命令，或者没成功的。成功的就删掉了。 */
data class OutboxItem(val id: String, val command: Command, val at: Long, val state: State, val error: String? = null) {
    enum class State { queued, sent, failed }

    /** What it says while not answered (mobile/contract/behavior.json `outboxStatus`): locale keys, joined with " · ". */
    fun status(computerOnline: Boolean, now: Long): List<String> {
        if (!computerOnline) return listOf("mobile.pending")
        val first = if (state == State.queued) "mobile.sending" else "mobile.awaitingComputer"
        return if (now - at > SLOW_AFTER_MS) listOf(first, "mobile.slowNetwork") else listOf(first)
    }

    companion object {
        /** Past this long a message waiting for the computer also says the network is slow. */
        const val SLOW_AFTER_MS = 15_000L
    }
}

/** What the phone keeps. Writes go one at a time, each in a transaction: all of it or none. Reads don't wait behind writes
 *  where the database lets them run side by side (docs/design/realtime-sync.md, D2). */
class LocalStore(private val db: Db) {
    private val lock = Any()

    /** The tasks each computer's stored overview has, to clean up after only when they change. Used under [lock]. */
    private val kept = mutableMapOf<String, Set<Long>>()

    /** How many times each task's events were replaced from the start, by "computer/task" ([restarts]). */
    private val restartCounts = java.util.concurrent.ConcurrentHashMap<String, Long>()

    init {
        migrate()
    }

    /** 数据库的版本只往上加，每一步都能从上一步升级。 */
    private fun migrate() {
        val steps = listOf(
            listOf(
                """create table computer (
                  id text primary key, name text not null, platform text not null, server text not null,
                  device_id text not null, desktop_key text not null, added_at integer not null)""",
                "create table overview (computer text primary key, rev integer not null, json text not null)",
                """create table event (
                  computer text not null, task integer not null, seq integer not null, json text not null, primary key (computer, task, seq))""",
                """create table review (
                  computer text not null, task integer not null, finished_at integer not null, output text not null, primary key (computer, task))""",
                """create table outbox (
                  id text primary key, computer text not null, json text not null, at integer not null, state text not null, error text)""",
            ),
            // Earlier rounds of a task's review, asked for once; `json` is null when the computer no longer kept it.
            listOf(
                """create table review_round (
                  computer text not null, task integer not null, round integer not null, json text, output text not null,
                  primary key (computer, task, round))""",
            ),
            // Tasks read in pages, left out of the overview's window, and a window's review findings read for the task's
            // version `v` they were asked for (docs/design/overview-size.md).
            listOf(
                "create table older_task (computer text not null, task integer not null, json text not null, primary key (computer, task))",
                """create table review_full (
                  computer text not null, task integer not null, v text not null, json text not null, primary key (computer, task))""",
            ),
        )
        steps.forEachIndexed { i, statements ->
            val version = db.query("pragma user_version") { it.long(0) }.firstOrNull() ?: 0
            if (version > i) return@forEachIndexed
            db.transaction {
                statements.forEach { db.run(it) }
                db.run("pragma user_version = ${i + 1}")
            }
        }
    }

    private inline fun <T> locked(body: () -> T): T = synchronized(lock, body)

    private inline fun <T> reading(body: () -> T): T = if (db.concurrentReads) body() else locked(body)

    // ---- 电脑 ----

    fun computers(): List<Computer> = reading {
        db.query("select id, name, platform, server, device_id, desktop_key from computer order by added_at, id") {
            Computer(it.text(0), it.text(1), it.text(2), it.text(3), it.text(4), it.text(5))
        }
    }

    /** 加一台电脑。重新配对同一台时换成新的，以前的任务缓存留着，没送出的命令作废（旧设备已经失效）。 */
    fun add(c: Computer, now: Long) = locked {
        db.transaction {
            db.run("delete from outbox where computer = ?", c.id)
            val known = db.query("select 1 from computer where id = ?", c.id) { it.long(0) }.isNotEmpty()
            if (known) {
                db.run(
                    "update computer set name = ?, platform = ?, server = ?, device_id = ?, desktop_key = ? where id = ?",
                    c.name, c.platform, c.server, c.deviceId, c.desktopKey, c.id,
                )
            } else {
                db.run(
                    "insert into computer (id, name, platform, server, device_id, desktop_key, added_at) values (?, ?, ?, ?, ?, ?, ?)",
                    c.id, c.name, c.platform, c.server, c.deviceId, c.desktopKey, now,
                )
            }
        }
    }

    fun rename(computer: String, name: String) = locked { db.run("update computer set name = ? where id = ?", name, computer) }

    fun remove(computer: String) = locked {
        db.transaction {
            for (table in listOf("overview", "event", "review", "review_round", "outbox", "older_task", "review_full")) {
                db.run("delete from $table where computer = ?", computer)
            }
            db.run("delete from computer where id = ?", computer)
        }
    }

    // ---- 总览 ----

    private fun storedRevision(computer: String) =
        db.query("select rev from overview where computer = ?", computer) { it.long(0) }.firstOrNull()

    internal fun overviewRevision(computer: String): Long? = reading { storedRevision(computer) }

    private fun storedOverview(computer: String): Overview? =
        db.query("select json from overview where computer = ?", computer) { it.text(0) }.firstOrNull()
            ?.let { runCatching { WireJson.decodeFromString<Overview>(it) }.getOrNull() }

    /** The overview as the list shows it: in a window, with the older tasks read in pages after it and the findings read
     *  for its reviews filled in. */
    fun overview(computer: String): Overview? = reading {
        val overview = storedOverview(computer) ?: return@reading null
        if (overview.older == null) return@reading overview
        val shown = overview.tasks.map { it.id }.toSet()
        val older = db.query("select json from older_task where computer = ?", computer) { it.text(0) }
            .mapNotNull { runCatching { WireJson.decodeFromString<TaskOverview>(it) }.getOrNull() }.filter { it.id !in shown }
        val kept = db.query("select task, json from review_full where computer = ?", computer) { it.long(0) to it.text(1) }
            .mapNotNull { (task, json) -> runCatching { WireJson.decodeFromString<ReviewOverview>(json) }.getOrNull()?.let { task to it } }
            .toMap()
        // The round's findings, even when some changed since (read again meanwhile): shown as they were till then.
        val tasks = (overview.tasks + older).map { task ->
            val review = task.review
            val read = kept[task.id] ?: return@map task
            if (review == null || !review.findingsLeftOut || read.round != review.round) task else task.copy(review = review.copy(findings = read.findings))
        }
        overview.copy(tasks = tasks)
    }

    /** The tasks in the window this phone has and their versions, for [PhoneMessage.Sync]; none outside a window. */
    fun windowRows(computer: String): List<RowVersion> = reading {
        val overview = storedOverview(computer)?.takeIf { it.older != null } ?: return@reading emptyList()
        overview.tasks.filter { it.v.isNotEmpty() }.map { RowVersion(it.id, it.v) }
    }

    /** The tasks kept outside the window and their versions, the latest first and [limit] at most, for
     *  [PhoneMessage.Sync]: the computer patches them by it (docs/design/push-pacing.md, P5). */
    fun olderRows(computer: String, limit: Int = 2048): List<RowVersion> = reading {
        db.query("select json from older_task where computer = ?", computer) { it.text(0) }
            .mapNotNull { runCatching { WireJson.decodeFromString<OlderHead>(it) }.getOrNull() }
            .filter { it.v.isNotEmpty() }
            .sortedWith(compareByDescending<OlderHead> { it.updatedAt }.thenByDescending { it.id })
            .take(limit)
            .map { RowVersion(it.id, it.v) }
    }

    /** What [olderRows] reads of a row kept outside the window. */
    @Serializable
    private data class OlderHead(val id: Long, val v: String = "", val updatedAt: Long = 0)

    /** Keeps tasks read in a page (older than the window). */
    fun saveOlder(tasks: List<TaskOverview>, computer: String) = locked {
        db.transaction {
            for (task in tasks) {
                db.run("insert or replace into older_task (computer, task, json) values (?, ?, ?)", computer, task.id, WireJson.encodeToString(task))
            }
        }
    }

    /** Drops the tasks read in pages: a whole window came, and the pages are read again from its end. */
    fun clearOlder(computer: String) = locked { db.run("delete from older_task where computer = ?", computer) }

    /** Keeps a review's findings, read for their version [v] (a window left them out). */
    fun saveFullReview(review: ReviewOverview, v: String, task: Long, computer: String) = locked {
        db.run(
            "insert or replace into review_full (computer, task, v, json) values (?, ?, ?, ?)", computer, task, v, WireJson.encodeToString(review),
        )
    }

    /** The round and version each task's findings were read for (two rounds may find the same). */
    fun fullReviewVersions(computer: String): Map<Long, Pair<Int, String>> = reading {
        db.query("select task, v, json from review_full where computer = ?", computer) { Triple(it.long(0), it.text(1), it.text(2)) }
            .mapNotNull { (task, v, json) ->
                runCatching { WireJson.decodeFromString<ReviewOverview>(json) }.getOrNull()?.let { task to (it.round to v) }
            }
            .toMap()
    }

    /** Drops what is kept of tasks gone from the computer. */
    fun forget(tasks: List<Long>, computer: String) {
        if (tasks.isEmpty()) return
        val list = tasks.joinToString(",")
        locked {
            db.transaction {
                for (table in listOf("event", "review", "review_round", "older_task", "review_full")) {
                    db.run("delete from $table where computer = ? and task in ($list)", computer)
                }
            }
        }
    }

    /** 换成新的总览；比现有的旧就不动，返回 false。已经没有的任务，它的事件一起清掉。 */
    fun save(overview: Overview, computer: String): Boolean {
        val json = WireJson.encodeToString(overview)
        return locked {
            db.transaction {
                val current = storedRevision(computer)
                if (current != null && current >= overview.rev) return@transaction false
                replace(overview, json, computer)
                true
            }
        }
    }

    sealed interface Patched {
        data object Applied : Patched

        /** The phone has this one or a newer one already. */
        data object Stale : Patched

        /** The phone's overview isn't the patch's base (it has [rev], null for none): the whole one is needed. */
        data class Missing(val rev: Long?) : Patched
    }

    /** Applies what changed in the overview, when the stored one is what it changed from. */
    fun apply(patch: OverviewPatch, computer: String): Patched = locked {
        db.transaction {
            val stored = db.query("select rev, json from overview where computer = ?", computer) { it.long(0) to it.text(1) }.firstOrNull()
                ?: return@transaction Patched.Missing(null)
            val (rev, json) = stored
            if (rev >= patch.rev) return@transaction Patched.Stale
            if (rev != patch.base) return@transaction Patched.Missing(rev)
            val overview = WireJson.decodeFromJsonElement<Overview>(patch.apply(WireJson.parseToJsonElement(json).jsonObject))
            // A task that only left the window stays in the list as a page's row, as last sent: the pages read go on
            // from older ones, and would never bring it back.
            val left = patch.removed.toSet() - patch.deleted.toSet()
            if (overview.older != null && left.isNotEmpty()) {
                for (task in WireJson.decodeFromString<Overview>(json).tasks) {
                    if (task.id !in left) continue
                    db.run("insert or replace into older_task (computer, task, json) values (?, ?, ?)", computer, task.id, WireJson.encodeToString(task))
                }
            }
            // Tasks outside the window that changed: in place of the rows read in pages, the others left out.
            for (task in patch.olderTasks) {
                db.run("update older_task set json = ? where computer = ? and task = ?", WireJson.encodeToString(task), computer, task.id)
            }
            replace(overview, WireJson.encodeToString(overview), computer)
            Patched.Applied
        }
    }

    /** Stores [overview] in place of the one there, inside a transaction under [lock]. */
    private fun replace(overview: Overview, json: String, computer: String) {
        db.run("insert or replace into overview (computer, rev, json) values (?, ?, ?)", computer, overview.rev, json)
        // Most overviews have the same tasks as the one before: nothing to clean up after. A window's tasks aren't all
        // there are: what is kept of the others goes only when the computer says they are gone ([forget]).
        val tasks = overview.tasks.map { it.id }.toSet()
        if (kept[computer] != tasks && overview.older == null) {
            val keep = tasks.joinToString(",")
            for (table in listOf("event", "review", "review_round")) db.run("delete from $table where computer = ? and task not in ($keep)", computer)
        }
        kept[computer] = tasks
    }

    // ---- 事件 ----

    sealed interface Append {
        /** 接上了；`more` 为真时电脑上还有后面的。 */
        data class Applied(val more: Boolean) : Append

        /** 中间缺了，要从 `after` 之后重新要。 */
        data class Gap(val after: Long) : Append
    }

    fun lastSeq(computer: String, task: Long): Long = reading { last(computer, task) }

    private fun last(computer: String, task: Long): Long =
        db.query("select coalesce(max(seq), 0) from event where computer = ? and task = ?", computer, task) { it.long(0) }.firstOrNull() ?: 0

    /** 存事件。只接连续的；电脑上最后的编号比手机上的还小，说明那边重来过，手机上的作废。 */
    fun append(events: List<TaskEvent>, task: Long, latest: Long, computer: String): Append {
        val rows = events.sortedBy { it.seq }.map { it.seq to it.raw.toString() }
        return locked {
            db.transaction {
                var last = last(computer, task)
                // Less than what is kept: the task's log started over on the computer. (A fetch's answer read before events
                // pushed since says as much as they do: the computer sees to it, `Link::send_fetched`.)
                if (latest < last) {
                    db.run("delete from event where computer = ? and task = ?", computer, task)
                    restartCounts.merge("$computer/$task", 1, Long::plus)
                    last = 0
                    if (rows.firstOrNull()?.first != 1L) return@transaction Append.Gap(0)
                }
                for ((seq, json) in rows) {
                    if (seq <= last) continue
                    if (last > 0 && seq != last + 1) return@transaction Append.Gap(last)
                    db.run("insert or ignore into event (computer, task, seq, json) values (?, ?, ?, ?)", computer, task, seq, json)
                    last = seq
                }
                Append.Applied(last < latest)
            }
        }
    }

    /** A task's stored events, or only those after [after]. */
    fun events(computer: String, task: Long, after: Long = 0): List<TaskEvent> = reading {
        db.query("select json from event where computer = ? and task = ? and seq > ? order by seq", computer, task, after) { it.text(0) }
    }.mapNotNull { runCatching { TaskEvent.parse(WireJson.parseToJsonElement(it).jsonObject) }.getOrNull() }

    /** The first and last of a task's stored events; null when it has none. Two lookups on the key, not a scan. */
    fun eventRange(computer: String, task: Long): LongRange? = reading {
        fun end(order: String) =
            db.query("select seq from event where computer = ? and task = ? order by seq $order limit 1", computer, task) { it.long(0) }.firstOrNull()
        val first = end("asc") ?: return@reading null
        first..(end("desc") ?: first)
    }

    /** Changes each time a task's events are replaced from the start (its log started over on the computer): what was
     *  read of it before no longer holds, even where the seqs are the same ([LiveTimeline]). */
    fun restarts(computer: String, task: Long): Long = restartCounts["$computer/$task"] ?: 0

    // ---- 审阅全文 ----

    fun saveReview(output: String, finishedAt: Long, task: Long, computer: String) = locked {
        db.run("insert or replace into review (computer, task, finished_at, output) values (?, ?, ?, ?)", computer, task, finishedAt, output)
    }

    fun review(computer: String, task: Long): String? = reading {
        db.query("select output from review where computer = ? and task = ?", computer, task) { it.text(0) }.firstOrNull()
    }

    // ---- Earlier review rounds ----

    fun saveReviewRound(review: ReviewOverview?, output: String, round: Int, task: Long, computer: String) {
        val json = review?.let { WireJson.encodeToString(it) }
        locked {
            db.run(
                "insert or replace into review_round (computer, task, round, json, output) values (?, ?, ?, ?, ?)",
                computer, task, round.toLong(), json, output,
            )
        }
    }

    /** A round asked for before: its review (null when the computer no longer had it) and text; null when never asked. */
    fun reviewRound(computer: String, task: Long, round: Int): StoredRound? = reading {
        db.query("select json, output from review_round where computer = ? and task = ? and round = ?", computer, task, round.toLong()) { row ->
            StoredRound(row.textOrNull(0)?.let { runCatching { WireJson.decodeFromString<ReviewOverview>(it) }.getOrNull() }, row.text(1))
        }.firstOrNull()
    }

    // ---- 待发送 ----

    fun enqueue(item: OutboxItem, computer: String) {
        val json = WireJson.encodeToString<Command>(item.command)
        locked {
            db.run(
                "insert or replace into outbox (id, computer, json, at, state, error) values (?, ?, ?, ?, ?, ?)",
                item.id, computer, json, item.at, item.state.name, item.error,
            )
        }
    }

    fun outbox(computer: String): List<OutboxItem> = reading {
        // In the order queued: the row's own number orders those of the same millisecond.
        db.query("select id, json, at, state, error from outbox where computer = ? order by at, rowid", computer) {
            runCatching {
                OutboxItem(it.text(0), WireJson.decodeFromString(it.text(1)), it.long(2), OutboxItem.State.valueOf(it.text(3)), it.textOrNull(4))
            }.getOrNull()
        }.filterNotNull()
    }

    fun mark(id: String, state: OutboxItem.State, error: String? = null) =
        locked { db.run("update outbox set state = ?, error = ? where id = ?", state.name, error, id) }

    fun dequeue(id: String) = locked { db.run("delete from outbox where id = ?", id) }
}

/** 一台电脑的机密：登录令牌、这台手机的私钥、配对时的一次性密码（后两个是 base64）。 */
@kotlinx.serialization.Serializable
data class Secrets(val token: String, val privateKey: String, val secret: String) {
    fun privateKeyBytes(): ByteArray = Base64.getDecoder().decode(privateKey)
    fun secretBytes(): ByteArray = Base64.getDecoder().decode(secret)
}

interface SecretStore {
    fun load(computer: String): Secrets?
    fun save(secrets: Secrets, computer: String)
    fun remove(computer: String)
}
