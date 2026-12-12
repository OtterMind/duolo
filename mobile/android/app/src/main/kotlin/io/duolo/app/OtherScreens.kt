package io.duolo.app

import android.provider.Settings
import android.content.Intent
import io.duolo.app.core.AppError
import io.duolo.app.core.Feature
import androidx.compose.foundation.layout.heightIn
import androidx.compose.material3.SwitchDefaults
import androidx.compose.material3.Switch
import io.duolo.app.core.AutomationRunOverview
import io.duolo.app.core.AutomationOverview
import io.duolo.app.core.Command
import io.duolo.app.core.Computer
import io.duolo.app.core.Localizer
import io.duolo.app.core.PairingLink
import io.duolo.app.core.SyncEngine
import android.content.ClipboardManager
import android.content.Context
import androidx.activity.compose.BackHandler
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.defaultMinSize
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.layout.wrapContentHeight
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.LocalTextStyle
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.rotate
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.platform.LocalUriHandler
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import com.journeyapps.barcodescanner.ScanContract
import com.journeyapps.barcodescanner.ScanOptions
import kotlinx.coroutines.launch

// ---- 连接电脑 ----

@Composable
fun PairScreen(cancel: (() -> Unit)? = null) {
    val model = LocalModel.current
    val t = model.t
    val context = LocalContext.current
    val scan = rememberLauncherForActivityResult(ScanContract()) { result -> result.contents?.let(model::handlePairing) }
    Column(Modifier.fillMaxSize().background(palette.bg).statusBarsPadding().navigationBarsPadding().padding(horizontal = 24.dp)) {
        if (cancel != null) IconButton(R.drawable.ic_x, t("common.cancel"), Modifier.offset(x = (-12).dp), onClick = cancel)
        Column(Modifier.weight(1f).verticalScroll(rememberScrollState()), Arrangement.Center) {
            Logo()
            VSpace(32)
            Label(t("mobile.pair.title"), Modifier.semantics { heading() }, size = 28.sp, weight = FontWeight.SemiBold)
            VSpace(8)
            Label(t("mobile.pair.body"), color = palette.muted)
        }
        BigButton(t("mobile.pair.scan")) {
            scan.launch(ScanOptions().setDesiredBarcodeFormats(ScanOptions.QR_CODE).setPrompt("").setBeepEnabled(false).setOrientationLocked(true))
        }
        VSpace(8)
        BigButton(t("mobile.pair.paste"), primary = false) {
            val clipboard = context.getSystemService(Context.CLIPBOARD_SERVICE) as ClipboardManager
            model.handlePairing(clipboard.primaryClip?.takeIf { it.itemCount > 0 }?.getItemAt(0)?.coerceToText(context)?.toString().orEmpty())
        }
        PrivacyPolicyLink()
        Label(
            t("mobile.pair.privacy"), Modifier.fillMaxWidth().padding(vertical = 16.dp), size = 13.sp, color = palette.dim, align = TextAlign.Center,
        )
    }
}

/** 标志：实心圆叠一个圆环，代表一写一审。和应用图标一致。 */
@Composable
private fun Logo() = Box {
    Box(Modifier.offset(x = 12.dp).size(38.dp).border(4.4.dp, palette.text, CircleShape))
    Box(Modifier.size(38.dp).clip(CircleShape).background(palette.text))
}

