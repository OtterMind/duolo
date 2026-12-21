package io.duolo.app

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.SwipeToDismissBox
import androidx.compose.material3.SwipeToDismissBoxValue
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.material3.rememberSwipeToDismissBoxState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import kotlinx.coroutines.launch
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.shadow
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import io.duolo.app.core.TaskRow
import io.duolo.app.core.BotAskOverview
import io.duolo.app.core.BotEntryOverview
import io.duolo.app.core.BotIcon
import io.duolo.app.core.Command
import io.duolo.app.core.Pending
import io.duolo.app.core.PlanOverview
import io.duolo.app.core.PlanProgress
import io.duolo.app.core.Localizer
import io.duolo.app.core.TaskOverview

// Duolo Bot on the phone (docs/mobile-bot.md): the chat stays a plain chat. What waits for you opens from the entry above its
// input into a sheet (a grouped list, then each item's form); the apps button by the input opens what it can do, its follow-ups and the
// request history. The same as the computer's side panel and iOS's BotSheets.swift.

/** The entry above the bot's input: the kinds that wait, stacked, and how many. */
@Composable
fun PendingEntry(open: () -> Unit) {
    val model = LocalModel.current
    val pending = model.botPending
    Box(Modifier.fillMaxWidth(), Alignment.Center) {
        Row(
            Modifier.shadow(6.dp, CircleShape).clip(CircleShape).background(palette.bg).border(1.dp, palette.line, CircleShape)
                .clickable(role = Role.Button, onClick = open).heightIn(min = 40.dp).padding(start = 8.dp, end = 12.dp),
            Arrangement.spacedBy(9.dp), Alignment.CenterVertically,
        ) {
            Row {
                pending.take(3).forEachIndexed { i, item ->
                    Box(Modifier.offset(x = (-6 * i).dp).clip(RoundedCornerShape(7.dp)).background(palette.bg).padding(2.dp)) { PendingTile(item, 20.dp) }
                }
            }
            Label(model.t("bot.pendingCount", "n" to pending.size), Modifier.offset(x = (-6 * (minOf(pending.size, 3) - 1)).dp), size = 14.sp, weight = FontWeight.Medium)
            Icon(R.drawable.ic_chevron_right, size = 12.dp, tint = palette.muted)
        }
    }
}

/** One color per kind of thing, the same on every screen: plans blue, choices amber, reviews purple. */
@Composable
fun PendingTile(item: Pending, size: Dp = 29.dp) {
    val (icon, color) = when (item) {
        is Pending.Plan -> R.drawable.ic_check_circle to palette.write
        is Pending.Ask, is Pending.Choice -> R.drawable.ic_ask to palette.wait
        is Pending.Review -> R.drawable.ic_eye to palette.review
    }
    Box(Modifier.size(size).clip(RoundedCornerShape(size * 0.24f)).background(color), Alignment.Center) {
        Icon(icon, size = size * 0.55f, tint = Color.White)
    }
}

/** What waits for you: a list; each item opens into its form. [start] opens one item straight away (from the home). */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun PendingSheet(start: String?, close: () -> Unit, prefill: (String) -> Unit) {
    val model = LocalModel.current
    val t = model.t
    val pending = model.botPending
    var opened by rememberSaveable { mutableStateOf(start) }
    // An item handled while its form is open leaves the list: back to the list.
    val item = pending.firstOrNull { it.key == opened }
    LaunchedEffect(item == null) { if (item == null) opened = null }
    DuoloSheet(close, sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true), containerColor = palette.bg, contentColor = palette.text) {
        BackHandler(item != null) { opened = null }
        Column(Modifier.navigationBarsPadding().padding(bottom = 16.dp).verticalScroll(rememberScrollState())) {
            if (item == null) {
                SheetTitle(t("bot.panelPending"))
                if (pending.isEmpty()) {
                    Label(t("bot.pendingNone"), Modifier.padding(20.dp), color = palette.muted)
                } else {
                    Group {
                        pending.forEachIndexed { i, p ->
                            if (i > 0) HorizontalDivider(Modifier.padding(start = 58.dp), color = palette.line)
                            PendingListRow(p) { opened = p.key }
                        }
                    }
                    Label(t("bot.pendingFooter"), Modifier.padding(horizontal = 32.dp, vertical = 8.dp), size = 13.sp, color = palette.muted)
                }
            } else {
                val openTask = { id: Long ->
                    close()
                    model.notificationTask = id
                }
                when (item) {
                    is Pending.Plan -> PlanForm(item.plan, back = { opened = null }, prefill = {
                        close()
                        prefill(it)
                    })
                    is Pending.Ask -> AskForm(item.ask, back = { opened = null })
                    is Pending.Choice -> ChoiceForm(item.task, back = { opened = null }, openTask)
                    is Pending.Review -> ReviewForm(item.task, back = { opened = null }) { id ->
                        close()
                        model.openReview(id)
                    }
                }
            }
        }
    }
}

