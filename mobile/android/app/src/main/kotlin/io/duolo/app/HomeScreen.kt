package io.duolo.app

import androidx.compose.foundation.background
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.tween
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.input.nestedscroll.nestedScroll
import androidx.compose.ui.input.nestedscroll.NestedScrollConnection
import androidx.compose.ui.input.nestedscroll.NestedScrollSource
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalContext
import android.view.accessibility.AccessibilityManager
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.compositionLocalOf
import androidx.compose.foundation.layout.asPaddingValues
import androidx.compose.foundation.border
import androidx.compose.foundation.layout.height
import androidx.compose.ui.draw.shadow
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Shape
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.consumeWindowInsets
import androidx.compose.foundation.layout.defaultMinSize
import androidx.compose.foundation.layout.isImeVisible
import androidx.compose.foundation.layout.navigationBars
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.wrapContentSize
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.clickable
import androidx.compose.material3.Text
import androidx.compose.runtime.saveable.rememberSaveableStateHolder
import androidx.compose.ui.draw.clip
import androidx.compose.ui.input.pointer.PointerEventPass
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.platform.LocalSoftwareKeyboardController
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.sp
import io.duolo.app.core.TaskRow
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.unit.dp
import io.duolo.app.core.LocalhostTarget
import kotlin.math.abs

/** The tabs along the bottom of the home screen. */
enum class HomeTab { Bot, Tasks, Automations, Tokens, Settings }

/**
 * The home screen (docs/mobile.md): tabs along the bottom, the chat with Duolo Bot, the task list, the scheduled tasks, the
 * tokens used and settings. A task opens over them, and back returns to the tab. With the bot turned off on the computer
 * there is no Bot tab, with scheduled tasks turned off no tab for them, and with its token usage plugin off none for tokens.
 */
