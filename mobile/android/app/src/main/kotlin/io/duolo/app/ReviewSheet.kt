package io.duolo.app

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.defaultMinSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.LocalTextStyle
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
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
import io.duolo.app.core.AgentOption
import io.duolo.app.core.Feature
import io.duolo.app.core.SyncEngine
import io.duolo.app.core.TaskOverview
import io.duolo.app.core.agentsFor
import io.duolo.app.core.reviewBody

/** "Start Review", "Review Again", or "Re-review" once the writer answered some findings (the desktop's wording). */
fun reviewTitle(task: TaskOverview): String {
    val review = task.review ?: return "review.start"
    return if (review.answered) "review.recheck" else "review.rerun"
}

/**
 * Review the task, or review it again: who reviews, and what it should look at. An older computer reviews with the task's own
 * reviewer only, so the choice is greyed out with why. Same as iOS (ReviewSheet.swift).
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun ReviewSheet(task: TaskOverview, close: () -> Unit) {
    val model = LocalModel.current
    val t = model.t
    var reviewer by rememberSaveable(task.id) { mutableStateOf(task.reviewer.kind) }
    var focus by rememberSaveable(task.id) { mutableStateOf("") }
    var sending by remember { mutableStateOf(false) }
    val availability = model.availability(Feature.REVIEW_WITH, task)
    // The agents that can review first; the writer last (it reviews its own work less well).
    val all = model.overview?.agentsFor(task) ?: listOf(task.reviewer)
    val agents = all.filter { it.kind != task.writer.kind } + all.filter { it.kind == task.writer.kind }
    val picked = agents.firstOrNull { it.kind == reviewer } ?: task.reviewer
    val canReview = picked.reviews != false

    DuoloSheet(close, containerColor = palette.bg, contentColor = palette.text) {
        Column(Modifier.padding(start = 24.dp, end = 24.dp, bottom = 24.dp), Arrangement.spacedBy(16.dp)) {
            Label(t(reviewTitle(task)), Modifier.semantics { heading() }, size = 18.sp, weight = FontWeight.SemiBold)
            Label(t("handoff.who"), size = 14.sp, weight = FontWeight.Medium, color = palette.muted)
            // Starts at the reviewer picked by default, which may be far down the row: it's clear who reviews.
            val chips = rememberLazyListState(initialFirstVisibleItemIndex = agents.indexOfFirst { it.kind == reviewer }.coerceAtLeast(0))
            LazyRow(state = chips, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                items(agents, key = { it.kind }) { agent -> ReviewerChip(agent, agent.kind == reviewer, true) { reviewer = agent.kind } }
            }
            if (availability.isAvailable) {
                BasicTextField(
                    focus, { focus = it },
                    Modifier.fillMaxWidth().clip(RoundedCornerShape(12.dp)).background(palette.raised).padding(12.dp)
                        .semantics { contentDescription = t("mobile.review.focus") },
                    textStyle = LocalTextStyle.current.copy(fontSize = 16.sp, lineHeight = 24.sp, color = palette.text),
                    cursorBrush = SolidColor(palette.green), maxLines = 4,
                ) { field ->
                    if (focus.isEmpty()) Label(t("mobile.review.focusPlaceholder"), color = palette.muted)
                    field()
                }
            } else {
                availability.explanation(t)?.let { Label(it, size = 13.sp, color = palette.muted) }
            }
            Label(
                if (canReview) t("handoff.reviewFoot", "agent" to picked.name) else t("handoff.cantReview", "agent" to picked.name),
                size = 13.sp, color = if (canReview) palette.muted else palette.wait,
            )
            BigButton(t("handoff.startReview"), enabled = canReview && !sending) {
                sending = true
                model.review(task, reviewer, focus) { ok ->
                    sending = false
                    if (ok) close()
                }
            }
        }
    }
}

@Composable
private fun ReviewerChip(agent: AgentOption, chosen: Boolean, enabled: Boolean, choose: () -> Unit) = Row(
    Modifier.clip(RoundedCornerShape(20.dp)).background(if (chosen) palette.greenSoft else palette.raised)
        .border(1.5.dp, if (chosen) palette.green else palette.raised, RoundedCornerShape(20.dp))
        .clickable(enabled, role = Role.RadioButton, onClick = choose).semantics { selected = chosen }
        .defaultMinSize(minHeight = 40.dp).padding(horizontal = 12.dp).alpha(if (agent.reviews == false) 0.45f else 1f),
    Arrangement.spacedBy(6.dp),
    Alignment.CenterVertically,
) {
    AgentMark(agent, 16.dp)
    Label(agent.name, size = 15.sp, weight = FontWeight.Medium)
}

/** The earlier rounds of a task's review, each fetched from the computer the first time it is opened. */
@Composable
fun EarlierRounds(task: TaskOverview, rounds: List<Int>) {
    val model = LocalModel.current
    val t = model.t
    var open by rememberSaveable(task.id) { mutableStateOf(false) }
    var shown by rememberSaveable(task.id) { mutableStateOf<Int?>(null) }
    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
        Row(
            Modifier.clickable(role = Role.Button) { open = !open }.defaultMinSize(minHeight = 44.dp),
            Arrangement.spacedBy(4.dp),
            Alignment.CenterVertically,
        ) {
            Icon(if (open) R.drawable.ic_chevron_down else R.drawable.ic_chevron_right, size = 14.dp, tint = palette.muted)
            Label(t("review.earlier", "n" to rounds.size), size = 14.sp, color = palette.muted)
        }
        if (open) rounds.reversed().forEach { round ->
            Row(
                Modifier.clickable(role = Role.Button) { shown = if (shown == round) null else round }.defaultMinSize(minHeight = 40.dp),
                Arrangement.spacedBy(4.dp),
                Alignment.CenterVertically,
            ) {
                Icon(if (shown == round) R.drawable.ic_chevron_down else R.drawable.ic_chevron_right, size = 12.dp)
                Label(t("review.round", "n" to round), size = 14.sp, weight = FontWeight.Medium)
            }
            if (shown == round) RoundContent(task, round)
        }
    }
}

@Composable
private fun RoundContent(task: TaskOverview, round: Int) {
    val model = LocalModel.current
    val stored = model.opened?.takeIf { it.id == task.id }?.rounds?.get(round)
    if (stored == null) {
        if (model.opened?.takeIf { it.id == task.id }?.unavailable?.contains(round) == true) {
            Column {
                Label(model.t("mobile.review.roundUnavailable"), size = 14.sp, color = palette.muted)
                TextButton({ model.fetchRound(task.id, round) }) {
                    Label(model.t("mobile.retry"), size = 14.sp, weight = FontWeight.Medium, color = palette.greenText)
                }
            }
            return
        }
        // Asked for once; while the computer is away it is asked for again when it is back.
        LaunchedEffect(task.id, round) { model.fetchRound(task.id, round) }
        if (model.link != SyncEngine.Link.Connected(true)) {
            Label(model.t.error("offlineToView"), size = 14.sp, color = palette.muted)
        } else {
            Box(Modifier.fillMaxWidth().heightIn(min = 44.dp), Alignment.Center) { CircularProgressIndicator(color = palette.green) }
        }
        return
    }
    val review = stored.review
    if (review?.truncated == true) Label(model.t("mobile.review.shortened"), size = 14.sp, color = palette.muted)
    when {
        review == null -> Label(model.t("mobile.review.roundGone"), size = 14.sp, color = palette.muted)
        review.findings.isEmpty() -> Markdown(reviewBody(stored.output))
        else -> review.findings.forEach { FindingRow(it, decide = null) }
    }
}
