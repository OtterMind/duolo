package io.duolo.app

import androidx.compose.foundation.Canvas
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
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.shadow
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import io.duolo.app.core.AgentOption
import io.duolo.app.core.Command
import io.duolo.app.core.Excerpt
import io.duolo.app.core.FindingOverview
import io.duolo.app.core.PlanActionOverview
import io.duolo.app.core.PlanAutomationOverview
import io.duolo.app.core.PlanOverview
import io.duolo.app.core.PlanProgress
import io.duolo.app.core.ReviewOverview
import io.duolo.app.core.TaskOverview
import io.duolo.app.core.TaskRow

// Duolo Bot（见 docs/mobile.md）：首页置顶的一行、对话里的引导、方案卡、等你选的卡片和需求记录；
// 任务页的审阅逐条问题也在这里。和 iOS 的 Dispatch.swift 一致。

/** Duolo 的标志（实心圆叠一个圆环，和应用图标同一个），Duolo Bot 的头像。`dot` 时右下角带个绿点，边框是 [ring] 色。 */
@Composable
fun DuoloMark(size: Dp, dot: Boolean = false, ring: Color = palette.bg) {
    Box(Modifier.size(size)) {
        Canvas(Modifier.size(size)) {
            val u = this.size.width / 100f
            val black = Color(0xFF0A0A0A)
            drawRoundRect(black, cornerRadius = CornerRadius(26 * u))
            // 内侧一圈细亮边：深色背景上也看得出方块的边（和应用图标一样，见 mobile/scripts/gen-app-icon.swift）。
            val edge = maxOf(1.dp.toPx(), 2 * u)
            drawRoundRect(
                Color.White.copy(alpha = 0.22f), Offset(edge / 2, edge / 2), Size(this.size.width - edge, this.size.height - edge),
                CornerRadius(26 * u - edge / 2), Stroke(width = edge),
            )
            drawCircle(Color.White, 23.92f * u, Offset(57.59f * u, 50 * u))
            drawCircle(black, 18.4f * u, Offset(57.59f * u, 50 * u))
            drawCircle(Color.White, 23.92f * u, Offset(42.41f * u, 50 * u))
        }
        if (dot) {
            Box(
                Modifier.align(Alignment.BottomEnd).padding(0.dp).size(size * 0.3f).clip(CircleShape).background(ring).padding(size * 0.05f)
                    .clip(CircleShape).background(palette.green),
            )
        }
    }
}

/**
 * 首页底部常驻的输入条：点一下打开和 Duolo Bot 的对话并弹出键盘；点麦克风或按住说话，说完直接发给 bot。
 * 黑白为主：和页面同色的底、淡淡的细边和阴影浮在列表上，麦克风是实心黑圆；贴近屏幕底部。
 * 等你拍板的事在首页顶上那一条，这里不重复。
 */
