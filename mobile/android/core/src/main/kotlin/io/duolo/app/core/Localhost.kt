package io.duolo.app.core

import kotlinx.coroutines.CompletableDeferred
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.contentOrNull
import kotlinx.serialization.json.int
import kotlinx.serialization.json.intOrNull
import kotlinx.serialization.json.jsonArray
import kotlinx.serialization.json.jsonPrimitive
import kotlinx.serialization.json.put
import java.util.Base64
import java.util.UUID
import java.util.concurrent.ConcurrentHashMap

/**
 * 手机上打开电脑本机的网页：网页视图的每个请求经加密通道发给电脑，电脑请求本机的这个端口，响应分段发回。
 * 消息格式见 mobile/contract/localhost.json 和 crates/duolo-link/src/localhost.rs，和 iOS 一致。
 */
object Localhost {
    /** 一个响应最多多大（和电脑一致）。 */
    const val MAX_RESPONSE = 8 * 1024 * 1024

    /** 请求正文最多多大。 */
    const val MAX_REQUEST_BODY = 96 * 1024

    /** 等电脑回多久：电脑等本机 20 秒，再加上传输。 */
    const val TIMEOUT_MS = 30_000L

    /** 最多跟几次重定向。 */
    const val MAX_REDIRECTS = 5
}

/** 电脑本机上的一个网页：端口和路径（带查询串）。只认 localhost / 127.0.0.1 / 0.0.0.0 / [::1]。 */
data class LocalhostTarget(val port: Int, val path: String) {
    /** 给人看、也是网页视图里加载的地址：`http://localhost:3000/`（Android 的网页视图能拦下所有请求）。 */
    val url: String get() = "http://localhost:$port$path"

    /** iOS 网页视图里用的地址，样例里两端都核对。 */
    val local: String get() = "$SCHEME://localhost:$port$path"

    /** 重定向到哪里：`Location` 相对这个地址算；跳出本机的返回空。 */
    fun redirect(location: String): LocalhostTarget? {
        val loc = location.trim()
        if ("://" in loc) return link(loc)
        if (loc.startsWith("//")) return null
        val base = path.substringBefore('?')
        if (loc.startsWith("?")) return LocalhostTarget(port, base + loc)
        val target = loc.substringBefore('?')
        val query = if ('?' in loc) "?" + loc.substringAfter('?') else ""
        val merged = if (target.startsWith("/")) target else base.substring(0, base.lastIndexOf('/') + 1) + target
        return LocalhostTarget(port, removeDots(merged) + query)
    }

