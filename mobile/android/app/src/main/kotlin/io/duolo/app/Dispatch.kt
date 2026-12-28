package io.duolo.app

import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.isImeVisible
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.platform.LocalSoftwareKeyboardController
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.text.style.TextAlign
import java.util.Calendar
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import io.duolo.app.core.Feature
import androidx.compose.foundation.selection.toggleable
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
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.MutableState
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
import io.duolo.app.core.BotGreeting
import io.duolo.app.core.CrewSummary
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
import io.duolo.app.core.agentsFor
import io.duolo.app.core.defaultPicks
import io.duolo.app.core.shortcuts

// Duolo Bot (docs/mobile.md, docs/mobile-bot.md): the home screen's header, introduction and tasks at work, and plan cards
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

/** The Duolo mark in one color, without its square: the solid circle over the ring. The icon of Duolo Bot's tab. */
@Composable
fun DuoloGlyph(size: Dp, color: Color) {
    Canvas(Modifier.size(size)) {
        // The mark's proportions ([DuoloMark]), scaled so its width fills the size.
        val u = this.size.width / 63.02f
        val y = this.size.height / 2
        drawCircle(color, 21.16f * u, Offset(39.1f * u, y), style = Stroke(width = 5.52f * u))
        drawCircle(color, 23.92f * u, Offset(23.92f * u, y))
    }
}

/**
 * The top of the home screen: Duolo Bot's name with a line about the tasks at work under it ([crew] opens them), and, once
 * something has been said, starting a new conversation ([newConversation], null while it's still empty). While the keyboard
 * is up, back on the left puts it away (the tab bar is away meanwhile).
 */
@OptIn(ExperimentalLayoutApi::class)
@Composable
fun BotHomeHeader(newConversation: (() -> Unit)? = null, crew: (() -> Unit)? = null) {
    val model = LocalModel.current
    val t = model.t
    val summary = TaskRow.crewSummary(model.crew)
    val focusManager = LocalFocusManager.current
    val keyboard = LocalSoftwareKeyboardController.current
    Column {
        Row(Modifier.fillMaxWidth().padding(horizontal = 4.dp, vertical = 2.dp), verticalAlignment = Alignment.CenterVertically) {
            // Keeps the name in the middle across from the pencil.
            if (WindowInsets.isImeVisible) {
                IconButton(R.drawable.ic_chevron_left, t("mobile.hideKeyboard")) {
                    focusManager.clearFocus()
                    keyboard?.hide()
                }
            } else {
                Spacer(Modifier.size(48.dp))
            }
            Column(
                Modifier.weight(1f).defaultMinSize(minHeight = 48.dp)
                    .then(if (crew != null && summary != null) Modifier.clickable(role = Role.Button, onClick = crew) else Modifier)
                    .semantics(mergeDescendants = true) { heading() },
                horizontalAlignment = Alignment.CenterHorizontally, verticalArrangement = Arrangement.Center,
            ) {
                Label(t("bot.name"), size = 17.sp, weight = FontWeight.SemiBold, maxLines = 1)
                if (crew != null && summary != null) {
                    Row(horizontalArrangement = Arrangement.spacedBy(5.dp), verticalAlignment = Alignment.CenterVertically) {
                        Box(Modifier.size(10.dp), Alignment.Center) {
                            when (summary.kind) {
                                CrewSummary.Kind.Active -> StatusRing(palette.write, 1.6.dp, Modifier.matchParentSize())
                                CrewSummary.Kind.Attention -> Box(Modifier.size(7.dp).clip(CircleShape).background(palette.wait))
                                CrewSummary.Kind.Done -> Box(Modifier.size(7.dp).clip(CircleShape).background(palette.gray))
                            }
                        }
                        val key = when (summary.kind) {
                            CrewSummary.Kind.Active -> "mobile.crew.active"
                            CrewSummary.Kind.Attention -> "mobile.crew.attention"
                            CrewSummary.Kind.Done -> "mobile.crew.done"
                        }
                        Label(t(key, "count" to summary.count), size = 12.sp, color = palette.muted, maxLines = 1)
                        Icon(R.drawable.ic_chevron_down, size = 10.dp, tint = palette.muted)
                    }
                }
            }
            if (newConversation != null) IconButton(R.drawable.ic_pencil, t("bot.newConversation"), onClick = newConversation) else Spacer(Modifier.size(48.dp))
        }
        HorizontalDivider(thickness = 0.5.dp, color = palette.line)
    }
}

