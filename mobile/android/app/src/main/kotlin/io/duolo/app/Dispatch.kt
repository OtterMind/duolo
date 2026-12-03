package io.duolo.app

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.defaultMinSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import io.duolo.app.core.AgentOption
import io.duolo.app.core.Command
import io.duolo.app.core.FindingOverview
import io.duolo.app.core.PlanOverview
import io.duolo.app.core.ReviewOverview
import io.duolo.app.core.TaskOverview
import io.duolo.app.core.TaskRow

// 调度 bot（见 docs/mobile.md）：首页置顶的一行、对话里的方案卡片；任务页的审阅逐条问题也在这里。
// 和 iOS 的 Dispatch.swift 一致。

/** 首页置顶的调度 bot：第二行是等你拍板的事和在跑的任务，右边有要你拍板的事时显示个数。 */
@Composable
fun BotRowView(onClick: () -> Unit) {
    val model = LocalModel.current
    val t = model.t
    val decide = model.botDecide
    val running = model.rows.count { it.state == TaskRow.State.Writing || it.state == TaskRow.State.Reviewing }
    val parts = listOfNotNull(
        decide.takeIf { it > 0 }?.let { t("bot.metaDecide", "n" to it) },
        running.takeIf { it > 0 }?.let { t("bot.metaRunning", "n" to it) },
    )
    Column(Modifier.fillMaxWidth().clickable(onClick = onClick).padding(horizontal = 16.dp).semantics(mergeDescendants = true) {}) {
        Row(Modifier.padding(vertical = 12.dp), Arrangement.spacedBy(12.dp), Alignment.CenterVertically) {
            Box(Modifier.size(24.dp).clip(RoundedCornerShape(7.dp)).background(palette.green), Alignment.Center) {
                Icon(R.drawable.ic_dependabot, size = 16.dp, tint = palette.onGreen)
            }
            Column(Modifier.weight(1f), Arrangement.spacedBy(3.dp)) {
                Label(t("bot.name"), weight = FontWeight.SemiBold, maxLines = 1)
                Label(parts.ifEmpty { listOf(t("bot.metaIdle")) }.joinToString(" · "), size = 14.sp, color = palette.muted, maxLines = 1)
            }
            if (decide > 0) {
                Box(Modifier.defaultMinSize(20.dp, 20.dp).clip(CircleShape).background(palette.green).padding(horizontal = 6.dp), Alignment.Center) {
                    Label("$decide", size = 12.sp, weight = FontWeight.SemiBold, color = palette.onGreen)
                }
            }
        }
        HorizontalDivider(color = palette.line)
    }
}

