package io.duolo.app

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.defaultMinSize
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.relocation.BringIntoViewRequester
import androidx.compose.foundation.relocation.bringIntoViewRequester
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Switch
import androidx.compose.material3.SwitchDefaults
import androidx.compose.material3.TextButton
import androidx.compose.material3.pulltorefresh.PullToRefreshBox
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.shadow
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.foundation.Canvas
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import io.duolo.app.core.AccountOverview
import io.duolo.app.core.AgentAccounts
import io.duolo.app.core.ExtraUsageOverview
import io.duolo.app.core.Feature
import io.duolo.app.core.SyncEngine
import io.duolo.app.core.TaskOverview
import io.duolo.app.core.Usage
import io.duolo.app.core.UsageWindowOverview
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import java.text.NumberFormat
import java.util.Currency

/**
 * The AI accounts on the computer (docs/design/mobile-notify-accounts-review.md, section 2): each agent's accounts with their
 * usage, which one new agents use, and whether to switch when one runs out. Adding and removing stay on the computer (signing
 * in needs its browser). Same as iOS (AccountsView.swift).
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun AccountsScreen(agent: String? = null, account: String? = null, close: () -> Unit) {
    val model = LocalModel.current
    val t = model.t
    // The account whose reset is being confirmed.
    var resetting by remember { mutableStateOf<Pair<String, AccountOverview>?>(null) }
    // Asked again once the computer is there (the page can open before the phone has connected).
    val ready = model.computerOnline && model.availability(Feature.ACCOUNTS).isAvailable
    LaunchedEffect(ready) { if (ready) model.loadAccounts() }
    DisposableEffect(Unit) { onDispose { model.accountSwitch = null } }
    // Spending a reset is asked first: it can't be had back.
    resetting?.let { (agentKind, picked) ->
        AlertDialog(
            onDismissRequest = { resetting = null },
            title = { Label(t("usage.resetConfirm"), size = 18.sp, weight = FontWeight.SemiBold) },
            text = { Label(t("usage.resetHint", "n" to (picked.resetCredits ?: 0)), size = 14.sp, color = palette.muted) },
            confirmButton = {
                TextButton({
                    resetting = null
                    model.resetUsageLimit(agentKind, picked)
                }) { Label(t("usage.reset"), color = palette.greenText, weight = FontWeight.Medium) }
            },
            dismissButton = { TextButton({ resetting = null }) { Label(t("common.cancel"), weight = FontWeight.Medium) } },
        )
    }
    Box(Modifier.fillMaxSize().background(palette.bg).statusBarsPadding().navigationBarsPadding()) {
        Column(Modifier.fillMaxSize()) {
            Row(Modifier.fillMaxWidth().padding(horizontal = 4.dp, vertical = 2.dp), verticalAlignment = Alignment.CenterVertically) {
                IconButton(R.drawable.ic_chevron_left, t("mobile.back"), onClick = close)
                Label(t("account.title"), Modifier.weight(1f).semantics { heading() }, weight = FontWeight.SemiBold, align = TextAlign.Center)
                Spacer(Modifier.size(48.dp))
            }
            // A pull asks every provider again, and spins until all have answered (refreshNotice says how it went).
            PullToRefreshBox(
                model.accountsRefresh is AppModel.AccountsRefresh.Checking,
                onRefresh = model::refreshAccounts,
                Modifier.weight(1f).fillMaxWidth(),
            ) {
                Column(Modifier.fillMaxSize().verticalScroll(rememberScrollState()).padding(16.dp), Arrangement.spacedBy(12.dp)) {
                    refreshNotice(model)?.let { Label(it, size = 13.sp, color = palette.muted) }
                    val accounts = model.accounts
                    when {
                        accounts != null -> {
                            Row(
                                Modifier.fillMaxWidth().clip(RoundedCornerShape(14.dp)).background(palette.raised)
                                    .toggleable(accounts.autoSwitch, role = Role.Switch, onValueChange = model::setAutoSwitch).padding(14.dp),
                                Arrangement.spacedBy(12.dp),
                                Alignment.CenterVertically,
                            ) {
                                Column(Modifier.weight(1f), Arrangement.spacedBy(2.dp)) {
                                    Label(t("account.autoSwitch"))
                                    Label(t("account.addedBody"), size = 13.sp, color = palette.muted)
                                }
                                Switch(accounts.autoSwitch, null, colors = SwitchDefaults.colors(checkedTrackColor = palette.green, checkedThumbColor = Color.White))
                            }
                            if (accounts.agents.isEmpty()) Label(t("mobile.accounts.none"), size = 15.sp, color = palette.muted)
                            // Scrolled to the task's account card (its agent's heading when that account isn't listed).
                            val target = accounts.agents.firstOrNull { it.agent.kind == agent }
                            val atCard = target?.accounts?.any { it.id == account } == true
                            accounts.agents.forEach { group ->
                                Row(
                                    Modifier.padding(top = 8.dp).focusedOnce(group == target && !atCard),
                                    Arrangement.spacedBy(8.dp), Alignment.CenterVertically,
                                ) {
                                    AgentMark(group.agent, 18.dp)
                                    Label(group.agent.name, Modifier.semantics { heading() }, size = 15.sp, weight = FontWeight.SemiBold)
                                }
                                group.accounts.forEachIndexed { index, it ->
                                    AccountCard(group, it, index, Modifier.focusedOnce(group == target && atCard && it.id == account)) {
                                        resetting = group.agent.kind to it
                                    }
                                }
                            }
                            Label(t("mobile.accounts.addOnComputer"), Modifier.padding(top = 4.dp), size = 13.sp, color = palette.muted)
                        }
                        model.link == SyncEngine.Link.Connected(false) -> Label(t("error.computerOffline"), size = 15.sp, color = palette.muted)
                        else -> Box(Modifier.fillMaxWidth().padding(top = 40.dp), Alignment.Center) {
                            CircularProgressIndicator(color = palette.green)
                        }
                    }
                }
            }
        }
        Switched(Modifier.align(Alignment.BottomCenter))
    }
}

/** Brings this into view the first time it is shown with [on]. */
@Composable
private fun Modifier.focusedOnce(on: Boolean): Modifier {
    if (!on) return this
    val requester = remember { BringIntoViewRequester() }
    var done by rememberSaveable { mutableStateOf(false) }
    LaunchedEffect(Unit) {
        if (!done) {
            done = true
            requester.bringIntoView()
        }
    }
    return bringIntoViewRequester(requester)
}

