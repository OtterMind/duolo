package io.duolo.app

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.defaultMinSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.SheetValue
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import io.duolo.app.core.AccountOverview
import io.duolo.app.core.AppError
import io.duolo.app.core.Command
import io.duolo.app.core.Feature
import io.duolo.app.core.TaskOverview
import io.duolo.app.core.Usage

/** Only the bot's writer changes. Read the host's account list on opening the sheet, never on a chat timer. */
@Composable
fun BotAccountPicker(task: TaskOverview, failed: Boolean) {
    val model = LocalModel.current
    val t = model.t
    val current = task.account ?: return
    if (task.host != null || !model.availability(Feature.ACCOUNTS).isAvailable ||
        !model.availability(Feature.TASK_ACCOUNT, task).isAvailable
    ) return
    var open by remember(task.id, task.writer.kind) { mutableStateOf(false) }
    val accounts = model.accounts?.agents?.firstOrNull { it.agent.kind == task.writer.kind }?.accounts.orEmpty()
    val index = accounts.indexOfFirst { it.id == current }
    val name = accounts.getOrNull(index)?.let { model.accountName(it, index) }
    Row(
        Modifier.fillMaxWidth().padding(horizontal = 16.dp).defaultMinSize(minHeight = 44.dp)
            .clickable(role = Role.Button, onClickLabel = t("bot.switchAccount")) { open = true }.padding(horizontal = 10.dp),
        Arrangement.spacedBy(6.dp), Alignment.CenterVertically,
    ) {
        AgentMark(task.writer, 15.dp)
        Label(if (name == null) t("bot.account", "agent" to task.writer.name) else task.writer.name,
            size = 14.sp, weight = FontWeight.Medium, color = palette.muted, maxLines = 1)
        Label(name ?: if (task.accountPinned) "" else t("accountPick.auto"), Modifier.weight(1f),
            size = 13.sp, color = palette.muted, maxLines = 1)
        if (failed) Label(t("bot.switchAccount"), size = 14.sp, weight = FontWeight.Medium, color = palette.greenText, maxLines = 1)
        Icon(R.drawable.ic_chevron_down, size = 14.dp, tint = palette.muted)
    }
    if (open) BotAccountSheet(task) { open = false }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun BotAccountSheet(task: TaskOverview, close: () -> Unit) {
    val model = LocalModel.current
    val t = model.t
    // null follows the agent. The empty string is a real account (the system default).
    var pick by remember { mutableStateOf<String?>(null) }
    var touched by remember { mutableStateOf(false) }
    var submitting by remember { mutableStateOf(false) }
    var checked by remember { mutableStateOf<List<AccountOverview>?>(null) }
    var problem by remember { mutableStateOf<AppError?>(null) }
    var retry by remember { mutableStateOf(0) }
    val selected = if (touched) pick else Usage.savedAccount(task)
    val accounts = checked.orEmpty()
    val canApply = model.computerOnline && !submitting && touched && Usage.canSwitch(task, selected, accounts)
    LaunchedEffect(model.computerOnline, retry) {
        checked = null
        problem = null
        if (model.computerOnline) {
            try {
                checked = model.checkedAccounts().agents.firstOrNull { it.agent.kind == task.writer.kind }?.accounts.orEmpty()
            } catch (error: AppError) {
                problem = error
            }
        }
    }
    val choose: (String?) -> Unit = {
        pick = it
        touched = true
    }
    val sheet = rememberModalBottomSheetState(
        skipPartiallyExpanded = true,
        confirmValueChange = { it != SheetValue.Hidden || !submitting },
    )
    DuoloSheet({ if (!submitting) close() }, sheetState = sheet) {
        SheetTitle(t("bot.account", "agent" to task.writer.name))
        Column(
            Modifier.weight(1f, fill = false).fillMaxWidth().verticalScroll(rememberScrollState()).padding(16.dp),
            Arrangement.spacedBy(12.dp),
        ) {
            Label(t("bot.accountHint"), size = 14.sp, color = palette.muted)
            val error = problem
            when {
                !model.computerOnline -> Label(t("error.computerOffline"), color = palette.wait)
                error != null -> {
                    Label(model.message(error), color = palette.wait)
                    BigButton(t("accountNote.tryAgain"), primary = false) { retry++ }
                }
                checked == null -> Label(t("common.pleaseWait"), color = palette.muted)
                accounts.isNotEmpty() -> Column(Modifier.clip(RoundedCornerShape(14.dp)).background(palette.raised)) {
                    val chosen = accounts.indexOfFirst { it.chosen }
                    BotAccountOption(t("accountPick.auto"), accounts.getOrNull(chosen)?.let { model.accountName(it, chosen) },
                        selected == null, false, false, submitting) { choose(null) }
                    accounts.forEachIndexed { index, account ->
                        HorizontalDivider(color = palette.line)
                        val detail = if (account.signedIn == false) t("usage.signedOut") else {
                            account.windows.filter { it.model == null }.joinToString(" · ") {
                                "${Usage.windowName(t, it.minutes, null)} ${Math.round(it.percent)}%"
                            }.ifEmpty { account.plan }
                        }
                        BotAccountOption(model.accountName(account, index), detail, selected == account.id,
                            account.id == task.account, account.signedIn == false, submitting) { choose(account.id) }
                    }
                }
            }
            Label(t("mobile.accounts.addOnComputer"), size = 13.sp, color = palette.muted)
        }
        Column(Modifier.navigationBarsPadding().padding(horizontal = 16.dp, vertical = 8.dp), Arrangement.spacedBy(8.dp)) {
            Label(t("bot.switchHint"), size = 13.sp, color = palette.muted)
            BigButton(t("accountPick.now"), enabled = canApply) {
                submitting = true
                model.submit(Command.SetTaskAccount(task.id, selected, restart = true)) { ok ->
                    submitting = false
                    if (ok) close()
                }
            }
        }
    }
}

@Composable
private fun BotAccountOption(
    name: String, detail: String?, selected: Boolean, current: Boolean, unavailable: Boolean, busy: Boolean, choose: () -> Unit,
) {
    Row(
        Modifier.fillMaxWidth().selectable(selected, !unavailable && !busy, Role.RadioButton, onClick = choose).padding(14.dp),
        Arrangement.spacedBy(8.dp), Alignment.CenterVertically,
    ) {
        Column(Modifier.weight(1f), Arrangement.spacedBy(3.dp)) {
            Label(name, size = 15.sp, weight = FontWeight.Medium)
            if (detail != null) Label(detail, size = 13.sp, color = if (unavailable) palette.wait else palette.muted)
        }
        if (current) Label(LocalModel.current.t("bot.accountInUse"), size = 12.sp, color = palette.muted)
        if (selected) Icon(R.drawable.ic_check, size = 16.dp, tint = palette.greenText)
    }
}