    companion object {
        const val SCHEME = "duolo-local"
        private val hosts = setOf("localhost", "127.0.0.1", "0.0.0.0", "[::1]")
        private val candidate = Regex("""(?i)http://[^\s<>"'`)\]*]+""")

        /** 地址（`http://localhost:3000/a`，或 `duolo-local://…`）。别的主机、https 都不认。 */
        fun link(text: String): LocalhostTarget? = parse(text.trim(), setOf("http", SCHEME))

        /** 用户手动输入的：`3000`、`:5173`、`localhost:8080/admin`，或者完整的地址。 */
        fun input(text: String): LocalhostTarget? {
            val t = text.trim()
            val digits = t.removePrefix(":")
            if (digits.isNotEmpty() && digits.all { it in '0'..'9' }) return port(digits)?.let { LocalhostTarget(it, "/") }
            if (t.isEmpty()) return null
            return parse(if ("://" in t) t else "http://$t", setOf("http"))
        }

        private fun parse(text: String, schemes: Set<String>): LocalhostTarget? {
            val split = text.indexOf("://")
            if (split < 0 || text.substring(0, split).lowercase() !in schemes) return null
            val rest = text.substring(split + 3).substringBefore('#')
            val end = rest.indexOfFirst { it == '/' || it == '?' }.let { if (it < 0) rest.length else it }
            val authority = rest.substring(0, end).lowercase()
            var path = rest.substring(end)
            if (path.isEmpty()) path = "/" else if (path.startsWith("?")) path = "/$path"
            if ('@' in authority || path.any { it.code <= 0x20 || it.code >= 0x7f }) return null
            val host: String
            var portText: String? = null
            if (authority.startsWith("[")) {
                val close = authority.indexOf(']')
                if (close < 0) return null
                host = authority.substring(0, close + 1)
                val after = authority.substring(close + 1)
                if (after.isNotEmpty()) {
                    if (!after.startsWith(":")) return null
                    portText = after.substring(1)
                }
            } else if (':' in authority) {
                host = authority.substringBeforeLast(':')
                portText = authority.substringAfterLast(':')
            } else {
                host = authority
            }
            if (host !in hosts) return null
            val port = if (portText == null) 80 else port(portText) ?: return null
            return LocalhostTarget(port, path)
        }

        private fun port(text: String): Int? =
            text.takeIf { it.length in 1..5 && it.all { c -> c in '0'..'9' } }?.toInt()?.takeIf { it in 1..65535 }

        /** 文字里每个本机地址的位置（去掉句末的标点），给界面加链接用。 */
        fun ranges(text: String): List<IntRange> = candidate.findAll(text).mapNotNull { m ->
            var end = m.range.last + 1
            while (end > m.range.first && text[end - 1] in ".,;:!?") end--
            val range = m.range.first until end
            range.takeIf { link(text.substring(range)) != null }
        }.toList()

        /** 文字里出现的本机地址，重复的只算一次，按出现的先后。 */
        fun find(text: String): List<String> = ranges(text).map { text.substring(it) }.distinct()

        /** 去掉路径里的 `.` 和 `..`。 */
        private fun removeDots(path: String): String {
            val out = ArrayList<String>()
            val parts = path.split('/').drop(1)
            parts.forEachIndexed { i, part ->
                val isLast = i == parts.size - 1
                when (part) {
                    "." -> if (isLast) out += ""
                    ".." -> {
                        if (out.isNotEmpty()) out.removeAt(out.size - 1)
                        if (isLast) out += ""
                    }
                    else -> out += part
                }
            }
            return "/" + out.joinToString("/")
        }
    }
}

/** 网页视图里的一个请求。 */
data class LocalhostRequest(
    val target: LocalhostTarget,
    val method: String = "GET",
    val headers: List<Pair<String, String>> = emptyList(),
    val body: ByteArray = ByteArray(0),
    val id: String = UUID.randomUUID().toString(),
    /** 发出的时间（Unix 毫秒）：电脑拒绝太旧的和重复的，服务器重放不了。 */
    val at: Long = System.currentTimeMillis(),
) {
    fun toJson(): JsonObject = buildJsonObject {
        put("v", WIRE_VERSION)
        put("type", "http_request")
        put("id", id)
        put("at", at)
        put("port", target.port)
        put("method", method.uppercase())
        put("path", target.path)
        put("headers", JsonArray(headers.map { JsonArray(listOf(JsonPrimitive(it.first), JsonPrimitive(it.second))) }))
        put("body", Base64.getEncoder().encodeToString(body))
    }
}

/** 响应的一段（`http_response`）。 */
data class LocalhostFrame(
    val id: String,
    val part: Int,
    val last: Int,
    val status: Int?,
    val headers: List<Pair<String, String>>?,
    val error: String?,
    val body: String,
) {
    companion object {
        /** 是这种消息才解出来；别的消息返回空，交给 [DesktopMessage]。 */
        fun parse(o: JsonObject): LocalhostFrame? {
            if (o["type"]?.jsonPrimitive?.contentOrNull != "http_response" || o["v"]?.jsonPrimitive?.intOrNull != WIRE_VERSION) return null
            return runCatching {
                LocalhostFrame(
                    id = o.getValue("id").jsonPrimitive.content,
                    part = o.getValue("part").jsonPrimitive.int,
                    last = o.getValue("last").jsonPrimitive.int,
                    status = o["status"]?.jsonPrimitive?.intOrNull,
                    headers = o["headers"]?.jsonArray?.mapNotNull { h ->
                        h.jsonArray.takeIf { it.size == 2 }?.let { it[0].jsonPrimitive.content to it[1].jsonPrimitive.content }
                    },
                    error = o["error"]?.jsonPrimitive?.contentOrNull,
                    body = o["body"]?.jsonPrimitive?.contentOrNull.orEmpty(),
                )
            }.getOrNull()
        }
    }
}