/** What refreshing or resetting did, at the top of the page. */
private fun refreshNotice(model: AppModel): String? {
    val t = model.t
    return when (val refresh = model.accountsRefresh) {
        is AppModel.AccountsRefresh.Checking -> t("usage.refreshing")
        is AppModel.AccountsRefresh.Done ->
            if (refresh.failed > 0) t("usage.refreshedSome", "n" to refresh.failed) else t("usage.refreshed", "time" to Times.clock(t, refresh.at))
        AppModel.AccountsRefresh.TimedOut -> t("mobile.accounts.refreshTimedOut")
        AppModel.AccountsRefresh.Reset -> t("usage.resetDone")
        null -> null
    }
}

@Composable
private fun AccountCard(agent: AgentAccounts, account: AccountOverview, index: Int, modifier: Modifier = Modifier, reset: () -> Unit) {
    val model = LocalModel.current
    val t = model.t
    val source = when (account.source) {
        "default" -> t("account.default")
        "duolo" -> t("account.sourceDuolo")
        else -> t("account.sourceApp", "app" to account.source)
    }
    // The default account without an email is already named so: its source once, not twice (as on the computer).
    val named = account.name.isEmpty() && account.email.isEmpty() && account.source == "default"
    val details = listOfNotNull(
        account.email.takeIf { it.isNotEmpty() && account.name.isNotEmpty() },
        source.takeUnless { named },
        account.plan,
        if (account.paused) t("account.paused") else null,
        if (account.inUse > 0) t("mobile.accounts.inUse", "n" to account.inUse) else null,
    ).joinToString(" · ")
    Column(
        modifier.fillMaxWidth().clip(RoundedCornerShape(14.dp)).background(palette.raised)
            .border(1.5.dp, if (account.chosen) palette.green else palette.raised, RoundedCornerShape(14.dp)).padding(14.dp),
        Arrangement.spacedBy(10.dp),
    ) {
        Row(verticalAlignment = Alignment.Top, horizontalArrangement = Arrangement.spacedBy(10.dp)) {
            Column(Modifier.weight(1f), Arrangement.spacedBy(2.dp)) {
                Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                    Label(model.accountName(account, index), Modifier.weight(1f, fill = false), weight = FontWeight.SemiBold, maxLines = 1)
                    if (account.chosen) {
                        Icon(R.drawable.ic_check, Modifier.semantics { contentDescription = t("usage.chosen") }, 14.dp, palette.greenText)
                    }
                }
                Label(details, size = 13.sp, color = palette.muted, maxLines = 2)
            }
            if (!account.chosen) {
                Box(
                    Modifier.defaultMinSize(minHeight = 44.dp).clip(RoundedCornerShape(10.dp))
                        .clickable(enabled = !model.choosingAccount, role = Role.Button) { model.chooseAccount(agent.agent.kind, account) }
                        .padding(horizontal = 8.dp),
                    Alignment.Center,
                ) { Label(t("usage.switch"), size = 15.sp, weight = FontWeight.SemiBold, color = palette.greenText) }
            }
        }
        val problem = when {
            account.signedIn == false || account.problem == "signedOut" -> t("usage.signedOut")
            // Updates by itself the next time the agent runs with this account: no need to sign in again.
            account.problem == "expired" -> t("usage.expired", "agent" to agent.agent.name)
            account.problem == "failed" -> t("usage.failed")
            else -> null
        }
        problem?.let { Label(it, size = 13.sp, color = palette.wait) }
        account.exhaustedAt?.let { exhausted ->
            val left = (exhausted + 3_600_000 - System.currentTimeMillis()) / 1000
            if (left > 0) Label(t("account.restoresIn", "duration" to Usage.duration(t, left)), size = 13.sp, color = palette.muted)
        }
        account.windows.forEach { UsageBar(it) }
        extra(t, account.extra)?.let { Label(it, size = 13.sp, color = palette.muted) }
        account.resetCredits?.takeIf { it > 0 }?.let { credits ->
            Row(verticalAlignment = Alignment.CenterVertically) {
                Label(t("usage.resetCredits", "n" to credits), Modifier.weight(1f), size = 13.sp, color = palette.muted)
                // Spending one: asked first; a computer too old for it shows only the count.
                if (model.availability(Feature.RESET_LIMITS).isAvailable) {
                    TextButton(reset) { Label(t("usage.reset"), size = 15.sp, weight = FontWeight.SemiBold, color = palette.greenText) }
                }
            }
        }
        // After the resets left, as on the computer.
        account.renewsAt?.let { renews ->
            val pattern = android.text.format.DateFormat.getBestDateTimePattern(t.locale, "MMMd")
            val date = java.text.SimpleDateFormat(pattern, t.locale).format(java.util.Date(renews))
            Label(t("usage.renews", "date" to date), size = 13.sp, color = palette.muted)
        }
        if (agent.usage) {
            Label(account.checkedAt?.let { t("usage.updated", "time" to Times.ago(t, it)) } ?: t("usage.checking"), size = 12.sp, color = palette.dim)
        }
    }
}