@Composable
internal fun SheetTitle(title: String, back: (() -> Unit)? = null, action: (@Composable () -> Unit)? = null) {
    val t = LocalModel.current.t
    Row(Modifier.fillMaxWidth().padding(horizontal = 8.dp).heightIn(min = 48.dp), verticalAlignment = Alignment.CenterVertically) {
        if (back != null) IconButton(R.drawable.ic_chevron_left, t("mobile.back"), onClick = back) else Spacer(Modifier.width(48.dp))
        Label(title, Modifier.weight(1f), size = 17.sp, weight = FontWeight.SemiBold, align = TextAlign.Center, maxLines = 1)
        // As wide as the action ("Approve and Dispatch" doesn't fit a fixed width); the title takes what's left.
        Box(Modifier.widthIn(min = 48.dp), Alignment.CenterEnd) { action?.invoke() }
    }
}

/** A white rounded group on the sheet, as grouped lists do. */
@Composable
internal fun Group(content: @Composable () -> Unit) {
    Column(Modifier.padding(horizontal = 16.dp, vertical = 6.dp).fillMaxWidth().clip(RoundedCornerShape(12.dp)).background(palette.raised)) { content() }
}

@Composable
private fun SectionTitle(text: String) {
    Label(text, Modifier.padding(start = 32.dp, end = 32.dp, top = 16.dp, bottom = 2.dp), size = 13.sp, color = palette.muted)
}

@Composable
private fun PendingListRow(item: Pending, open: () -> Unit) {
    val model = LocalModel.current
    val t = model.t
    val (title, sub) = when (item) {
        is Pending.Plan -> item.plan.title to t("bot.pendingPlan", "plan" to item.plan.id, "n" to count(item.plan))
        is Pending.Ask -> item.ask.question.ifEmpty { t("bot.askTitle") } to t("bot.askSub")
        is Pending.Choice -> "#${item.task.id} ${model.title(item.task)}" to t("bot.pendingChoice")
        is Pending.Review -> "#${item.task.id} ${model.title(item.task)}" to
            t("bot.pendingReview", "n" to (item.task.review?.waitingCount ?: 0))
    }
    Row(
        Modifier.fillMaxWidth().heightIn(min = 56.dp).clickable(role = Role.Button, onClick = open).padding(horizontal = 14.dp, vertical = 8.dp),
        Arrangement.spacedBy(14.dp), Alignment.CenterVertically,
    ) {
        PendingTile(item)
        Column(Modifier.weight(1f)) {
            Label(title, maxLines = 1)
            Label(sub, size = 13.sp, color = palette.muted, maxLines = 1)
        }
        Icon(R.drawable.ic_chevron_right, size = 14.dp, tint = palette.dim)
    }
}

private fun count(plan: PlanOverview) = plan.items.size + plan.automations.size + plan.actions.size