@Composable
fun BotDock() {
    val model = LocalModel.current
    val t = model.t
    Row(
        Modifier.fillMaxWidth().background(palette.bg).navigationBarsPadding().padding(start = 16.dp, end = 16.dp, top = 8.dp, bottom = 4.dp)
            .shadow(6.dp, RoundedCornerShape(26.dp)).clip(RoundedCornerShape(26.dp)).background(palette.bg)
            .border(1.dp, palette.text.copy(alpha = 0.14f), RoundedCornerShape(26.dp)).padding(end = 2.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Row(
            Modifier.weight(1f).defaultMinSize(minHeight = 52.dp)
                .clickable(role = Role.Button) { model.openBot(AppModel.BotIntent(focus = true)) }
                .semantics(mergeDescendants = true) { contentDescription = t("bot.name") }
                .padding(start = 12.dp),
            Arrangement.spacedBy(10.dp),
            Alignment.CenterVertically,
        ) {
            DuoloMark(28.dp, ring = palette.bg)
            Label(t("bot.dockPlaceholder"), size = 16.sp, color = palette.text, maxLines = 1)
        }
        Box(Modifier.size(48.dp, 52.dp), Alignment.Center) {
            VoiceButton(prominent = true) { text, edit -> model.tellBot(text, edit) }
        }
    }
}

/** 第一次和 bot 说话之前：它是谁、能做什么，和几句点一下就能说的话。 */
@Composable
fun BotWelcome(send: (String) -> Unit, prefill: (String) -> Unit) {
    val t = LocalModel.current.t
    Column(Modifier.fillMaxWidth().padding(top = 8.dp), Arrangement.spacedBy(20.dp)) {
        Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
            DuoloMark(52.dp)
            Label(t("bot.welcomeTitle"), size = 22.sp, weight = FontWeight.SemiBold)
            Label(t("bot.welcomeBody"), size = 15.sp, color = palette.muted)
        }
        Column(verticalArrangement = Arrangement.spacedBy(14.dp)) {
            listOf(
                Triple(R.drawable.ic_git_merge, "bot.canSplit", "bot.canSplitBody"),
                Triple(R.drawable.ic_sync, "bot.canFollow", "bot.canFollowBody"),
                Triple(R.drawable.ic_check, "bot.canAsk", "bot.canAskBody"),
            ).forEach { (icon, title, body) ->
                Row(horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                    Box(Modifier.size(32.dp).clip(RoundedCornerShape(10.dp)).background(palette.greenSoft), Alignment.Center) {
                        Icon(icon, size = 16.dp, tint = palette.greenText)
                    }
                    Column(Modifier.weight(1f)) {
                        Label(t(title), size = 15.sp, weight = FontWeight.SemiBold)
                        Label(t(body), size = 14.sp, color = palette.muted)
                    }
                }
            }
        }
        Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
            Label(t("bot.tryTitle"), size = 13.sp, color = palette.muted, weight = FontWeight.Medium)
            listOf<Pair<String, () -> Unit>>(
                t("bot.trySplit") to { prefill(t("bot.trySplitPrefix")) },
                t("bot.tryStatus") to { send(t("bot.tryStatus")) },
                t("bot.tryArchive") to { send(t("bot.tryArchive")) },
            ).forEach { (text, go) ->
                Row(
                    Modifier.fillMaxWidth().heightIn(min = 48.dp).clip(RoundedCornerShape(14.dp)).border(1.dp, palette.line, RoundedCornerShape(14.dp))
                        .clickable(role = Role.Button, onClick = go).padding(horizontal = 14.dp, vertical = 12.dp),
                    Arrangement.spacedBy(10.dp), Alignment.CenterVertically,
                ) {
                    Label(text, Modifier.weight(1f), size = 15.sp)
                    Icon(R.drawable.ic_chevron_right, size = 14.dp, tint = palette.muted)
                }
            }
        }
    }
}

/**
 * bot 拆出来的方案：等批准时是几个任务、谁写谁审、接口约定和冲突，可以改一改、批准或取消；批准后原地变成进度，
 * 每个建好的任务一行，全部做完了可以直接让 bot 合并或开 PR。
 */
