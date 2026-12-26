package io.duolo.app.core

import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.launch
import kotlinx.coroutines.suspendCancellableCoroutine
import kotlinx.serialization.KSerializer
import kotlinx.serialization.Serializable
import kotlinx.serialization.encodeToString
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonObjectBuilder
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.contentOrNull
import kotlinx.serialization.json.put
import okhttp3.Call
import okhttp3.Callback
import okhttp3.MediaType.Companion.toMediaType
import okhttp3.OkHttpClient
import okhttp3.Request
import okhttp3.RequestBody
import okhttp3.RequestBody.Companion.toRequestBody
import okhttp3.Response
import okhttp3.WebSocket
import okhttp3.WebSocketListener
import java.io.IOException
import java.util.Base64
import java.util.concurrent.TimeUnit
import kotlin.coroutines.resume
import kotlin.coroutines.resumeWithException
import kotlin.random.Random

/** 给用户看的错误：错误码，文案是 `error.<code>`。 */
data class AppError(val code: String) : Exception(code) {
    /** What its text names (`{base}`, `{files}`), as the computer said ([CommandResult.params]). Not part of what the
     *  error is. */
    var params: Map<String, String> = emptyMap()
        private set

    constructor(code: String, params: Map<String, String>) : this(code) {
        this.params = params
    }

    companion object {
        val network = AppError("network")
        val server = AppError("server")
        val unauthorized = AppError("unauthorized")
        val computerOffline = AppError("computerOffline")
        val storage = AppError("storage")
        val badPairingLink = AppError("badPairingLink")
        /** The install QR (`<server>/app`) was scanned where a pairing code belongs. */
        val installCode = AppError("installCode")
        /** The server wants this phone signed in before it pairs. */
        val signInRequired = AppError("signInRequired")
        /** A decision went to the computer but no result came back in time: it may or may not have been done. */
        val noReply = AppError("noReply")
        /** Something asked of the computer couldn't be: it was away all along. */
        val offlineToView = AppError("offlineToView")
        /** Something asked of the computer had no answer in time. */
        val noAnswer = AppError("noAnswer")
    }
}

@Serializable
data class PeerInfo(val id: String, val name: String, val platform: String, val online: Boolean = false, val publicKey: String = "")

fun defaultHttp(): OkHttpClient = OkHttpClient.Builder().connectTimeout(20, TimeUnit.SECONDS).callTimeout(0, TimeUnit.SECONDS).build()

/** 服务端的 HTTP 接口（server/src/app.ts）。 */
/** Where the images of a message go before it (the server's `/v1/blobs`, docs/design/attachments.md). */
fun interface ImageServer {
    /** Keeps an image this phone sealed for computer [to]. Sending the same image again is fine. Throws
     *  `blobQuotaExceeded` or `imageTooLarge` when the server won't keep it, [AppError.network] when it can't be asked now. */
    suspend fun putImage(id: String, sealed: ByteArray, to: String, token: String)
}

/** Error codes the server gives that are shown as they are (`error.<code>`). */
private val SHOWN = setOf("invalidPairingCode", "signInRequired", "pairingOtherAccount", "signInFailed", "signInExpired", "tooManyCodes")

class ServerApi(private val server: String, http: OkHttpClient) : ImageServer {
    private val http = http.newBuilder().callTimeout(20, TimeUnit.SECONDS).build()
    private val uploads = http.newBuilder().callTimeout(120, TimeUnit.SECONDS).build()

    override suspend fun putImage(id: String, sealed: ByteArray, to: String, token: String) {
        val request = Request.Builder().url("$server/v1/blobs/$id").put(sealed.toRequestBody("application/octet-stream".toMediaType()))
            .header("authorization", "Bearer $token").header("duolo-to", to).build()
        val response = try {
            uploads.newCall(request).await()
        } catch (_: IOException) {
            throw AppError.network
        }
        response.use {
            if (it.isSuccessful) return
            val text = runCatching { it.body?.string().orEmpty() }.getOrDefault("")
            val code = runCatching { (WireJson.decodeFromString<JsonObject>(text)["error"] as? JsonPrimitive)?.contentOrNull }.getOrNull()
            throw when (it.code) {
                401 -> AppError.unauthorized
                413 -> AppError(if (code == "blobQuotaExceeded") code else "imageTooLarge")
                // Busy for now: tried again with the rest of the outbox.
                429, in 500..599 -> AppError.network
                else -> AppError("imageUnavailable")
            }
        }
    }