/** The big icon, kind, title and description at the top of a form. */
@Composable
private fun FormHero(item: Pending, kicker: String, title: String, detail: String = "") {
    Column(Modifier.fillMaxWidth().padding(horizontal = 24.dp, vertical = 8.dp), horizontalAlignment = Alignment.CenterHorizontally) {
        PendingTile(item, 52.dp)
        Label(kicker, Modifier.padding(top = 10.dp), size = 13.sp, color = palette.muted, align = TextAlign.Center)
        Label(title, size = 21.sp, weight = FontWeight.Bold, align = TextAlign.Center)
        if (detail.isNotEmpty()) Label(detail, size = 15.sp, color = palette.muted, align = TextAlign.Center)
    }
}

/**
 * A plan waiting for approval: every task, automation and action can be unticked (numbered from 1 in that order, as on the
 * computer); approve what is ticked, revise it through the bot, or discard it.
 */
@Composable
private fun PlanForm(plan: PlanOverview, back: () -> Unit, prefill: (String) -> Unit) {
    val model = LocalModel.current
    val t = model.t
    val count = count(plan)
    var unticked by remember(plan.id) { mutableStateOf(setOf<Int>()) }
    var busy by remember(plan.id) { mutableStateOf(false) }
    val chosen = count - unticked.size
    SheetTitle(t("bot.planTitle", "plan" to plan.id), back) {
        Label(
            if (chosen < count) t("plan.approveSome", "n" to chosen) else t("plan.approve"),
            Modifier.clip(CircleShape).clickable(!busy && chosen > 0, role = Role.Button) {
                busy = true
                val items = if (unticked.isEmpty()) null else (1..count).filter { it !in unticked }
                model.submit(Command.ApprovePlan(plan.id, items)) { ok ->
                    busy = false
                    if (ok) model.markHandled(Pending.Plan(plan))
                }
            }.padding(horizontal = 12.dp, vertical = 10.dp).alpha(if (!busy && chosen > 0) 1f else 0.4f),
            weight = FontWeight.SemiBold, maxLines = 1,
        )
    }
    FormHero(Pending.Plan(plan), t("bot.pendingPlan", "plan" to plan.id, "n" to count), plan.title)
    SectionTitle(t("plan.items"))
    Group {
        var n = 0
        plan.items.forEach { item ->
            n++
            if (n > 1) HorizontalDivider(Modifier.padding(start = 48.dp), color = palette.line)
            val meta = listOf(
                item.task?.let { t("plan.continues", "id" to it) } ?: item.project.orEmpty(),
                t("plan.writes", "agent" to item.writer.name),
                if (item.review) t("plan.reviews", "agent" to item.reviewer.name) else t("plan.noReview"),
            ).filter { it.isNotEmpty() }.joinToString(" · ")
            TickRow(n, count, unticked, { unticked = it }) {
                Label(item.title)
                Label(meta, size = 13.sp, color = palette.muted)
                item.prompt?.let { Label(it, size = 14.sp, maxLines = 6) }
            }
        }
        plan.automations.forEach { a ->
            n++
            if (n > 1) HorizontalDivider(Modifier.padding(start = 48.dp), color = palette.line)
            TickRow(n, count, unticked, { unticked = it }) {
                Label("${t(if (a.remove) "plan.automationRemove" else "plan.automationAdd")} · ${a.name}")
                Text(a.cron, color = palette.muted, fontSize = 13.sp, fontFamily = FontFamily.Monospace)
            }
        }
        plan.actions.forEach { a ->
            n++
            if (n > 1) HorizontalDivider(Modifier.padding(start = 48.dp), color = palette.line)
            val risky = a.risk == "hard" || a.risk == "external"
            TickRow(n, count, unticked, { unticked = it }) {
                Label(a.title)
                Row(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                    a.risk?.let { Label(t(riskKey(it)), size = 13.sp, color = if (risky) palette.wait else palette.muted) }
                    if (a.detail.isNotEmpty()) Label(a.detail, size = 13.sp, color = palette.muted, maxLines = 1)
                }
                a.reason?.takeIf { it.isNotEmpty() }?.let { Label(it, size = 13.sp, color = palette.muted) }
            }
        }
    }
    plan.agreement?.let {
        SectionTitle(t("plan.agreement"))
        Group { Label(it, Modifier.padding(14.dp), size = 15.sp) }
    }
    if (plan.conflicts.isNotEmpty()) {
        SectionTitle(t("plan.conflict"))
        Group { plan.conflicts.forEach { Label(it, Modifier.padding(14.dp), size = 15.sp) } }
    }
    Spacer(Modifier.heightIn(min = 16.dp))
    Group {
        SheetButton(t("plan.revise")) { prefill(t("plan.revisePrefix", "plan" to plan.id) + " ") }
        HorizontalDivider(color = palette.line)
        SheetButton(t("plan.discardPlan"), palette.bad, enabled = !busy) {
            busy = true
            model.submit(Command.DiscardPlan(plan.id)) { ok ->
                busy = false
                if (ok) model.markHandled(Pending.Plan(plan))
            }
        }
    }
}