/** 确认要连到哪个服务器：链接可能来自别的应用，不能不问就连。 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun PairConfirm(link: PairingLink) {
    val model = LocalModel.current
    val t = model.t
    val scope = rememberCoroutineScope()
    var working by remember(link) { mutableStateOf(false) }
    var failure by remember(link) { mutableStateOf<AppError?>(null) }
    DuoloSheet({ if (!working) model.pendingPairing = null }, containerColor = palette.bg, contentColor = palette.text) {
        Column(Modifier.padding(start = 24.dp, end = 24.dp, bottom = 24.dp), Arrangement.spacedBy(12.dp)) {
            Label(t("mobile.pair.confirm", "server" to link.serverName), size = 20.sp, weight = FontWeight.SemiBold)
            Label(t("mobile.pair.privacy"), size = 14.sp, color = palette.muted)
            failure?.let { Label(t.error(it.code), size = 14.sp, color = palette.bad) }
            BigButton(t(if (working) "mobile.connecting" else "mobile.pair.connect"), enabled = !working) {
                working = true
                failure = null
                scope.launch {
                    try {
                        model.pair(link)
                        model.pendingPairing = null
                    } catch (e: AppError) {
                        failure = e
                    }
                    working = false
                }
            }
            BigButton(t("common.cancel"), primary = false, enabled = !working) { model.pendingPairing = null }
        }
    }
}

// ---- 新任务 ----

/** 整页只写需求，其他按电脑上的默认值，要改再展开。 */
@Composable
fun NewTaskScreen(initial: String, close: () -> Unit) {
    val model = LocalModel.current
    val t = model.t
    val overview = model.overview
    var prompt by rememberSaveable { mutableStateOf(initial) }
    var expanded by rememberSaveable { mutableStateOf(false) }
    var project by rememberSaveable { mutableStateOf<String?>(null) }
    var base by rememberSaveable { mutableStateOf<String?>(null) }
    var writer by rememberSaveable { mutableStateOf<String?>(null) }
    var reviewer by rememberSaveable { mutableStateOf<String?>(null) }
    /** The writer's own account ([AccountOverview.id]); null: the one chosen for the agent. Not remembered. */
    var account by rememberSaveable { mutableStateOf<String?>(null) }
    var sending by remember { mutableStateOf(false) }
    /** Images that go with the request. */
    var images by remember { mutableStateOf(emptyList<io.duolo.app.core.MessageImage>()) }
    val focus = remember { FocusRequester() }
    LaunchedEffect(Unit) { if (initial.isEmpty()) focus.requestFocus() }

    val chosen = overview?.projects?.firstOrNull { it.id == project } ?: model.defaultProject
    val selectedWriter = writer?.takeIf { kind -> overview?.agents?.any { it.kind == kind } == true }
    val selectedReviewer = reviewer?.takeIf { kind -> overview?.agents?.any { it.kind == kind } == true }
    val writerKind = selectedWriter ?: overview?.writer.orEmpty()
    val reviewerKind = selectedReviewer ?: overview?.reviewer.orEmpty()
    // The writer's accounts to pick from: on this computer (a remote host's are its own), when it knows how and there
    // is more than one.
    val accounts = model.accounts?.agents?.firstOrNull { it.agent.kind == writerKind }?.accounts.orEmpty()
        .takeIf { it.size > 1 && chosen?.host == null && model.availability(Feature.TASK_ACCOUNT).isAvailable }
    LaunchedEffect(Unit) { model.loadAccounts() }
    // Words or images alone: a screenshot is a request too.
    val ready = (prompt.isNotBlank() || images.isNotEmpty()) && !sending && chosen != null && writerKind.isNotEmpty() && model.preparingImages == 0

    Column(Modifier.fillMaxSize().background(palette.bg).statusBarsPadding().imePadding().navigationBarsPadding()) {
        Row(Modifier.fillMaxWidth().padding(start = 4.dp, end = 16.dp, top = 4.dp), verticalAlignment = Alignment.CenterVertically) {
            IconButton(R.drawable.ic_x, t("common.cancel"), onClick = close)
            Spacer(Modifier.weight(1f))
            Box(
                Modifier.defaultMinSize(minHeight = 44.dp).clip(RoundedCornerShape(22.dp)).background(palette.green).clickable(ready, role = Role.Button) {
                    sending = true
                    model.submit(Command.CreateTask(chosen!!.id, prompt.trim(), base = base, writer = selectedWriter, reviewer = selectedReviewer.takeUnless { overview?.reviewsDisabled == true }, images = images, account = account.takeIf { accounts != null })) { ok ->
                        sending = false
                        if (ok) {
                            // 只看一个项目时换到新任务的项目，看全部时不动。
                            if (model.currentProject != null) model.choose(chosen.id)
                            close()
                        }
                    }
                }.alpha(if (ready) 1f else 0.45f).padding(horizontal = 20.dp, vertical = 10.dp),
                Alignment.Center,
            ) { Label(t("mobile.send"), weight = FontWeight.Medium, color = palette.onGreen) }
        }
        Column(Modifier.verticalScroll(rememberScrollState()).padding(start = 24.dp, end = 24.dp, top = 16.dp)) {
            BasicTextField(
                prompt, { prompt = it }, Modifier.fillMaxWidth().defaultMinSize(minHeight = 120.dp).focusRequester(focus),
                textStyle = LocalTextStyle.current.copy(fontSize = 17.sp, lineHeight = 26.sp), cursorBrush = SolidColor(palette.green),
            ) { field ->
                if (prompt.isEmpty()) Label(t("mobile.new.prompt"), size = 17.sp, color = palette.muted)
                field()
            }
            if (images.isNotEmpty() || model.preparingImages > 0) DraftImages(images) { gone -> images = images - gone }
            Row(verticalAlignment = Alignment.CenterVertically) {
                Row(
                    Modifier.weight(1f).clickable(role = Role.Button) { expanded = !expanded }.defaultMinSize(minHeight = 48.dp),
                    Arrangement.spacedBy(6.dp),
                    Alignment.CenterVertically,
                ) {
                    Label(
                        t(
                            if (overview?.reviewsDisabled == true) "mobile.new.writerSummary" else "mobile.new.summary", "project" to chosen?.label.orEmpty(), "writer" to model.agentName(writerKind),
                            "reviewer" to model.agentName(reviewerKind),
                        ),
                        Modifier.weight(1f, fill = false), size = 14.sp, color = palette.muted,
                    )
                    Icon(R.drawable.ic_chevron_down, Modifier.rotate(if (expanded) 180f else 0f), 14.dp, palette.muted)
                }
                if (model.takesImages(null)) ImageButton(images) { images = images + it }
                VoiceButton { said, _ -> prompt = if (prompt.isEmpty()) said else "$prompt\n$said" }
            }
            if (expanded) {
                HorizontalDivider(Modifier.padding(vertical = 8.dp), color = palette.line)
                val agents = overview?.agents.orEmpty().map { it.kind to it.name }
                Choice(t("newTask.project"), chosen?.label.orEmpty(), overview?.projects.orEmpty().map { it.id to it.label }) {
                    project = it
                    base = null
                }
                // A window's overview doesn't carry them: read for the project picked.
                LaunchedEffect(chosen?.id) { chosen?.id?.let(model::loadBranches) }
                Choice(t("newTask.baseBranch"), base ?: chosen?.branch.orEmpty(), chosen?.let(model::branches).orEmpty().map { it to it }) { base = it }
                Choice(t("newTask.writerTitle"), model.agentName(writerKind), agents) {
                    if (it != writerKind) account = null
                    writer = it
                }
                if (accounts != null) {
                    val at = accounts.indexOfFirst { it.id == account }
                    val names = accounts.mapIndexed { i, a -> a.id to model.accountName(a, i) }
                    Choice(t("accountPick.title"), if (at < 0) t("accountPick.auto") else names[at].second, listOf(AUTO to t("accountPick.auto")) + names) {
                        account = it.takeUnless { it == AUTO }
                    }
                    if (account != null) Label(t("accountPick.hint"), Modifier.padding(bottom = 8.dp), size = 13.sp, color = palette.muted)
                }
                if (overview?.reviewsDisabled != true) {
                    Choice(t("newTask.reviewerTitle"), model.agentName(reviewerKind), agents) { reviewer = it }
                }
            }
            if (!model.computerOnline) Label(t("mobile.new.queued"), Modifier.padding(top = 8.dp), size = 14.sp, color = palette.muted)
        }
    }
}