@Composable
private fun UsageBar(window: UsageWindowOverview) {
    val t = LocalModel.current.t
    val runsOut = window.runsOutAt
    val resets = window.resetsAt
    // When it resets, how long until then and the day and time (the computer shows the time on hover); a window not
    // used yet has no reset time.
    val caption = when {
        resets != null ->
            "${t("usage.resetsIn", "duration" to Usage.duration(t, (resets - System.currentTimeMillis()) / 1000))} · ${Times.clock(t, resets)}"
        window.percent > 0 -> null
        else -> t("usage.notStarted")
    }
    // Whether it lasts until then, as on the computer: only for the account's own windows once they're in use. Used up
    // says so whatever the pace: the computer has none early in a window or once its reset time has passed.
    val usedUp = window.percent >= 100
    val pace = when {
        window.model != null || resets == null || window.percent <= 0 -> null
        usedUp -> t("usage.paceUsedUp", "time" to Times.clock(t, resets))
        runsOut != null -> t("usage.paceFast", "time" to Times.clock(t, runsOut))
        else -> t("usage.paceSteady")
    }
    val name = Usage.windowName(t, window.minutes, window.model)
    val percent = "${Math.round(window.percent)}%"
    val color = levelColor(window.level)
    Column(Modifier.clearAndSetSemantics { contentDescription = listOfNotNull(name, percent, caption, pace).joinToString(", ") }, Arrangement.spacedBy(4.dp)) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            Label(name, Modifier.weight(1f), size = 13.sp, weight = FontWeight.Medium)
            Label(percent, size = 13.sp, weight = FontWeight.SemiBold, color = color)
        }
        Box(Modifier.fillMaxWidth().height(6.dp).clip(RoundedCornerShape(3.dp)).background(palette.line)) {
            Box(Modifier.fillMaxHeight().fillMaxWidth((window.percent / 100).toFloat().coerceIn(0f, 1f)).clip(RoundedCornerShape(3.dp)).background(color))
        }
        caption?.let { Label(it, size = 12.sp, color = palette.muted) }
        pace?.let { Label(it, size = 12.sp, color = if (usedUp || runsOut != null) palette.wait else palette.muted) }
    }
}