/**
 * What Duolo Bot says before the first message: a greeting for the time of day, who it is, and that what it can do is
 * under the apps button by the input. Kept short; the shortcuts above the input show the rest.
 */
@Composable
fun BotIntro(modifier: Modifier = Modifier) {
    val t = LocalModel.current.t
    val greeting = BotGreeting.key(Calendar.getInstance().get(Calendar.HOUR_OF_DAY))
    Column(modifier.fillMaxWidth().padding(horizontal = 32.dp, vertical = 24.dp)) {
        DuoloMark(60.dp, dot = true)
        Label(t(greeting), Modifier.padding(top = 22.dp), size = 30.sp, weight = FontWeight.SemiBold)
        Label(t("bot.introBody"), Modifier.padding(top = 8.dp), size = 16.sp, color = palette.muted)
        Row(Modifier.padding(top = 20.dp), Arrangement.spacedBy(12.dp)) {
            Icon(R.drawable.ic_apps, Modifier.padding(top = 2.dp), size = 17.dp, tint = palette.muted)
            Text(appsText(t("bot.introMore", "icon" to APPS_MARK)), color = palette.muted, fontSize = 15.sp, lineHeight = 22.5.sp, inlineContent = appsInline(palette.muted))
        }
    }
}

/**
 * Above the input until the first message: the shortcuts the computer sends (`botHome.quick`, translated there, plugins can
 * add some). One that's complete is said straight away, one that needs more fills the input.
 */