/** "Auto" in the account picker: no account is the empty id (the default account's). */
private const val AUTO = "\u0000auto"

/** 一行：左边名字，右边当前的值，点开选。 */
@Composable
private fun Choice(label: String, value: String, items: List<Pair<String, String>>, choose: (String) -> Unit) {
    var open by remember { mutableStateOf(false) }
    Box {
        Row(
            Modifier.fillMaxWidth().clickable(items.isNotEmpty(), role = Role.DropdownList) { open = true }.defaultMinSize(minHeight = 52.dp),
            Arrangement.spacedBy(12.dp),
            Alignment.CenterVertically,
        ) {
            Label(label, Modifier.weight(1f), color = palette.muted)
            Label(value, Modifier.weight(1f), align = TextAlign.End)
            Icon(R.drawable.ic_chevron_down, size = 12.dp, tint = palette.dim)
        }
        Box(Modifier.align(Alignment.BottomEnd)) {
            DropdownMenu(open, { open = false }) {
                items.forEach { (id, name) ->
                    DropdownMenuItem({ Label(name) }, {
                        open = false
                        choose(id)
                    }, trailingIcon = { if (name == value) Icon(R.drawable.ic_check, size = 14.dp, tint = palette.greenText) })
                }
            }
        }
    }
}

// ---- Settings rows ----