/** A row with a tick on the left when there is more than one item, as in a checklist. */
@Composable
private fun TickRow(n: Int, count: Int, unticked: Set<Int>, set: (Set<Int>) -> Unit, content: @Composable () -> Unit) {
    val on = n !in unticked
    Row(
        Modifier.fillMaxWidth().clickable(count > 1, role = Role.Checkbox) { set(if (on) unticked + n else unticked - n) }
            .semantics { selected = on }.padding(14.dp),
        Arrangement.spacedBy(12.dp),
    ) {
        if (count > 1) {
            Box(
                Modifier.size(22.dp).clip(CircleShape).background(if (on) palette.green else Color.Transparent)
                    .border(1.5.dp, if (on) palette.green else palette.dim, CircleShape),
                Alignment.Center,
            ) { if (on) Icon(R.drawable.ic_check, size = 13.dp, tint = Color.White) }
        }
        Column(Modifier.weight(1f).alpha(if (on) 1f else 0.45f), verticalArrangement = Arrangement.spacedBy(3.dp)) { content() }
    }
}

@Composable
private fun SheetButton(text: String, color: Color = palette.text, enabled: Boolean = true, onClick: () -> Unit) {
    Box(
        Modifier.fillMaxWidth().heightIn(min = 48.dp).clickable(enabled, role = Role.Button, onClick = onClick).padding(horizontal = 14.dp),
        Alignment.Center,
    ) { Label(text, color = color, maxLines = 1) }
}

