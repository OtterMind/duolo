package io.duolo.app

import android.annotation.SuppressLint
import android.content.ActivityNotFoundException
import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import android.content.Intent
import android.graphics.Color as AndroidColor
import android.net.Uri
import android.os.Handler
import android.os.Looper
import android.view.HapticFeedbackConstants
import android.view.inputmethod.InputMethodManager
import android.webkit.JavascriptInterface
import android.webkit.WebResourceRequest
import android.webkit.WebView
import android.webkit.WebViewClient
import androidx.activity.compose.BackHandler
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.gestures.waitForUpOrCancellation
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.isImeVisible
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.defaultMinSize
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.role
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.viewinterop.AndroidView
import androidx.compose.material3.LocalTextStyle
import io.duolo.app.core.AppError
import io.duolo.app.core.Command
import io.duolo.app.core.Feature
import io.duolo.app.core.LocalhostTarget
import io.duolo.app.core.TerminalEvent
import io.duolo.app.core.TerminalModifiers
import io.duolo.app.core.TerminalSession
import io.duolo.app.core.TerminalStep
import kotlinx.coroutines.cancel
import kotlinx.coroutines.delay
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import org.json.JSONObject
import java.util.Base64

/** The terminal's own background, as the desktop's (app/src/styles.css). */
private val TERMINAL_BG = Color(0xFF161616)

/**
 * A task's terminal on the phone (docs/mobile.md, "Terminal on the phone"): the computer's terminal as it shows it,
 * drawn by xterm.js (mobile/terminal/, shared with iOS), at the computer's size fitted to the phone's width. Watching
 * only until "Type" is on; then the keyboard and the key bar type into it, as Orca's mobile terminal.
 */
@SuppressLint("SetJavaScriptEnabled")
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun TerminalScreen(task: Long, close: () -> Unit, openLocalhost: (LocalhostTarget) -> Unit) {
    val model = LocalModel.current
    val t = model.t
    val context = LocalContext.current
    val screen = remember { TerminalPage(context) }
    var moreKeys by remember { mutableStateOf(false) }
    screen.onLink = { url ->
        val target = LocalhostTarget.link(url)
        if (target != null) openLocalhost(target) else openOutside(context, Uri.parse(url))
    }

    LaunchedEffect(task) { screen.start { model.openTerminal(task) } }
    DisposableEffect(screen) { onDispose { screen.stop() } }
    BackHandler(onBack = close)

    Column(Modifier.fillMaxSize().background(palette.bg).statusBarsPadding()) {
        Row(Modifier.fillMaxWidth().padding(horizontal = 4.dp, vertical = 2.dp), verticalAlignment = Alignment.CenterVertically) {
            IconButton(R.drawable.ic_x, t("common.collapse"), onClick = close)
            Label(
                model.row(task)?.let { model.title(it.task) }.orEmpty(), Modifier.weight(1f), weight = FontWeight.SemiBold, maxLines = 1,
                align = TextAlign.Center,
            )
            IconButton(R.drawable.ic_copy, t("mobile.terminal.copy")) { screen.copyText() }
            // Shows the other way: the computer's width while at the phone's size, and back.
            IconButton(
                if (screen.phoneFit) R.drawable.ic_device_desktop else R.drawable.ic_device_mobile,
                t(if (screen.phoneFit) "mobile.terminal.desktopWidth" else "mobile.terminal.phoneSize"),
            ) { screen.usePhoneFit(!screen.phoneFit) }
        }
        Box(Modifier.fillMaxWidth().height(1.dp).background(palette.line))
        Column(Modifier.weight(1f).fillMaxWidth().navigationBarsPadding().imePadding()) {
            Box(Modifier.weight(1f).fillMaxWidth().background(TERMINAL_BG)) {
                AndroidView({ screen.web }, Modifier.fillMaxSize())
                Overlay(screen, task)
            }
            if (screen.typing) KeyBar(screen) { moreKeys = true }
        }
    }
    if (moreKeys) {
        ModalBottomSheet({ moreKeys = false }, containerColor = palette.bg) {
            MoreKeys(screen) { moreKeys = false }
        }
    }
}