/** The bar after a switch: what changed, with undo. */
@Composable
private fun Switched(modifier: Modifier) {
    val model = LocalModel.current
    val t = model.t
    val last = model.accountSwitch ?: return
    LaunchedEffect(last) {
        delay(8_000)
        if (model.accountSwitch == last) model.accountSwitch = null
    }
    Row(
        modifier.padding(16.dp).fillMaxWidth().shadow(8.dp, RoundedCornerShape(14.dp)).clip(RoundedCornerShape(14.dp)).background(palette.raised)
            .padding(horizontal = 16.dp, vertical = 4.dp),
        Arrangement.spacedBy(12.dp),
        Alignment.CenterVertically,
    ) {
        Label(t("mobile.accounts.switched", "account" to last.name), Modifier.weight(1f), size = 14.sp)
        Box(
            Modifier.defaultMinSize(minHeight = 44.dp).clip(RoundedCornerShape(10.dp))
                .clickable(enabled = !model.choosingAccount, role = Role.Button) { model.undoAccountSwitch() }
                .padding(horizontal = 8.dp),
            Alignment.Center,
        ) { Label(t("menu.undo"), size = 15.sp, weight = FontWeight.SemiBold, color = palette.greenText) }
    }
}

private fun extra(t: io.duolo.app.core.Localizer, extra: ExtraUsageOverview?): String? = when (extra?.kind) {
    "spend" -> {
        val money = NumberFormat.getCurrencyInstance(t.locale).apply { runCatching { currency = Currency.getInstance(extra.currency) } }
        val text = extra.limit?.let { t("usage.spentOf", "spent" to money.format(extra.spent), "limit" to money.format(it)) }
            ?: t("usage.spentNoLimit", "spent" to money.format(extra.spent))
        "${t("usage.extraSpend")}: $text"
    }
    "credits" -> {
        val text = if (extra.unlimited) t("usage.creditsUnlimited") else t("usage.creditsBalance", "n" to NumberFormat.getNumberInstance(t.locale).format(extra.balance))
        "${t("usage.extraCredits")}: $text"
    }
    "balance" -> {
        val money = NumberFormat.getCurrencyInstance(t.locale).apply { runCatching { currency = Currency.getInstance(extra.currency) } }
        "${t("usage.extraBalance")}: ${money.format(extra.balance)}"
    }
    else -> null
}

@Composable
private fun levelColor(level: String): Color = when (level) {
    "critical" -> palette.bad
    "warning" -> palette.wait
    else -> palette.green
}
