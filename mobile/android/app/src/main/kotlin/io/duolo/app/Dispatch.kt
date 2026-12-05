package io.duolo.app

import android.provider.Settings
import androidx.compose.animation.core.LinearEasing
import androidx.compose.animation.core.animateFloat
import androidx.compose.animation.core.infiniteRepeatable
import androidx.compose.animation.core.rememberInfiniteTransition
import androidx.compose.animation.core.tween
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.widthIn
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.runtime.remember
import androidx.compose.ui.graphics.PathEffect
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.text.style.TextAlign
import java.util.Calendar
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

// Duolo Bot (docs/mobile.md, docs/mobile-bot.md): the home screen's header, introduction and row of avatars, and plan cards
// (opened from the request history); what waits for you and the + are in BotSheets.kt. A task's review findings are here
// too. The same as iOS's Dispatch.swift.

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

/** The top of the home screen: the menu and Duolo Bot's name. Nothing else; the row of avatars under it says what's going on. */
@Composable
fun BotHomeHeader(menu: () -> Unit) {
    val t = LocalModel.current.t
    Row(Modifier.fillMaxWidth().padding(horizontal = 4.dp, vertical = 2.dp), verticalAlignment = Alignment.CenterVertically) {
        IconButton(R.drawable.ic_three_bars, t("mobile.menu.title"), onClick = menu)
        Label(
            t("bot.name"), Modifier.weight(1f).semantics { heading() }, size = 17.sp, weight = FontWeight.SemiBold, maxLines = 1,
            align = TextAlign.Center,
        )
        Spacer(Modifier.size(48.dp))
    }
}

/**
 * What Duolo Bot says before the first message: a greeting for the time of day, who it is and four lines on what it does.
 * The rest of what it can do is under the + by the input.
 */
@Composable
fun BotIntro(modifier: Modifier = Modifier) {
    val t = LocalModel.current.t
    val greeting = when (Calendar.getInstance().get(Calendar.HOUR_OF_DAY)) {
        in 5..11 -> "bot.greetMorning"
        in 12..17 -> "bot.greetAfternoon"
        else -> "bot.greetEvening"
    }
    Column(modifier.fillMaxWidth().padding(horizontal = 32.dp, vertical = 24.dp)) {
        DuoloMark(60.dp, dot = true)
        Label(t(greeting), Modifier.padding(top = 22.dp), size = 30.sp, weight = FontWeight.SemiBold)
        Label(t("bot.introBody"), Modifier.padding(top = 8.dp), size = 16.sp, color = palette.muted)
        Column(Modifier.padding(top = 28.dp), Arrangement.spacedBy(16.dp)) {
            listOf(
                R.drawable.ic_git_merge to "bot.introSplit", R.drawable.ic_eye to "bot.introFollow", R.drawable.ic_alert to "bot.introAsk",
                R.drawable.ic_plus to "bot.introMore",
            ).forEach { (icon, key) ->
                Row(horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                    Icon(icon, Modifier.padding(top = 2.dp), size = 17.dp, tint = palette.muted)
                    Label(t(key), size = 15.sp, color = if (key == "bot.introMore") palette.muted else palette.text)
                }
            }
        }
    }
}

/** A few things to say, above the input until the first message: one is said straight away, splitting a request fills the input. */
@Composable
fun BotSuggestions(say: (String) -> Unit, prefill: (String) -> Unit) {
    val t = LocalModel.current.t
    Row(Modifier.fillMaxWidth().horizontalScroll(rememberScrollState()).padding(horizontal = 16.dp), Arrangement.spacedBy(8.dp)) {
        listOf<Pair<String, () -> Unit>>(
            t("bot.tryStatus") to { say(t("bot.tryStatus")) },
            t("bot.trySplit") to { prefill(t("bot.trySplitPrefix")) },
            t("bot.tryArchive") to { say(t("bot.tryArchive")) },
        ).forEach { (text, go) ->
            Box(
                Modifier.heightIn(min = 38.dp).clip(CircleShape).border(1.dp, palette.line, CircleShape).clickable(role = Role.Button, onClick = go)
                    .padding(horizontal = 14.dp),
                Alignment.Center,
            ) { Label(text, size = 14.sp, maxLines = 1) }
        }
    }
}

/**
 * Under the home screen's title: the tasks at work, one avatar each (the writer's icon) with a ring that says how it's going,
 * like the badges in the task list (contract `crew`). A tap opens the task, a long press says what it's doing, the last one
 * opens all tasks.
 */
