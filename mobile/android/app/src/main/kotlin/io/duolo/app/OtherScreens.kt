package io.duolo.app

import io.duolo.app.core.AppError
import io.duolo.app.core.Feature
import io.duolo.app.core.Command
import io.duolo.app.core.needsLook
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
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.isImeVisible
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.platform.LocalSoftwareKeyboardController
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
import androidx.compose.material3.Switch
import androidx.compose.material3.SwitchDefaults
import kotlinx.serialization.encodeToString
import kotlinx.serialization.json.Json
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
import androidx.compose.ui.unit.TextUnit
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
        val startScan = capturePermission(android.Manifest.permission.CAMERA) {
            scan.launch(ScanOptions().setDesiredBarcodeFormats(ScanOptions.QR_CODE).setPrompt("").setBeepEnabled(false).setOrientationLocked(true))
        }
        BigButton(t("mobile.pair.scan")) { startScan() }
        VSpace(8)
        BigButton(t("mobile.pair.paste"), primary = false) {
            val clipboard = context.getSystemService(Context.CLIPBOARD_SERVICE) as ClipboardManager
            model.handlePairing(clipboard.primaryClip?.takeIf { it.itemCount > 0 }?.getItemAt(0)?.coerceToText(context)?.toString().orEmpty())
        }
        var access by rememberSaveable { mutableStateOf(false) }
        Row(Modifier.fillMaxWidth().padding(top = 16.dp), Arrangement.spacedBy(24.dp, Alignment.CenterHorizontally)) {
            Link(t("access.title"), modifier = Modifier, size = 14.sp) { access = true }
            PrivacyPolicyLink(Modifier, size = 14.sp)
        }
        if (access) AccessGuide { access = false }
        Label(
            t("mobile.pair.privacy"), Modifier.fillMaxWidth().padding(bottom = 16.dp), size = 13.sp, color = palette.dim, align = TextAlign.Center,
        )
    }
}

/** 标志：实心圆叠一个圆环，代表一写一审。和应用图标一致。 */
@Composable
fun Logo() = Box {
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
    /** The link's server wants this phone signed in first. */
    var signingIn by remember(link) { mutableStateOf(false) }
    fun connect() {
        working = true
        failure = null
        scope.launch {
            try {
                model.pair(link)
                model.pendingPairing = null
            } catch (e: AppError) {
                if (e == AppError.signInRequired) signingIn = true else failure = e
            }
            working = false
        }
    }
    DuoloSheet({ if (!working) model.pendingPairing = null }, containerColor = palette.bg, contentColor = palette.text) {
        Column(Modifier.padding(start = 24.dp, end = 24.dp, bottom = 24.dp), Arrangement.spacedBy(12.dp)) {
            if (signingIn) {
                SignInScreen(link.server, compact = true) {
                    signingIn = false
                    connect()
                }
                BigButton(t("common.cancel"), primary = false, enabled = !working) { model.pendingPairing = null }
                return@Column
            }
            Label(t("mobile.pair.confirm", "server" to link.serverName), size = 20.sp, weight = FontWeight.SemiBold)
            Label(t("mobile.pair.privacy"), size = 14.sp, color = palette.muted)
            failure?.let { Label(t.error(it.code), size = 14.sp, color = palette.bad) }
            BigButton(t(if (working) "mobile.connecting" else "mobile.pair.connect"), enabled = !working) { connect() }
            BigButton(t("common.cancel"), primary = false, enabled = !working) { model.pendingPairing = null }
        }
    }
}

// ---- 新任务 ----

/** New task screen: write the prompt; other fields use desktop defaults and expand on tap. */
@OptIn(ExperimentalLayoutApi::class)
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

// ---- Settings ----