@Composable
private fun Overlay(screen: TerminalPage, task: Long) {
    val model = LocalModel.current
    val t = model.t
    val scope = rememberCoroutineScope()
    val ended = screen.ended
    when {
        ended != null -> Column(
            Modifier.fillMaxSize().background(palette.bg).padding(32.dp), Arrangement.spacedBy(16.dp, Alignment.CenterVertically),
            Alignment.CenterHorizontally,
        ) {
            Icon(R.drawable.ic_terminal, size = 24.dp, tint = palette.muted)
            Label(ended.error?.let(model::message) ?: t("mobile.terminal.ended"), align = TextAlign.Center)
            if (ended.error?.code == "terminalInChat") {
                val switching = model.availability(Feature.SET_SURFACE, model.row(task)?.task)
                BigButton(t("mobile.terminal.switch"), enabled = switching.isAvailable && !screen.switching) {
                    screen.switching = true
                    model.submit(Command.SetSurface(task, "terminal")) { ok ->
                        scope.launch {
                            // The computer starts the terminal after answering; give it a moment before asking for it.
                            if (ok) {
                                delay(1_500)
                                screen.reopen()
                            }
                            screen.switching = false
                        }
                    }
                }
                switching.explanation(t)?.let { Label(it, size = 13.sp, color = palette.muted, align = TextAlign.Center) }
            } else {
                BigButton(t("mobile.retry")) { scope.launch { screen.reopen() } }
            }
        }
        screen.state == TerminalSession.State.Connecting -> Column(
            Modifier.fillMaxSize(), Arrangement.spacedBy(12.dp, Alignment.CenterVertically), Alignment.CenterHorizontally,
        ) {
            CircularProgressIndicator(color = palette.green)
            Label(t("mobile.terminal.connecting"), size = 13.sp, color = palette.muted)
        }
        screen.state == TerminalSession.State.Offline -> Box(Modifier.fillMaxWidth().padding(12.dp), Alignment.TopCenter) {
            Label(
                t("mobile.terminal.offline"), Modifier.clip(RoundedCornerShape(8.dp)).background(palette.raised).padding(horizontal = 12.dp, vertical = 8.dp),
                size = 13.sp,
            )
        }
    }
}

/**
 * The keys a phone keyboard lacks, above it: two rows that fit the width, so every key is in sight (none scrolled
 * off). Enter, which sends what was typed, is green at the end of the first row; the rest of the keys are under ⋯.
 */
@OptIn(androidx.compose.foundation.layout.ExperimentalLayoutApi::class)
@Composable
private fun KeyBar(screen: TerminalPage, more: () -> Unit) {
    val t = LocalModel.current.t
    Column(Modifier.fillMaxWidth().background(palette.raised).padding(6.dp), Arrangement.spacedBy(6.dp)) {
        Row(Modifier.fillMaxWidth(), Arrangement.spacedBy(5.dp), Alignment.CenterVertically) {
            val key = Modifier.weight(1f)
            KeyCap("Esc", key) { screen.key("escape") }
            KeyCap("Tab", key) { screen.key("tab") }
            KeyCap("⇧Tab", key) { screen.key("shiftTab") }
            KeyCap("←", key, repeats = true) { screen.key("arrowLeft") }
            KeyCap("↑", key, repeats = true) { screen.key("arrowUp") }
            KeyCap("↓", key, repeats = true) { screen.key("arrowDown") }
            KeyCap("→", key, repeats = true) { screen.key("arrowRight") }
            KeyCap("⏎", key, primary = true, spoken = t("mobile.terminal.enter")) { screen.key("enter") }
        }
        Row(Modifier.fillMaxWidth(), Arrangement.spacedBy(5.dp), Alignment.CenterVertically) {
            val key = Modifier.weight(1f)
            KeyCap("Ctrl", key, held = screen.modifiers.ctrl) { screen.modifiers = screen.modifiers.copy(ctrl = !screen.modifiers.ctrl) }
            KeyCap("Alt", key, held = screen.modifiers.alt) { screen.modifiers = screen.modifiers.copy(alt = !screen.modifiers.alt) }
            KeyCap("^C", key) { screen.key("ctrlC") }
            KeyCap("^D", key) { screen.key("ctrlD") }
            KeyCap("^Z", key) { screen.key("ctrlZ") }
            KeyCap("^R", key) { screen.key("ctrlR") }
            IconKey(R.drawable.ic_paste, t("mobile.terminal.paste"), key) { screen.paste() }
            IconKey(R.drawable.ic_kebab_horizontal, t("mobile.terminal.moreKeys"), key, more)
            if (WindowInsets.isImeVisible) {
                IconKey(R.drawable.ic_chevron_down, t("mobile.terminal.hideKeyboard"), key) { screen.hideKeyboard() }
            } else {
                IconKey(R.drawable.ic_keyboard, t("mobile.terminal.showKeyboard"), key) { screen.showKeyboard() }
            }
        }
    }
}

