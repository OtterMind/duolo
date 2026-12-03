package io.duolo.app

import android.annotation.SuppressLint
import android.content.ActivityNotFoundException
import android.content.Context
import android.content.Intent
import android.graphics.Bitmap
import android.net.Uri
import android.os.Handler
import android.os.Looper
import android.webkit.WebResourceRequest
import android.webkit.WebResourceResponse
import android.webkit.WebView
import android.webkit.WebViewClient
import androidx.activity.compose.BackHandler
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.LocalTextStyle
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.compositionLocalOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.viewinterop.AndroidView
import io.duolo.app.core.AppError
import io.duolo.app.core.LocalhostResponse
import io.duolo.app.core.LocalhostTarget
import kotlinx.coroutines.runBlocking
import java.io.ByteArrayInputStream

/** 对话里的本机地址点了在应用里打开（[TaskScreen] 提供）。 */
val LocalOpenLocalhost = compositionLocalOf<((LocalhostTarget) -> Unit)?> { null }

/**
 * 打开电脑本机的网页（Agent 起的开发服务器）。网页视图照常加载 `http://localhost:端口/…`，
 * 发往本机地址的每个请求都被拦下，经电脑代为发出（[AppModel.loadLocalhost]）；别的网站照常从手机上网。
 * 拦下的请求拿不到正文（系统不给），表单的 POST 只能发出空正文；不支持 WebSocket（热更新），点刷新即可。
 */
@SuppressLint("SetJavaScriptEnabled")
@Composable
fun LocalhostScreen(target: LocalhostTarget, close: () -> Unit) {
    val model = LocalModel.current
    val t = model.t
    val context = LocalContext.current
    var address by remember { mutableStateOf(target.url) }
    var loading by remember { mutableStateOf(true) }
    var error by remember { mutableStateOf<AppError?>(null) }
    val web = remember {
        WebView(context).apply {
            settings.javaScriptEnabled = true
            settings.domStorageEnabled = true
            webViewClient = TunnelClient(
                context,
                load = { target, method, headers, follow -> runBlocking { model.loadLocalhost(target, method, headers, follow) } },
                failed = { error = it },
                started = {
                    loading = true
                    error = null
                },
                finished = { loading = false },
                moved = { url -> LocalhostTarget.link(url)?.let { address = it.url } },
            )
            loadUrl(target.url)
        }
    }
    DisposableEffect(web) { onDispose { web.destroy() } }
    BackHandler { if (web.canGoBack()) web.goBack() else close() }

    Column(Modifier.fillMaxSize().background(palette.bg).statusBarsPadding()) {
        Row(Modifier.fillMaxWidth().padding(horizontal = 4.dp, vertical = 2.dp), verticalAlignment = Alignment.CenterVertically) {
            IconButton(R.drawable.ic_x, t("common.collapse"), onClick = close)
            Label(address, Modifier.weight(1f), size = 13.sp, color = palette.muted, maxLines = 1, align = TextAlign.Center, style = LocalTextStyle.current.copy(fontFamily = FontFamily.Monospace))
            IconButton(R.drawable.ic_sync, t("mobile.localhost.reload")) {
                error = null
                web.reload()
            }
        }
        Box(Modifier.fillMaxWidth().height(1.dp).background(palette.line))
        Box(Modifier.weight(1f).fillMaxWidth().navigationBarsPadding()) {
            AndroidView({ web }, Modifier.fillMaxSize())
            if (loading && error == null) CircularProgressIndicator(Modifier.align(Alignment.Center), color = palette.green)
            error?.let { problem ->
                Column(
                    Modifier.fillMaxSize().background(palette.bg).padding(32.dp), Arrangement.spacedBy(16.dp, Alignment.CenterVertically),
                    Alignment.CenterHorizontally,
                ) {
                    Icon(R.drawable.ic_alert, size = 24.dp, tint = palette.muted)
                    Label(model.message(problem), align = TextAlign.Center)
                    BigButton(t("mobile.retry")) {
                        error = null
                        web.reload()
                    }
                }
            }
        }
    }
}