/** Duolo Bot asks you to pick one: the option you tap is said to it (it can also be answered in the chat). */
@Composable
private fun AskForm(ask: BotAskOverview, back: () -> Unit) {
    val model = LocalModel.current
    val t = model.t
    var busy by remember(ask.at) { mutableStateOf(false) }
    SheetTitle(t("bot.name"), back)
    FormHero(Pending.Ask(ask), t("bot.askTitle"), ask.question.ifEmpty { t("bot.askTitle") })
    SectionTitle(t("bot.pickOne"))
    Group {
        ask.options.forEachIndexed { i, option ->
            if (i > 0) HorizontalDivider(Modifier.padding(start = 14.dp), color = palette.line)
            Row(
                Modifier.fillMaxWidth().heightIn(min = 48.dp).clickable(!busy, role = Role.Button) {
                    val bot = model.overview?.bot ?: return@clickable
                    busy = true
                    model.submit(Command.SendMessage(bot, option)) { ok ->
                        busy = false
                        if (ok) model.markHandled(Pending.Ask(ask))
                    }
                }.padding(horizontal = 14.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) { Label(option, Modifier.weight(1f)) }
        }
    }
    Label(t("bot.askHint"), Modifier.padding(horizontal = 32.dp, vertical = 8.dp), size = 13.sp, color = palette.muted)
}

/** A task the bot dispatched waits for your choice: pick one option and send it. */
@Composable
private fun ChoiceForm(task: TaskOverview, back: () -> Unit, openTask: (Long) -> Unit) {
    val model = LocalModel.current
    val t = model.t
    // No question to answer here (its screen, or its usage it waits for): what it waits on, and the task to act in.
    val prompt = task.prompt
    var picked by remember(task.id) { mutableStateOf<Int?>(null) }
    var busy by remember(task.id) { mutableStateOf(false) }
    SheetTitle("#${task.id}", back) {
        if (prompt != null) Label(
            t("mobile.send"),
            Modifier.clip(CircleShape).clickable(!busy && picked != null, role = Role.Button) {
                val option = picked ?: return@clickable
                busy = true
                model.submit(Command.Answer(task.id, option, prompt.seq)) { ok ->
                    busy = false
                    if (ok) model.markHandled(Pending.Choice(task))
                }
            }.padding(horizontal = 12.dp, vertical = 10.dp).alpha(if (!busy && picked != null) 1f else 0.4f),
            weight = FontWeight.SemiBold,
        )
    }
    FormHero(
        Pending.Choice(task), "#${task.id} ${model.title(task)} · ${task.writer.name}",
        prompt?.question?.ifEmpty { null } ?: waitsFor(task, t),
    )
    if (prompt != null && prompt.detail.isNotEmpty()) {
        Group { Text(prompt.detail, Modifier.padding(14.dp), color = palette.text, fontSize = 13.sp, fontFamily = FontFamily.Monospace, maxLines = 10) }
    }
    if (prompt != null) SectionTitle(t("bot.pickOne"))
    if (prompt != null) Group {
        prompt.options.forEachIndexed { i, option ->
            if (i > 0) HorizontalDivider(Modifier.padding(start = 14.dp), color = palette.line)
            Row(
                Modifier.fillMaxWidth().heightIn(min = 48.dp).clickable(role = Role.RadioButton) { picked = i }
                    .semantics { selected = picked == i }.padding(horizontal = 14.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Label(option, Modifier.weight(1f))
                if (picked == i) Icon(R.drawable.ic_check, size = 18.dp, tint = palette.green)
            }
        }
    }
    Spacer(Modifier.heightIn(min = 16.dp))
    Group { SheetButton(t("bot.openTask")) { openTask(task.id) } }
}

/** What a task waiting for you waits on, when it has no question: its usage, a start that failed, or a choice. */
private fun waitsFor(task: TaskOverview, t: Localizer): String = when {
    task.waiting.any { it.startsWith("quota-") } -> t("accountNote.lineWaiting")
    task.waiting.any { it.startsWith("restart-") } -> t("accountNote.lineFailed")
    else -> t("bot.pendingChoice")
}

/** A review waiting for your decision: the review's page has the findings and their buttons. */
@Composable
private fun ReviewForm(task: TaskOverview, back: () -> Unit, openReview: (Long) -> Unit) {
    val model = LocalModel.current
    val t = model.t
    SheetTitle("#${task.id}", back)
    FormHero(
        Pending.Review(task), "#${task.id} ${model.title(task)}",
        t("bot.pendingReview", "n" to (task.review?.waitingCount ?: 0)), t("mobile.review.pendingBody"),
    )
    Group { SheetButton(t("mobile.review.open")) { openReview(task.id) } }
}

@Composable
internal fun PhotoRow(icon: Int, title: String, onClick: () -> Unit) {
    Row(
        Modifier.fillMaxWidth().heightIn(min = 52.dp).clickable(role = Role.Button, onClick = onClick).padding(horizontal = 14.dp, vertical = 8.dp),
        Arrangement.spacedBy(14.dp), Alignment.CenterVertically,
    ) {
        Box(Modifier.size(29.dp).clip(RoundedCornerShape(7.dp)).background(palette.green), Alignment.Center) {
            Icon(icon, size = 16.dp, tint = Color.White)
        }
        Label(title, Modifier.weight(1f), maxLines = 1)
    }
}

/** The + by the bot's input: adding photos first ([photos], where the message takes them; no separate image button there),
 *  then what it can do (from the computer, already translated), its follow-ups, and the request history. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun BotMoreSheet(close: () -> Unit, photos: ImagePicker? = null, pick: (BotEntryOverview) -> Unit) {
    val model = LocalModel.current
    val t = model.t
    val home = model.overview?.botHome
    var records by rememberSaveable { mutableStateOf(false) }
    var openedPlan by rememberSaveable { mutableStateOf<Long?>(null) }
    DuoloSheet(close, containerColor = palette.bg, contentColor = palette.text) {
        val plan = openedPlan?.let { id -> model.allBotPlans.firstOrNull { it.id == id } }
        BackHandler(plan != null || records) {
            if (plan != null) openedPlan = null else records = false
        }
        Column(Modifier.navigationBarsPadding().padding(bottom = 16.dp).verticalScroll(rememberScrollState())) {
            when {
                plan != null -> {
                    SheetTitle(if (plan.direct) t("plan.direct") else plan.title, back = { openedPlan = null })
                    Box(Modifier.padding(16.dp)) {
                        PlanCard(plan, open = {
                            close()
                            model.notificationTask = it
                        }, revise = {}, say = { text -> model.overview?.bot?.let { model.submit(Command.SendMessage(it, text)) } })
                    }
                }
                records -> Records(back = { records = false }) { openedPlan = it }
                else -> {
                    SheetTitle(t("bot.panelCan"))
                    // Adding photos comes first, while the message can take more.
                    if (photos != null && photos.room > 0) {
                        Group {
                            PhotoRow(R.drawable.ic_image, t("mobile.image.library")) {
                                close()
                                photos.library()
                            }
                            if (photos.hasCamera) {
                                HorizontalDivider(Modifier.padding(start = 57.dp), color = palette.line)
                                PhotoRow(R.drawable.ic_camera, t("mobile.image.camera")) {
                                    close()
                                    photos.camera()
                                }
                            }
                        }
                    }
                    home?.groups.orEmpty().forEach { group ->
                        SectionTitle(group.title)
                        Group {
                            group.entries.forEachIndexed { i, entry ->
                                if (i > 0) HorizontalDivider(Modifier.padding(start = 57.dp), color = palette.line)
                                Row(
                                    Modifier.fillMaxWidth().heightIn(min = 52.dp).clickable(role = Role.Button) {
                                        close()
                                        pick(entry)
                                    }.padding(horizontal = 14.dp, vertical = 8.dp),
                                    Arrangement.spacedBy(14.dp), Alignment.CenterVertically,
                                ) {
                                    Box(Modifier.size(29.dp).clip(RoundedCornerShape(7.dp)).background(palette.gray), Alignment.Center) {
                                        Icon(octicon(BotIcon.phone(entry.icon)), size = 16.dp, tint = Color.White)
                                    }
                                    Column(Modifier.weight(1f)) {
                                        Label(entry.title, maxLines = 1)
                                        if (entry.body.isNotEmpty()) Label(entry.body, size = 13.sp, color = palette.muted, maxLines = 2)
                                    }
                                }
                            }
                        }
                    }
                    val wakes = home?.wakes.orEmpty()
                    if (wakes.isNotEmpty()) {
                        SectionTitle(t("home.wakes"))
                        Group {
                            wakes.forEachIndexed { i, wake ->
                                key(wake.id) {
                                    if (i > 0) HorizontalDivider(Modifier.padding(start = 14.dp), color = palette.line)
                                    val wakeState = rememberSwipeToDismissBoxState()
                                    val scope = rememberCoroutineScope()
                                    SwipeToDismissBox(
                                        wakeState,
                                        backgroundContent = {
                                            if (wakeState.dismissDirection == SwipeToDismissBoxValue.EndToStart) {
                                                Box(Modifier.fillMaxSize().background(palette.bad).padding(horizontal = 20.dp), Alignment.CenterEnd) {
                                                    Label(t("home.wakeCancel"), weight = FontWeight.Medium, color = palette.onGreen)
                                                }
                                            } else {
                                                Box(Modifier.fillMaxSize())
                                            }
                                        },
                                        enableDismissFromStartToEnd = false,
                                        onDismiss = { value ->
                                            if (value == SwipeToDismissBoxValue.EndToStart) model.submit(Command.CancelWake(wake.id))
                                            scope.launch { wakeState.reset() }
                                        },
                                    ) {
                                        Row(
                                            Modifier.fillMaxWidth().background(palette.raised).padding(14.dp),
                                            Arrangement.spacedBy(12.dp), Alignment.CenterVertically,
                                        ) {
                                            Icon(R.drawable.ic_clock, size = 16.dp, tint = palette.muted)
                                            Column(Modifier.weight(1f)) {
                                                Label(wake.message, size = 15.sp)
                                                Label(wake.`when`, size = 13.sp, color = palette.muted)
                                            }
                                            Label(
                                                t("home.wakeCancel"),
                                                Modifier.clip(CircleShape).clickable(role = Role.Button) { model.submit(Command.CancelWake(wake.id)) }.padding(8.dp),
                                                size = 15.sp, color = palette.bad,
                                            )
                                        }
                                    }
                                }
                            }
                        }
                    }
                    Spacer(Modifier.heightIn(min = 12.dp))
                    Group {
                        Row(
                            Modifier.fillMaxWidth().heightIn(min = 48.dp).clickable(role = Role.Button) { records = true }.padding(horizontal = 14.dp),
                            verticalAlignment = Alignment.CenterVertically,
                        ) {
                            Label(t("bot.history"), Modifier.weight(1f))
                            Icon(R.drawable.ic_chevron_right, size = 14.dp, tint = palette.dim)
                        }
                    }
                }
            }
        }
    }
}

/** The request history: plans newest first, in progress then done; each opens its card (progress, merge, open a PR). */
@Composable
private fun Records(back: () -> Unit, open: (Long) -> Unit) {
    val model = LocalModel.current
    val t = model.t
    // The overview's window holds the latest plans only: the rest are read for this list.
    LaunchedEffect(Unit) { model.loadPlanHistory() }
    val rows = model.allBotPlans.reversed().map { it to PlanProgress.of(it, model.botTasks, model.historyStates) }
    SheetTitle(t("bot.history"), back)
    if (rows.isEmpty()) Label(t("bot.historyEmpty"), Modifier.padding(20.dp), color = palette.muted)
    listOf(PlanProgress.Group.Active to "bot.historyActive", PlanProgress.Group.Done to "bot.historyDone").forEach { (group, key) ->
        val list = rows.filter { it.second.group == group }
        if (list.isEmpty()) return@forEach
        SectionTitle(t(key))
        Group {
            list.forEachIndexed { i, (plan, progress) ->
                if (i > 0) HorizontalDivider(Modifier.padding(start = 14.dp), color = palette.line)
                val meta = when {
                    plan.status == "proposed" -> t("plan.statusProposed")
                    plan.status == "discarded" -> t("plan.statusDiscarded")
                    progress.finished -> t("plan.statusDone")
                    plan.auto -> "${t("plan.auto")} · ${t("plan.progress", "done" to progress.done, "n" to progress.total)}"
                    else -> t("plan.progress", "done" to progress.done, "n" to progress.total)
                }
                Row(
                    Modifier.fillMaxWidth().heightIn(min = 56.dp).clickable(role = Role.Button) { open(plan.id) }.padding(horizontal = 14.dp, vertical = 8.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Column(Modifier.weight(1f)) {
                        Label(if (plan.direct) t("plan.direct") else plan.title, maxLines = 1)
                        Label(meta, size = 13.sp, color = palette.muted, maxLines = 1)
                    }
                    Icon(R.drawable.ic_chevron_right, size = 14.dp, tint = palette.dim)
                }
            }
        }
    }
}

/** The drawable of a phone icon name (the Octicons the app carries; see `BotIcon`). */
private fun octicon(name: String): Int = when (name) {
    "sync" -> R.drawable.ic_sync
    "alert" -> R.drawable.ic_alert
    "repo" -> R.drawable.ic_repo
    "issue-opened" -> R.drawable.ic_issue_opened
    "check" -> R.drawable.ic_check
    "clock" -> R.drawable.ic_clock
    "browser" -> R.drawable.ic_browser
    "link" -> R.drawable.ic_link
    "eye" -> R.drawable.ic_eye
    "pencil" -> R.drawable.ic_pencil
    "file-directory" -> R.drawable.ic_file_directory
    "git-merge" -> R.drawable.ic_git_merge
    "check-circle" -> R.drawable.ic_check_circle
    "ask" -> R.drawable.ic_ask
    "search" -> R.drawable.ic_search
    "arrow-up" -> R.drawable.ic_arrow_up
    "device-desktop" -> R.drawable.ic_device_desktop
    "dependabot" -> R.drawable.ic_dependabot
    "x" -> R.drawable.ic_x
    else -> R.drawable.ic_gear
}

/**
 * The tasks at work ([AppModel.crew]), from the line under the home screen's title: by group like the task list, each with
 * the line that says how it's going; the last row opens all tasks.
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun CrewSheet(close: () -> Unit, open: (Long) -> Unit, all: () -> Unit) {
    val model = LocalModel.current
    val t = model.t
    val crew = model.crew
    var answering by rememberSaveable { mutableStateOf<Long?>(null) }
    var closing by remember { mutableStateOf<TaskOverview?>(null) }
    DuoloSheet(close, containerColor = palette.bg, contentColor = palette.text) {
        Column(Modifier.navigationBarsPadding().padding(bottom = 16.dp).verticalScroll(rememberScrollState())) {
            SheetTitle(t("mobile.crew.title"))
            TaskRow.Group.entries.forEach { group ->
                val rows = crew.filter { it.group == group }
                if (rows.isEmpty()) return@forEach
                SectionTitle(t(group.key))
                Group {
                    rows.forEachIndexed { i, row ->
                        key(row.id) {
                            if (i > 0) HorizontalDivider(Modifier.padding(start = 44.dp), color = palette.line)
                            val style = statusStyle(row.state, t)
                            SwipeRow(
                                canAnswer = row.state == TaskRow.State.NeedsYou && row.task.prompt != null,
                                answer = { answering = row.id },
                                close = { closing = row.task },
                            ) {
                                Row(
                                    Modifier.fillMaxWidth().background(palette.raised).heightIn(min = 56.dp).clickable(role = Role.Button) { open(row.id) }
                                        .padding(horizontal = 14.dp, vertical = 8.dp),
                                    Arrangement.spacedBy(12.dp), Alignment.CenterVertically,
                                ) {
                                    AgentMark(row.task.writer, 18.dp)
                                    Column(Modifier.weight(1f)) {
                                        Label(model.title(row.task), maxLines = 1)
                                        Label(row.detail.ifEmpty { style.label }, size = 13.sp, color = palette.muted, maxLines = 1)
                                    }
                                    StatusBadge(style, 22.dp)
                                }
                            }
                        }
                    }
                }
            }
            Spacer(Modifier.heightIn(min = 12.dp))
            Group {
                Row(
                    Modifier.fillMaxWidth().heightIn(min = 48.dp).clickable(role = Role.Button, onClick = all).padding(horizontal = 14.dp),
                    Arrangement.spacedBy(8.dp), Alignment.CenterVertically,
                ) {
                    Label(t("mobile.menu.allTasks"), Modifier.weight(1f))
                    Label("${model.rows.size}", color = palette.muted)
                    Icon(R.drawable.ic_chevron_right, size = 14.dp, tint = palette.dim)
                }
            }
        }
    }
    answering?.let { id -> AnswerSheet(id) { answering = null } }
    closing?.let { task ->
        AlertDialog(
            onDismissRequest = { closing = null },
            title = { Label(t("confirm.closeTitle", "title" to model.title(task)), size = 18.sp, weight = FontWeight.SemiBold) },
            text = { Label(t("confirm.closeBody", "branch" to task.branch), size = 14.sp, color = palette.muted) },
            confirmButton = {
                TextButton({
                    closing = null
                    model.submit(Command.CloseTask(task.id))
                }) { Label(t("confirm.closeAction"), color = palette.bad, weight = FontWeight.Medium) }
            },
            dismissButton = { TextButton({ closing = null }) { Label(t("common.cancel"), weight = FontWeight.Medium) } },
        )
    }
}