@Composable
fun PlanCard(plan: PlanOverview, open: (Long) -> Unit, revise: () -> Unit, say: (String) -> Unit) {
    val model = LocalModel.current
    val t = model.t
    val proposed = plan.status == "proposed"
    val progress = PlanProgress.of(plan, model.botTasks)
    val approved = plan.status == "approved" && progress.total > 0
    // 点开看需求全文的几项；只有一项时一开始就展开。
    var expanded by rememberSaveable(plan.id) { mutableStateOf(emptySet<Int>()) }
    Column(Modifier.fillMaxWidth().alpha(if (plan.status == "discarded") 0.55f else 1f).clip(RoundedCornerShape(16.dp)).background(palette.raised)) {
        Row(Modifier.padding(start = 14.dp, top = 12.dp, bottom = 12.dp, end = 6.dp), Arrangement.spacedBy(8.dp), Alignment.CenterVertically) {
            Column(Modifier.weight(1f), Arrangement.spacedBy(2.dp)) {
                Label(plan.title, size = 16.sp, weight = FontWeight.SemiBold, maxLines = 2)
                if (plan.direct) {
                    Label(t("plan.direct"), size = 13.sp, color = palette.muted)
                } else if (approved || plan.items.isNotEmpty() || plan.actions.isNotEmpty()) {
                    Label(
                        when {
                            approved -> t("plan.progress", "done" to progress.done, "n" to progress.total)
                            plan.items.isEmpty() -> t("plan.actionCount", "n" to plan.actions.size)
                            else -> t("plan.count", "n" to plan.items.size)
                        },
                        size = 13.sp, color = palette.muted,
                    )
                }
            }
            val (status, soft) = when {
                proposed -> "plan.statusProposed" to true
                plan.status == "discarded" -> "plan.statusDiscarded" to false
                progress.finished -> "plan.statusDone" to true
                else -> "plan.statusApproved" to false
            }
            Label(
                t(status), Modifier.clip(CircleShape).background(if (soft) palette.greenSoft else palette.button).padding(horizontal = 8.dp, vertical = 2.dp),
                size = 12.sp, weight = FontWeight.Medium, color = if (soft) palette.greenText else palette.muted,
            )
            if (proposed) IconButton(R.drawable.ic_x, t("plan.discard"), tint = palette.muted) { model.submit(Command.DiscardPlan(plan.id)) }
        }
        if (approved) {
            progress.rows.forEach { row ->
                HorizontalDivider(color = palette.line)
                Row(
                    Modifier.fillMaxWidth().heightIn(min = 48.dp).clickable(row.task != null, role = Role.Button) { open(row.id) }
                        .padding(horizontal = 14.dp, vertical = 10.dp),
                    Arrangement.spacedBy(10.dp), Alignment.CenterVertically,
                ) {
                    Label("#${row.id}", size = 13.sp, color = palette.muted, weight = FontWeight.Medium)
                    Label(row.title, Modifier.weight(1f), size = 15.sp, weight = FontWeight.Medium, maxLines = 1)
                    val task = row.task
                    if (task != null) {
                        val style = statusStyle(TaskRow(task).state, t)
                        StatusBadge(style, 16.dp)
                        Label(style.label, size = 13.sp, color = style.color, maxLines = 1)
                    } else {
                        Label(t("plan.closed"), size = 13.sp, color = palette.muted)
                    }
                }
            }
        } else {
            plan.items.forEachIndexed { i, item ->
                HorizontalDivider(color = palette.line)
                val open = i in expanded || plan.items.size == 1
                val canOpen = item.prompt != null && plan.items.size > 1
                Row(
                    Modifier.fillMaxWidth().clickable(canOpen, role = Role.Button) { expanded = if (open) expanded - i else expanded + i }
                        .padding(14.dp),
                    Arrangement.spacedBy(10.dp),
                ) {
                    Label("${i + 1}", size = 13.sp, color = palette.muted)
                    Column(Modifier.weight(1f), Arrangement.spacedBy(4.dp)) {
                        Label(item.title, size = 15.sp, weight = FontWeight.SemiBold, maxLines = 2)
                        Row(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalAlignment = Alignment.CenterVertically) {
                            Label(
                                item.task?.let { t("plan.continues", "id" to it) } ?: item.project.orEmpty(),
                                Modifier.clip(RoundedCornerShape(6.dp)).background(palette.bg).padding(horizontal = 6.dp),
                                size = 12.sp, color = palette.muted, weight = FontWeight.Medium, maxLines = 1,
                            )
                            AgentName(item.writer, t("plan.writes", "agent" to item.writer.name))
                            if (item.review) AgentName(item.reviewer, t("plan.reviews", "agent" to item.reviewer.name))
                            else Label(t("plan.noReview"), size = 13.sp, color = palette.muted)
                        }
                        if (item.files.isNotEmpty()) {
                            Text(
                                item.files.joinToString(" · "), color = palette.muted, fontSize = 12.sp, fontFamily = FontFamily.Monospace,
                                maxLines = if (open) Int.MAX_VALUE else 1,
                            )
                        }
                        // 交给写代码的 Agent 的需求和不审阅的理由：批准前看清楚要做什么。
                        val prompt = item.prompt
                        if (open && prompt != null) {
                            Label(
                                prompt, Modifier.padding(top = 4.dp).fillMaxWidth().clip(RoundedCornerShape(8.dp)).background(palette.bg)
                                    .padding(horizontal = 10.dp, vertical = 8.dp),
                                size = 14.sp,
                            )
                            item.reviewNote?.takeIf { it.isNotEmpty() }?.let { Label(it, size = 13.sp, color = palette.muted) }
                        }
                    }
                    if (canOpen) Icon(if (open) R.drawable.ic_chevron_down else R.drawable.ic_chevron_right, size = 14.dp, tint = palette.muted)
                }
            }
        }
        plan.automations.forEach {
            HorizontalDivider(color = palette.line)
            PlanAutomationRow(it)
        }
        plan.actions.forEach {
            HorizontalDivider(color = palette.line)
            PlanActionRow(it, open)
        }
        plan.agreement?.let { PlanNote(R.drawable.ic_link, t("plan.agreement"), it, warn = false) }
        plan.conflicts.forEach { PlanNote(R.drawable.ic_git_merge, t("plan.conflict"), it, warn = true) }
        if (proposed) {
            HorizontalDivider(color = palette.line)
            Row(Modifier.padding(14.dp), Arrangement.spacedBy(10.dp)) {
                BigButton(t("plan.revise"), Modifier.weight(1f), primary = false, onClick = revise)
                BigButton(t("plan.approve"), Modifier.weight(2f)) { model.submit(Command.ApprovePlan(plan.id)) }
            }
        }
        val left = progress.rows.filter { it.task != null }.joinToString(" ") { "#${it.id}" }
        if (progress.finished && left.isNotEmpty()) {
            HorizontalDivider(color = palette.line)
            Row(Modifier.padding(14.dp), Arrangement.spacedBy(10.dp)) {
                BigButton(t("plan.openPr"), Modifier.weight(1f), primary = false) { say(t("plan.askPr", "tasks" to left)) }
                BigButton(t("plan.merge"), Modifier.weight(1f)) { say(t("plan.askMerge", "tasks" to left)) }
            }
        }
    }
}