@OptIn(ExperimentalLayoutApi::class)
@Composable
fun HomeScreen(
    tab: HomeTab, choose: (HomeTab) -> Unit, open: (Long) -> Unit, openAutomation: (Long) -> Unit, newTask: () -> Unit,
    openLocalhost: (LocalhostTarget) -> Unit, addComputer: () -> Unit, accounts: () -> Unit,
) {
    val model = LocalModel.current
    val overview = model.overview
    val botHome = overview?.dispatchDisabled == false
    // Scheduled tasks once the computer says they are on, as the bot's tab.
    val tabs = listOfNotNull(
        HomeTab.Bot.takeIf { botHome }, HomeTab.Tasks, HomeTab.Automations.takeIf { overview?.automationsDisabled == false },
        HomeTab.Tokens.takeIf { model.tokenUsageOn }, HomeTab.Settings,
    )
    // Scheduled tasks turned off while their tab was open: on the task list, not back on them if they come back on.
    val automationsOff = overview?.automationsDisabled == true
    LaunchedEffect(automationsOff) {
        if (automationsOff && tab == HomeTab.Automations) choose(HomeTab.Tasks)
    }
    // The same for the tokens, when the computer's token usage plugin is turned off.
    val tokensOff = overview != null && !model.tokenUsageOn
    LaunchedEffect(tokensOff) {
        if (tokensOff && tab == HomeTab.Tokens) choose(HomeTab.Tasks)
    }
    // Bot's tab is the task list while the bot is off.
    val shown = if (tab in tabs) tab else HomeTab.Tasks
    // The keyboard is up: the tab bar steps aside so the input sits right on it.
    val keyboard = WindowInsets.isImeVisible
    // A tab's saved state (a draft, the search) survives switching to another one and back.
    val saved = rememberSaveableStateHolder()
    val focusManager = LocalFocusManager.current
    val keyboardController = LocalSoftwareKeyboardController.current
    // The task list runs on under the tab bar, and scrolling it down slides the bar away (a little back up brings it back);
    // the other pages stop above it. Not with TalkBack, which needs the bar where it was.
    val density = LocalDensity.current
    var barHeight by remember { mutableIntStateOf(0) }
    var barHidden by remember { mutableStateOf(false) }
    LaunchedEffect(shown) { barHidden = false }
    val floats = shown == HomeTab.Tasks && !keyboard
    val talkBack = LocalContext.current.getSystemService(AccessibilityManager::class.java)?.isTouchExplorationEnabled == true
    val slide by animateFloatAsState(if (floats && barHidden && !talkBack) barHeight.toFloat() else 0f, tween(250), label = "tabBar")
    val threshold = with(density) { 24.dp.toPx() }
    val hidesBar = remember(threshold) { HidesTabBarOnScroll(threshold) { barHidden = it } }
    val barInset = with(density) { barHeight.toDp() }
    Box(Modifier.fillMaxSize().background(palette.bg)) {
        // The tab bar takes the navigation bar's inset, so the page above it doesn't pad for it again.
        Box(
            Modifier.fillMaxSize().then(if (keyboard) Modifier else Modifier.consumeWindowInsets(WindowInsets.navigationBars))
                .padding(bottom = if (floats || keyboard) 0.dp else barInset)
                .then(if (floats) Modifier.nestedScroll(hidesBar) else Modifier)
                .swipeDownHidesKeyboard(keyboard) {
                    focusManager.clearFocus()
                    keyboardController?.hide()
                },
        ) {
            CompositionLocalProvider(LocalTabBarInset provides if (floats) barInset else 0.dp) { saved.SaveableStateProvider(shown.name) {
                val bot = model.botRow
                when {
                    shown == HomeTab.Settings -> SettingsScreen(addComputer, accounts)
                    shown == HomeTab.Tokens -> TokensScreen()
                    shown == HomeTab.Automations -> AutomationsScreen(open = openAutomation)
                    overview == null -> Box(Modifier.fillMaxSize(), Alignment.Center) { CircularProgressIndicator(color = palette.green) }
                    shown == HomeTab.Tasks -> TaskListScreen(open = open, newTask = newTask)
                    // "All tasks" under the tasks at work means all of them, whatever project the list picked last.
                    // Keyed: what was typed for one computer's bot isn't restored into another's.
                    bot != null -> key(model.current?.id, bot.id) {
                        TaskScreen(bot.id, back = {}, openLocalhost = openLocalhost, home = BotHome(open) {
                            model.choose(null)
                            choose(HomeTab.Tasks)
                        })
                    }
                    else -> BotStartScreen()
                }
            } }
        }
        if (!keyboard) {
            Column(Modifier.align(Alignment.BottomCenter).fillMaxWidth().onSizeChanged { barHeight = it.height }.graphicsLayer { translationY = slide }) {
                if (shown != HomeTab.Settings) {
                    AppUpdateReminder()
                    NotificationReminder()
                }
                HomeTabBar(tabs, shown, choose)
            }
        }
    }
}

/** How much of the page's bottom the tab bar covers: the task list, which runs on under it, pads its end by this much. */
val LocalTabBarInset = compositionLocalOf { 0.dp }

/** Scrolling down slides the tab bar away, scrolling back up a little (or reaching the top) brings it back. */
private class HidesTabBarOnScroll(private val threshold: Float, private val hide: (Boolean) -> Unit) : NestedScrollConnection {
    /** How far it went the same way since it last turned; positive is on down the page. */
    private var run = 0f

    override fun onPostScroll(consumed: Offset, available: Offset, source: NestedScrollSource): Offset {
        val step = -consumed.y
        if (step == 0f) return Offset.Zero
        if ((step > 0) != (run > 0)) run = 0f
        run += step
        if (run > threshold) hide(true) else if (run < -threshold) hide(false)
        return Offset.Zero
    }
}

/**
 * A little swipe down anywhere puts the keyboard away, also where nothing scrolls: the tab bar is away while it is up. It
 * only watches, so the swipe still scrolls what is under it.
 */
internal fun Modifier.swipeDownHidesKeyboard(keyboard: Boolean, hide: () -> Unit) = pointerInput(keyboard) {
    if (!keyboard) return@pointerInput
    val far = 24.dp.toPx()
    awaitEachGesture {
        val down = awaitFirstDown(requireUnconsumed = false, pass = PointerEventPass.Initial)
        while (true) {
            val change = awaitPointerEvent(PointerEventPass.Initial).changes.firstOrNull { it.id == down.id } ?: break
            if (!change.pressed) break
            val moved = change.position - down.position
            if (moved.y > far && moved.y > abs(moved.x)) {
                hide()
                break
            }
        }
    }
}