/** bot 拆出来的方案：几个任务、谁写谁审、接口约定和冲突；等你批准或取消。 */
@Composable
fun PlanCard(plan: PlanOverview, open: (Long) -> Unit) {
    val model = LocalModel.current
    val t = model.t
    val proposed = plan.status == "proposed"
    Column(Modifier.fillMaxWidth().alpha(if (plan.status == "discarded") 0.55f else 1f).clip(RoundedCornerShape(14.dp)).background(palette.raised)) {
        Row(Modifier.padding(14.dp), Arrangement.spacedBy(8.dp), Alignment.CenterVertically) {
            Column(Modifier.weight(1f), Arrangement.spacedBy(2.dp)) {
                Label(t("plan.title", "title" to plan.title), weight = FontWeight.SemiBold)
                Label(t("plan.count", "n" to plan.items.size), size = 13.sp, color = palette.muted)
            }
            val status = when (plan.status) {
                "proposed" -> "plan.statusProposed"
                "approved" -> "plan.statusApproved"
                else -> "plan.statusDiscarded"
            }
            Label(
                t(status), Modifier.clip(CircleShape).background(if (proposed) palette.greenSoft else palette.button).padding(horizontal = 8.dp, vertical = 2.dp),
                size = 12.sp, weight = FontWeight.Medium, color = if (proposed) palette.greenText else palette.muted,
            )
        }
        plan.items.forEachIndexed { i, item ->
            HorizontalDivider(color = palette.line)
            Row(Modifier.padding(14.dp), Arrangement.spacedBy(10.dp)) {
                Label("${i + 1}", size = 13.sp, color = palette.muted)
                Column(Modifier.weight(1f), Arrangement.spacedBy(4.dp)) {
                    Row(horizontalArrangement = Arrangement.spacedBy(6.dp), verticalAlignment = Alignment.CenterVertically) {
                        Label(item.title, Modifier.weight(1f, fill = false), size = 15.sp, weight = FontWeight.Medium, maxLines = 2)
                        item.created?.let { id ->
                            Label("#$id", Modifier.clickable { open(id) }, size = 14.sp, weight = FontWeight.Medium, color = palette.greenText)
                        }
                    }
                    Label(item.task?.let { t("plan.continues", "id" to it) } ?: item.project.orEmpty(), size = 13.sp, color = palette.muted)
                    Row(horizontalArrangement = Arrangement.spacedBy(10.dp), verticalAlignment = Alignment.CenterVertically) {
                        AgentName(item.writer)
                        if (item.review) AgentName(item.reviewer) else Label(t("plan.noReview"), size = 13.sp, color = palette.muted)
                    }
                    if (item.files.isNotEmpty()) {
                        Text(item.files.joinToString(" · "), color = palette.muted, fontSize = 12.sp, fontFamily = FontFamily.Monospace, maxLines = 2)
                    }
                }
            }
        }
        plan.agreement?.let { PlanNote(R.drawable.ic_link, t("plan.agreement"), it, warn = false) }
        plan.conflicts.forEach { PlanNote(R.drawable.ic_git_merge, t("plan.conflict"), it, warn = true) }
        if (proposed) {
            HorizontalDivider(color = palette.line)
            Row(Modifier.padding(14.dp), Arrangement.spacedBy(10.dp)) {
                BigButton(t("plan.discard"), Modifier.weight(1f), primary = false) { model.submit(Command.DiscardPlan(plan.id)) }
                BigButton(t("plan.approve"), Modifier.weight(1f)) { model.submit(Command.ApprovePlan(plan.id)) }
            }
        }
    }
}

@Composable
private fun AgentName(agent: AgentOption) = Row(horizontalArrangement = Arrangement.spacedBy(4.dp), verticalAlignment = Alignment.CenterVertically) {
    AgentMark(agent, 12.dp)
    Label(agent.name, size = 13.sp)
}

@Composable
private fun PlanNote(icon: Int, title: String, text: String, warn: Boolean) {
    HorizontalDivider(color = palette.line)
    Row(Modifier.padding(14.dp), Arrangement.spacedBy(6.dp)) {
        Icon(icon, Modifier.padding(top = 3.dp), size = 14.dp, tint = if (warn) palette.wait else palette.muted)
        val line = buildAnnotatedString {
            withStyle(SpanStyle(color = if (warn) palette.wait else palette.text, fontWeight = FontWeight.Medium)) { append("$title  ") }
            withStyle(SpanStyle(color = palette.muted)) { append(text) }
        }
        Text(line, fontSize = 14.sp, lineHeight = 21.sp)
    }
}