@Composable
fun BotSuggestions(say: (String) -> Unit, prefill: (String) -> Unit) {
    val shortcuts = LocalModel.current.overview?.botHome?.shortcuts.orEmpty()
    if (shortcuts.isEmpty()) return
    Row(Modifier.fillMaxWidth().horizontalScroll(rememberScrollState()).padding(horizontal = 16.dp), Arrangement.spacedBy(8.dp)) {
        shortcuts.forEach { entry ->
            Box(
                Modifier.heightIn(min = 38.dp).clip(CircleShape).border(1.dp, palette.line, CircleShape)
                    .clickable(role = Role.Button) { if (entry.send) say(entry.say) else prefill(entry.say) }.padding(horizontal = 14.dp),
                Alignment.Center,
            ) { Label(entry.title, size = 14.sp, maxLines = 1) }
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
    val progress = PlanProgress.of(plan, model.botTasks, model.historyStates)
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
                    // A task the plan history gave only the state of shows that state.
                    val state = row.task?.let { TaskRow(it).state } ?: row.state.takeIf { it != "closed" }?.let { TaskRow.State.of(it, row.issues) }
                    if (state != null) {
                        val style = statusStyle(state, t)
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
        val left = progress.rows.filter { it.state != "closed" }.joinToString(" ") { "#${it.id}" }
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

/** Which findings of a review go back to be fixed, and by whom, while its page is open. */
class FindingPicks(private val review: ReviewOverview, private val ticked: MutableState<List<Int>?>, private val fixer: MutableState<String?>) {
    /** Those ticked by hand, else the defaults ([ReviewOverview.defaultPicks]). */
    var ids: Set<Int>
        get() = ticked.value?.toSet() ?: review.defaultPicks
        set(ids) { ticked.value = ids.toList() }

    /** Who fixes them, when not the writer. */
    var fixerKind: String? by fixer
}

/** The picks made in this round: a new round starts over. */
@Composable
fun rememberFindingPicks(task: Long, review: ReviewOverview): FindingPicks {
    val ticked = rememberSaveable(task, review.round) { mutableStateOf<List<Int>?>(null) }
    val fixer = rememberSaveable(task, review.round) { mutableStateOf<String?>(null) }
    return FindingPicks(review, ticked, fixer)
}

/** Who did this review: the agent as the computer lists it, else the task's reviewer. */
private fun AppModel.reviewer(review: ReviewOverview, task: TaskOverview): AgentOption =
    review.reviewer?.let { kind -> overview?.agents?.firstOrNull { it.kind == kind } } ?: task.reviewer

/** The latest review's findings: those the writer declined are yours to decide, first; then those that can go back to be
 *  fixed, P0 ticked by default ([SendFindingsBar] sends them); what is settled is folded away. */
@Composable
fun FindingsSection(task: TaskOverview, review: ReviewOverview, picks: FindingPicks) {
    val model = LocalModel.current
    val t = model.t
    val reviewer = model.reviewer(review, task)
    val waiting = review.findings.filter { it.awaitsYou }
    val fixing = review.findings.filter { it.open && it.fixed == null }
    val handled = review.findings.filter { !it.open }
    val todo = fixing.filter { it.toSend }
    val extra = todo.filter { it.severity == "style" }
    val main = fixing - extra.toSet()
    val all = todo.all { it.id in picks.ids }
    // P2 is optional: folded away until opened, unless one of them goes back by default. Select all opens it, so none is
    // ticked unseen.
    var optionalOpen by rememberSaveable(task.id, review.round) { mutableStateOf<Boolean?>(null) }
    val showsExtra = optionalOpen ?: extra.any { it.id in review.defaultPicks }
    // Nothing else to look at: what became of the findings is the result.
    var handledOpen by rememberSaveable(task.id, review.round) { mutableStateOf<Boolean?>(null) }
    val showsHandled = handledOpen ?: (waiting.isEmpty() && fixing.isEmpty())
    val canSend = model.overview?.reviewsDisabled != true
    // Ticks everything that can go back, or unticks it all.
    val selectAll = @Composable {
        if (canSend && todo.size > 1) {
            Box(
                Modifier.clickable(role = Role.Button) {
                    picks.ids = if (all) emptySet() else todo.map { it.id }.toSet()
                    if (!all) optionalOpen = true
                }.defaultMinSize(minHeight = 48.dp).padding(start = 16.dp),
                Alignment.Center,
            ) {
                Label(t(if (all) "review.deselectAll" else "review.selectAll"), size = 14.sp, weight = FontWeight.Medium, maxLines = 1)
            }
        }
    }
    Column {
        Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
            // Who reviewed, which round and when: one quiet line above the conclusion.
            Row(horizontalArrangement = Arrangement.spacedBy(7.dp), verticalAlignment = Alignment.CenterVertically) {
                AgentMark(reviewer, 14.dp)
                Label(
                    listOf(reviewer.name, t("review.round", "n" to review.round), Times.ago(t, review.finishedAt)).joinToString(" · "),
                    size = 13.sp, color = palette.muted,
                )
            }
            if (review.verdict == "pass" && review.staleBase == null) {
                Row(horizontalArrangement = Arrangement.spacedBy(6.dp), verticalAlignment = Alignment.CenterVertically) {
                    Icon(R.drawable.ic_check, size = 16.dp, tint = stateFill.pass)
                    Label(t("review.metaPass"), size = 15.sp, weight = FontWeight.Medium)
                }
            }
            if (review.summary.isNotEmpty()) Label(review.summary, size = 15.sp)
            review.reason?.let { Label(t("review.reason", "reason" to it), size = 13.sp, color = palette.muted) }
            review.focus?.let { Label(t("review.focus", "focus" to it), size = 13.sp, color = palette.muted) }
            if (review.verdict == "rework") Label(t("review.rework", "agent" to reviewer.name), size = 13.sp, color = palette.wait)
        }
        if (waiting.isNotEmpty()) {
            GroupHead(t("review.toDecide"), waiting.size, palette.wait)
            waiting.forEach { f -> FindingRow(f, writer = task.writer.name) { decision -> model.decideFinding(task, review, f, decision) } }
        }
        if (main.isNotEmpty()) {
            GroupHead(t("review.toFix"), main.size, palette.muted, selectAll)
            main.forEach { PickRow(it, picks, canSend) }
        }
        if (extra.isNotEmpty()) {
            Row(Modifier.fillMaxWidth(), Arrangement.SpaceBetween, Alignment.CenterVertically) {
                Fold(t("review.optionalItems", "n" to extra.size), showsExtra) { optionalOpen = !showsExtra }
                if (main.isEmpty()) selectAll()
            }
            if (showsExtra) extra.forEach { PickRow(it, picks, canSend) }
        }
        if (handled.isNotEmpty()) {
            Fold(t("review.handled", "n" to handled.size), showsHandled) { handledOpen = !showsHandled }
            if (showsHandled) handled.forEach { FindingRow(it, decide = null) }
        }
        if (review.earlier.isNotEmpty() && model.availability(Feature.REVIEW_ROUNDS, task).isAvailable) EarlierRounds(task, review.earlier)
    }
}

@Composable
private fun GroupHead(title: String, count: Int, color: Color, trailing: @Composable () -> Unit = {}) =
    Row(Modifier.fillMaxWidth().padding(top = 6.dp).heightIn(min = 48.dp), Arrangement.spacedBy(6.dp), Alignment.CenterVertically) {
        Label(title, Modifier.semantics { heading() }, size = 13.sp, weight = FontWeight.SemiBold, color = color)
        Label("$count", size = 13.sp, color = palette.muted)
        Spacer(Modifier.weight(1f))
        trailing()
    }

/** A quiet line that opens what is folded away below it. */
@Composable
fun Fold(title: String, open: Boolean, toggle: () -> Unit) = Row(
    Modifier.clickable(role = Role.Button, onClick = toggle).defaultMinSize(minHeight = 48.dp),
    Arrangement.spacedBy(6.dp),
    Alignment.CenterVertically,
) {
    Label(title, size = 13.sp, color = palette.muted)
    Icon(if (open) R.drawable.ic_chevron_down else R.drawable.ic_chevron_right, size = 12.dp, tint = palette.muted)
}

/** One still to be fixed, with its tick when it can go with the others: a thin ring, and once ticked just the tick. */
@Composable
private fun PickRow(f: FindingOverview, picks: FindingPicks, canSend: Boolean) {
    if (!canSend || !f.toSend) return FindingRow(f, decide = null)
    val on = f.id in picks.ids
    // The whole row ticks it: the ring alone would be hard to hit.
    Row(
        Modifier.toggleable(on, role = Role.Checkbox) { picks.ids = if (it) picks.ids + f.id else picks.ids - f.id },
        Arrangement.spacedBy(12.dp),
    ) {
        Icon(
            if (on) R.drawable.ic_check else R.drawable.ic_circle, Modifier.padding(top = 10.dp), size = 20.dp,
            tint = if (on) palette.text else palette.dim,
        )
        FindingRow(f, Modifier.weight(1f), decide = null)
    }
}

/** Sends the ticked findings to be fixed, by the writer or by another agent that takes the task over. Stays at the bottom
 *  of the page; nothing when there is none to send. */
@Composable
fun SendFindingsBar(task: TaskOverview, review: ReviewOverview, picks: FindingPicks, modifier: Modifier = Modifier) {
    val model = LocalModel.current
    val t = model.t
    // One you wanted fixed anyway was already handed back by the computer: not sent again.
    val todo = review.findings.filter { it.toSend }
    if (todo.isEmpty() || model.overview?.reviewsDisabled == true) return
    val picked = todo.filter { it.id in picks.ids }
    val agents = model.overview?.agentsFor(task) ?: listOf(task.writer)
    val fixer = picks.fixerKind?.let { kind -> agents.firstOrNull { it.kind == kind } } ?: task.writer
    Column(modifier.padding(horizontal = 20.dp, vertical = 10.dp), Arrangement.spacedBy(8.dp)) {
        if (fixer.kind != task.writer.kind) Label(t("review.fixerNote", "agent" to task.writer.name), size = 13.sp, color = palette.muted)
        Row(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalAlignment = Alignment.CenterVertically) {
            BigButton(
                t("review.sendItems", "n" to picked.size, "agent" to fixer.name), Modifier.weight(1f),
                enabled = picked.isNotEmpty() && model.pending(task.id).isEmpty(),
            ) {
                // Always named: with none, the computer sends only the P0 ones.
                model.sendFindings(task, review, picked.map { it.id }, fixer.kind.takeIf { it != task.writer.kind })
            }
            if (model.availability(Feature.SEND_FINDINGS_TO, task).isAvailable) FixerMenu(agents, fixer) { picks.fixerKind = it.kind }
        }
    }
}

/** Who fixes the ticked findings: the writer, or another agent that takes the task over. */
@Composable
private fun FixerMenu(agents: List<AgentOption>, current: AgentOption, choose: (AgentOption) -> Unit) = Box {
    val t = LocalModel.current.t
    var open by rememberSaveable { mutableStateOf(false) }
    Box(
        Modifier.size(50.dp).clip(RoundedCornerShape(25.dp)).background(palette.button).clickable(role = Role.Button) { open = true }
            .semantics { contentDescription = t("review.fixerTitle") },
        Alignment.Center,
    ) {
        Icon(R.drawable.ic_chevron_down, size = 14.dp, tint = palette.text)
    }
    DropdownMenu(open, { open = false }, containerColor = palette.bg) {
        Label(t("review.fixerTitle"), Modifier.padding(horizontal = 16.dp, vertical = 8.dp), size = 13.sp, color = palette.muted)
        agents.forEach { agent ->
            DropdownMenuItem(
                { Label(agent.name, maxLines = 1) },
                {
                    open = false
                    choose(agent)
                },
                leadingIcon = { AgentMark(agent, 16.dp) },
                trailingIcon = { if (agent.kind == current.kind) Icon(R.drawable.ic_check, size = 14.dp, tint = palette.text) },
            )
        }
    }
}

/** [writer]: who declined it, where that is for you to decide on. [decide]: your decision on it; null where it can't be
 *  decided any more (an earlier round). */
@Composable
fun FindingRow(f: FindingOverview, modifier: Modifier = Modifier, writer: String? = null, decide: ((String) -> Unit)?) {
    val t = LocalModel.current.t
    val level = when (f.severity) {
        "critical" -> "P0" to "review.severity.critical"
        "style" -> "P2" to "review.severity.style"
        else -> "P1" to "review.severity.suggestion"
    }
    Column(modifier.fillMaxWidth().padding(vertical = 9.dp), Arrangement.spacedBy(4.dp)) {
        Label(f.text, size = 15.sp, color = if (f.open) palette.text else palette.muted)
        Row(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalAlignment = Alignment.CenterVertically) {
            Label(
                level.first, Modifier.semantics { contentDescription = t(level.second) }, size = 12.sp,
                color = if (f.severity == "critical") palette.bad else palette.muted,
            )
            f.location?.let {
                Text(
                    // Cut at the start: the file and line say the most, and the folders tell two files of one name apart.
                    it, Modifier.weight(1f, fill = false), color = palette.muted, fontSize = 12.sp, fontFamily = FontFamily.Monospace,
                    maxLines = 1, overflow = androidx.compose.ui.text.style.TextOverflow.StartEllipsis,
                )
            }
            Label("#${f.id}", size = 12.sp, color = palette.muted)
        }
        f.fixed?.let { fixed ->
            FindingNote(
                if (writer != null && !fixed && f.note.isNotEmpty()) t("review.declined", "agent" to writer, "note" to f.note)
                else listOf(t(if (fixed) "review.replyFixed" else "review.replyDeclined"), f.note).filter { it.isNotEmpty() }.joinToString(" · "),
            )
        }
        if (f.decision == "accepted") FindingNote(t("review.accepted"))
        if ((f.decision == "must_fix" || f.sent) && f.fixed == null) FindingNote(t("review.sentBack"))
        else if (f.queued && f.fixed == null) FindingNote(t("review.queued"))
        if (f.awaitsYou && decide != null && LocalModel.current.overview?.reviewsDisabled != true) {
            Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                AnswerButton(t("review.accept")) { decide("accepted") }
                AnswerButton(t("review.insist")) { decide("must_fix") }
            }
        }
    }
}

@Composable
private fun FindingNote(text: String) = Label(text, size = 14.sp, color = palette.muted)

/** A small button, as easy to hit as a big one. */
@Composable
private fun AnswerButton(text: String, onClick: () -> Unit) = Box(
    Modifier.clip(RoundedCornerShape(24.dp)).clickable(role = Role.Button, onClick = onClick).defaultMinSize(minHeight = 48.dp).padding(vertical = 6.dp),
    Alignment.Center,
) {
    Box(
        Modifier.defaultMinSize(minHeight = 36.dp).clip(RoundedCornerShape(18.dp)).background(palette.button).padding(horizontal = 16.dp, vertical = 7.dp),
        Alignment.Center,
    ) { Label(text, size = 14.sp, weight = FontWeight.Medium) }
}