    @Serializable
    data class Claim(val token: String, val device: PeerInfo, val desktop: PeerInfo)

    @Serializable
    private data class DeviceBody(val name: String, val platform: String, val publicKey: String)

    @Serializable
    private data class ClaimBody(val code: String, val device: DeviceBody)

    /** Registers this phone with a pairing code. [account]: the token this phone signed in to the server with; the computer
     *  joins that account. Throws `signInRequired` without one where the server requires it. */
    suspend fun claim(code: String, name: String, platform: String, publicKey: ByteArray, account: String? = null): Claim {
        val body = ClaimBody(code, DeviceBody(name.take(80), platform, Base64.getEncoder().encodeToString(publicKey)))
        return call("POST", "/v1/pairings/claim", Claim.serializer(), json(WireJson.encodeToString(body)), account)
    }

    // ---- Account (docs/design/mobile-sign-in.md) ----

    @Serializable
    private data class Token(val token: String)

    @Serializable
    private data class User(val email: String)

    @Serializable
    private data class AccountBody(val user: User)

    private fun json(text: String) = text.toRequestBody("application/json".toMediaType())

    private fun json(vararg fields: Pair<String, String>) = json(buildJsonObject { for ((k, v) in fields) put(k, v) }.toString())

    /** Whether this server wants phones signed in, and how they can sign in. A server from before accounts: [SignInOptions.none]. */
    suspend fun signInOptions(): SignInOptions = try {
        call("GET", "/v1/account/options", SignInOptions.serializer())
    } catch (e: AppError) {
        if (e == AppError.network) throw e
        SignInOptions.none
    }

    /** Mails a sign-in code, in [locale]'s language. */
    suspend fun sendCode(email: String, locale: String) {
        call(
            "POST", "/v1/auth/email-otp/send-verification-otp", JsonObject.serializer(), json("email" to email, "type" to "sign-in"), locale = locale,
            refusals = mapOf("INVALID_EMAIL" to AppError("invalidEmail")),
        )
    }

    /** Signs in with a mailed code; the account's token. */
    suspend fun signIn(email: String, code: String): String {
        val wrong = AppError("invalidSignInCode")
        return call(
            "POST", "/v1/auth/sign-in/email-otp", Token.serializer(), json("email" to email, "otp" to code),
            refusals = mapOf("INVALID_OTP" to wrong, "OTP_EXPIRED" to wrong, "TOO_MANY_ATTEMPTS" to wrong),
        ).token
    }

    /** Takes the session a sign-in in the browser left for this phone ([BrowserSignIn]). */
    suspend fun exchange(flow: String, verifier: String): String =
        call("POST", "/v1/account/native/exchange", Token.serializer(), json("flow" to flow, "verifier" to verifier)).token

    /** The email of the account; `unauthorized` when the sign-in ended. */
    suspend fun accountEmail(token: String): String = call("GET", "/v1/account", AccountBody.serializer(), token = token).user.email

    /** Takes a computer paired before signing in into the account, by this phone's token for it. Throws
     *  `pairingOtherAccount` when it is in another account. */
    suspend fun adopt(computerToken: String, token: String) {
        call("POST", "/v1/account/adopt", JsonObject.serializer(), json("token" to computerToken), token)
    }

    suspend fun signOut(token: String) {
        call("POST", "/v1/account/sign-out", JsonObject.serializer(), token = token)
    }

    /** Deletes the account: every phone and computer in it is disconnected. */
    suspend fun deleteAccount(token: String) {
        call("DELETE", "/v1/account", JsonObject.serializer(), token = token)
    }

    @Serializable
    private data class PushBody(val kind: String, val token: String, val locale: String)

    /** 上报 FCM 令牌。`locale` 和 iOS 一样一起报上去（Android 自己显示通知，服务器用不上）。 */
    suspend fun registerPush(pushToken: String, locale: String, token: String) {
        val body = WireJson.encodeToString(PushBody("fcm", pushToken, locale)).toRequestBody("application/json".toMediaType())
        call("PUT", "/v1/devices/me/push", JsonObject.serializer(), body, token)
    }