/** 方案里的一个定时任务：新建的写清楚在哪里做、接下来几次的时间和每次的需求，批准前看得出时间表写得对不对。 */
@Composable
private fun PlanAutomationRow(a: PlanAutomationOverview) {
    val t = LocalModel.current.t
    Row(Modifier.fillMaxWidth().padding(14.dp).semantics(mergeDescendants = true) {}, Arrangement.spacedBy(10.dp)) {
        Icon(if (a.remove) R.drawable.ic_x else R.drawable.ic_clock, Modifier.padding(top = 2.dp), size = 14.dp, tint = palette.muted)
        Column(Modifier.weight(1f), Arrangement.spacedBy(4.dp)) {
            Label("${t(if (a.remove) "plan.automationRemove" else "plan.automationAdd")} · ${a.name}", size = 15.sp, weight = FontWeight.SemiBold, maxLines = 2)
            Row(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalAlignment = Alignment.CenterVertically) {
                Label(
                    a.task?.let { t("plan.continues", "id" to it) } ?: a.project ?: t("automation.noProject"),
                    Modifier.clip(RoundedCornerShape(6.dp)).background(palette.bg).padding(horizontal = 6.dp),
                    size = 12.sp, color = palette.muted, weight = FontWeight.Medium, maxLines = 1,
                )
                Text(a.cron, color = palette.muted, fontSize = 12.sp, fontFamily = FontFamily.Monospace, maxLines = 1)
            }
            if (!a.remove && a.nextRuns.isNotEmpty()) {
                Label(t("automation.next", "when" to a.nextRuns.joinToString(" · ") { Times.at(t, it) }), size = 13.sp)
            }
            a.prompt?.takeIf { it.isNotEmpty() }?.let {
                Label(
                    it, Modifier.padding(top = 4.dp).fillMaxWidth().clip(RoundedCornerShape(8.dp)).background(palette.bg)
                        .padding(horizontal = 10.dp, vertical = 8.dp),
                    size = 14.sp,
                )
            }
        }
    }
}

