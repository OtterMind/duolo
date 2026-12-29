package io.duolo.app

import androidx.compose.animation.AnimatedContent
import androidx.compose.animation.core.tween
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.slideInVertically
import androidx.compose.animation.slideOutVertically
import androidx.compose.animation.togetherWith
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.semantics.clearAndSetSemantics
import io.duolo.app.core.ComposerHint
import io.duolo.app.core.EmptyConversation
import io.duolo.app.core.NextStep
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.platform.LocalFocusManager
import io.duolo.app.core.BotAsk
import io.duolo.app.core.Command
import io.duolo.app.core.Feature
import io.duolo.app.core.FormAnswer
import io.duolo.app.core.FormQuestion
import io.duolo.app.core.Localizer
import io.duolo.app.core.MarkdownBlock
import io.duolo.app.core.MarkdownBlocks
import io.duolo.app.core.MarkdownTable
import io.duolo.app.core.MessageImage
import io.duolo.app.core.OutboxItem
import io.duolo.app.core.PromptOverview
import io.duolo.app.core.TaskOverview
import io.duolo.app.core.UnreadMessage
import io.duolo.app.core.TaskRow
import io.duolo.app.core.Timeline
import android.icu.text.CompactDecimalFormat
import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import androidx.compose.foundation.background
import io.duolo.app.core.ScreenChoices
import androidx.compose.ui.semantics.selected
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.defaultMinSize
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.isImeVisible
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.ui.platform.LocalSoftwareKeyboardController
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.AlertDialog
import kotlinx.coroutines.delay
import io.duolo.app.core.SyncEngine
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.LocalTextStyle
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.produceState
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.snapshotFlow
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.PathEffect
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.LinkAnnotation
import androidx.compose.ui.text.TextLinkStyles
import androidx.compose.ui.text.style.TextDecoration
import androidx.compose.ui.text.withLink
import androidx.compose.ui.unit.Constraints
import androidx.compose.ui.layout.Layout
import io.duolo.app.core.LocalhostTarget
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.withStyle
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.selection.toggleable
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.text.input.VisualTransformation
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.material3.Text
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.mutableIntStateOf
import kotlin.math.roundToInt

/** Duolo Bot's chat as the home screen ([HomeScreen]): opening a task and the task list. */
class BotHome(val open: (Long) -> Unit, val tasks: () -> Unit)

