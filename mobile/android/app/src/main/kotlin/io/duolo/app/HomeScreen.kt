package io.duolo.app

import androidx.compose.foundation.background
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
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.unit.dp
import io.duolo.app.core.LocalhostTarget

/**
 * The home screen (docs/mobile.md): the chat with Duolo Bot, with the tasks at work in a row under its title, the task list
 * one level down ([tasks]) and everything else in the menu. With the bot turned off on the computer the task list is the
 * home screen.
 */
@Composable
fun HomeScreen(
    open: (Long) -> Unit, tasks: () -> Unit, newTask: () -> Unit, openLocalhost: (LocalhostTarget) -> Unit, addComputer: () -> Unit,
    settings: () -> Unit, automations: () -> Unit,
) {
    val model = LocalModel.current
    var menu by rememberSaveable { mutableStateOf(false) }
    val overview = model.overview
    val botHome = overview?.dispatchDisabled == false
    val bot = model.botRow
    Box(Modifier.fillMaxSize().background(palette.bg)) {
        when {
            overview == null -> Box(Modifier.fillMaxSize(), Alignment.Center) { CircularProgressIndicator(color = palette.green) }
            !botHome -> TaskListScreen(nested = false, back = {}, openMenu = { menu = true }, open = open, newTask = newTask)
            bot != null -> TaskScreen(bot.id, back = {}, openLocalhost = openLocalhost, home = BotHome({ menu = true }, open, tasks))
            else -> BotStartScreen { menu = true }
        }
        Menu(
            menu, { menu = false }, filtering = !botHome,
            tasks = { project ->
                model.choose(project)
                if (botHome) tasks()
            },
            addComputer, settings, automations,
        )
    }
}

/**
 * The home screen before the computer has made Duolo Bot: its introduction and the input. What's said first asks the
 * computer for the bot and is said to it once it's there.
 */
@Composable
private fun BotStartScreen(menu: () -> Unit) {
    val model = LocalModel.current
    val t = model.t
    var draft by rememberSaveable { mutableStateOf("") }
    var moreOpen by rememberSaveable { mutableStateOf(false) }
    val focus = remember { FocusRequester() }
    val prefill: (String) -> Unit = {
        draft = it
        runCatching { focus.requestFocus() }
    }
    Column(Modifier.fillMaxSize().background(palette.bg).statusBarsPadding().imePadding()) {
        BotHomeHeader(menu)
        Box(Modifier.weight(1f).fillMaxWidth().verticalScroll(rememberScrollState()), Alignment.Center) { BotIntro() }
        LinkNotice()
        Column(Modifier.navigationBarsPadding()) {
            Box(Modifier.padding(top = 4.dp, bottom = 6.dp)) { BotSuggestions(say = { model.tellBot(it, false) }, prefill = prefill) }
            Composer(
                draft, { draft = it }, Modifier.padding(start = 16.dp, end = 16.dp, top = 4.dp, bottom = 8.dp), placeholder = t("bot.placeholder"),
                focus = focus, more = { moreOpen = true },
            ) { model.tellBot(it, false) }
        }
    }
    if (moreOpen) BotMoreSheet(close = { moreOpen = false }) { entry -> if (entry.send) model.tellBot(entry.say, false) else prefill(entry.say) }
}