/**
  * One action in a plan (clean, archive…): the title and detail the desktop wrote, its risk level, Duolo Bot's reason, and the outcome once run.
  * Phones approve a whole plan; items can't be unticked.
 */
@Composable
private fun PlanActionRow(a: PlanActionOverview, open: (Long) -> Unit) {
    val t = LocalModel.current.t
    val risky = a.risk == "hard" || a.risk == "external"
    val (icon, tint) = when (a.status) {
        "done" -> R.drawable.ic_check to palette.greenText
        "failed" -> R.drawable.ic_x to palette.bad
        "skipped" -> R.drawable.ic_skip to palette.muted
        else -> R.drawable.ic_gear to palette.muted
    }
    Row(
        Modifier.fillMaxWidth().alpha(if (a.status == "skipped") 0.5f else 1f).padding(14.dp),
        Arrangement.spacedBy(10.dp),
    ) {
        Icon(icon, Modifier.padding(top = 2.dp), size = 14.dp, tint = tint)
        Column(Modifier.weight(1f), Arrangement.spacedBy(4.dp)) {
            Label(a.title, size = 15.sp, weight = FontWeight.SemiBold, maxLines = 2)
            Row(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalAlignment = Alignment.CenterVertically) {
                a.risk?.let { risk ->
                    Label(
                        t(riskKey(risk)),
                        Modifier.clip(RoundedCornerShape(6.dp)).background(palette.bg).padding(horizontal = 6.dp),
                        size = 12.sp, color = if (risky) palette.wait else palette.muted, weight = FontWeight.Medium, maxLines = 1,
                    )
                }
                if (a.detail.isNotEmpty()) Label(a.detail, size = 13.sp, color = palette.muted, maxLines = 1)
            }
            a.reason?.takeIf { it.isNotEmpty() }?.let { Label(it, size = 13.sp, color = palette.muted) }
            when {
                a.status == "skipped" -> Label(t("plan.skipped"), size = 13.sp, color = palette.muted)
                a.note.isNotEmpty() -> Label(a.note, size = 13.sp, color = if (a.status == "failed") palette.bad else palette.text)
            }
        }
        a.task?.let { task ->
            Label("#$task", Modifier.clickable(role = Role.Button) { open(task) }, size = 13.sp, color = palette.greenText, weight = FontWeight.Medium)
        }
    }
}

/** The risk level's name, as on the desktop. */
private fun riskKey(risk: String) = when (risk) {
    "read" -> "bot.risk.read"
    "reversible" -> "bot.risk.reversible"
    "hard" -> "bot.risk.hard"
    else -> "bot.risk.external"
}

/** 等批准的方案下面几句常用的改法，点了就发给 bot。 */
@Composable
fun PlanQuick(plan: PlanOverview, say: (String) -> Unit) {
    val t = LocalModel.current.t
    Row(Modifier.horizontalScroll(rememberScrollState()), Arrangement.spacedBy(8.dp)) {
        listOf(t("plan.quickNoReview"), t("plan.quickOneTask")).forEach { q ->
            Label(
                q,
                Modifier.heightIn(min = 36.dp).clip(RoundedCornerShape(18.dp)).border(1.dp, palette.line, RoundedCornerShape(18.dp))
                    .clickable(role = Role.Button) { say(t("plan.revisePrefix", "plan" to plan.id) + " " + q) }
                    .padding(horizontal = 14.dp, vertical = 8.dp),
                size = 14.sp, maxLines = 1,
            )
        }
    }
}