@OptIn(ExperimentalLayoutApi::class)
@Composable
fun TaskScreen(
    id: Long, back: () -> Unit, openLocalhost: (LocalhostTarget) -> Unit = {}, home: BotHome? = null,
    openChanges: () -> Unit = {}, openTerminal: () -> Unit = {},
) {
    val model = LocalModel.current
    val t = model.t
    val focusManager = LocalFocusManager.current
    val keyboardController = LocalSoftwareKeyboardController.current
    val keyboard = WindowInsets.isImeVisible
    val row = model.row(id)
    val timeline = model.opened?.takeIf { it.id == id }?.timeline ?: Timeline()
    var draft by rememberSaveable { mutableStateOf("") }
    /** Images going with the next message. */
    var draftImages by remember { mutableStateOf(emptyList<MessageImage>()) }
    /** The apps button's panel (Duolo Bot's, a task's) adds photos with it. */
    val photos = rememberImagePicker(draftImages) { draftImages = draftImages + it }
    var steps by rememberSaveable { mutableStateOf(false) }
    var confirmClose by rememberSaveable { mutableStateOf(false) }
    var reviewing by rememberSaveable { mutableStateOf(false) }
    // The review on its own page (ReviewPage).
    var reviewPage by rememberSaveable { mutableStateOf(false) }
    var handingOff by rememberSaveable { mutableStateOf(false) }
    // The task as it was when stopping its review was asked about: a stop confirmed later still names that run.
    var stopReview by remember { mutableStateOf<TaskOverview?>(null) }
    var pickLocalhost by rememberSaveable { mutableStateOf(false) }
    // Duolo Bot: what waits for you (and which item to open first), and the apps button by its input.
    val bot = id == model.overview?.bot
    var pendingOpen by rememberSaveable { mutableStateOf(false) }
    // Duolo Bot's earlier conversations, shown when asked for (Timeline.earlier).
    var showEarlier by rememberSaveable { mutableStateOf(false) }
    // A task the phone doesn't know yet (opened from a notification before the computer's overview came) loads for a
    // while before it's said to be gone.
    var rowGivenUp by remember(id) { mutableStateOf(false) }
    LaunchedEffect(id, row == null) {
        if (row != null) return@LaunchedEffect
        delay(ROW_WAIT_MS)
        rowGivenUp = true
    }
    // The tasks at work (CrewSheet), from the line under the home screen's title.
    var crewOpen by rememberSaveable { mutableStateOf(false) }
    var pendingStart by rememberSaveable { mutableStateOf<String?>(null) }
    var moreOpen by rememberSaveable { mutableStateOf(false) }
    // A task's panel behind the apps button.
    var panelOpen by rememberSaveable { mutableStateOf(false) }
    // Delivering the changes: asked to confirm (a pull request or a merge), under way, and what came of it.
    var deliverAsk by remember { mutableStateOf<TaskPanelPick?>(null) }
    var delivering by remember { mutableStateOf<TaskPanelPick?>(null) }
    var prOpened by remember { mutableStateOf<String?>(null) }
    var mergedText by remember { mutableStateOf<String?>(null) }
    var mergeCommitAsk by remember { mutableStateOf<MergeCommitAsk?>(null) }
    // 自己发了几句：每发一句对话都回到底部。
    var sends by remember { mutableIntStateOf(0) }
    val composerFocus = remember { FocusRequester() }

    // 从首页打开 bot 时顺带要做的：写好输入框、弹出键盘、打开那件待你确认的事。做完再清掉（清掉会取消这个 effect）。
    LaunchedEffect(bot, model.botIntent) {
        val intent = model.botIntent?.takeIf { bot } ?: return@LaunchedEffect
        if (intent.draft.isNotEmpty()) draft = intent.draft
        if (intent.say.isNotEmpty()) {
            sends++
            model.submit(Command.SendMessage(id, intent.say))
        }
        intent.pending?.let { key ->
            val pending = model.botPending
            pendingStart = if (key != AppModel.BotIntent.ANY_PENDING) key else pending.singleOrNull()?.key
            pendingOpen = true
        }
        if (intent.focus) {
            // 等推进来的动画走完、输入框排好再要焦点。
            delay(450)
            runCatching { composerFocus.requestFocus() }
        }
        model.botIntent = null
    }

    DisposableEffect(id) {
        model.open(id)
        onDispose { model.leave(id) }
    }

    // Nothing said to Duolo Bot yet: its introduction instead of the chat, and a few things to say above the input.
    // The overview's last line says so before the conversation is read, so a chat with history doesn't flash the introduction.
    val welcome = bot && !showEarlier && row?.task?.last?.isEmpty() == true && timeline.items.none { it is Timeline.Item.User || it is Timeline.Item.Agent } &&
        model.pending(id).isEmpty() && model.sent(id, timeline).isEmpty()

    Column(
        Modifier.fillMaxSize().background(palette.bg).statusBarsPadding().imePadding()
            .then(if (home == null) Modifier.swipeDownHidesKeyboard(keyboard) {
                focusManager.clearFocus()
                keyboardController?.hide()
            } else Modifier),
    ) {
        if (bot && home != null) {
            val empty = timeline.items.isEmpty() && model.pending(id).isEmpty()
            BotHomeHeader(newConversation = if (empty) null else ({
                // Starts Duolo Bot over; plans, tasks, follow-ups and its notes carry on.
                showEarlier = false
                draft = ""
                model.submit(Command.NewBotConversation)
            }), crew = { crewOpen = true })
        } else {
            TaskHeader(row, back, showSteps = { steps = true }, close = { confirmClose = true }, pickLocalhost = { pickLocalhost = true },
                review = { reviewing = true }, handoff = { handingOff = true }, openReview = { reviewPage = true }, openChanges = openChanges,
                openTerminal = openTerminal)
        }
        if (row == null) {
            val loading = !rowGivenUp && (model.link == SyncEngine.Link.Connecting || model.link == SyncEngine.Link.Connected(true))
            Box(Modifier.fillMaxSize(), Alignment.Center) {
                if (loading) CircularProgressIndicator(color = palette.muted) else Label(t("error.taskNotFound"), color = palette.muted)
            }
        } else {
            // 对话里的 http://localhost:端口 在应用里经电脑打开。
            CompositionLocalProvider(LocalOpenLocalhost provides openLocalhost) {
                if (welcome) {
                    Box(Modifier.weight(1f).fillMaxWidth().verticalScroll(rememberScrollState()), Alignment.Center) {
                        Column(horizontalAlignment = Alignment.CenterHorizontally) {
                            BotIntro()
                            if (timeline.earlier.isNotEmpty()) EarlierButton { showEarlier = true }
                        }
                    }
                } else {
                    Conversation(
                        // A tap on the conversation puts the keyboard away (on the home screen, the tab bar comes back with it).
                        row, timeline, sends, Modifier.weight(1f).pointerInput(Unit) { detectTapGestures { focusManager.clearFocus() } }, bot, showEarlier,
                        offerEarlier = if (bot && !showEarlier && timeline.earlier.isNotEmpty()) ({ showEarlier = true }) else null,
                        openReview = { reviewPage = true },
                    ) { steps = true }
                }
            }
            LinkNotice(answering = row.state == TaskRow.State.NeedsYou)
            val prompt = row.task.prompt
            if (row.state == TaskRow.State.NeedsYou && prompt != null) {
                PromptPanel(row.task, prompt)
            } else {
                Column(Modifier.navigationBarsPadding()) {
                    // 认不出要选什么：有画面时照着画面按键，没有时（旧版电脑）只能去电脑上答。
                    val screen = row.task.screen
                    if (row.state == TaskRow.State.NeedsYou && screen != null) {
                        ScreenPanel(row.task, screen)
                    } else if (row.state == TaskRow.State.NeedsYou) {
                        Row(Modifier.padding(horizontal = 24.dp, vertical = 6.dp), Arrangement.spacedBy(10.dp), Alignment.CenterVertically) {
                            StatusBadge(statusStyle(row.state, t), 18.dp)
                            Label(t("mobile.prompt.unreadable"), size = 14.sp, color = palette.wait)
                        }
                    }
                    Activity(row, timeline, stopReview = { stopReview = row.task }) { steps = true }
                    // The one entry to what waits for you.
                    if (bot && model.botPending.isNotEmpty()) {
                        Box(Modifier.padding(start = 16.dp, end = 16.dp, top = 4.dp, bottom = 6.dp)) {
                            PendingEntry {
                                pendingStart = null
                                pendingOpen = true
                            }
                        }
                    }
                    if (welcome) {
                        Box(Modifier.padding(top = 4.dp, bottom = 6.dp)) {
                            BotSuggestions(say = {
                                sends++
                                if (home != null) focusManager.clearFocus()
                                model.submit(Command.SendMessage(id, it))
                            }) {
                                draft = it
                                runCatching { composerFocus.requestFocus() }
                            }
                        }
                    }
                    val deliverable = row != null && model.deliverUnavailable(row.task) == null
                    val nextStep = !bot && row != null && NextStep.shows(
                        changes = (row.task.diff?.files ?: 0) > 0, deliver = deliverable, working = row.state == TaskRow.State.Writing,
                        reviewing = row.task.reviewingSince != null, typing = keyboard || draft.isNotEmpty(),
                        dismissed = model.nextStepDismissed(row.task),
                    )
                    if (!bot && row != null && (delivering != null || nextStep)) {
                        NextStepBar(row.task, delivering, Modifier.padding(start = 16.dp, end = 16.dp, top = 4.dp), openChanges = openChanges) {
                            deliverAsk = TaskPanelPick.PULL_REQUEST
                        }
                    }
                    if (bot) {
                        val failed = timeline.items.lastOrNull() is Timeline.Item.Error ||
                            row.task.waiting.any { it.startsWith("quota-") || it.startsWith("restart-") }
                        BotAccountPicker(row.task, failed)
                    }
                    Composer(
                        draft, { draft = it }, Modifier.padding(start = 16.dp, end = 16.dp, top = 4.dp, bottom = 8.dp),
                        placeholder = if (bot) t("bot.placeholder") else t("mobile.composer"), focus = composerFocus,
                        more = if (bot) ({ moreOpen = true }) else ({
                            model.openedPanel()
                            panelOpen = true
                        }),
                        moreLabel = t(if (bot) "bot.panelCan" else "mobile.taskPanel"),
                        moreDot = !bot && row != null && delivering == null && model.nextStepWaiting(row.task),
                        images = draftImages.takeIf { model.takesImages(row?.task) },
                        addImage = { draftImages = draftImages + it }, removeImage = { draftImages = draftImages - it },
                        hints = if (bot || row == null) emptyList() else remember(row, model.overview, model.panelOpened) {
                            composerHints(
                                ComposerHint.order(
                                    working = row.state == TaskRow.State.Writing,
                                    changes = (row.task.diff?.files ?: 0) > 0 && changesWhy(model, row.task) == null,
                                    terminal = model.availability(Feature.TERMINAL, row.task).isAvailable,
                                    handoff = model.availability(Feature.HANDOFF, row.task).isAvailable,
                                    images = model.takesImages(row.task),
                                    deliver = model.deliverUnavailable(row.task) == null,
                                    learned = model.panelOpened >= ComposerHint.LEARNED_AFTER,
                                ),
                                t,
                            )
                        },
                    ) {
                        sends++
                        // Duolo Bot on the home screen: the keyboard goes once said, so the tab bar is back.
                        if (home != null) focusManager.clearFocus()
                        val images = draftImages
                        draftImages = emptyList()
                        model.submit(Command.SendMessage(id, it, images))
                    }
                }
            }
        }
    }
    if (steps) StepsSheet(row?.task, timeline) { steps = false }
    if (pendingOpen) PendingSheet(pendingStart, close = { pendingOpen = false }) {
        draft = it
        runCatching { composerFocus.requestFocus() }
    }
    if (crewOpen && home != null) CrewSheet(close = { crewOpen = false }, open = {
        crewOpen = false
        home.open(it)
    }) {
        crewOpen = false
        home.tasks()
    }
    if (moreOpen) BotMoreSheet(close = { moreOpen = false }, photos = photos.takeIf { model.takesImages(row?.task) }) { entry ->
        if (entry.send) {
            sends++
            model.submit(Command.SendMessage(id, entry.say))
        } else {
            draft = entry.say
            runCatching { composerFocus.requestFocus() }
        }
    }
    if (pickLocalhost) {
        // 对话里出现过的本机地址，新的在前。
        val links = remember(timeline) {
            timeline.items.reversed().flatMap {
                when (it) {
                    is Timeline.Item.User -> LocalhostTarget.find(it.text)
                    is Timeline.Item.Agent -> LocalhostTarget.find(it.text)
                    else -> emptyList()
                }
            }.distinct()
        }
        LocalhostPicker(links, open = {
            pickLocalhost = false
            openLocalhost(it)
        }) { pickLocalhost = false }
    }
    if (reviewing && row != null) ReviewSheet(row.task) { reviewing = false }
    if (reviewPage && row != null) ReviewPage(id) { reviewPage = false }
    // Taken only once the page is up: clearing it first would restart this effect and cancel the wait.
    val reviewWanted = model.reviewIntent == id
    LaunchedEffect(reviewWanted) {
        if (!reviewWanted) return@LaunchedEffect
        // After the sheet it came from has gone.
        delay(500)
        reviewPage = true
        model.reviewIntent = null
    }
    if (handingOff && row != null) HandoffSheet(row.task) { handingOff = false }
    if (panelOpen && row != null) {
        TaskPanelSheet(row.task, changesWhy(model, row.task), close = { panelOpen = false }, photos = photos.takeIf { model.takesImages(row.task) }) {
            when (it) {
                TaskPanelPick.HANDOFF -> handingOff = true
                TaskPanelPick.TERMINAL -> openTerminal()
                TaskPanelPick.CHANGES -> openChanges()
                TaskPanelPick.PULL_REQUEST, TaskPanelPick.MERGE -> deliverAsk = it
            }
        }
    }
    if (row != null) {
        val task = row.task
        DeliverDialogs(
            task, deliverAsk, { deliverAsk = null }, prOpened, { prOpened = null }, mergedText, { mergedText = null },
            mergeCommitAsk, { mergeCommitAsk = null },
            openPr = { draft ->
                delivering = TaskPanelPick.PULL_REQUEST
                model.createPr(task, draft) { url ->
                    prOpened = url
                    delivering = null
                }
            },
            merge = { mergeCommit, push ->
                delivering = TaskPanelPick.MERGE
                model.mergeTask(task, mergeCommit, push) { outcome ->
                    when (outcome) {
                        AppModel.MergeOutcome.Merged -> mergedText = t(if (push) "mobile.deliver.mergedPushed" else "mobile.deliver.merged")
                        is AppModel.MergeOutcome.NeedsMergeCommit -> mergeCommitAsk = MergeCommitAsk(outcome.error, push)
                        AppModel.MergeOutcome.Failed -> {}
                    }
                    delivering = null
                }
            },
        )
    }
    stopReview?.let { seen ->
        // Stopping a review loses what it found so far: asked first.
        val since = seen.reviewingSince ?: System.currentTimeMillis()
        AlertDialog(
            onDismissRequest = { stopReview = null },
            title = { Label(t("mobile.review.stopTitle"), size = 18.sp, weight = FontWeight.SemiBold) },
            text = {
                Label(t("mobile.review.stopBody", "agent" to seen.reviewer.name, "time" to Times.lasting(t, since)), size = 14.sp, color = palette.muted)
            },
            confirmButton = {
                TextButton({
                    stopReview = null
                    model.cancelReview(seen)
                }) { Label(t("review.stop"), color = palette.bad, weight = FontWeight.Medium) }
            },
            dismissButton = { TextButton({ stopReview = null }) { Label(t("common.cancel"), weight = FontWeight.Medium) } },
        )
    }
    if (confirmClose && row != null) {
        AlertDialog(
            onDismissRequest = { confirmClose = false },
            title = { Label(t("confirm.closeTitle", "title" to model.title(row.task)), size = 18.sp, weight = FontWeight.SemiBold) },
            text = { Label(t("confirm.closeBody", "branch" to row.task.branch), size = 14.sp, color = palette.muted) },
            confirmButton = {
                TextButton({
                    confirmClose = false
                    model.submit(Command.CloseTask(id)) { ok -> if (ok) back() }
                }) { Label(t("confirm.closeAction"), color = palette.bad, weight = FontWeight.Medium) }
            },
            dismissButton = { TextButton({ confirmClose = false }) { Label(t("common.cancel"), weight = FontWeight.Medium) } },
        )
    }
}