/** 凑齐了的响应。`target` 是跟过重定向后最后的地址。 */
class LocalhostResponse(val status: Int, val headers: List<Pair<String, String>>, val body: ByteArray, val target: LocalhostTarget) {
    fun header(name: String): String? = headers.firstOrNull { it.first.equals(name, ignoreCase = true) }?.second

    /** `content-type` 里的类型。 */
    val mimeType: String? get() = header("content-type")?.substringBefore(';')?.trim()?.lowercase()

    /** `content-type` 里的字符集。 */
    val charset: String? get() = header("content-type")?.split(';')?.drop(1)?.map { it.trim() }
        ?.firstOrNull { it.startsWith("charset=", ignoreCase = true) }?.substringAfter('=')?.trim('"')

    val isRedirect: Boolean get() = status in setOf(301, 302, 303, 307, 308) && header("location") != null
}

/** 把一个响应的几段按序号拼起来（可能乱序、重复）。 */
class LocalhostAssembler {
    class Done(val status: Int, val headers: List<Pair<String, String>>, val body: ByteArray)

    private val parts = HashMap<Int, ByteArray>()
    private var head: Pair<Int, List<Pair<String, String>>>? = null
    private var size = 0

    /** 收到一段。凑齐了返回；出错抛错误码；还差的返回空。 */
    fun add(frame: LocalhostFrame): Done? {
        frame.error?.let { throw AppError(it) }
        if (frame.part < 0 || frame.part > frame.last || frame.part in parts) return null
        val data = runCatching { Base64.getDecoder().decode(frame.body) }.getOrNull() ?: return null
        size += data.size
        if (size > Localhost.MAX_RESPONSE) throw AppError("localhostTooLarge")
        parts[frame.part] = data
        if (frame.part == 0) head = (frame.status ?: 502) to frame.headers.orEmpty()
        val head = head ?: return null
        if (parts.size != frame.last + 1) return null
        val body = (0..frame.last).fold(ByteArray(0)) { acc, i -> acc + (parts[i] ?: ByteArray(0)) }
        return Done(head.first, head.second, body)
    }
}

/** 在等电脑回的请求。同步引擎收到 `http_response` 交给这里，断线时全部失败。可以从任何线程调用。 */
class LocalhostTunnel {
    private class Waiting(val assembler: LocalhostAssembler, val reply: CompletableDeferred<LocalhostAssembler.Done>)

    private val waiting = ConcurrentHashMap<String, Waiting>()

    fun register(id: String): CompletableDeferred<LocalhostAssembler.Done> =
        CompletableDeferred<LocalhostAssembler.Done>().also { waiting[id] = Waiting(LocalhostAssembler(), it) }

    fun forget(id: String) {
        waiting.remove(id)
    }

    fun receive(frame: LocalhostFrame) {
        val entry = waiting[frame.id] ?: return
        val done = try {
            synchronized(entry) { entry.assembler.add(frame) } ?: return
        } catch (e: AppError) {
            waiting.remove(frame.id)
            entry.reply.completeExceptionally(e)
            return
        }
        waiting.remove(frame.id)
        entry.reply.complete(done)
    }

    /** 服务器说电脑不在线。是这里的请求返回 true。 */
    fun fail(id: String, error: AppError): Boolean {
        val entry = waiting.remove(id) ?: return false
        entry.reply.completeExceptionally(error)
        return true
    }

    fun failAll(error: AppError) {
        for (id in waiting.keys.toList()) fail(id, error)
    }
}