    /** 解除这台手机：它的登录一起失效。 */
    suspend fun unlink(device: String, token: String) {
        call("DELETE", "/v1/devices/$device", JsonObject.serializer(), token = token)
    }

    /** Error reports (`POST /v1/reports`), without the account: nothing says whose they are. */
    suspend fun sendReports(body: String): ErrorReportQueue.Answer {
        val response = try {
            http.newCall(Request.Builder().url("$server/v1/reports").post(json(body)).header("user-agent", "Duolo").build()).await()
        } catch (_: IOException) {
            return ErrorReportQueue.Answer.Later
        }
        return response.use {
            when (it.code) {
                in 200..299 -> ErrorReportQueue.Answer.Taken
                400, 413, 422 -> ErrorReportQueue.Answer.Refused
                else -> ErrorReportQueue.Answer.Later
            }
        }
    }

    /** [refusals]: what better-auth's error codes mean for this call, so that only a refusal of what the user typed is
     *  shown as one. Ours give `error`; better-auth's give `code`. */
    /** The newest phone apps this server knows (`GET /v1/app/latest`); null from a server without the route. */
    suspend fun latestApps(): AppUpdate.Latest? {
        val response = try {
            http.newCall(Request.Builder().url("$server/v1/app/latest").build()).await()
        } catch (_: IOException) {
            throw AppError.network
        }
        response.use {
            if (it.code == 404) return null
            if (!it.isSuccessful) throw AppError.server
            val text = try {
                it.body?.string().orEmpty()
            } catch (_: IOException) {
                throw AppError.network
            }
            return runCatching { WireJson.decodeFromString(AppUpdate.Latest.serializer(), text) }.getOrElse { throw AppError.server }
        }
    }

    private suspend fun <T> call(
        method: String, path: String, type: KSerializer<T>, body: RequestBody? = null, token: String? = null, locale: String? = null,
        refusals: Map<String, AppError> = emptyMap(),
    ): T {
        val request = Request.Builder().url(server + path).method(method, body ?: if (method == "POST") ByteArray(0).toRequestBody() else null)
        if (token != null) request.header("authorization", "Bearer $token")
        if (locale != null) request.header("accept-language", locale)
        val response = try {
            http.newCall(request.build()).await()
        } catch (_: IOException) {
            throw AppError.network
        }
        response.use {
            val text = try {
                it.body?.string().orEmpty()
            } catch (_: IOException) {
                throw AppError.network
            }
            if (!it.isSuccessful) {
                val error = runCatching { WireJson.decodeFromString<JsonObject>(text) }.getOrNull()
                fun field(name: String) = (error?.get(name) as? JsonPrimitive)?.contentOrNull
                val code = field("error")
                throw when {
                    field("code") in refusals -> refusals.getValue(field("code")!!)
                    it.code == 401 -> AppError.unauthorized
                    code in SHOWN -> AppError(code!!)
                    else -> AppError.server
                }
            }
            return runCatching { WireJson.decodeFromString(type, text) }.getOrElse { throw AppError.server }
        }
    }
}

private suspend fun Call.await(): Response = suspendCancellableCoroutine { c ->
    c.invokeOnCancellation { cancel() }
    enqueue(object : Callback {
        override fun onFailure(call: Call, e: IOException) = c.resumeWithException(e)
        override fun onResponse(call: Call, response: Response) = c.resume(response) { _, r, _ -> r.close() }
    })
}

/** 到服务器的一条连接。测试里换成假的。 */
interface RelayConnection {
    /** 发出去了（进了发送队列）返回 true。 */
    fun send(text: String): Boolean

    /** 下一条消息；断开时抛 `RelayClosed`。 */
    suspend fun receive(): String
    fun close()
}

interface RelayTransport {
    suspend fun open(server: String, token: String): RelayConnection
}

/** WebSocket 关闭码：4401 = 登录失效，4000 = 同一台设备在别处连上了。 */
class RelayClosed(val code: Int) : Exception("closed $code")