@Composable
private fun TaskHeader(
    row: TaskRow?, back: () -> Unit, showSteps: () -> Unit, close: () -> Unit, pickLocalhost: () -> Unit, review: () -> Unit,
    handoff: () -> Unit, openReview: () -> Unit, openChanges: () -> Unit, openTerminal: () -> Unit,
) {
    val model = LocalModel.current
    val t = model.t
    val context = LocalContext.current
    var menu by remember { mutableStateOf(false) }
    Row(Modifier.fillMaxWidth().padding(horizontal = 4.dp, vertical = 2.dp), verticalAlignment = Alignment.CenterVertically) {
        IconButton(R.drawable.ic_chevron_left, t("mobile.back"), onClick = back)
        Label(
            row?.let { model.title(it.task) }.orEmpty(), Modifier.weight(1f).semantics { heading() }, weight = FontWeight.SemiBold, maxLines = 1,
            align = TextAlign.Center,
        )
        if (row != null && row.id != model.overview?.bot) ReviewMark(row, openReview)
        Box {
            IconButton(R.drawable.ic_kebab_horizontal, t("common.more"), enabled = row != null) { menu = true }
            DropdownMenu(menu, { menu = false }) {
                @Composable
                fun item(text: String, color: Color = palette.text, action: () -> Unit) = DropdownMenuItem({ Label(text, color = color) }, {
                    menu = false
                    action()
                })
                item(t("mobile.steps.title"), action = showSteps)
                item(t("mobile.localhost.open"), action = pickLocalhost)
                if (row != null && !row.task.inPlace && row.task.reviewingSince == null && model.overview?.reviewsDisabled != true) {
                    item(t(reviewTitle(row.task)), action = review)
                }
                item(t("sidebar.copyBranch")) { row?.let { copy(context, it.task.branch) } }
                item(t("confirm.closeAction"), palette.bad, close)
            }
        }
    }
}

/** Why the task's changes can't be read now: an older computer, or a task run right in the project folder; null when they can. */
private fun changesWhy(model: AppModel, task: TaskOverview): String? {
    return if (task.inPlace) model.t("mobile.changes.inPlace") else model.availability(Feature.CHANGES, task).explanation(model.t)
}

private fun copy(context: Context, text: String) =
    (context.getSystemService(Context.CLIPBOARD_SERVICE) as ClipboardManager).setPrimaryClip(ClipData.newPlainText(text, text))

/** 一次多显示多少段对话，更早的点了再加。和 iOS 一样。 */
private const val PAGE = 60

/** The rows a conversation was placed with (`Conversation`): not drawn, so not observed. */
private class PlacedWith {
    var lines: Pair<Int, Long?>? = null
}

/** Shows Duolo Bot's earlier conversations. */
@Composable
private fun EarlierButton(show: () -> Unit) {
    val t = LocalModel.current.t
    Box(Modifier.fillMaxWidth().heightIn(min = 44.dp).clickable(role = Role.Button, onClick = show), Alignment.Center) {
        Label(t("bot.earlierConversations"), size = 14.sp, color = palette.muted, weight = FontWeight.Medium)
    }
}

/** In place of a conversation with nothing in it ([EmptyConversation]): it spins only while its events are on their way.
 *  [stored]: the last of them on the phone. */
@Composable
private fun NoConversation(row: TaskRow, stored: Long, sending: Boolean) {
    val model = LocalModel.current
    val t = model.t
    val online = model.computerOnline
    var waited by remember(row.id) { mutableStateOf(false) }
    // Counts the times it was asked for again: each waits anew.
    var tries by remember(row.id) { mutableIntStateOf(0) }
    val missing = stored < row.task.seq
    // Waited for anew once the computer is back: it is asked again then.
    LaunchedEffect(row.id, missing, online, tries) {
        waited = false
        if (!missing) return@LaunchedEffect
        delay(EmptyConversation.WAIT_MS)
        waited = true
        model.conversationLate(row.id)
    }
    val note: @Composable (String) -> Unit = { Label(it, size = 15.sp, color = palette.muted, align = TextAlign.Center) }
    val shown = EmptyConversation.of(row.task.seq, stored, row.state, waited, sending)
    if (shown == EmptyConversation.None) return
    Column(
        Modifier.fillMaxWidth().padding(vertical = if (shown == EmptyConversation.Loading) 40.dp else 24.dp),
        Arrangement.spacedBy(12.dp), Alignment.CenterHorizontally,
    ) {
        when (shown) {
            EmptyConversation.None -> {}
            EmptyConversation.Loading -> CircularProgressIndicator(color = palette.green)
            EmptyConversation.NotLoaded -> {
                note(t(if (online) "mobile.conversation.notLoaded" else "error.offlineToView"))
                if (online) {
                    Box(
                        Modifier.heightIn(min = 44.dp).clickable(role = Role.Button) {
                            tries++
                            model.reloadConversation(row.id)
                        }.padding(horizontal = 16.dp),
                        Alignment.Center,
                    ) { Label(t("mobile.retry"), size = 15.sp, color = palette.greenText, weight = FontWeight.Medium) }
                }
            }
            EmptyConversation.Crashed -> note(t("mobile.conversation.crashed", "agent" to row.task.writer.name))
            EmptyConversation.Nothing -> note(t("mobile.conversation.empty"))
        }
    }
}

/**
 * [bot]: Duolo Bot's chat. Its plans aren't in it: they wait in the entry above the input. [showEarlier] puts its earlier
 * conversations first; [offerEarlier] offers them.
 */