/** A key of the key bar drawn as an icon (paste, more keys, the keyboard). */
@Composable
private fun IconKey(id: Int, label: String, modifier: Modifier, action: () -> Unit) {
    val view = LocalView.current
    Box(
        modifier.heightIn(min = 36.dp).clip(RoundedCornerShape(6.dp)).background(palette.button)
            .clickable(role = Role.Button) {
                view.performHapticFeedback(HapticFeedbackConstants.KEYBOARD_TAP)
                action()
            }
            .semantics { contentDescription = label },
        Alignment.Center,
    ) { Icon(id, tint = palette.text) }
}

/** The rest of the keys (Orca's more-keys sheet). */
@Composable
private fun MoreKeys(screen: TerminalPage, done: () -> Unit) {
    val t = LocalModel.current.t
    val rows = listOf(
        listOf("Home" to "home", "End" to "end", "PgUp" to "pageUp", "PgDn" to "pageDown", "Ins" to "insert", "Del" to "delete"),
        listOf("F1" to "f1", "F2" to "f2", "F3" to "f3", "F4" to "f4", "F5" to "f5", "F6" to "f6"),
        listOf("F7" to "f7", "F8" to "f8", "F9" to "f9", "F10" to "f10", "F11" to "f11", "F12" to "f12"),
        listOf("^A" to "ctrlA", "^E" to "ctrlE", "^W" to "ctrlW", "^U" to "ctrlU", "^K" to "ctrlK", "^O" to "ctrlO"),
        listOf("^B" to "ctrlB", "^C" to "ctrlC", "^D" to "ctrlD", "^Z" to "ctrlZ", "^L" to "ctrlL", "^R" to "ctrlR"),
    )
    Column(Modifier.fillMaxWidth().padding(16.dp).navigationBarsPadding(), Arrangement.spacedBy(10.dp)) {
        Label(t("mobile.terminal.moreKeys"), size = 16.sp, weight = FontWeight.SemiBold)
        for (row in rows) {
            Row(Modifier.fillMaxWidth(), Arrangement.spacedBy(6.dp)) {
                for ((label, key) in row) {
                    KeyCap(label, Modifier.weight(1f)) {
                        screen.key(key)
                        done()
                    }
                }
            }
        }
    }
}

/** One key; [repeats] keeps typing while held, like a keyboard's arrows. */
@Composable
private fun KeyCap(
    label: String,
    modifier: Modifier = Modifier,
    held: Boolean = false,
    repeats: Boolean = false,
    /** Green, as the main key (Enter). */
    primary: Boolean = false,
    /** What TalkBack says, when the key's text alone doesn't say it. */
    spoken: String? = null,
    action: () -> Unit,
) {
    val green = held || primary
    val view = LocalView.current
    // Repeating ends with the key: also when the key bar goes away while it is held (offline, the page closed).
    val scope = rememberCoroutineScope()
    val tap = {
        view.performHapticFeedback(HapticFeedbackConstants.KEYBOARD_TAP)
        action()
    }
    val base = modifier.defaultMinSize(minWidth = 30.dp, minHeight = 36.dp).clip(RoundedCornerShape(6.dp))
        .background(if (green) palette.green else palette.button)
        .semantics {
            contentDescription = spoken ?: label
            role = Role.Button
        }
    val input = if (repeats) {
        base.pointerInput(Unit) {
            awaitEachGesture {
                awaitFirstDown()
                tap()
                val job = scope.launch {
                    delay(400)
                    while (isActive) {
                        action()
                        delay(60)
                    }
                }
                try {
                    waitForUpOrCancellation()
                } finally {
                    job.cancel()
                }
            }
        }
    } else {
        base.clickable(onClick = tap)
    }
    Box(input.padding(horizontal = 2.dp), Alignment.Center) {
        Label(
            label, size = 13.sp, color = if (green) palette.onGreen else palette.text, maxLines = 1,
            style = LocalTextStyle.current.copy(fontFamily = FontFamily.Monospace),
        )
    }
}