/** 第 n 次重连前等多久（毫秒）：翻倍，最多 30 秒。实际再乘 0.5～1，免得服务器恢复时一起涌上来。 */
object Backoff {
    fun delay(attempt: Int): Long = minOf(30_000L, 1000L shl attempt.coerceIn(0, 5))
    fun jittered(attempt: Int): Long = (delay(attempt) * Random.nextDouble(0.5, 1.0)).toLong()
}

class OkHttpTransport(private val http: OkHttpClient) : RelayTransport {
    override suspend fun open(server: String, token: String): RelayConnection {
        // 令牌放请求头，不放地址里，免得进日志。
        val request = Request.Builder().url("$server/v1/connect").header("authorization", "Bearer $token").build()
        if (token.startsWith("demo_http_") && request.url.encodedPath.endsWith("/demo/v1/connect")) {
            return DemoConnection(http, request)
        }
        return Connection(http, request)
    }

    // Only the demo computer replies synchronously. Serialize requests to preserve the relay's ordering.
    private class DemoConnection(http: OkHttpClient, request: Request) : RelayConnection {
        private val outbox = Channel<String>(64)
        private val inbox = Channel<String>(64)
        private val worker = CoroutineScope(Dispatchers.IO).launch {
            var code = 0
            try {
                for (text in outbox) {
                    val body = text.toRequestBody("application/json".toMediaType())
                    val call = http.newCall(request.newBuilder().post(body).build())
                    call.timeout().timeout(20, TimeUnit.SECONDS)
                    val frames = call.await().use { response ->
                        if (response.code == 401) code = 4401
                        if (!response.isSuccessful) return@launch
                        WireJson.decodeFromString<List<String>>(response.body?.string() ?: return@launch)
                    }
                    for (frame in frames) inbox.send(frame)
                }
            } catch (_: IOException) {
                // Reconnect through the normal relay backoff.
            } catch (_: IllegalArgumentException) {
                // Invalid frame list.
            } finally {
                outbox.close()
                inbox.close(RelayClosed(code))
            }
        }

        init { send("""{"type":"hello"}""") }
        override fun send(text: String) = outbox.trySend(text).isSuccess
        override suspend fun receive(): String = inbox.receive()
        override fun close() {
            worker.cancel()
            outbox.close()
            inbox.close(RelayClosed(1001))
        }
    }

    private class Connection(http: OkHttpClient, request: Request) : WebSocketListener(), RelayConnection {
        private val inbox = Channel<String>(Channel.UNLIMITED)
        private val socket = http.newWebSocket(request, this)

        override fun onMessage(webSocket: WebSocket, text: String) {
            inbox.trySend(text)
        }

        override fun onClosing(webSocket: WebSocket, code: Int, reason: String) {
            inbox.close(RelayClosed(code))
            webSocket.close(1000, null)
        }

        override fun onClosed(webSocket: WebSocket, code: Int, reason: String) {
            inbox.close(RelayClosed(code))
        }

        override fun onFailure(webSocket: WebSocket, t: Throwable, response: Response?) {
            inbox.close(RelayClosed(0))
        }

        override fun send(text: String) = socket.send(text)
        override suspend fun receive(): String = inbox.receive()
        override fun close() {
            inbox.close(RelayClosed(1001))
            if (!socket.close(1001, null)) socket.cancel()
        }
    }
}

/** 服务器转发协议里，手机发给服务器的（server/src/relay.ts）。 */
internal object RelayFrames {
    private fun frame(type: String, body: JsonObjectBuilder.() -> Unit = {}) = buildJsonObject {
        put("type", type)
        body()
    }.toString()

    /** [transient]: kept out of the server's offline mailbox, an error back when the other is away (requests for pages on the
     *  computer). [ttl] (ms): how long the server may keep it for a device that is away; older servers keep it as long as
     *  anything. */
    fun send(to: String, id: String, body: String, transient: Boolean = false, ttl: Long? = null) = frame("send") {
        put("to", to)
        put("id", id)
        put("body", body)
        if (transient) put("transient", true)
        if (ttl != null && !transient) put("ttl", ttl)
    }

    fun ack(ids: List<String>) = frame("ack") { put("ids", kotlinx.serialization.json.JsonArray(ids.map { JsonPrimitive(it) })) }
    fun ping() = frame("ping")
}