@Composable
private fun Conversation(
    row: TaskRow, timeline: Timeline, sends: Int, modifier: Modifier, bot: Boolean = false, showEarlier: Boolean = false,
    offerEarlier: (() -> Unit)? = null, openReview: () -> Unit = {}, showSteps: () -> Unit,
) {
    val model = LocalModel.current
    val pending = model.pending(row.id)
    // Delivered, not in the conversation yet: shown anyway, so it doesn't flash away once sent.
    val unread = row.task.unread
    val sent = model.sent(row.id, timeline)
    val all = if (showEarlier) timeline.earlier + timeline.items else timeline.items
    // Where this conversation was read up to when it was last left (switching between Duolo Bot and a task): shown again
    // once its lines are read back, instead of jumping to the latest.
    val readingAt = remember(row.id) { model.readingAt(row.id) }
    // Said something since it was opened: back to the end, not to where it was read up to.
    val sendsAtOpen = remember(row.id) { sends }
    // Placed once its lines are first there: at that spot, or else at the latest. Until then new lines don't move it.
    var placed by remember(row.id) { mutableStateOf(false) }
    // What it was placed with: only lines that come after move it.
    val placedWith = remember(row.id) { PlacedWith() }
    var shown by rememberSaveable(row.id) { mutableIntStateOf(maxOf(PAGE, readingAt?.shown ?: 0)) }
    val items = all.takeLast(shown)
    val earlier = all.size > shown
    val list = rememberLazyListState()
    // In place of a conversation with nothing in it (NoConversation, below).
    val emptyRow = timeline.items.isEmpty() && !showEarlier && !row.task.repliesUnseen
    // The rows above the conversation's lines, as the list below puts them.
    val head = (if (earlier) 1 else 0) + (if (offerEarlier != null && !earlier) 1 else 0) +
        (if (row.task.repliesUnseen && !earlier) 1 else 0) + (if (emptyRow) 1 else 0)
    val count = head + items.size + unread.size + sent.size + pending.size
    // Not by what's on screen: by the time this runs the list may already show the lines that came, from the top.
    LaunchedEffect(items, head, all.isEmpty(), sends) {
        // Waits for its lines, unless it has none to read.
        if (placed || (all.isEmpty() && row.task.seq > 0)) return@LaunchedEffect
        val kept = readingAt?.takeIf { sends == sendsAtOpen }
        val at = kept?.let { r -> items.indexOfFirst { it.seq == r.seq } } ?: -1
        val inAll = kept?.let { r -> all.indexOfFirst { it.seq == r.seq } } ?: -1
        when {
            kept != null && at >= 0 -> list.scrollToItem(head + at, kept.offset)
            // Further up than the lines shown: show back to it, and this runs again with them.
            inAll >= 0 && all.size - inAll > shown -> {
                shown = all.size - inAll
                return@LaunchedEffect
            }
            // Gone from the conversation, or nothing kept: the latest.
            count > 0 -> list.scrollToItem(count - 1, Int.MAX_VALUE / 2)
        }
        placedWith.lines = count to timeline.items.lastOrNull()?.seq
        placed = true
    }
    // New lines scroll to the end, unless reading further up. Sending something always goes back to the end.
    LaunchedEffect(count, timeline.items.lastOrNull()?.seq, placed) {
        // Its lines are placed first; what's shown before they come (messages going out) follows as usual.
        if (!placed && all.isNotEmpty()) return@LaunchedEffect
        if (placed && placedWith.lines == (count to timeline.items.lastOrNull()?.seq)) return@LaunchedEffect
        val last = list.layoutInfo.visibleItemsInfo.lastOrNull()?.index ?: 0
        if (count > 0 && (last == 0 || last >= list.layoutInfo.totalItemsCount - 3)) list.scrollToItem(count - 1, Int.MAX_VALUE / 2)
    }
    // Keeps where it's read up to, while its lines are on screen (not while another task's open empties them on the way out).
    val keeping by rememberUpdatedState(placed && all.isNotEmpty())
    val shownNow by rememberUpdatedState(shown)
    LaunchedEffect(row.id, list) {
        snapshotFlow { list.layoutInfo }.collect { info ->
            if (!keeping) return@collect
            val visible = info.visibleItemsInfo
            // Right at the end, not just near it: reading up within a long last line is kept too.
            val atEnd = !list.canScrollForward
            val top = visible.firstOrNull { (it.key as? String)?.startsWith("seq:") == true }
            val seq = (top?.key as? String)?.removePrefix("seq:")?.toLongOrNull()
            if (atEnd || seq == null) {
                model.keepReadingAt(row.id, null)
            } else {
                val offset = if (top.index == list.firstVisibleItemIndex) list.firstVisibleItemScrollOffset else 0
                model.keepReadingAt(row.id, AppModel.ReadingAt(seq, offset, shownNow))
            }
        }
    }
    LaunchedEffect(sends) {
        if (sends > sendsAtOpen) model.keepReadingAt(row.id, null)
        if (sends > 0 && count > 0) list.animateScrollToItem(count - 1, Int.MAX_VALUE / 2)
    }
    LazyColumn(modifier.fillMaxWidth(), list, PaddingValues(horizontal = 24.dp, vertical = 12.dp), verticalArrangement = Arrangement.spacedBy(16.dp)) {
        if (earlier) item("earlier") {
            val t = model.t
            Box(Modifier.fillMaxWidth().heightIn(min = 44.dp).clickable(role = Role.Button) { shown += PAGE }, Alignment.Center) {
                Label(t("mobile.earlier"), size = 14.sp, color = palette.greenText, weight = FontWeight.Medium)
            }
        }
        if (offerEarlier != null && !earlier) item("conversations") { EarlierButton(offerEarlier) }
        if (row.task.repliesUnseen && !earlier) item("unseen") { RepliesUnseenLine(row.task.writer.name) }
        if (emptyRow) item("empty") {
            NoConversation(row, stored = model.opened?.takeIf { it.id == row.id }?.stored ?: 0, sending = unread.isNotEmpty() || sent.isNotEmpty() || pending.isNotEmpty())
        }
        items(items, { "seq:" + it.seq }) { item ->
            when (item) {
                is Timeline.Item.User -> Bubble(item.text, timeline.images[item.seq].orEmpty())
                // Duolo Bot's options line is dropped: its question waits above the input.
                is Timeline.Item.Agent -> Markdown(if (bot) BotAsk.shown(item.text) else item.text)
                is Timeline.Item.Steps -> StepsLine(item.steps, showSteps)
                // One line per round; the review itself is on its own page.
                is Timeline.Item.Review -> ReviewLine(item, openReview)
                is Timeline.Item.Fresh -> FreshSessionLine(item, resume = if (item.current) ({ model.submit(Command.ResumeSession(row.id)) }) else null)
                is Timeline.Item.Account -> {
                    // Buttons only while the task still waits on it (its waiting key), and the computer knows how.
                    val waits = (if (item.note == "failed") "restart-${item.seq}" else "quota-${item.seq}") in row.task.waiting
                    val tryNow = waits && model.availability(Feature.RESTART_AGENT, row.task).isAvailable
                    val others = waits && item.note.startsWith("waiting") && row.task.accountPinned &&
                        model.availability(Feature.TASK_ACCOUNT, row.task).isAvailable
                    AccountLine(
                        item,
                        tryNow = if (tryNow) ({ model.submit(Command.RestartAgent(row.id)) }) else null,
                        useOthers = if (others) ({ model.submit(Command.SetTaskAccount(row.id, null, restart = true)) }) else null,
                    )
                }
                is Timeline.Item.Notices -> NoticesLine(item, showSteps)
                // Only inside a group.
                is Timeline.Item.Notice -> {}
                is Timeline.Item.Error -> AgentErrorLine(row.task.writer.name, item.text)
            }
        }
        items(unread, { "unread:" + it.id }) { UnreadBubble(it, row.task) }
        items(sent, { "sent:" + it.id }) { EchoBubble(it, row.task.writer.name, asks = row.task.status == "needs_input") }
        items(pending, { it.id }) { PendingBubble(it) }
    }
}

@Composable
private fun StepsLine(steps: List<Timeline.Step>, onClick: () -> Unit) {
    val t = LocalModel.current.t
    val n = Timeline.Counts.of(steps)
    val text = listOfNotNull(
        n.read.takeIf { it > 0 }?.let { t("mobile.steps.read", "count" to it) },
        n.edit.takeIf { it > 0 }?.let { t("mobile.steps.edit", "count" to it) },
        n.run.takeIf { it > 0 }?.let { t("mobile.steps.run", "count" to it) },
        n.other.takeIf { it > 0 }?.let { t("mobile.steps.other", "count" to it) },
    ).joinToString(" · ")
    Row(
        Modifier.clickable(role = Role.Button, onClick = onClick).defaultMinSize(minHeight = 40.dp),
        Arrangement.spacedBy(4.dp),
        Alignment.CenterVertically,
    ) {
        Label(text, size = 14.sp, color = palette.muted)
        Icon(R.drawable.ic_chevron_right, size = 14.dp, tint = palette.muted)
    }
}

/** What Duolo told the bot on its own, and the bot's answers, folded into one line; opened to read them. */
@Composable
private fun NoticesLine(group: Timeline.Item.Notices, showSteps: () -> Unit) {
    val t = LocalModel.current.t
    var open by rememberSaveable(group.seq) { mutableStateOf(false) }
    val latest = group.notices.lastOrNull()?.lineSequence()?.firstOrNull().orEmpty()
    Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
        Row(
            Modifier.fillMaxWidth().clickable(role = Role.Button) { open = !open }.defaultMinSize(minHeight = 40.dp),
            Arrangement.spacedBy(8.dp),
            Alignment.CenterVertically,
        ) {
            Icon(R.drawable.ic_sync, size = 14.dp, tint = palette.muted)
            Label(t("bot.notices", "n" to group.notices.size), size = 14.sp, color = palette.muted, weight = FontWeight.Medium, maxLines = 1)
            Label(latest, Modifier.weight(1f), size = 14.sp, color = palette.muted, maxLines = 1)
            Icon(if (open) R.drawable.ic_chevron_down else R.drawable.ic_chevron_right, size = 14.dp, tint = palette.muted)
        }
        if (open) {
            val line = palette.line
            Column(
                Modifier.drawBehind { drawRect(line, size = Size(2.dp.toPx(), size.height)) }.padding(start = 14.dp),
                Arrangement.spacedBy(12.dp),
            ) {
                group.items.forEach { item ->
                    when (item) {
                        is Timeline.Item.Notice -> Label(item.text, size = 15.sp, color = palette.muted)
                        is Timeline.Item.Agent -> Markdown(BotAsk.shown(item.text))
                        is Timeline.Item.Steps -> StepsLine(item.steps, showSteps)
                        else -> {}
                    }
                }
            }
        }
    }
}

/** 换账号时上下文太大、开了新会话接着做：说一句，还能接回原会话时（[resume] 不为 null）下面是按钮。和电脑任务顶部的提示同一份文案。 */
@Composable
private fun FreshSessionLine(item: Timeline.Item.Fresh, resume: (() -> Unit)?) {
    val t = LocalModel.current.t
    val percent = if (item.window > 0) (item.tokens * 100.0 / item.window).roundToInt() else 0
    val tokens = CompactDecimalFormat.getInstance(t.locale, CompactDecimalFormat.CompactStyle.SHORT).format(item.tokens)
    Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
        Row(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
            Icon(R.drawable.ic_sync, Modifier.padding(top = 3.dp), size = 14.dp, tint = palette.muted)
            Label(t("freshSession.notice", "tokens" to tokens, "percent" to percent), size = 14.sp, color = palette.muted)
        }
        if (resume != null) {
            Box(Modifier.clickable(role = Role.Button, onClick = resume).defaultMinSize(minHeight = 44.dp), Alignment.CenterStart) {
                Label(t("freshSession.resume"), size = 14.sp, color = palette.greenText, weight = FontWeight.Medium)
            }
        }
    }
}

/** How the agent went on after running out of usage (docs/design/task-accounts.md); the same words as iOS's. */
/** The agent couldn't do the user's turn: who, then why in its own words (not translated), selectable to copy. */
@Composable
private fun AgentErrorLine(agent: String, text: String) {
    val t = LocalModel.current.t
    Column(Modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(4.dp)) {
        Row(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
            Icon(R.drawable.ic_alert, Modifier.padding(top = 3.dp), size = 14.dp, tint = palette.bad)
            Label(t("mobile.agentError", "agent" to agent), size = 14.sp, color = palette.bad, weight = FontWeight.Medium)
        }
        androidx.compose.foundation.text.selection.SelectionContainer { Label(text, size = 14.sp) }
    }
}