/** 方案派出去的任务在等你选：问题、说明和选项直接在对话里，点了就回答。 */
@Composable
fun BotWaitingCard(task: TaskOverview, open: (Long) -> Unit) {
    val model = LocalModel.current
    val t = model.t
    val prompt = task.prompt ?: return
    Column(
        Modifier.fillMaxWidth().clip(RoundedCornerShape(16.dp)).border(1.5.dp, palette.line, RoundedCornerShape(16.dp)).padding(14.dp),
        Arrangement.spacedBy(8.dp),
    ) {
        Row(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalAlignment = Alignment.CenterVertically) {
            StatusBadge(statusStyle(TaskRow.State.NeedsYou, t), 20.dp)
            Label(t("bot.waiting", "id" to task.id), Modifier.weight(1f), size = 15.sp, weight = FontWeight.SemiBold, maxLines = 1)
            Label(
                t("bot.openTask"), Modifier.heightIn(min = 44.dp).clickable(role = Role.Button) { open(task.id) }.padding(start = 8.dp, top = 12.dp),
                size = 14.sp, weight = FontWeight.Medium, color = palette.greenText,
            )
        }
        if (prompt.question.isNotEmpty()) Label(prompt.question, size = 15.sp)
        if (prompt.detail.isNotEmpty()) {
            Text(
                prompt.detail, Modifier.fillMaxWidth().clip(RoundedCornerShape(8.dp)).background(palette.raised).padding(horizontal = 10.dp, vertical = 8.dp),
                color = palette.text, fontSize = 13.sp, fontFamily = FontFamily.Monospace, maxLines = 6,
            )
        }
        Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
            prompt.options.forEachIndexed { i, option ->
                BigButton(option, primary = i == 0) { model.submit(Command.Answer(task.id, i, prompt.seq)) }
            }
        }
    }
}