/**
 * The tabs along the bottom (docs/design/mobile-tabbar): Duolo Bot on its own on the left, the others joined in one capsule,
 * icons only, floating over the page with a hairline and a shadow. The one shown is green on a faint capsule. Only the
 * first carries a number: what waits for you (the "N to confirm" above Duolo Bot's input, or the tasks that need you while
 * the bot is off). Scheduled tasks get a dot when one wants a look.
 */
@Composable
private fun HomeTabBar(tabs: List<HomeTab>, shown: HomeTab, choose: (HomeTab) -> Unit) {
    Row(
        // A little into the navigation bar's space, as the system's own bottom bars sit.
        Modifier.fillMaxWidth().background(palette.bg).padding(start = 16.dp, end = 16.dp, top = 6.dp)
            .padding(bottom = (WindowInsets.navigationBars.asPaddingValues().calculateBottomPadding() - 4.dp).coerceAtLeast(0.dp)),
        horizontalArrangement = Arrangement.spacedBy(12.dp), verticalAlignment = Alignment.CenterVertically,
    ) {
        if (HomeTab.Bot in tabs) {
            Box(Modifier.size(58.dp).glass(CircleShape), Alignment.Center) { TabItem(HomeTab.Bot, tabs, shown, choose, Modifier.fillMaxSize()) }
        }
        Row(Modifier.weight(1f).height(58.dp).glass(RoundedCornerShape(29.dp)).padding(horizontal = 5.dp), verticalAlignment = Alignment.CenterVertically) {
            tabs.filter { it != HomeTab.Bot }.forEach { TabItem(it, tabs, shown, choose, Modifier.weight(1f)) }
        }
    }
}

@Composable
private fun TabItem(tab: HomeTab, tabs: List<HomeTab>, shown: HomeTab, choose: (HomeTab) -> Unit, modifier: Modifier) {
    val model = LocalModel.current
    val t = model.t
    val on = tab == shown
    val color = if (on) palette.green else palette.tabIcon
    val (label, count, note) = when (tab) {
        HomeTab.Bot -> model.botPending.size.let { n -> Triple(t("mobile.menu.bot"), n, if (n > 0) t("bot.pendingCount", "n" to n) else null) }
        HomeTab.Tasks -> (if (tab == tabs.first()) model.rows.count { it.group == TaskRow.Group.Attention } else 0)
            .let { n -> Triple(t("mobile.menu.tasks"), n, if (n > 0) t("mobile.crew.attention", "count" to n) else null) }
        HomeTab.Automations -> model.automationsNeedingLook
            .let { n -> Triple(t("automation.title"), 0, if (n > 0) t("sidebar.needsYou", "count" to n) else null) }
        HomeTab.Tokens -> Triple(t("tokens.title"), 0, null)
        HomeTab.Settings -> Triple(t("settings.title"), 0, null)
    }
    Box(
        modifier.height(48.dp).clip(CircleShape)
            .then(if (on && tab != HomeTab.Bot) Modifier.background(palette.text.copy(alpha = 0.08f)) else Modifier)
            .clickable(role = Role.Tab) { choose(tab) }
            .semantics(mergeDescendants = true) {
                contentDescription = label
                selected = on
                note?.let { stateDescription = it }
            },
        Alignment.Center,
    ) {
        Box(Modifier.size(24.dp), Alignment.Center) {
            when (tab) {
                HomeTab.Bot -> DuoloGlyph(26.dp, color)
                HomeTab.Tasks -> Icon(R.drawable.ic_check_circle, size = 22.dp, tint = color)
                HomeTab.Automations -> Icon(R.drawable.ic_clock, size = 22.dp, tint = color)
                HomeTab.Tokens -> Icon(R.drawable.ic_chart, size = 24.dp, tint = color)
                HomeTab.Settings -> Icon(R.drawable.ic_gear, size = 22.dp, tint = color)
            }
            if (count > 0) {
                Box(
                    Modifier.align(Alignment.TopEnd).offset(x = 12.dp, y = (-8).dp).wrapContentSize(unbounded = true)
                        .defaultMinSize(18.dp, 18.dp).clip(RoundedCornerShape(9.dp)).background(palette.wait).padding(horizontal = 5.dp),
                    Alignment.Center,
                ) {
                    Text(
                        if (count > 99) "99+" else "$count", color = palette.bg, fontSize = 11.sp, fontWeight = FontWeight.SemiBold,
                        lineHeight = 13.sp, maxLines = 1,
                    )
                }
            } else if (note != null) {
                Box(Modifier.align(Alignment.TopEnd).offset(x = 4.dp, y = (-1).dp).size(8.dp).clip(CircleShape).background(palette.wait))
            }
        }
    }
}

