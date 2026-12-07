package io.duolo.app

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.RowScope
import androidx.compose.foundation.layout.defaultMinSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.LocalTextStyle
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.TextButton
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import io.duolo.app.core.Handoff
import io.duolo.app.core.HandoffMode
import io.duolo.app.core.TaskOverview
import io.duolo.app.core.agentsFor

/**
 * Hand the task to another agent, like the desktop's HandoffDialog: who, what (continue or review), where (take over here or
 * a new task) and a note. Stopping a writer that works or waits for you is confirmed first, for the task as it was when
 * asked: a writer that moved on meanwhile isn't stopped (the computer answers `taskChanged`). Same as iOS (HandoffSheet.swift);
 * what it says is worked out by [Handoff].
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun HandoffSheet(task: TaskOverview, close: () -> Unit) {
    val model = LocalModel.current
    val t = model.t
    val agents = model.overview?.agentsFor(task) ?: listOf(task.writer, task.reviewer)
    var to by rememberSaveable(task.id) { mutableStateOf(Handoff.defaultAgent(task, agents)) }
    var reviewing by rememberSaveable(task.id) { mutableStateOf(false) }
    var fork by rememberSaveable(task.id) { mutableStateOf(false) }
    var request by rememberSaveable(task.id) { mutableStateOf("") }
    var sending by remember { mutableStateOf(false) }
    // The task as it was when stopping its writer was asked about.
    var confirming by remember { mutableStateOf<TaskOverview?>(null) }
    val picked = agents.firstOrNull { it.kind == to } ?: task.reviewer
    val mode = if (reviewing) HandoffMode.REVIEW else if (fork) HandoffMode.FORK else HandoffMode.RELAY
    val check = Handoff.check(task, picked, mode)
    val names = arrayOf("agent" to picked.name, "from" to task.writer.name, "to" to picked.name)
    // Hands over `seen`: the task as the user saw it when they decided.
    val send = { seen: TaskOverview ->
        sending = true
        model.handoff(seen, to, mode, request) { ok ->
            sending = false
            if (ok) close()
        }
    }

    ModalBottomSheet(close, sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true), containerColor = palette.bg, contentColor = palette.text) {
        Column(
            Modifier.verticalScroll(rememberScrollState()).padding(start = 24.dp, end = 24.dp, bottom = 24.dp),
            Arrangement.spacedBy(16.dp),
        ) {
            Label(t("handoff.title"), Modifier.semantics { heading() }, size = 18.sp, weight = FontWeight.SemiBold)
            Label(t("handoff.who"), size = 14.sp, weight = FontWeight.Medium, color = palette.muted)
            Row(Modifier.horizontalScroll(rememberScrollState()), Arrangement.spacedBy(8.dp)) {
                agents.forEach { agent ->
                    val chosen = agent.kind == to
                    Row(
                        Modifier.clip(RoundedCornerShape(20.dp)).background(if (chosen) palette.greenSoft else palette.raised)
                            .border(1.5.dp, if (chosen) palette.green else palette.raised, RoundedCornerShape(20.dp))
                            .clickable(role = Role.RadioButton) { to = agent.kind }.semantics { selected = chosen }
                            .defaultMinSize(minHeight = 40.dp).padding(horizontal = 12.dp)
                            .alpha(if (agent.kind == task.writer.kind && !chosen) 0.6f else 1f),
                        Arrangement.spacedBy(6.dp),
                        Alignment.CenterVertically,
                    ) {
                        AgentMark(agent, 16.dp)
                        Label(agent.name, size = 15.sp, weight = FontWeight.Medium)
                    }
                }
            }
            Label(t("handoff.what"), size = 14.sp, weight = FontWeight.Medium, color = palette.muted)
            Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                Option(t("handoff.continue"), t("handoff.continueNote"), !reviewing) { reviewing = false }
                Option(t("handoff.review"), t("handoff.reviewNote"), reviewing) { reviewing = true }
            }
            if (!reviewing) {
                Label(t("handoff.where"), size = 14.sp, weight = FontWeight.Medium, color = palette.muted)
                Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    Option(t("handoff.relay"), t("handoff.relayNote", "agent" to task.writer.name), !fork) { fork = false }
                    Option(t("handoff.fork"), t("handoff.forkNote", "agent" to task.writer.name), fork, Modifier.alpha(if (task.inPlace) 0.45f else 1f)) {
                        fork = true
                    }
                }
            }
            val label = t(if (reviewing) "mobile.review.focus" else "handoff.request")
            BasicTextField(
                request, { request = it },
                Modifier.fillMaxWidth().clip(RoundedCornerShape(12.dp)).background(palette.raised).padding(12.dp)
                    .semantics { contentDescription = label },
                textStyle = LocalTextStyle.current.copy(fontSize = 16.sp, lineHeight = 24.sp, color = palette.text),
                cursorBrush = SolidColor(palette.green), minLines = 2, maxLines = 5,
            ) { field ->
                if (request.isEmpty()) Label(t(if (reviewing) "mobile.review.focusPlaceholder" else "handoff.requestPlaceholder"), color = palette.muted)
                field()
            }
            if (!reviewing) Label(t("handoff.carries"), size = 13.sp, color = palette.muted)
            Label(t(check.blocked ?: check.foot.orEmpty(), *names), size = 13.sp, color = if (check.blocked == null) palette.muted else palette.wait)
            BigButton(t(check.action, *names), enabled = check.blocked == null && !sending) {
                if (check.confirm) confirming = task else send(task)
            }
        }
    }
    confirming?.let { seen ->
        AlertDialog(
            onDismissRequest = { confirming = null },
            title = { Label(t("mobile.handoff.stopTitle", "agent" to seen.writer.name), size = 18.sp, weight = FontWeight.SemiBold) },
            text = { Label(t(check.foot.orEmpty(), *names), size = 14.sp, color = palette.muted) },
            confirmButton = {
                TextButton({
                    confirming = null
                    send(seen)
                }) { Label(t(check.action, *names), color = palette.bad, weight = FontWeight.Medium) }
            },
            dismissButton = { TextButton({ confirming = null }) { Label(t("common.cancel"), weight = FontWeight.Medium) } },
        )
    }
}

@Composable
private fun RowScope.Option(title: String, note: String, chosen: Boolean, modifier: Modifier = Modifier, choose: () -> Unit) = Column(
    modifier.weight(1f).clip(RoundedCornerShape(12.dp)).background(if (chosen) palette.greenSoft else palette.raised)
        .border(1.5.dp, if (chosen) palette.green else palette.raised, RoundedCornerShape(12.dp))
        .clickable(role = Role.RadioButton, onClick = choose).semantics { selected = chosen }
        .defaultMinSize(minHeight = 56.dp).padding(horizontal = 12.dp, vertical = 8.dp),
    Arrangement.spacedBy(2.dp),
) {
    Label(title, size = 15.sp, weight = FontWeight.SemiBold)
    Label(note, size = 12.sp, color = palette.muted, maxLines = 2)
}