@Composable
private fun AccountLine(item: Timeline.Item.Account, tryNow: (() -> Unit)?, useOthers: (() -> Unit)?) {
    val t = LocalModel.current.t
    val text = when (item.note) {
        "back" -> t("accountNote.lineBack")
        "failed" -> t("accountNote.lineFailed")
        "waiting" -> item.resetsAt?.let { t("accountNote.lineWaitingUntil", "time" to Times.clock(t, it)) } ?: t("accountNote.lineWaiting")
        "waitingSignedOut" -> t("accountNote.lineWaitingSignedOut")
        "signedOut" -> t("accountNote.lineSignedOut")
        else -> t("accountNote.lineSwitched")
    }
    val icon = when (item.note) {
        "failed" -> R.drawable.ic_alert
        "waiting", "waitingSignedOut" -> R.drawable.ic_clock
        else -> R.drawable.ic_sync
    }
    Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
        Row(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
            Icon(icon, Modifier.padding(top = 3.dp), size = 14.dp, tint = palette.muted)
            Label(text, size = 14.sp, color = palette.muted)
        }
        Row(horizontalArrangement = Arrangement.spacedBy(20.dp)) {
            if (tryNow != null) {
                Box(Modifier.clickable(role = Role.Button, onClick = tryNow).defaultMinSize(minHeight = 44.dp), Alignment.CenterStart) {
                    Label(t(if (item.note == "failed") "accountNote.tryAgain" else "accountNote.tryNow"), size = 14.sp, color = palette.greenText, weight = FontWeight.Medium)
                }
            }
            if (useOthers != null) {
                Box(Modifier.clickable(role = Role.Button, onClick = useOthers).defaultMinSize(minHeight = 44.dp), Alignment.CenterStart) {
                    Label(t("accountNote.useOthers"), size = 14.sp, color = palette.greenText, weight = FontWeight.Medium)
                }
            }
        }
    }
}

@Composable
private fun ReviewLine(item: Timeline.Item.Review, open: () -> Unit) {
    val model = LocalModel.current
    val state = when {
        !item.ok -> TaskRow.State.ReviewFailed
        item.verdict == "issues" -> TaskRow.State.Issues(item.issues)
        item.verdict == "pass" -> TaskRow.State.Passed
        else -> TaskRow.State.Reviewed
    }
    val style = statusStyle(state, model.t)
    Row(
        Modifier.clickable(role = Role.Button, onClick = open).defaultMinSize(minHeight = 40.dp),
        horizontalArrangement = Arrangement.spacedBy(8.dp), verticalAlignment = Alignment.CenterVertically,
    ) {
        StatusBadge(style, 16.dp)
        Label("${model.agentName(item.reviewer)} · ${style.label}", size = 14.sp, weight = FontWeight.Medium, color = style.color)
    }
}

@Composable
fun Bubble(text: String, images: List<MessageImage> = emptyList()) = Column(Modifier.fillMaxWidth(), Arrangement.spacedBy(6.dp)) {
    if (images.isNotEmpty()) MessageImages(images)
    if (text.isNotEmpty()) Box(Modifier.fillMaxWidth().padding(start = 48.dp), Alignment.CenterEnd) {
        SelectionContainer {
            Label(text, Modifier.clip(RoundedCornerShape(20.dp)).background(palette.bubble).padding(horizontal = 16.dp, vertical = 10.dp))
        }
    }
}

/** A message the writer has not read yet, with what can be done about it. As on iOS. */
@Composable
private fun UnreadBubble(message: UnreadMessage, task: TaskOverview) = Column(Modifier.fillMaxWidth(), horizontalAlignment = Alignment.End) {
    val model = LocalModel.current
    val t = model.t
    val agent = "agent" to task.writer.name
    val works = task.status == "running" || task.status == "needs_input"
    if (message.text.isNotEmpty()) Box(Modifier.alpha(0.6f)) { Bubble(message.text) }
    Row(verticalAlignment = Alignment.CenterVertically) {
        if (message.images > 0) Icon(R.drawable.ic_image, Modifier.padding(end = 6.dp), size = 13.dp, tint = palette.muted)
        Label(
            t(if (message.held) "chat.held" else "chat.waiting", agent), Modifier.weight(1f, fill = false), size = 13.sp, color = palette.muted,
            align = TextAlign.End,
        )
        IconButton(R.drawable.ic_arrow_up, if (works) t("chat.sendNow", agent) else t("chat.send"), tint = palette.muted, enabled = model.computerOnline) {
            model.submit(Command.SendMessageNow(task.id, message.id))
        }
        if (message.removable) IconButton(R.drawable.ic_x, t("chat.removeWaiting"), tint = palette.muted, enabled = model.computerOnline) {
            model.submit(Command.WithdrawMessage(task.id, message.id))
        }
    }
}

/** A delivered message the conversation doesn't have yet. Past a few seconds the agent hasn't taken it (busy with a
 *  turn, it gets it once the turn ends), and it says so; while the agent [asks] the user something, the computer keeps
 *  it until they answer (an Enter would answer for them), which it says instead. As on iOS. */
@Composable
private fun EchoBubble(echo: AppModel.Echo, agent: String, asks: Boolean) = Column(Modifier.fillMaxWidth(), Arrangement.spacedBy(6.dp), Alignment.End) {
    Bubble(echo.text, echo.images)
    val waiting by produceState(System.currentTimeMillis() - echo.at >= ECHO_WAIT_MS, echo.at) {
        delay((ECHO_WAIT_MS - (System.currentTimeMillis() - echo.at)).coerceAtLeast(0))
        value = true
    }
    val line = if (asks) "mobile.sentAfterAnswer" else "mobile.sentWaiting"
    if (waiting) Label(LocalModel.current.t(line, "agent" to agent), size = 13.sp, color = palette.muted, align = TextAlign.End)
}

/** How long a delivered message waits before it says the agent hasn't taken it yet (ms). As on iOS. */
private const val ECHO_WAIT_MS = 5_000L

/** The computer can't read what the writer says: only what was sent to it is in the conversation. */
@Composable
private fun RepliesUnseenLine(agent: String) = Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
    Icon(R.drawable.ic_device_desktop, Modifier.padding(top = 2.dp), size = 14.dp, tint = palette.muted)
    Label(LocalModel.current.t("mobile.repliesUnseen", "agent" to agent), size = 13.sp, color = palette.muted)
}

/** A message not delivered yet, or that didn't go through. */
@Composable
private fun PendingBubble(item: OutboxItem) {
    val model = LocalModel.current
    val t = model.t
    val failed = item.state == OutboxItem.State.failed
    val outline = if (failed) palette.bad else palette.dim
    val images = item.command.images
    val uploaded = model.uploading[item.id]
    Column(Modifier.fillMaxWidth().padding(start = 48.dp), Arrangement.spacedBy(6.dp), Alignment.End) {
        (item.command as? Command.SendMessage)?.let {
            if (images.isNotEmpty()) MessageImages(images, Modifier.alpha(0.6f).padding(start = 0.dp))
            val stroke = Stroke(3f, pathEffect = PathEffect.dashPathEffect(floatArrayOf(12f, 9f)))
            // Not delivered yet, or failed: selectable, to copy it, change it and send again.
            if (it.text.isNotEmpty()) SelectionContainer {
                Label(
                    it.text,
                    Modifier.drawBehind { drawRoundRect(outline, style = stroke, cornerRadius = CornerRadius(20.dp.toPx())) }
                        .padding(horizontal = 16.dp, vertical = 10.dp),
                    color = palette.muted,
                )
            }
        }
        Label(
            when {
                failed -> "${t("mobile.notDelivered")} · ${t.error(item.error ?: "internal")}"
                uploaded != null -> t("mobile.image.uploading", "done" to uploaded, "total" to images.size)
                else -> model.waiting(item, rememberNow())
            },
            size = 13.sp, color = if (failed) palette.bad else palette.muted, align = TextAlign.End,
        )
        if (failed) Row {
            TextButton({ model.discard(item) }) { Label(t("common.cancel"), size = 14.sp, weight = FontWeight.Medium) }
            TextButton({ model.retry(item) }) { Label(t("mobile.retry"), size = 14.sp, weight = FontWeight.Medium, color = palette.greenText) }
        }
    }
}