/** 拦下发往本机地址的请求，交给电脑。回调都在网页视图的后台线程上，界面状态切回主线程改。 */
private class TunnelClient(
    private val context: Context,
    private val load: (LocalhostTarget, String, List<Pair<String, String>>, Boolean) -> LocalhostResponse,
    private val failed: (AppError) -> Unit,
    private val started: () -> Unit,
    private val finished: () -> Unit,
    private val moved: (String) -> Unit,
) : WebViewClient() {
    private val main = Handler(Looper.getMainLooper())

    override fun shouldInterceptRequest(view: WebView, request: WebResourceRequest): WebResourceResponse? {
        val target = LocalhostTarget.link(request.url.toString()) ?: return null
        val isMain = request.isForMainFrame
        val response = try {
            // 网页本身的重定向让网页视图换地址（相对链接才对）；子资源的由核心库跟着走。
            load(target, request.method, request.requestHeaders.toList(), !isMain)
        } catch (e: AppError) {
            if (isMain) main.post { failed(e) }
            return WebResourceResponse("text/plain", "utf-8", 502, "Bad Gateway", emptyMap(), ByteArrayInputStream(ByteArray(0)))
        }
        if (response.isRedirect) {
            val location = response.header("location").orEmpty()
            val next = response.target.redirect(location)
            if (next == null) {
                main.post { openOutside(Uri.parse(location)) }
                return WebResourceResponse("text/plain", "utf-8", 204, "No Content", emptyMap(), ByteArrayInputStream(ByteArray(0)))
            }
            val url = org.json.JSONObject.quote(next.url)
            val html = "<!doctype html><meta charset=utf-8><script>location.replace($url)</script>"
            return WebResourceResponse("text/html", "utf-8", 200, "OK", emptyMap(), ByteArrayInputStream(html.toByteArray()))
        }
        val headers = LinkedHashMap<String, String>()
        for ((name, value) in response.headers) headers[name] = headers[name]?.let { "$it, $value" } ?: value
        // 系统只接受 1xx/2xx/4xx/5xx 的状态码，原因短语也不能为空。
        val status = response.status.takeIf { it in 100..299 || it in 400..599 } ?: 502
        return WebResourceResponse(
            response.mimeType ?: "application/octet-stream", response.charset, status, reason(status), headers, ByteArrayInputStream(response.body),
        )
    }

    override fun shouldOverrideUrlLoading(view: WebView, request: WebResourceRequest): Boolean {
        val url = request.url
        if (url.scheme in setOf("http", "https") && LocalhostTarget.link(url.toString()) != null) return false
        // 别的网站交给系统浏览器。
        openOutside(url)
        return true
    }

    override fun onPageStarted(view: WebView, url: String, favicon: Bitmap?) {
        started()
        moved(url)
    }

    override fun onPageFinished(view: WebView, url: String) = finished()

    override fun doUpdateVisitedHistory(view: WebView, url: String, isReload: Boolean) = moved(url)

    private fun openOutside(uri: Uri) {
        try {
            context.startActivity(Intent(Intent.ACTION_VIEW, uri).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
        } catch (_: ActivityNotFoundException) {
        }
    }

    private fun reason(status: Int) = when (status) {
        200 -> "OK"
        201 -> "Created"
        204 -> "No Content"
        400 -> "Bad Request"
        401 -> "Unauthorized"
        403 -> "Forbidden"
        404 -> "Not Found"
        500 -> "Internal Server Error"
        502 -> "Bad Gateway"
        else -> "Status"
    }
}

/** 选一个要打开的本机网页：手动输入端口或地址，或者点任务对话里出现过的地址。 */
@Composable
fun LocalhostPicker(links: List<String>, open: (LocalhostTarget) -> Unit, dismiss: () -> Unit) {
    val t = LocalModel.current.t
    var input by remember { mutableStateOf("") }
    var invalid by remember { mutableStateOf(false) }
    val go = {
        val target = LocalhostTarget.input(input)
        if (target == null) invalid = true else open(target)
    }
    AlertDialog(
        onDismissRequest = dismiss,
        containerColor = palette.bg,
        title = { Label(t("mobile.localhost.title"), size = 18.sp, weight = FontWeight.SemiBold) },
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
                BasicTextField(
                    input, {
                        input = it
                        invalid = false
                    },
                    Modifier.fillMaxWidth().clip(RoundedCornerShape(10.dp)).background(palette.raised).padding(horizontal = 12.dp, vertical = 12.dp),
                    singleLine = true,
                    textStyle = LocalTextStyle.current.copy(color = palette.text, fontFamily = FontFamily.Monospace, fontSize = 16.sp),
                    cursorBrush = SolidColor(palette.green),
                    keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Uri, imeAction = ImeAction.Go),
                    keyboardActions = KeyboardActions(onGo = { go() }),
                ) { field ->
                    if (input.isEmpty()) Label(t("mobile.localhost.placeholder"), color = palette.muted, maxLines = 1)
                    field()
                }
                if (invalid) Label(t("mobile.localhost.invalid"), size = 14.sp, color = palette.bad)
                if (links.isNotEmpty()) {
                    Label(t("mobile.localhost.found"), size = 14.sp, color = palette.muted)
                    LazyColumn(Modifier.heightIn(max = 220.dp)) {
                        items(links) { link ->
                            Row(
                                Modifier.fillMaxWidth().heightIn(min = 44.dp).clickable { LocalhostTarget.link(link)?.let(open) },
                                Arrangement.spacedBy(10.dp), Alignment.CenterVertically,
                            ) {
                                Icon(R.drawable.ic_browser, size = 16.dp, tint = palette.muted)
                                Label(link, size = 14.sp, maxLines = 1, style = LocalTextStyle.current.copy(fontFamily = FontFamily.Monospace))
                            }
                        }
                    }
                }
                Label(t("mobile.localhost.hint"), size = 13.sp, color = palette.muted)
            }
        },
        confirmButton = { TextButton({ go() }, enabled = input.isNotBlank()) { Label(t("mobile.localhost.go"), color = palette.greenText, weight = FontWeight.Medium) } },
        dismissButton = { TextButton(dismiss) { Label(t("common.cancel"), weight = FontWeight.Medium) } },
    )
}
