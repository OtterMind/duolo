package io.duolo.app

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.defaultMinSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.wrapContentSize
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Text
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import io.duolo.app.core.Feature
import io.duolo.app.core.ReviewOverview
import io.duolo.app.core.TaskOverview
import io.duolo.app.core.TaskRow
import io.duolo.app.core.reviewBody

/**
 * A task's review on a page of its own, like the computer's review panel: the latest round's findings to decide and hand
 * back (or its text, when it has no numbered findings), then the earlier rounds. The chat keeps one line per round, and
 * the line above the input ([ReviewEntry]) opens this page. iOS's ReviewPage.swift is the same.
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun ReviewPage(id: Long, close: () -> Unit) {
    val model = LocalModel.current
    val t = model.t
    val row = model.row(id)
    var reviewAgain by rememberSaveable { mutableStateOf(false) }
    // Closed (Done, or swiped away): what waits for a decision has been looked at.
    DisposableEffect(id) { onDispose { model.lookedAt(id) } }
    DuoloSheet(close, sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true)) {
        Box(Modifier.fillMaxWidth().padding(horizontal = 8.dp).heightIn(min = 48.dp)) {
            if (row != null && !row.task.inPlace && row.task.reviewingSince == null && model.overview?.reviewsDisabled != true) {
                HeaderButton(t(reviewTitle(row.task)), Modifier.align(Alignment.CenterStart)) { reviewAgain = true }
            }
            Label(t("mobile.review.title"), Modifier.align(Alignment.Center).semantics { heading() }, size = 17.sp, weight = FontWeight.SemiBold)
            HeaderButton(t("mobile.done"), Modifier.align(Alignment.CenterEnd), FontWeight.SemiBold, close)
        }
        val review = row?.task?.review
        val picks = review?.let { rememberFindingPicks(id, it) }
        // The bar keeps its height; the findings scroll in what is left above it.
        Column(Modifier.navigationBarsPadding()) {
            Column(
                Modifier.weight(1f, fill = false).verticalScroll(rememberScrollState()).padding(start = 20.dp, end = 20.dp, top = 4.dp, bottom = 12.dp),
                Arrangement.spacedBy(12.dp),
            ) {
                if (row != null) ReviewContent(row, picks)
            }
            if (row != null && row.state != TaskRow.State.Reviewing && review != null && picks != null) SendFindingsBar(row.task, review, picks)
        }
    }
    if (reviewAgain && row != null) ReviewSheet(row.task) { reviewAgain = false }
}

@Composable
private fun HeaderButton(text: String, modifier: Modifier, weight: FontWeight = FontWeight.Normal, onClick: () -> Unit) =
    Label(text, modifier.clip(CircleShape).clickable(role = Role.Button, onClick = onClick).padding(horizontal = 12.dp, vertical = 10.dp), weight = weight, maxLines = 1)

@Composable
private fun ReviewContent(row: TaskRow, picks: FindingPicks?) {
    val model = LocalModel.current
    val t = model.t
    val review = row.task.review
    review?.staleBase?.takeIf { row.state != TaskRow.State.Reviewing }?.let { base ->
        Label(t("review.staleNote", "base" to base), size = 14.sp, color = palette.wait)
    }
    when {
        row.state == TaskRow.State.Reviewing -> Row(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalAlignment = Alignment.CenterVertically) {
            StatusBadge(statusStyle(TaskRow.State.Reviewing, t), 16.dp)
            Label("${t("state.reviewing")} · ${row.task.reviewer.name}", size = 14.sp, weight = FontWeight.Medium, color = palette.muted)
        }
        review == null -> Label(t("mobile.review.none"), size = 15.sp, color = palette.muted)
        review.findings.isNotEmpty() && picks != null -> FindingsSection(row.task, review, picks)
        else -> {
            val style = statusStyle(reviewState(review), t)
            Row(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalAlignment = Alignment.CenterVertically) {
                StatusBadge(style, 16.dp)
                Label("${model.agentName(review.reviewer ?: row.task.reviewer.kind)} · ${style.label}", size = 14.sp, weight = FontWeight.Medium, color = style.color)
            }
            // The latest review's text when it has no numbered findings; when it found problems, handing it back to the writer.
            model.reviewOutput(row.task, review)?.let { output ->
                Markdown(reviewBody(output))
                if (row.state is TaskRow.State.Issues) {
                    BigButton(t("review.sendToWriter", "agent" to row.task.writer.name), enabled = model.pending(row.id).isEmpty()) {
                        model.sendFindings(row.task, review, null)
                    }
                }
            }
        }
    }
    // FindingsSection shows the earlier rounds itself; otherwise they're here, also after a recheck that passed.
    val earlier = review?.earlier.orEmpty()
    if (row.state != TaskRow.State.Reviewing && review?.findings.isNullOrEmpty() && earlier.isNotEmpty() &&
        model.availability(Feature.REVIEW_ROUNDS, row.task).isAvailable
    ) {
        EarlierRounds(row.task, earlier)
    }
}

/** How a review went, as the chat's line for it says. A round for another base shows no verdict. */
fun reviewState(review: ReviewOverview): TaskRow.State = when {
    review.staleBase != null -> TaskRow.State.Reviewed
    !review.ok -> TaskRow.State.ReviewFailed
    review.verdict == "issues" -> TaskRow.State.Issues(review.issues)
    review.verdict == "pass" -> TaskRow.State.Passed
    else -> TaskRow.State.Reviewed
}

/**
 * The task's review next to its title: how it went, as its status icon (one that found issues has their number in it),
 * with how many findings wait for your decision on it; nothing before the first. Opens [ReviewPage].
 */
@Composable
fun ReviewMark(row: TaskRow, open: () -> Unit) {
    val model = LocalModel.current
    val t = model.t
    val review = row.task.review
    val reviewing = row.state == TaskRow.State.Reviewing
    if (!reviewing && review == null) return
    val style = statusStyle(if (reviewing || review == null) TaskRow.State.Reviewing else reviewState(review), t)
    val waiting = if (reviewing) 0 else review?.waitingCount ?: 0
    val name = review?.reviewer?.let(model::agentName) ?: row.task.reviewer.name
    val label = if (waiting > 0) t("mobile.review.entryWaiting", "n" to waiting) else "$name · ${style.label}"
    Box(
        Modifier.size(48.dp).clickable(role = Role.Button, onClick = open).semantics { contentDescription = label },
        Alignment.Center,
    ) {
        Box {
            StatusBadge(style, 20.dp)
            if (waiting > 0) {
                Box(
                    Modifier.align(Alignment.TopEnd).offset(x = 8.dp, y = (-6).dp).wrapContentSize(unbounded = true)
                        .defaultMinSize(15.dp, 15.dp).clip(RoundedCornerShape(8.dp)).background(palette.wait).padding(horizontal = 4.dp),
                    Alignment.Center,
                ) {
                    Text(
                        if (waiting > 99) "99+" else "$waiting", color = palette.bg, fontSize = 10.sp, fontWeight = FontWeight.SemiBold,
                        lineHeight = 12.sp, maxLines = 1,
                    )
                }
            }
        }
    }
}