@Composable
fun CrewStrip(open: (Long) -> Unit, all: () -> Unit) {
    val model = LocalModel.current
    val t = model.t
    val crew = model.crew
    if (crew.isEmpty()) return
    Column {
        Row(
            Modifier.fillMaxWidth().horizontalScroll(rememberScrollState()).padding(start = 16.dp, end = 16.dp, top = 6.dp, bottom = 10.dp)
                .semantics { contentDescription = t("mobile.crew.title") },
            Arrangement.spacedBy(14.dp),
        ) {
            crew.forEach { row -> CrewMember(row) { open(row.id) } }
            Column(
                Modifier.widthIn(min = 56.dp).clickable(role = Role.Button, onClick = all), horizontalAlignment = Alignment.CenterHorizontally,
                verticalArrangement = Arrangement.spacedBy(5.dp),
            ) {
                val dim = palette.dim.copy(alpha = 0.6f)
                Box(Modifier.size(52.dp), Alignment.Center) {
                    Canvas(Modifier.matchParentSize()) {
                        val w = 1.dp.toPx()
                        drawCircle(dim, size.minDimension / 2 - w / 2, style = Stroke(w, pathEffect = PathEffect.dashPathEffect(floatArrayOf(3.dp.toPx(), 3.dp.toPx()))))
                    }
                    Icon(R.drawable.ic_chevron_right, size = 16.dp, tint = palette.muted)
                }
                Label(t("mobile.crew.all", "count" to model.rows.size), size = 12.sp, color = palette.muted, maxLines = 1)
            }
        }
        HorizontalDivider(thickness = 0.5.dp, color = palette.line)
    }
}

@Composable
private fun CrewMember(row: TaskRow, open: () -> Unit) {
    val model = LocalModel.current
    val t = model.t
    val style = statusStyle(row.state, t)
    var menu by remember { mutableStateOf(false) }
    val still = LocalContext.current.let { Settings.Global.getFloat(it.contentResolver, Settings.Global.ANIMATOR_DURATION_SCALE, 1f) == 0f }
    val turn = if (style.active && !still) {
        val angle by rememberInfiniteTransition(label = "turn").animateFloat(0f, 360f, infiniteRepeatable(tween(1600, easing = LinearEasing)), "angle")
        angle
    } else {
        0f
    }
    val attention = row.group == TaskRow.Group.Attention
    Box {
        Column(
            Modifier.widthIn(min = 56.dp).combinedClickable(role = Role.Button, onLongClick = { menu = true }, onClick = open)
                .semantics(mergeDescendants = true) { contentDescription = t("mobile.crew.label", "title" to model.title(row.task), "state" to style.label) },
            horizontalAlignment = Alignment.CenterHorizontally,
            verticalArrangement = Arrangement.spacedBy(5.dp),
        ) {
            Box(Modifier.size(56.dp, 52.dp)) {
                Box(Modifier.size(52.dp).align(Alignment.Center), Alignment.Center) {
                    // Spins while it writes or reviews, like the badges in the task list; a full ring in the state's color otherwise.
                    Canvas(Modifier.matchParentSize()) {
                        val w = 2.5.dp.toPx()
                        val r = size.minDimension / 2 - w / 2
                        if (style.active) {
                            drawCircle(style.fill.copy(alpha = 0.25f), r, style = Stroke(w))
                            drawArc(style.fill, turn - 90f, 108f, false, Offset(w / 2, w / 2), Size(r * 2, r * 2), style = Stroke(w, cap = StrokeCap.Round))
                        } else {
                            drawCircle(style.fill, r, style = Stroke(w))
                        }
                    }
                    Box(Modifier.size(42.dp).clip(CircleShape).background(palette.raised), Alignment.Center) { AgentMark(row.task.writer, 22.dp) }
                }
                if (attention) {
                    Box(Modifier.align(Alignment.TopEnd).clip(CircleShape).background(palette.bg).padding(2.dp)) { StatusBadge(style, 18.dp) }
                }
            }
            Label("#${row.id}", size = 12.sp, weight = FontWeight.Medium, color = if (attention) palette.text else palette.muted, maxLines = 1)
        }
        DropdownMenu(menu, { menu = false }) {
            DropdownMenuItem({
                Column {
                    Label(model.title(row.task), weight = FontWeight.Medium, maxLines = 1)
                    Label(row.detail.ifEmpty { style.label }, size = 13.sp, color = palette.muted, maxLines = 2)
                }
            }, {
                menu = false
                open()
            })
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
internal fun riskKey(risk: String) = when (risk) {
    "read" -> "bot.risk.read"
    "reversible" -> "bot.risk.reversible"
    "hard" -> "bot.risk.hard"
    else -> "bot.risk.external"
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