/** 最近一次审阅的逐条问题：写代码的 Agent 的回应；它说不改的由你定；还没处理的交回去。 */
@Composable
fun FindingsSection(task: TaskOverview, review: ReviewOverview) {
    val model = LocalModel.current
    val t = model.t
    val reviewer = review.reviewer?.let { kind -> model.overview?.agents?.firstOrNull { it.kind == kind } } ?: task.reviewer
    // 你说还是要改的那条电脑已经交回去了，不再发。
    val todo = review.findings.filter { it.open && it.fixed == null && it.decision != "must_fix" }
    Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
        HorizontalDivider(color = palette.line)
        Row(Modifier.padding(top = 4.dp), Arrangement.spacedBy(8.dp), Alignment.CenterVertically) {
            AgentMark(reviewer, 16.dp)
            Label(t("mobile.review.by", "agent" to reviewer.name), weight = FontWeight.SemiBold)
            Label(t("review.round", "n" to review.round), size = 14.sp, color = palette.muted)
        }
        review.reason?.let { Label(t("review.reason", "reason" to it), size = 14.sp, color = palette.muted) }
        review.findings.forEach { f ->
            FindingRow(f) { decision -> model.submit(Command.DecideFinding(task.id, f.id, decision)) }
        }
        if (todo.isNotEmpty()) {
            BigButton(t("review.sendItems", "n" to todo.size, "agent" to task.writer.name), enabled = model.pending(task.id).isEmpty()) {
                val lines = todo.map { f -> "${f.id}. [${f.severity}] ${f.location?.let { "$it — " }.orEmpty()}${f.text}" }
                val text = t("review.handoffItems", "agent" to reviewer.name) + "\n\n" + lines.joinToString("\n")
                model.submit(Command.SendMessage(task.id, text))
            }
        }
    }
}

@Composable
private fun FindingRow(f: FindingOverview, decide: (String) -> Unit) {
    val t = LocalModel.current.t
    val severity: Color = when (f.severity) {
        "critical" -> palette.bad
        "style" -> palette.gray
        else -> palette.wait
    }
    val pass = stateFill.pass
    Column(
        Modifier.fillMaxWidth().alpha(if (f.open) 1f else 0.6f).clip(RoundedCornerShape(12.dp)).background(palette.raised).padding(12.dp),
        Arrangement.spacedBy(6.dp),
    ) {
        Row(horizontalArrangement = Arrangement.spacedBy(6.dp), verticalAlignment = Alignment.CenterVertically) {
            Label("${f.id}", size = 13.sp, color = palette.muted)
            val key = when (f.severity) {
                "critical" -> "review.severity.critical"
                "style" -> "review.severity.style"
                else -> "review.severity.suggestion"
            }
            Label(
                t(key), Modifier.clip(RoundedCornerShape(4.dp)).background(severity.copy(alpha = 0.14f)).padding(horizontal = 6.dp, vertical = 1.dp),
                size = 12.sp, weight = FontWeight.Medium, color = severity,
            )
            f.location?.let { Text(it, color = palette.muted, fontSize = 12.sp, fontFamily = FontFamily.Monospace, maxLines = 1) }
        }
        Label(f.text, size = 15.sp)
        f.fixed?.let { fixed ->
            Row(horizontalArrangement = Arrangement.spacedBy(5.dp)) {
                Icon(if (fixed) R.drawable.ic_check else R.drawable.ic_skip, Modifier.padding(top = 3.dp), size = 14.dp, tint = if (fixed) pass else palette.wait)
                val line = buildAnnotatedString {
                    withStyle(SpanStyle(color = if (fixed) pass else palette.wait, fontWeight = FontWeight.Medium)) {
                        append(t(if (fixed) "review.replyFixed" else "review.replyDeclined"))
                    }
                    if (f.note.isNotEmpty()) withStyle(SpanStyle(color = palette.muted)) { append(" · ${f.note}") }
                }
                Text(line, fontSize = 14.sp, lineHeight = 21.sp)
            }
        }
        if (f.decision == "accepted") Label(t("review.accepted"), size = 13.sp, color = palette.muted)
        if (f.decision == "must_fix" && f.fixed == null) Label(t("review.sentBack"), size = 13.sp, color = palette.muted)
        if (f.awaitsYou) {
            Row(horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                BigButton(t("review.accept"), Modifier.weight(1f), primary = false) { decide("accepted") }
                BigButton(t("review.insist"), Modifier.weight(1f), primary = false) { decide("must_fix") }
            }
        }
    }
}