/** 此刻在做什么，右边停止。 */
@Composable
private fun Activity(row: TaskRow, timeline: Timeline, stopReview: () -> Unit, showSteps: () -> Unit) {
    if (row.group != TaskRow.Group.Active) return
    val model = LocalModel.current
    val t = model.t
    val tick = rememberTick()
    val step = timeline.activity
    val text = when {
        row.state == TaskRow.State.Reviewing -> "${t("state.reviewing")} · ${row.task.reviewer.name}"
        step == null || step.target.isEmpty() -> t("mobile.working", "agent" to row.task.writer.name)
        else -> "${stepLabel(step.kind, t)} ${step.target}"
    }
    Row(Modifier.fillMaxWidth().padding(start = 24.dp, end = 12.dp), verticalAlignment = Alignment.CenterVertically) {
        Row(
            Modifier.weight(1f).clickable(role = Role.Button, onClick = showSteps).defaultMinSize(minHeight = 48.dp),
            Arrangement.spacedBy(10.dp),
            Alignment.CenterVertically,
        ) {
            StatusBadge(statusStyle(row.state, t), 18.dp)
            Label(text, Modifier.weight(1f), size = 14.sp, color = palette.muted, maxLines = 1)
            row.since?.let { since -> Label(remember(tick, since, t) { Times.lasting(t, since) }, size = 14.sp, color = palette.muted, maxLines = 1) }
        }
        if (row.state == TaskRow.State.Writing) {
            IconButton(R.drawable.ic_square_fill, t("mobile.stop"), tint = palette.muted, enabled = model.computerOnline) {
                // What the agent has not read stays when it shows here.
                model.submit(Command.Interrupt(row.id, keep = model.availability(Feature.WAITING_MESSAGES, row.task).isAvailable))
            }
        } else if (row.state == TaskRow.State.Reviewing && row.task.reviewRun != null && model.availability(Feature.CANCEL_REVIEW, row.task).isAvailable) {
            IconButton(R.drawable.ic_square_fill, t("review.stop"), tint = palette.muted, onClick = stopReview)
        }
    }
}

/** 输入框：有字时是发送，没字时按住说话。 */
@Composable
fun Composer(
    text: String, change: (String) -> Unit, modifier: Modifier, placeholder: String, focus: FocusRequester = remember { FocusRequester() },
    /** The apps button before the input: Duolo Bot's panel (what it can do, follow-ups, history), or a task's. */
    more: (() -> Unit)? = null,
    /** The apps button's spoken name. */
    moreLabel: String = "",
    /** A dot on the apps button: something in its panel waits (the changes to deliver, once the next step was closed). */
    moreDot: Boolean = false,
    /** The images going with the message; null where none can go (the computer doesn't take them). */
    images: List<MessageImage>? = null,
    addImage: (MessageImage) -> Unit = {},
    removeImage: (MessageImage) -> Unit = {},
    /** Said in turn by the empty input, a few seconds each, instead of [placeholder] ([composerHints]). */
    hints: List<AnnotatedString> = emptyList(),
    send: (String) -> Unit,
) {
    val model = LocalModel.current
    val t = model.t
    val hasImages = !images.isNullOrEmpty() || (images != null && model.preparingImages > 0)
    // Photos still being made ready go with this message, not the next.
    val ready = model.preparingImages == 0
    Column(modifier.fillMaxWidth().clip(RoundedCornerShape(26.dp)).background(palette.raised)) {
        if (images != null && hasImages) DraftImages(images, removeImage)
        Row(
            Modifier.fillMaxWidth().padding(start = if (more == null && images == null) 20.dp else 2.dp, end = 2.dp),
            verticalAlignment = Alignment.Bottom,
        ) {
            if (more != null) {
                Box(Modifier.size(48.dp, 52.dp), Alignment.Center) {
                    IconButton(R.drawable.ic_apps, moreLabel, tint = palette.muted, onClick = more)
                    if (moreDot) Box(Modifier.offset(9.dp, (-9).dp).size(7.dp).clip(CircleShape).background(palette.green))
                }
            }
            // The panel behind the apps button has the photos first.
            if (images != null && more == null) ImageButton(images, addImage)
            var focused by remember { mutableStateOf(false) }
            BasicTextField(
                text, change,
                Modifier.weight(1f).padding(vertical = 14.dp).focusRequester(focus).onFocusChanged { focused = it.isFocused }
                    .semantics { if (hints.isNotEmpty()) contentDescription = placeholder },
                maxLines = 6, textStyle = LocalTextStyle.current,
                cursorBrush = SolidColor(palette.green),
            ) { field ->
                if (text.isEmpty()) {
                    if (hints.isEmpty()) Label(placeholder, color = palette.muted, maxLines = 1) else RotatingHint(hints, focused)
                }
                field()
            }
            Box(Modifier.size(48.dp, 52.dp), Alignment.Center) {
                if (text.isBlank() && !hasImages) {
                    VoiceButton { said, edit ->
                        if (edit) {
                            change(said)
                            focus.requestFocus()
                        } else {
                            send(said)
                        }
                    }
                } else {
                    Box(
                        Modifier.size(48.dp).clip(CircleShape).clickable(role = Role.Button, enabled = ready) {
                            send(text.trim())
                            change("")
                        }.semantics { contentDescription = t("mobile.send") }.alpha(if (ready) 1f else 0.45f),
                        Alignment.Center,
                    ) {
                        Box(Modifier.size(36.dp).clip(CircleShape).background(palette.green), Alignment.Center) {
                            Icon(R.drawable.ic_arrow_up, tint = palette.onGreen)
                        }
                    }
                }
            }
        }
    }
}

/** The empty input's hints, the next sliding up in every few seconds; still while typing (only the first then). */
@Composable
private fun RotatingHint(hints: List<AnnotatedString>, focused: Boolean) {
    var hint by remember { mutableIntStateOf(0) }
    LaunchedEffect(focused, hints.size) {
        if (focused) return@LaunchedEffect
        while (true) {
            delay(4_000)
            hint++
        }
    }
    val shown = if (focused) 0 else hint % hints.size
    // Animations follow the system's animator scale: with animations off, the line just changes.
    AnimatedContent(shown, transitionSpec = {
        (slideInVertically(tween(350)) { it } + fadeIn(tween(350))) togetherWith (slideOutVertically(tween(350)) { -it } + fadeOut(tween(350)))
    }, label = "hint") { i ->
        Text(
            hints[i.coerceIn(hints.indices)], color = palette.muted, fontSize = 16.sp, lineHeight = 24.sp, maxLines = 1,
            overflow = TextOverflow.Ellipsis, inlineContent = appsInline(palette.muted), modifier = Modifier.clearAndSetSemantics {},
        )
    }
}

/** 首页右滑回答：上面是任务名，下面和任务页底部一样的回答面板；答完（不再等你）就收起。 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun AnswerSheet(id: Long, close: () -> Unit) {
    val model = LocalModel.current
    val row = model.row(id)
    val prompt = row?.task?.prompt
    if (row == null || row.state != TaskRow.State.NeedsYou || prompt == null) {
        LaunchedEffect(Unit) { close() }
        return
    }
    // Opens whole: half open, a form's button to send the answers was below the screen.
    val sheet = rememberModalBottomSheetState(skipPartiallyExpanded = true)
    DuoloSheet(close, sheetState = sheet, containerColor = palette.raised, contentColor = palette.text) {
        Label(model.title(row.task), Modifier.padding(horizontal = 20.dp), size = 17.sp, weight = FontWeight.SemiBold, maxLines = 2)
        LinkNotice(answering = true)
        PromptPanel(row.task, prompt)
    }
}

/** Agent 在等你选：选项代替输入框，来自 Agent，原样显示。 */
@Composable
private fun PromptPanel(task: TaskOverview, prompt: PromptOverview) {
    val model = LocalModel.current
    val t = model.t
    var answering by remember(prompt.seq) { mutableStateOf(false) }
    // The computer took the answer: waiting for the agent to move on; answerable again if it's still asked a while later.
    var answered by remember(prompt.seq) { mutableStateOf(false) }
    // A form's answers as filled in so far, one for each question.
    var answers by remember(prompt.seq) { mutableStateOf(prompt.questions.map { FormAnswer(text = it.textInput?.prefill.orEmpty()) }) }
    fun submit(command: Command) {
        answering = true
        model.submit(command) { ok ->
            answering = false
            answered = ok
        }
    }
    LaunchedEffect(answered) {
        if (answered) {
            delay(ANSWER_WAIT_MS)
            answered = false
        }
    }
    Column(
        Modifier.fillMaxWidth().clip(RoundedCornerShape(topStart = 24.dp, topEnd = 24.dp)).background(palette.raised).navigationBarsPadding()
            .padding(start = 20.dp, end = 20.dp, top = 20.dp, bottom = 12.dp),
        Arrangement.spacedBy(16.dp),
    ) {
        Row(horizontalArrangement = Arrangement.spacedBy(10.dp), verticalAlignment = Alignment.CenterVertically) {
            StatusBadge(statusStyle(TaskRow.State.NeedsYou, t), 18.dp)
            Label(t("mobile.prompt.title", "agent" to task.writer.name), size = 14.sp, weight = FontWeight.Medium, color = palette.wait)
        }
        if (prompt.questions.isNotEmpty()) {
            FormFields(prompt.questions, answers, enabled = !answering && !answered) { answers = it }
            val ready = answers.size == prompt.questions.size && answers.zip(prompt.questions).all { (a, q) -> a.fits(q) }
            BigButton(t("chat.form.send"), primary = true, enabled = ready && !answering && !answered && model.computerOnline) {
                submit(Command.AnswerForm(task.id, prompt.seq, answers.zip(prompt.questions) { a, q -> a.sent(q) }))
            }
        } else {
            Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
                if (prompt.detail.isNotEmpty()) {
                    SelectionContainer(Modifier.heightIn(max = 180.dp).verticalScroll(rememberScrollState())) {
                        Text(prompt.detail, color = palette.text, fontFamily = FontFamily.Monospace, fontSize = 15.sp, lineHeight = 22.sp)
                    }
                }
                val plain = prompt.detail.isEmpty()
                Label(prompt.question, size = if (plain) 16.sp else 14.sp, color = if (plain) palette.text else palette.muted)
            }
            Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                prompt.options.forEachIndexed { i, option ->
                    BigButton(option, primary = i == 0, enabled = !answering && !answered && model.computerOnline) {
                        submit(Command.Answer(task.id, i, prompt.seq))
                    }
                }
            }
        }
        if (answering || answered) {
            Row(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalAlignment = Alignment.CenterVertically) {
                CircularProgressIndicator(Modifier.size(14.dp), color = palette.muted, strokeWidth = 2.dp)
                Label(
                    if (answered) t("mobile.prompt.answered", "agent" to task.writer.name) else t("mobile.prompt.sending"),
                    size = 14.sp, color = palette.muted,
                )
            }
        }
    }
}