private fun linkLabel(link: SyncEngine.Link, t: Localizer) = when (link) {
    is SyncEngine.Link.Connected -> t(if (link.computerOnline) "mobile.online" else "mobile.offline")
    SyncEngine.Link.Connecting, SyncEngine.Link.Waiting -> t("mobile.connecting")
    SyncEngine.Link.Unlinked -> t("mobile.offline")
}

@Composable
private fun SettingsHeading(text: String) = Label(
    text, Modifier.padding(start = 12.dp, end = 12.dp, top = 20.dp, bottom = 6.dp).semantics { heading() }, size = 12.sp, weight = FontWeight.SemiBold,
    color = palette.dim,
)

@Composable
private fun SettingsItem(icon: Int, label: String, note: Pair<String, Color>? = null, selected: Boolean = false, onClick: () -> Unit) = Row(
    Modifier.fillMaxWidth().defaultMinSize(minHeight = 48.dp).clip(RoundedCornerShape(12.dp))
        .background(if (selected) palette.greenSoft else Color.Transparent).clickable(role = Role.Button, onClick = onClick)
        .semantics { this.selected = selected }.padding(horizontal = 12.dp),
    Arrangement.spacedBy(14.dp),
    Alignment.CenterVertically,
) {
    Icon(icon, tint = if (selected) palette.greenText else palette.muted)
    Label(label, Modifier.weight(1f), weight = FontWeight.Medium, maxLines = 1)
    note?.let { (text, color) -> Label(text, size = 13.sp, weight = FontWeight.SemiBold, color = color, maxLines = 1) }
}

// ---- 定时任务 ----

/** 连续失败几次自动暂停，和 crates/duolo-engine/src/automation.rs 的 `FAILURES_TO_PAUSE` 一致。 */
private const val FAILURES_TO_PAUSE = 3

/** 要你看一下：连续失败被自动暂停了，或者最近一次发现问题、没做成、在等你。 */
val AutomationOverview.needsLook: Boolean
    get() = autoPaused || runs.firstOrNull()?.status in setOf("attention", "failed", "waiting", "error")

/** 这次怎么样：有结果的说结果，没执行的说为什么。 */
private fun AutomationRunOverview.label(t: Localizer) = when (status) {
    "ok", "attention", "failed", "waiting" -> t("automation.result.$status")
    "skipped" -> t("automation.skip.${reason ?: "missed"}")
    "error" -> t("automation.runFailedUnknown")
    else -> t("automation.result.running")
}

private val AutomationRunOverview.color: Color
    @Composable get() = when (status) {
        "ok" -> palette.greenText
        "attention", "waiting" -> palette.wait
        "failed", "error" -> palette.bad
        else -> palette.muted
    }

/**
 * 定时任务页：每个定时任务的时间表、下一次、最近几次的结果和总结；能暂停、恢复、立即运行，点一次结果打开它建的任务。
 * 新建、修改交给 Duolo Bot（它提方案等你批准），这里不放表单。
 */