/** The tab bar's glass: Compose can't blur what is behind, so a translucent fill, a hairline and a shadow (as designed). */
@Composable
private fun Modifier.glass(shape: Shape): Modifier {
    val dark = palette.dark
    val fill = if (dark) Color(0xFF262A32).copy(alpha = 0.92f) else Color.White.copy(alpha = 0.92f)
    val line = if (dark) Color.White.copy(alpha = 0.12f) else Color.Black.copy(alpha = 0.08f)
    return shadow(if (dark) 12.dp else 10.dp, shape, ambientColor = Color.Black, spotColor = Color.Black)
        .clip(shape).background(fill).border(0.5.dp, line, shape)
}

/**
 * The home screen before the computer has made Duolo Bot: its introduction and the input. What's said first asks the
 * computer for the bot and is said to it once it's there.
 */
@Composable
private fun BotStartScreen() {
    val model = LocalModel.current
    val t = model.t
    var draft by rememberSaveable { mutableStateOf("") }
    var moreOpen by rememberSaveable { mutableStateOf(false) }
    val focus = remember { FocusRequester() }
    val focusManager = LocalFocusManager.current
    // Said: the keyboard goes, and with it back the tab bar.
    val say: (String) -> Unit = {
        focusManager.clearFocus()
        model.tellBot(it, false)
    }
    val prefill: (String) -> Unit = {
        draft = it
        runCatching { focus.requestFocus() }
    }
    // The computer couldn't make the bot: what was said comes back to the input (see AppModel.openBot).
    val back = model.botIntent?.draft.orEmpty()
    LaunchedEffect(back) {
        if (back.isEmpty()) return@LaunchedEffect
        draft = back
        model.botIntent = null
    }
    // Said before the bot was there: shown until the computer has made it and it's said to the bot.
    val saying = model.botIntent?.say.orEmpty()
    Column(Modifier.fillMaxSize().background(palette.bg).statusBarsPadding().imePadding()) {
        BotHomeHeader()
        // The tab bar is away while the keyboard is up: a tap off the input brings it back.
        Box(
            Modifier.weight(1f).fillMaxWidth().pointerInput(Unit) { detectTapGestures { focusManager.clearFocus() } }.verticalScroll(rememberScrollState()),
            Alignment.Center,
        ) { BotIntro() }
        if (saying.isNotEmpty()) Box(Modifier.padding(start = 24.dp, end = 24.dp, bottom = 8.dp).alpha(0.6f)) { Bubble(saying) }
        LinkNotice()
        Column(Modifier.navigationBarsPadding()) {
            if (saying.isEmpty()) Box(Modifier.padding(top = 4.dp, bottom = 6.dp)) { BotSuggestions(say = say, prefill = prefill) }
            Composer(
                draft, { draft = it }, Modifier.padding(start = 16.dp, end = 16.dp, top = 4.dp, bottom = 8.dp), placeholder = t("bot.placeholder"),
                focus = focus, more = { moreOpen = true }, moreLabel = t("bot.panelCan"),
            ) { say(it) }
        }
    }
    if (moreOpen) BotMoreSheet(close = { moreOpen = false }) { entry -> if (entry.send) say(entry.say) else prefill(entry.say) }
}