/** The page that draws the terminal and the session it mirrors. */
@SuppressLint("SetJavaScriptEnabled", "JavascriptInterface")
private class TerminalPage(private val context: Context) {
    /** How the stream ended: [error] is null when it just ended. */
    data class Ended(val error: AppError?)

    var state by mutableStateOf(TerminalSession.State.Connecting)
        private set
    var ended by mutableStateOf<Ended?>(null)
        private set
    /** Typing goes in whenever the terminal is live, as Orca's. */
    val typing: Boolean get() = state == TerminalSession.State.Live && ended == null
    var switching by mutableStateOf(false)

    /** Held on the key bar for the next key (Orca's sticky modifiers). */
    var modifiers by mutableStateOf(TerminalModifiers())

    /** The program asked for application cursor keys: the arrows type their SS3 form. */
    private var appCursor = false
    var onLink: (String) -> Unit = {}
    private var session: TerminalSession? = null
    private var opener: (suspend () -> TerminalSession?)? = null
    /** The size the page last asked for: it asks once, maybe before the session is there, which gets it when attached. */
    private var wantedFit: Pair<Int, Int>? = null
    private var listener: kotlinx.coroutines.Job? = null
    private val main = Handler(Looper.getMainLooper())
    private val ui = kotlinx.coroutines.MainScope()
    private var ready = false
    private val pending = mutableListOf<String>()
    private val prefs = context.getSharedPreferences("terminal", Context.MODE_PRIVATE)

    /** At the phone's own size (Orca's phone fit); off: at the computer's, fitted to the phone's width. */
    var phoneFit by mutableStateOf(prefs.getBoolean("phoneFit", true))
        private set

    val web: WebView = WebView(context).apply {
        setBackgroundColor(AndroidColor.TRANSPARENT)
        settings.javaScriptEnabled = true
        settings.allowFileAccess = false
        isVerticalScrollBarEnabled = false
        isHorizontalScrollBarEnabled = false
        overScrollMode = WebView.OVER_SCROLL_NEVER
        addJavascriptInterface(Bridge(), "DuoloBridge")
        webViewClient = object : WebViewClient() {
            override fun shouldOverrideUrlLoading(view: WebView, request: WebResourceRequest): Boolean {
                onLink(request.url.toString())
                return true
            }
        }
        loadUrl("file:///android_asset/terminal/terminal.html")
    }

    /** Opens the terminal with [open]; again on retry while it has none (the computer wasn't there). */
    suspend fun start(open: suspend () -> TerminalSession?) {
        if (session != null) return
        opener = open
        attach(open())
    }

    private fun attach(session: TerminalSession?) {
        if (session == null) {
            ended = Ended(AppError.computerOffline)
            return
        }
        this.session = session
        wantedFit?.let { (cols, rows) -> ui.launch { session.fit(cols, rows) } }
        listener = ui.launch { session.events.collect(::handle) }
    }

    fun stop() {
        listener?.cancel()
        session?.let { kotlinx.coroutines.MainScope().launch { it.close() } }
        session = null
        ui.cancel()
        web.destroy()
    }

    suspend fun reopen() {
        ended = null
        state = TerminalSession.State.Connecting
        val session = session
        if (session != null) session.reopen() else attach(opener?.invoke())
    }

    fun usePhoneFit(on: Boolean) {
        phoneFit = on
        prefs.edit().putBoolean("phoneFit", on).apply()
        call(JSONObject().put("t", "phoneFit").put("on", on))
    }

    fun showKeyboard() {
        if (!typing) return
        web.requestFocus()
        call(JSONObject().put("t", "focus"))
        (context.getSystemService(Context.INPUT_METHOD_SERVICE) as InputMethodManager).showSoftInput(web, 0)
    }

    fun copyText() = call(JSONObject().put("t", "text"))

    /** A key on the key bar ([io.duolo.app.core.TerminalKeys.plain]'s names), with the held modifiers. */
    fun key(name: String) {
        val held = modifiers
        modifiers = TerminalModifiers()
        val session = session ?: return
        call(JSONObject().put("t", "clear"))
        ui.launch { session.key(name, held, appCursor) }
    }