@Composable
fun AutomationsScreen(open: (Long) -> Unit) {
    val model = LocalModel.current
    val t = model.t
    val automations = model.overview?.automations.orEmpty()
    // A tab of the home screen: titled as Settings is.
    Column(Modifier.fillMaxSize().background(palette.bg).statusBarsPadding().navigationBarsPadding()) {
        Row(Modifier.fillMaxWidth().padding(horizontal = 4.dp, vertical = 2.dp), verticalAlignment = Alignment.CenterVertically) {
            Spacer(Modifier.size(12.dp))
            Label(
                t("automation.title"), Modifier.weight(1f).defaultMinSize(minHeight = 48.dp).wrapContentHeight().semantics { heading() },
                size = 17.sp, weight = FontWeight.SemiBold, maxLines = 1,
            )
        }
        Column(Modifier.verticalScroll(rememberScrollState()).padding(16.dp), Arrangement.spacedBy(12.dp)) {
            if (automations.isEmpty()) {
                Label(t("automation.empty"), size = 15.sp)
                Label(t("mobile.automation.askBot"), size = 14.sp, color = palette.muted)
            }
            automations.forEach { AutomationCard(it, open) }
        }
    }
}

@Composable
private fun AutomationCard(a: AutomationOverview, open: (Long) -> Unit) {
    val model = LocalModel.current
    val t = model.t
    val state = when {
        !a.enabled && a.autoPaused -> t("automation.autoPaused", "count" to FAILURES_TO_PAUSE)
        !a.enabled -> t("automation.paused")
        else -> a.nextRunAt?.let { t("automation.next", "when" to Times.at(t, it)) } ?: t("automation.never")
    }
    Column(Modifier.fillMaxWidth().clip(RoundedCornerShape(16.dp)).background(palette.raised)) {
        Row(Modifier.padding(14.dp), Arrangement.spacedBy(10.dp)) {
            Column(Modifier.weight(1f), Arrangement.spacedBy(4.dp)) {
                Label(a.name, size = 16.sp, weight = FontWeight.SemiBold, maxLines = 2)
                Row(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalAlignment = Alignment.CenterVertically) {
                    Label(
                        a.task?.let { t("plan.continues", "id" to it) } ?: a.project ?: t("automation.noProject"),
                        Modifier.clip(RoundedCornerShape(6.dp)).background(palette.bg).padding(horizontal = 6.dp),
                        size = 12.sp, color = palette.muted, weight = FontWeight.Medium, maxLines = 1,
                    )
                    Text(a.cron, color = palette.muted, fontSize = 12.sp, fontFamily = FontFamily.Monospace, maxLines = 1)
                }
                Label(state, size = 13.sp, color = if (!a.enabled && a.autoPaused) palette.bad else palette.muted)
            }
            Switch(
                a.enabled, { model.submit(Command.SetAutomationEnabled(a.id, it)) },
                Modifier.semantics { contentDescription = t(if (a.enabled) "automation.pause" else "automation.resume") },
                colors = SwitchDefaults.colors(checkedTrackColor = palette.green, checkedThumbColor = Color.White),
            )
        }
        if (a.runs.isEmpty()) {
            HorizontalDivider(color = palette.line)
            Label(t("mobile.automation.noRuns"), Modifier.padding(14.dp), size = 14.sp, color = palette.muted)
        }
        a.runs.take(3).forEach { run ->
            HorizontalDivider(color = palette.line)
            val task = run.task?.let { id -> model.overview?.tasks?.firstOrNull { it.id == id } }
            Column(
                Modifier.fillMaxWidth().clickable(task != null, role = Role.Button) { task?.let { open(it.id) } }
                    .padding(horizontal = 14.dp, vertical = 10.dp),
                Arrangement.spacedBy(4.dp),
            ) {
                Row(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalAlignment = Alignment.CenterVertically) {
                    Label(Times.at(t, run.at), size = 13.sp, color = palette.muted)
                    val color = run.color
                    Label(
                        run.label(t), Modifier.clip(CircleShape).background(color.copy(alpha = 0.12f)).padding(horizontal = 6.dp, vertical = 1.dp),
                        size = 12.sp, weight = FontWeight.Medium, color = color, maxLines = 1,
                    )
                    Spacer(Modifier.weight(1f))
                    if (task != null) Icon(R.drawable.ic_chevron_right, size = 13.dp, tint = palette.muted)
                }
                if (run.summary.isNotEmpty()) Label(run.summary, size = 14.sp, maxLines = 3)
            }
        }
        HorizontalDivider(color = palette.line)
        Label(
            t("automation.runNow"),
            Modifier.fillMaxWidth().heightIn(min = 44.dp).clickable(role = Role.Button) { model.submit(Command.RunAutomation(a.id)) }
                .padding(vertical = 12.dp),
            size = 15.sp, weight = FontWeight.Medium, align = TextAlign.Center,
        )
    }
}