/** As the server gets it: fields without a value left out. */
private val SENT_JSON = Json {
    prettyPrint = true
    explicitNulls = false
}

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
    var confirmSignOut by remember { mutableStateOf(false) }
    var confirmDelete by remember { mutableStateOf(false) }
    var licenses by rememberSaveable { mutableStateOf(false) }
    BackHandler(licenses) { licenses = false }
    var sentReports by remember { mutableStateOf<String?>(null) }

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
                model.homeAccount?.let { account ->
                    HorizontalDivider(Modifier.padding(horizontal = 12.dp, vertical = 8.dp), color = palette.line)
                    SettingsHeading(t("mobile.duoloAccount.title"))
                    SettingsItem(R.drawable.ic_mail, account.email) {}
                    Column(Modifier.padding(horizontal = 12.dp)) {
                        Link(t("mobile.duoloAccount.signOut")) { confirmSignOut = true }
                        Link(t("mobile.duoloAccount.delete"), palette.bad) { confirmDelete = true }
                    }
                }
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
                Label(t("access.title"), Modifier.padding(top = 12.dp), size = 13.sp, color = palette.dim)
                SystemAccess()
                model.current?.let { computer ->
                    HorizontalDivider(Modifier.padding(vertical = 12.dp), color = palette.line)
                    Label(computer.name, size = 13.sp, color = palette.dim)
                    Link(t("mobile.settings.disconnect"), palette.bad) { disconnecting = computer }
                }
                HorizontalDivider(Modifier.padding(vertical = 12.dp), color = palette.line)
                Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                    Column(Modifier.weight(1f)) {
                        Label(t("reports.toggle"))
                        Label(t(if (model.errorReportsPossible) "reports.toggleHint" else "reports.otherServer"), size = 13.sp, color = palette.dim)
                    }
                    Switch(
                        model.errorReportsOn && model.errorReportsAgreed && model.errorReportsPossible, model::setErrorReports,
                        Modifier.semantics { contentDescription = t("reports.toggle") }, enabled = model.errorReportsPossible,
                        colors = SwitchDefaults.colors(checkedTrackColor = palette.green, checkedThumbColor = Color.White),
                    )
                }
                Link(t("reports.sent")) {
                    scope.launch {
                        val sent = model.sentErrorReports()
                        sentReports = if (sent.isEmpty()) "" else SENT_JSON.encodeToString(sent)
                    }
                }
                HorizontalDivider(Modifier.padding(vertical = 12.dp), color = palette.line)
                model.appUpdate?.let { offer -> Link(t("mobile.settings.update", "version" to offer.version), palette.greenText) { model.openAppUpdate(offer) } }
                PrivacyPolicyLink()
                Link(t("mobile.settings.licenses")) { licenses = true }
                Label(t("mobile.settings.version", "version" to BuildConfig.VERSION_NAME), Modifier.padding(bottom = 16.dp), size = 13.sp, color = palette.dim)
            }
        }
    }
    sentReports?.let { text ->
        AlertDialog(
            onDismissRequest = { sentReports = null },
            title = { Label(t("reports.sent"), size = 18.sp, weight = FontWeight.SemiBold) },
            text = {
                Column(Modifier.verticalScroll(rememberScrollState())) {
                    Label(t(if (text.isEmpty()) "reports.none" else "reports.sentHint"), size = 14.sp, color = palette.muted)
                    Text(text, color = palette.text, fontFamily = FontFamily.Monospace, fontSize = 11.sp, lineHeight = 16.sp)
                }
            },
            confirmButton = { TextButton({ sentReports = null }) { Label(t("common.done"), weight = FontWeight.Medium) } },
        )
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
    if (confirmSignOut) {
        AlertDialog(
            onDismissRequest = { confirmSignOut = false },
            title = { Label(t("mobile.duoloAccount.signOutTitle"), size = 18.sp, weight = FontWeight.SemiBold) },
            text = {
                Label(t("mobile.duoloAccount.signOutBody", "server" to android.net.Uri.parse(model.homeServer).host.orEmpty()), size = 14.sp, color = palette.muted)
            },
            confirmButton = {
                TextButton({
                    confirmSignOut = false
                    scope.launch { model.signOut() }
                }) { Label(t("mobile.duoloAccount.signOut"), color = palette.bad, weight = FontWeight.Medium) }
            },
            dismissButton = { TextButton({ confirmSignOut = false }) { Label(t("common.cancel"), weight = FontWeight.Medium) } },
        )
    }
    if (confirmDelete) {
        AlertDialog(
            onDismissRequest = { confirmDelete = false },
            title = { Label(t("mobile.duoloAccount.deleteTitle"), size = 18.sp, weight = FontWeight.SemiBold) },
            text = { Label(t("mobile.duoloAccount.deleteBody"), size = 14.sp, color = palette.muted) },
            confirmButton = {
                TextButton({
                    confirmDelete = false
                    scope.launch {
                        try {
                            model.deleteAccount()
                        } catch (e: AppError) {
                            model.problem = e
                        }
                    }
                }) { Label(t("mobile.duoloAccount.deleteAction"), color = palette.bad, weight = FontWeight.Medium) }
            },
            dismissButton = { TextButton({ confirmDelete = false }) { Label(t("common.cancel"), weight = FontWeight.Medium) } },
        )
    }
}

/** How many scheduled tasks want a look (paused after failing, or their last run needs you); the Settings tab's dot. */
val AppModel.automationsNeedingLook: Int
    get() = if (overview?.automationsDisabled == true) 0 else overview?.automations.orEmpty().count { it.needsLook }

@Composable
fun PrivacyPolicyLink(modifier: Modifier = Modifier.fillMaxWidth(), alignment: Alignment = Alignment.CenterStart, size: TextUnit = 16.sp) {
    val model = LocalModel.current
    val uri = LocalUriHandler.current
    val server = model.pendingPairing?.server ?: model.homeServer
    Link(model.t("site.privacy"), modifier = modifier, alignment = alignment, size = size) {
        val policy = android.net.Uri.parse(server).buildUpon().path("/privacy").clearQuery()
            .fragment(null).appendQueryParameter("lang", model.t.code).build()
        uri.openUri(policy.toString())
    }
}

@Composable
private fun Link(
    text: String,
    color: Color = palette.text,
    modifier: Modifier = Modifier.fillMaxWidth(),
    alignment: Alignment = Alignment.CenterStart,
    size: TextUnit = 16.sp,
    onClick: () -> Unit,
) = Box(
    modifier.clickable(role = Role.Button, onClick = onClick).defaultMinSize(minHeight = 52.dp).semantics { contentDescription = text },
    alignment,
) { Label(text, size = size, color = color) }