/** 需求记录：每份方案一行，分进行中、已完成；点一条跳到对话里那张卡。 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun BotHistorySheet(jump: (Long) -> Unit, close: () -> Unit) {
    val model = LocalModel.current
    val t = model.t
    val rows = model.botPlans.reversed().map { it to PlanProgress.of(it, model.botTasks) }
    ModalBottomSheet(close, containerColor = palette.bg, contentColor = palette.text) {
        Column(Modifier.navigationBarsPadding().padding(bottom = 16.dp)) {
            Row(Modifier.padding(horizontal = 20.dp, vertical = 4.dp), verticalAlignment = Alignment.CenterVertically) {
                Label(t("bot.history"), Modifier.weight(1f), size = 18.sp, weight = FontWeight.SemiBold)
                Label(t("bot.historyHint"), size = 13.sp, color = palette.muted)
            }
            if (rows.isEmpty()) Label(t("bot.historyEmpty"), Modifier.padding(20.dp), color = palette.muted)
            listOf(PlanProgress.Group.Active to "bot.historyActive", PlanProgress.Group.Done to "bot.historyDone").forEach { (group, key) ->
                val list = rows.filter { it.second.group == group }
                if (list.isEmpty()) return@forEach
                Label("${t(key)} · ${list.size}", Modifier.padding(start = 20.dp, top = 12.dp, bottom = 4.dp), size = 13.sp, color = palette.muted, weight = FontWeight.Medium)
                list.forEach { (plan, progress) ->
                    Row(
                        Modifier.fillMaxWidth().heightIn(min = 60.dp).clickable(role = Role.Button) { jump(plan.id) }.padding(horizontal = 20.dp, vertical = 10.dp),
                        Arrangement.spacedBy(12.dp), Alignment.CenterVertically,
                    ) {
                        PlanMark(plan, progress)
                        Column(Modifier.weight(1f)) {
                            Label(plan.title, size = 15.sp, weight = FontWeight.SemiBold, maxLines = 1)
                            val meta = when {
                                plan.status == "proposed" -> t("plan.statusProposed")
                                plan.status == "discarded" -> t("plan.statusDiscarded")
                                progress.finished -> t("plan.statusDone")
                                else -> t("plan.progress", "done" to progress.done, "n" to progress.total)
                            }
                            Label(meta, size = 13.sp, color = palette.muted, maxLines = 1)
                        }
                    }
                }
            }
        }
    }
}

/** 需求记录每行前面的状态：等批准是绿点，进行中转圈，做完打勾，取消是叉。 */
@Composable
private fun PlanMark(plan: PlanOverview, progress: PlanProgress) {
    val t = LocalModel.current.t
    when {
        plan.status == "proposed" -> Box(Modifier.size(22.dp).clip(CircleShape).background(palette.greenSoft), Alignment.Center) {
            Box(Modifier.size(8.dp).clip(CircleShape).background(palette.green))
        }
        plan.status == "discarded" -> Box(Modifier.size(22.dp).clip(CircleShape).background(palette.button), Alignment.Center) {
            Icon(R.drawable.ic_x, size = 12.dp, tint = palette.muted)
        }
        progress.finished -> StatusBadge(statusStyle(TaskRow.State.Passed, t), 22.dp)
        else -> StatusBadge(statusStyle(TaskRow.State.Writing, t), 22.dp)
    }
}

@Composable
private fun AgentName(agent: AgentOption, label: String) = Row(horizontalArrangement = Arrangement.spacedBy(4.dp), verticalAlignment = Alignment.CenterVertically) {
    AgentMark(agent, 12.dp)
    Label(label, size = 13.sp, maxLines = 1)
}

/** 接口约定、冲突：一行带过，点开看全文。 */
@Composable
private fun PlanNote(icon: Int, title: String, text: String, warn: Boolean) {
    var open by rememberSaveable(text) { mutableStateOf(false) }
    HorizontalDivider(color = palette.line)
    Row(
        Modifier.fillMaxWidth().heightIn(min = 44.dp).clickable(role = Role.Button) { open = !open }.padding(horizontal = 14.dp, vertical = 12.dp)
            .semantics { contentDescription = "$title $text" },
        Arrangement.spacedBy(8.dp),
    ) {
        Icon(icon, Modifier.padding(top = 3.dp), size = 14.dp, tint = if (warn) palette.wait else palette.muted)
        val line = buildAnnotatedString {
            withStyle(SpanStyle(color = if (warn) palette.wait else palette.text, fontWeight = FontWeight.Medium)) { append("$title  ") }
            withStyle(SpanStyle(color = palette.muted)) { append(text) }
        }
        Text(
            line, Modifier.weight(1f), fontSize = 14.sp, lineHeight = 21.sp, maxLines = if (open) Int.MAX_VALUE else 1,
            overflow = androidx.compose.ui.text.style.TextOverflow.Ellipsis,
        )
        Icon(if (open) R.drawable.ic_chevron_down else R.drawable.ic_chevron_right, Modifier.padding(top = 3.dp), size = 14.dp, tint = palette.muted)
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
        if (todo.isNotEmpty() && model.overview?.reviewsDisabled != true) {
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
        if (f.awaitsYou && LocalModel.current.overview?.reviewsDisabled != true) {
            Row(horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                BigButton(t("review.accept"), Modifier.weight(1f), primary = false) { decide("accepted") }
                BigButton(t("review.insist"), Modifier.weight(1f), primary = false) { decide("must_fix") }
            }
        }
    }
}