// ---- 设置 ----

/**
 * The Settings tab of the home screen ([HomeScreen]): the computers, the computer's scheduled tasks and AI accounts, then the
 * app's own settings. What the menu used to hold, except the projects (the task list's title picks them).
 */
@Composable
fun SettingsScreen(addComputer: () -> Unit, accounts: () -> Unit) {
    val model = LocalModel.current
    val t = model.t
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    var disconnecting by remember { mutableStateOf<Computer?>(null) }
    var licenses by rememberSaveable { mutableStateOf(false) }
    BackHandler(licenses) { licenses = false }

    Column(Modifier.fillMaxSize().background(palette.bg).statusBarsPadding().navigationBarsPadding()) {
        Row(Modifier.fillMaxWidth().padding(horizontal = 4.dp, vertical = 2.dp), verticalAlignment = Alignment.CenterVertically) {
            if (licenses) {
                IconButton(R.drawable.ic_chevron_left, t("mobile.back")) { licenses = false }
            } else {
                Spacer(Modifier.size(12.dp))
            }
            Label(
                t(if (licenses) "mobile.settings.licenses" else "settings.title"), Modifier.weight(1f).defaultMinSize(minHeight = 48.dp)
                    .wrapContentHeight().semantics { heading() },
                size = 17.sp, weight = FontWeight.SemiBold, maxLines = 1,
            )
        }
        if (licenses) {
            val text = remember { listOf("LICENSES.md", "OFL.txt").joinToString("\n\n") { f -> context.assets.open(f).use { it.readBytes().decodeToString() } } }
            Text(
                text, Modifier.verticalScroll(rememberScrollState()).padding(20.dp), color = palette.muted, fontFamily = FontFamily.Monospace,
                fontSize = 12.sp, lineHeight = 18.sp,
            )
            return@Column
        }
        Column(Modifier.verticalScroll(rememberScrollState())) {
            Column(Modifier.padding(horizontal = 12.dp)) {
                SettingsHeading(t("mobile.menu.computers"))
                model.computers.forEach { computer ->
                    val current = computer.id == model.current?.id
                    val note = if (current) linkLabel(model.link, t) to (if (model.computerOnline) palette.greenText else palette.dim) else null
                    SettingsItem(R.drawable.ic_device_desktop, computer.name, note, current && model.computers.size > 1) { model.select(computer) }
                }
                SettingsItem(R.drawable.ic_plus, t("mobile.menu.add"), onClick = addComputer)
                HorizontalDivider(Modifier.padding(horizontal = 12.dp, vertical = 8.dp), color = palette.line)
                // The computer's AI accounts; greyed out with why on a computer that can't tell.
                val accountsAvailable = model.availability(Feature.ACCOUNTS)
                Box(Modifier.alpha(if (accountsAvailable.isAvailable) 1f else 0.55f)) {
                    SettingsItem(R.drawable.ic_person, t("account.title"), accountsAvailable.explanation(t)?.let { it to palette.dim }) {
                        if (accountsAvailable.isAvailable) accounts()
                    }
                }
            }
            Column(Modifier.padding(horizontal = 24.dp)) {
                HorizontalDivider(Modifier.padding(vertical = 12.dp), color = palette.line)
                val languages = listOf("auto" to t("sidebar.languageAuto")) + Localizer.locales
                Choice(t("settings.language"), languages.first { it.first == model.language }.second, languages, model::setLanguagePreference)
                val looks = listOf("auto" to t("mobile.settings.system"), "light" to t("mobile.settings.light"), "dark" to t("mobile.settings.dark"))
                Choice(t("mobile.settings.appearance"), looks.first { it.first == model.appearance }.second, looks, model::setAppearancePreference)
                Row(
                    Modifier.fillMaxWidth().toggleable(model.followTheme, role = Role.Switch, onValueChange = model::setFollowThemePreference)
                        .padding(vertical = 12.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Label(t("mobile.settings.followTheme"), Modifier.weight(1f))
                    Switch(model.followTheme, null, colors = SwitchDefaults.colors(checkedTrackColor = palette.green, checkedThumbColor = Color.White))
                }
                NotificationSection()
                model.current?.let { computer ->
                    HorizontalDivider(Modifier.padding(vertical = 12.dp), color = palette.line)
                    Label(computer.name, size = 13.sp, color = palette.dim)
                    Link(t("mobile.settings.disconnect"), palette.bad) { disconnecting = computer }
                }
                HorizontalDivider(Modifier.padding(vertical = 12.dp), color = palette.line)
                PrivacyPolicyLink()
                Link(t("mobile.settings.licenses")) { licenses = true }
                Label(t("mobile.settings.version", "version" to BuildConfig.VERSION_NAME), Modifier.padding(bottom = 16.dp), size = 13.sp, color = palette.dim)
            }
        }
    }
    disconnecting?.let { computer ->
        AlertDialog(
            onDismissRequest = { disconnecting = null },
            title = { Label(t("mobile.settings.disconnectTitle", "computer" to computer.name), size = 18.sp, weight = FontWeight.SemiBold) },
            text = { Label(t("mobile.settings.disconnectBody"), size = 14.sp, color = palette.muted) },
            confirmButton = {
                TextButton({
                    disconnecting = null
                    scope.launch { model.disconnect(computer) }
                }) { Label(t("mobile.settings.disconnectAction"), color = palette.bad, weight = FontWeight.Medium) }
            },
            dismissButton = { TextButton({ disconnecting = null }) { Label(t("common.cancel"), weight = FontWeight.Medium) } },
        )
    }
}

/** How many scheduled tasks want a look (paused after failing, or their last run needs you); the Settings tab's dot. */
val AppModel.automationsNeedingLook: Int
    get() = if (overview?.automationsDisabled == true) 0 else overview?.automations.orEmpty().count { it.needsLook }

/** Whether notifications reach this phone, and the way to turn them on. */
@Composable
private fun NotificationSection() {
    val model = LocalModel.current
    val t = model.t
    val context = LocalContext.current
    LaunchedEffect(Unit) { model.refreshNotificationStatus() }
    HorizontalDivider(Modifier.padding(vertical = 12.dp), color = palette.line)
    Label(t("mobile.settings.notifications"), size = 13.sp, color = palette.dim)
    if (model.notificationsOn) {
        Row(Modifier.fillMaxWidth().defaultMinSize(minHeight = 52.dp), verticalAlignment = Alignment.CenterVertically) {
            Label(t("mobile.settings.notifications"), Modifier.weight(1f))
            Label(t("mobile.notify.on"), color = palette.muted)
        }
    } else {
        Label(t("mobile.notify.off"), Modifier.padding(top = 8.dp), size = 14.sp, color = palette.muted)
        Link(t("mobile.notify.openSettings"), palette.greenText) {
            val intent = Intent(Settings.ACTION_APP_NOTIFICATION_SETTINGS).putExtra(Settings.EXTRA_APP_PACKAGE, context.packageName)
            runCatching { context.startActivity(intent) }
        }
    }
}

@Composable
private fun PrivacyPolicyLink() {
    val model = LocalModel.current
    val uri = LocalUriHandler.current
    val server = model.pendingPairing?.server ?: model.current?.server ?: BuildConfig.PUBLIC_URL
    Link(model.t("site.privacy")) {
        val policy = android.net.Uri.parse(server).buildUpon().path("/privacy").clearQuery()
            .fragment(null).appendQueryParameter("lang", model.t.code).build()
        uri.openUri(policy.toString())
    }
}

@Composable
private fun Link(text: String, color: Color = palette.text, onClick: () -> Unit) = Box(
    Modifier.fillMaxWidth().clickable(role = Role.Button, onClick = onClick).defaultMinSize(minHeight = 52.dp).semantics { contentDescription = text },
    Alignment.CenterStart,
) { Label(text, color = color) }