    fun paste() {
        val clip = (context.getSystemService(Context.CLIPBOARD_SERVICE) as ClipboardManager).primaryClip
        val text = clip?.takeIf { it.itemCount > 0 }?.getItemAt(0)?.coerceToText(context)?.toString().orEmpty()
        if (text.isNotEmpty()) call(JSONObject().put("t", "paste").put("text", text))
    }

    fun hideKeyboard() {
        call(JSONObject().put("t", "blur"))
        (context.getSystemService(Context.INPUT_METHOD_SERVICE) as InputMethodManager).hideSoftInputFromWindow(web.windowToken, 0)
    }

    private fun handle(event: TerminalEvent) {
        when (event) {
            is TerminalEvent.State -> {
                state = event.state
                if (event.state == TerminalSession.State.Live) ended = null
                call(JSONObject().put("t", "input").put("enabled", typing))
            }
            is TerminalEvent.Ended -> {
                ended = Ended(event.error)
                call(JSONObject().put("t", "input").put("enabled", false))
            }
            is TerminalEvent.Step -> when (val step = event.step) {
                is TerminalStep.Reset -> {
                    call(
                        JSONObject().put("t", "reset").put("seq", event.seq).put("cols", step.cols).put("rows", step.rows)
                            .put("data", Base64.getEncoder().encodeToString(step.data)),
                    )
                    if (typing) call(JSONObject().put("t", "input").put("enabled", true))
                }
                is TerminalStep.Resize -> call(JSONObject().put("t", "resize").put("cols", step.cols).put("rows", step.rows))
                is TerminalStep.Write -> call(
                    JSONObject().put("t", "write").put("seq", event.seq).put("data", Base64.getEncoder().encodeToString(step.data)),
                )
                TerminalStep.Resync -> {}
            }
        }
    }

    private fun call(message: JSONObject) {
        val script = "window.duolo.receive($message)"
        if (ready) web.evaluateJavascript(script, null) else pending += script
    }

    /** What the page posts; called on a background thread, handled on the main one. */
    private inner class Bridge {
        @JavascriptInterface
        fun post(json: String) {
            main.post { receive(JSONObject(json)) }
        }
    }

    private fun receive(message: JSONObject) {
        when (message.optString("t")) {
            "ready" -> {
                ready = true
                val zoom = prefs.getFloat("zoom", 1f)
                val init = JSONObject().put("t", "init").put("zoom", zoom.toDouble()).put("phoneFit", phoneFit)
                web.evaluateJavascript("window.duolo.receive($init)", null)
                for (script in pending) web.evaluateJavascript(script, null)
                pending.clear()
            }
            "written" -> {
                val seq = message.optLong("seq")
                val session = session ?: return
                ui.launch { session.drawn(seq) }
            }
            "data" -> {
                if (!typing) return
                val text = message.optString("text")
                val held = modifiers
                modifiers = TerminalModifiers()
                val session = session ?: return
                // A chord ends the page's line: its field starts again, so what it sends next lines up with the terminal.
                if (held.any) call(JSONObject().put("t", "clear"))
                ui.launch { session.type(text, held) }
            }
            "scroll" -> {
                // A full-screen program's own scrolling (wheel reports or arrows): looking around, so not only while typing.
                val text = message.optString("text")
                val session = session ?: return
                ui.launch { session.scroll(text) }
            }
            "modes" -> appCursor = message.optBoolean("appCursor")
            "link" -> onLink(message.optString("url"))
            "text" -> {
                val text = message.optString("text")
                (context.getSystemService(Context.CLIPBOARD_SERVICE) as ClipboardManager).setPrimaryClip(ClipData.newPlainText(text, text))
            }
            "zoom" -> prefs.edit().putFloat("zoom", message.optDouble("value", 1.0).toFloat()).apply()
            "fit" -> {
                val (cols, rows) = message.optInt("cols") to message.optInt("rows")
                wantedFit = cols to rows
                val session = session ?: return
                ui.launch { session.fit(cols, rows) }
            }
            // A tap on the terminal: the keyboard comes up to type there (the page focuses its field).
            "tap" -> showKeyboard()
        }
    }
}

private fun openOutside(context: Context, uri: Uri) {
    try {
        context.startActivity(Intent(Intent.ACTION_VIEW, uri).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
    } catch (_: ActivityNotFoundException) {
    }
}