/** Still asked this long after the computer took the answer: the agent didn't, so it can be answered again. */
private const val ANSWER_WAIT_MS = 20_000L

/**
 * A form the agent asks in chat mode: each question with its options (ticks for a multi-select) and a field for the
 * user's own words where it takes them. The rules are the core's [FormAnswer] (the contract's `forms`); same as iOS.
 */
@Composable
private fun ColumnScope.FormFields(questions: List<FormQuestion>, answers: List<FormAnswer>, enabled: Boolean, change: (List<FormAnswer>) -> Unit) {
    val t = LocalModel.current.t
    fun set(n: Int, answer: FormAnswer) = change(answers.toMutableList().also { it[n] = answer })
    Column(Modifier.weight(1f, fill = false).heightIn(max = 420.dp).verticalScroll(rememberScrollState()), Arrangement.spacedBy(20.dp)) {
        questions.forEachIndexed { n, q ->
            val answer = answers.getOrNull(n) ?: return@forEachIndexed
            Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                if (q.header.isNotEmpty()) Label(q.header, size = 12.sp, weight = FontWeight.Medium, color = palette.muted)
                Label(q.question, size = 16.sp, color = palette.text)
                if (q.multi) Label(t("chat.form.pickAny"), size = 13.sp, color = palette.muted)
                q.options.forEachIndexed { i, option ->
                    val on = i in answer.picked
                    val pick = { set(n, answer.toggled(i, q)) }
                    val row = Modifier.fillMaxWidth().defaultMinSize(minHeight = 44.dp).clip(RoundedCornerShape(12.dp)).background(palette.button)
                    Row(
                        (
                            if (q.multi) row.toggleable(value = on, enabled = enabled, role = Role.Checkbox, onValueChange = { pick() })
                            else row.selectable(selected = on, enabled = enabled, role = Role.RadioButton, onClick = pick)
                        )
                            .padding(horizontal = 12.dp, vertical = 10.dp),
                        Arrangement.spacedBy(10.dp),
                    ) {
                        Label(if (q.multi) (if (on) "☑" else "☐") else (if (on) "◉" else "○"), size = 17.sp, color = if (on) palette.wait else palette.muted)
                        Column(Modifier.weight(1f), Arrangement.spacedBy(2.dp)) {
                            Label(option.label, size = 15.sp, color = palette.text)
                            if (option.description.isNotEmpty()) Label(option.description, size = 13.sp, color = palette.muted)
                        }
                    }
                }
                if (q.takesWords) {
                    val hint = q.textInput?.placeholder?.takeIf { it.isNotEmpty() } ?: t(if (q.options.isEmpty()) "chat.form.answer" else "chat.form.other")
                    BasicTextField(
                        answer.text, { set(n, answer.written(it, q)) },
                        Modifier.fillMaxWidth().clip(RoundedCornerShape(12.dp)).background(palette.button).padding(12.dp),
                        enabled = enabled, singleLine = q.secret || q.textInput?.multiline == false, maxLines = if (q.secret || q.textInput?.multiline == false) 1 else 6,
                        textStyle = LocalTextStyle.current.copy(color = palette.text, fontSize = 15.sp), cursorBrush = SolidColor(palette.green),
                        visualTransformation = if (q.secret) PasswordVisualTransformation() else VisualTransformation.None,
                    ) { field ->
                        if (answer.text.isEmpty()) Label(hint, size = 15.sp, color = palette.muted, maxLines = 1)
                        field()
                    }
                }
            }
        }
    }
}

/**
 * Duolo can't tell what the agent asks: the question and its numbered options read off the bottom of its terminal
 * ([ScreenChoices]), each answered with a tap that presses its number; the keys under them for anything else, and the
 * screen itself one tap away. Keys go with the screen they answer: if the computer's has changed, nothing is pressed.
 * Same as iOS's `ScreenPanel`.
 */
@Composable
private fun ScreenPanel(task: TaskOverview, screen: String) {
    val model = LocalModel.current
    val t = model.t
    val choices = remember(screen) { ScreenChoices.read(screen) }
    var pressing by remember(screen) { mutableStateOf(false) }
    var showsScreen by remember { mutableStateOf(false) }
    val enabled = !pressing && model.computerOnline
    fun press(key: String) {
        pressing = true
        model.submit(Command.PressKeys(task.id, listOf(key), screen)) { pressing = false }
    }
    Column(
        Modifier.fillMaxWidth().padding(start = 12.dp, end = 12.dp, top = 8.dp, bottom = 4.dp).clip(RoundedCornerShape(16.dp))
            .background(palette.raised).padding(14.dp),
        Arrangement.spacedBy(12.dp),
    ) {
        Row(verticalAlignment = Alignment.Top) {
            Column(Modifier.weight(1f), Arrangement.spacedBy(2.dp)) {
                Label(t("mobile.screen.title", "agent" to task.writer.name), size = 15.sp, weight = FontWeight.SemiBold)
                Label(t("mobile.screen.hint"), size = 13.sp, color = palette.muted)
            }
            Label(
                t(if (showsScreen) "mobile.screen.hideScreen" else "mobile.screen.showScreen"),
                Modifier.padding(start = 8.dp).clickable(role = Role.Button) { showsScreen = !showsScreen }.padding(4.dp),
                size = 13.sp, weight = FontWeight.Medium, color = palette.greenText,
            )
        }
        if (showsScreen || choices.options.isEmpty()) {
            val vertical = rememberScrollState(Int.MAX_VALUE)
            SelectionContainer(
                Modifier.fillMaxWidth().heightIn(max = 220.dp).clip(RoundedCornerShape(10.dp)).background(palette.bg)
                    .verticalScroll(vertical).padding(10.dp),
            ) {
                Text(
                    if (showsScreen) screen else choices.question.joinToString("\n"), color = palette.text,
                    fontFamily = FontFamily.Monospace, fontSize = 12.sp, lineHeight = 16.sp,
                )
            }
        } else if (choices.question.isNotEmpty()) {
            SelectionContainer { Label(choices.question.joinToString("\n"), size = 15.sp) }
        }
        for (option in choices.options) {
            val shape = RoundedCornerShape(12.dp)
            Row(
                Modifier.fillMaxWidth().defaultMinSize(minHeight = 44.dp).clip(shape).background(palette.button)
                    .then(if (option.current) Modifier.border(1.5.dp, palette.green, shape) else Modifier)
                    .clickable(enabled, role = Role.Button) { press(option.key) }
                    .semantics { selected = option.current }.padding(horizontal = 12.dp, vertical = 10.dp),
                Arrangement.spacedBy(10.dp),
            ) {
                Box(
                    Modifier.size(22.dp).clip(CircleShape).background(if (option.current) palette.green else palette.bg),
                    Alignment.Center,
                ) {
                    Label(option.key, size = 13.sp, weight = FontWeight.SemiBold, color = if (option.current) palette.onGreen else palette.muted)
                }
                Column(Modifier.weight(1f), Arrangement.spacedBy(2.dp)) {
                    Label(option.text, size = 15.sp)
                    if (option.detail.isNotEmpty()) Label(option.detail.joinToString(" "), size = 13.sp, color = palette.muted)
                }
            }
        }
        Row(Modifier.fillMaxWidth(), Arrangement.spacedBy(6.dp)) {
            val keys = listOf(
                Triple("up", "↑", t("mobile.key.up")),
                Triple("down", "↓", t("mobile.key.down")),
                Triple("left", "←", t("mobile.key.left")),
                Triple("right", "→", t("mobile.key.right")),
                // Space ticks a box and Tab moves on in a multi-select form.
                Triple("space", "␣", t("mobile.key.space")),
                Triple("tab", "⇥", t("mobile.key.tab")),
                Triple("esc", "Esc", t("mobile.key.esc")),
            )
            for ((key, label, name) in keys) {
                Box(
                    Modifier.weight(1f).height(40.dp).clip(RoundedCornerShape(10.dp)).background(palette.button)
                        .clickable(enabled, onClickLabel = name, role = Role.Button) { press(key) }
                        .semantics { contentDescription = name },
                    Alignment.Center,
                ) {
                    Text(label, color = if (enabled) palette.text else palette.dim, fontFamily = FontFamily.Monospace, fontSize = 15.sp, maxLines = 1)
                }
            }
        }
        Box(
            Modifier.fillMaxWidth().height(44.dp).clip(RoundedCornerShape(10.dp)).background(palette.green)
                .clickable(enabled, role = Role.Button) { press("enter") }.semantics { contentDescription = t("mobile.key.enter") },
            Alignment.Center,
        ) {
            Label(t("mobile.screen.enter"), size = 15.sp, weight = FontWeight.SemiBold, color = palette.onGreen)
        }
    }
}

fun stepLabel(kind: Timeline.StepKind, t: Localizer): String = when (kind) {
    Timeline.StepKind.Read -> t("mobile.step.read")
    Timeline.StepKind.Edit -> t("mobile.step.edit")
    Timeline.StepKind.Run -> t("mobile.step.run")
    Timeline.StepKind.Search -> t("mobile.step.search")
    Timeline.StepKind.Other -> t("mobile.step.other")
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun StepsSheet(task: TaskOverview?, timeline: Timeline, close: () -> Unit) {
    val t = LocalModel.current.t
    DuoloSheet(close, containerColor = palette.bg, contentColor = palette.text) {
        LazyColumn(contentPadding = PaddingValues(start = 24.dp, end = 24.dp, bottom = 32.dp)) {
            item {
                Label(t("mobile.steps.title"), Modifier.padding(bottom = 12.dp).semantics { heading() }, size = 18.sp, weight = FontWeight.SemiBold)
                (timeline.diff ?: task?.diff)?.let { diff ->
                    Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                        Label(t("mobile.steps.files", "count" to diff.files))
                        Label("+${diff.insertions}", color = palette.greenText)
                        Label("−${diff.deletions}", color = palette.bad)
                    }
                }
                task?.branch?.takeIf { it.isNotEmpty() }?.let {
                    SelectionContainer { Text(it, color = palette.muted, fontFamily = FontFamily.Monospace, fontSize = 13.sp) }
                }
                VSpace(12)
            }
            items(timeline.steps, { it.seq }) { step ->
                Row(
                    Modifier.fillMaxWidth().defaultMinSize(minHeight = 40.dp).semantics(mergeDescendants = true) {},
                    Arrangement.spacedBy(12.dp),
                    Alignment.CenterVertically,
                ) {
                    Label(stepLabel(step.kind, t), Modifier.width(72.dp), size = 14.sp, color = palette.muted, maxLines = 1)
                    Text(
                        if (step.target.isEmpty() || step.target.startsWith("***")) step.tool else step.target,
                        color = palette.text, fontFamily = FontFamily.Monospace, fontSize = 14.sp, maxLines = 2,
                    )
                }
            }
        }
    }
}

private val inlineMark = Regex("""\*\*(.+?)\*\*|`([^`]+)`|\[([^\]]+)]\(([^)]*)\)""")

/** 本机地址做成能点的链接，点了在应用里打开（[LocalhostScreen]）。 */
private class LocalLinks(val open: (LocalhostTarget) -> Unit, val style: TextLinkStyles)

private fun inline(text: String, links: LocalLinks? = null): AnnotatedString = buildAnnotatedString {
    var at = 0
    for (m in inlineMark.findAll(text)) {
        append(text.substring(at, m.range.first))
        val (bold, code, label, url) = m.destructured
        when {
            bold.isNotEmpty() -> withStyle(SpanStyle(fontWeight = FontWeight.SemiBold)) { append(inline(bold, links)) }
            code.isNotEmpty() -> withStyle(SpanStyle(fontFamily = FontFamily.Monospace, fontSize = 14.sp)) { append(linked(code, links)) }
            else -> {
                val target = LocalhostTarget.link(url)
                if (links != null && target != null) {
                    withLink(LinkAnnotation.Clickable(url, links.style) { links.open(target) }) { append(label) }
                } else {
                    append(label)
                }
            }
        }
        at = m.range.last + 1
    }
    append(linked(text.substring(at), links))
}

/** 没写成链接的本机地址（`http://localhost:3000`）也能点。 */
private fun linked(text: String, links: LocalLinks?): AnnotatedString = buildAnnotatedString {
    append(text)
    if (links == null) return@buildAnnotatedString
    for (range in LocalhostTarget.ranges(text)) {
        val target = LocalhostTarget.link(text.substring(range)) ?: continue
        addLink(LinkAnnotation.Clickable(target.url, links.style) { links.open(target) }, range.first, range.last + 1)
    }
}

/** Agent 的话：段落、标题、列表、代码块、表格（分块见 [MarkdownBlocks]）。只做常见的格式，其余原样显示。 */
@Composable
fun Markdown(markdown: String) {
    val blocks = remember(markdown) { MarkdownBlocks.parse(markdown) }
    val open = LocalOpenLocalhost.current
    val linkColor = palette.write
    val links = remember(open, linkColor) {
        open?.let { LocalLinks(it, TextLinkStyles(SpanStyle(color = linkColor, textDecoration = TextDecoration.Underline))) }
    }
    fun inline(text: String) = inline(text, links)
    SelectionContainer {
        Column(Modifier.fillMaxWidth(), Arrangement.spacedBy(10.dp)) {
            for (block in blocks) when (block) {
                is MarkdownBlock.Paragraph -> Text(inline(block.text), color = palette.text, lineHeight = 26.sp)
                is MarkdownBlock.Heading -> Text(inline(block.text), color = palette.text, fontWeight = FontWeight.SemiBold)
                is MarkdownBlock.Item -> Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    Label(block.marker, Modifier.widthIn(min = 10.dp), color = palette.muted)
                    Text(inline(block.text), color = palette.text, lineHeight = 26.sp)
                }
                is MarkdownBlock.Table -> MarkdownTableView(block.table, ::inline)
                is MarkdownBlock.Code -> Box(Modifier.clip(RoundedCornerShape(10.dp)).background(palette.raised).horizontalScroll(rememberScrollState())) {
                    Text(linked(block.text, links), Modifier.padding(12.dp), color = palette.text, fontFamily = FontFamily.Monospace, fontSize = 13.sp, lineHeight = 19.sp, softWrap = false)
                }
            }
        }
    }
}

/** 表格：宽了可以横着滑；格子之间 1dp 的缝露出底下的线色，当作表格线。 */
@Composable
private fun MarkdownTableView(table: MarkdownTable, inline: (String) -> AnnotatedString) {
    @Composable
    fun Cell(text: String, alignment: MarkdownTable.Alignment, header: Boolean) {
        val align = when (alignment) {
            MarkdownTable.Alignment.Center -> TextAlign.Center
            MarkdownTable.Alignment.Right -> TextAlign.End
            else -> TextAlign.Start
        }
        Text(
            inline(text),
            Modifier.background(if (header) palette.raised else palette.bg).padding(horizontal = 10.dp, vertical = 6.dp),
            color = palette.text,
            fontWeight = if (header) FontWeight.SemiBold else null,
            textAlign = align,
            lineHeight = 22.sp,
        )
    }
    Box(Modifier.horizontalScroll(rememberScrollState())) {
        TableLayout(
            table.header.size,
            Modifier.clip(RoundedCornerShape(8.dp)).background(palette.line).padding(1.dp),
        ) {
            table.header.forEachIndexed { column, text -> Cell(text, table.alignments[column], header = true) }
            for (row in table.rows) row.forEachIndexed { column, text -> Cell(text, table.alignments[column], header = false) }
        }
    }
}

/** 表格的格子按行依次排：每列和这一列最宽的格子一样宽（最宽 240dp，再长折行），每行和这一行最高的格子一样高。 */
@Composable
private fun TableLayout(columns: Int, modifier: Modifier, content: @Composable () -> Unit) {
    Layout(content, modifier) { cells, _ ->
        val gap = 1.dp.roundToPx()
        val maxColumn = 240.dp.roundToPx()
        val widths = IntArray(columns)
        cells.forEachIndexed { i, cell -> widths[i % columns] = maxOf(widths[i % columns], minOf(cell.maxIntrinsicWidth(Constraints.Infinity), maxColumn)) }
        val rows = (cells.size + columns - 1) / columns
        val heights = IntArray(rows)
        cells.forEachIndexed { i, cell -> heights[i / columns] = maxOf(heights[i / columns], cell.minIntrinsicHeight(widths[i % columns])) }
        val placeables = cells.mapIndexed { i, cell -> cell.measure(Constraints.fixed(widths[i % columns], heights[i / columns])) }
        val width = widths.sum() + gap * maxOf(0, columns - 1)
        val height = heights.sum() + gap * maxOf(0, rows - 1)
        layout(width, height) {
            var y = 0
            for (row in 0 until rows) {
                var x = 0
                for (column in 0 until columns) {
                    placeables.getOrNull(row * columns + column)?.place(x, y)
                    x += widths[column] + gap
                }
                y += heights[row] + gap
            }
        }
    }
}

/** The time now, again every few seconds: what waits past a while says the network is slow. */
@Composable
internal fun rememberNow(every: Long = 5_000): Long = produceState(System.currentTimeMillis()) {
    while (true) {
        delay(every)
        value = System.currentTimeMillis()
    }
}.value

/** How long a task the phone doesn't know yet shows as loading before it's said to be gone. */
private const val ROW_WAIT_MS = 10_000L
