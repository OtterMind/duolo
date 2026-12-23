package io.duolo.app

import androidx.compose.foundation.ScrollState
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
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
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.LocalTextStyle
import androidx.compose.material3.Slider
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.rememberModalBottomSheetState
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
import androidx.compose.ui.draw.rotate
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.platform.LocalSoftwareKeyboardController
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardCapitalization
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import io.duolo.app.core.AddingProject
import io.duolo.app.core.AgentOption
import io.duolo.app.core.Command
import io.duolo.app.core.Feature
import io.duolo.app.core.Localizer
import io.duolo.app.core.MessageImage
import io.duolo.app.core.ModelOverview
import io.duolo.app.core.ProjectOverview
import kotlin.math.roundToInt
import kotlinx.coroutines.delay

/** What a row of the new task opens. */
private enum class Pick { Project, Repos, Base, Writer, Model, Account, Reviewer, AddProject }

/**
 * A new task: the request on top, then two cards, "Where" and "Who", the blocks and words of the desktop's panel.
 * Each choice is a row that opens a sheet of its own, searchable when long: a menu can't fit long names, and a branch or
 * model may have to be typed. Same as iOS (NewTaskView.swift).
 */
@OptIn(ExperimentalLayoutApi::class)
@Composable
fun NewTaskScreen(initial: String, close: () -> Unit) {
    val model = LocalModel.current
    val t = model.t
    val overview = model.overview
    val focusManager = LocalFocusManager.current
    val keyboardController = LocalSoftwareKeyboardController.current
    val keyboard = WindowInsets.isImeVisible
    var prompt by rememberSaveable { mutableStateOf(initial) }
    /** The account and reviewer rows are shown. */
    var more by rememberSaveable { mutableStateOf(false) }
    var project by rememberSaveable { mutableStateOf<String?>(null) }
    /** The base of a project of one repository; null: the computer's default. */
    var base by rememberSaveable { mutableStateOf<String?>(null) }
    var writer by rememberSaveable { mutableStateOf<String?>(null) }
    var reviewer by rememberSaveable { mutableStateOf<String?>(null) }
    /** The writer's own account ([AccountOverview.id]); null: the one chosen for the agent. Not remembered. */
    var account by rememberSaveable { mutableStateOf<String?>(null) }
    /** The repositories of a project of several the task changes, the first one first (by their names in
     *  [ProjectOverview.repos]); null: the default ones. */
    var picked by rememberSaveable { mutableStateOf<List<String>?>(null) }
    /** The branch each of them starts from, when picked here; the others start from the project's default. */
    var bases by remember { mutableStateOf(emptyMap<String, String>()) }
    /** The new branch's name; empty: named from the request. */
    var branch by rememberSaveable { mutableStateOf("") }
    /** The writer's model ([ModelOverview.id]); null: its default. */
    var chosenModel by rememberSaveable { mutableStateOf<String?>(null) }
    var sending by remember { mutableStateOf(false) }
    var sheet by remember { mutableStateOf<Pick?>(null) }
    /** The folder of a project being added from here: picked once it is in. */
    var awaiting by rememberSaveable { mutableStateOf<String?>(null) }
    /** Images that go with the request. */
    var images by remember { mutableStateOf(emptyList<MessageImage>()) }
    val focus = remember { FocusRequester() }
    LaunchedEffect(Unit) { if (initial.isEmpty()) focus.requestFocus() }

    val chosen = overview?.projects?.firstOrNull { it.id == project } ?: model.defaultProject
    val agents = overview?.agents.orEmpty()
    val selectedWriter = writer?.takeIf { kind -> agents.any { it.kind == kind } }
    val selectedReviewer = reviewer?.takeIf { kind -> agents.any { it.kind == kind } }
    val writerKind = selectedWriter ?: overview?.writer.orEmpty()
    val reviewerKind = selectedReviewer ?: overview?.reviewer.orEmpty()
    fun agent(kind: String) = agents.firstOrNull { it.kind == kind }
    val multi = model.availability(Feature.MULTI_REPO).isAvailable
    // The repositories to choose from: a project of several, on a computer that takes them.
    val repos = chosen?.takeIf { !it.quick && multi }?.repos.orEmpty()
    // The repositories ticked, the first one first: those of the last task started in the project, else all of a small
    // project (as the computer does), else the first; never none.
    val last = chosen?.let { model.lastRepos(it.id) }?.filter { it in repos }?.ifEmpty { null }
    val ticked = (picked ?: last ?: if (repos.size <= 4) repos else repos.take(1)).filter { it in repos }.ifEmpty { repos.take(1) }
    val mainRepo = ticked.firstOrNull()
    // Each repository can start from a branch of its own (else only the first one's is sent).
    val eachBase = model.availability(Feature.REPO_BASES).isAvailable
    // Quick tasks have no git: no branches to pick or name.
    val hasGit = chosen?.quick != true
    // The branch the project's one repository starts new tasks from, as set on the computer; else the one checked out.
    val projectBase = chosen?.takeIf { it.repos.isEmpty() }?.repoBases?.values?.firstOrNull()
    val takesModel = model.availability(Feature.TASK_MODEL).isAvailable && chosen?.host == null
    val models = model.models(writerKind)
    var effort by rememberSaveable(writerKind, account, chosenModel, takesModel) { mutableStateOf<String?>(null) }
    var fast by rememberSaveable(writerKind, account, chosenModel, takesModel) { mutableStateOf<Boolean?>(null) }
    var persistent by rememberSaveable(writerKind, account, chosenModel, takesModel) { mutableStateOf(false) }
    // Quick tasks are a project the computer lists: the switch at the top goes to it and back.
    // Quick tasks: the one open, else this computer's. One on another host (WSL) is picked from the project list.
    val quicks = overview?.projects.orEmpty().filter { it.quick }
    val quickProject = model.currentProject?.takeIf { it.quick } ?: quicks.firstOrNull { it.host == null } ?: quicks.firstOrNull()
    // The writer's accounts to pick from: on this computer (a remote host's are its own), when it knows how and there
    // is more than one.
    val accounts = model.accounts?.agents?.firstOrNull { it.agent.kind == writerKind }?.accounts.orEmpty()
        .takeIf { it.size > 1 && chosen?.host == null && model.availability(Feature.TASK_ACCOUNT).isAvailable }
    LaunchedEffect(Unit) { model.loadAccounts() }
    // Only the current account's catalog is available on the phone.
    val tuning = models?.firstOrNull { if (chosenModel == null) it.default else it.id == chosenModel }
        ?.takeIf { takesModel && (account == null || accounts?.any { a -> a.id == account && a.chosen } == true) }
    val tuningPanel: (@Composable () -> Unit)? = if (tuning != null && (tuning.efforts.isNotEmpty() || tuning.defaultFast != null)) {
        {
            Column {
                ModelControls(t, tuning, effort, fast, persistent,
                    pick = { effort = it; persistent = false }, speed = { fast = it },
                    toggle = { persistent = !persistent }, reset = { effort = null; fast = null; persistent = false })
            }
        }
    } else null

    fun chooseProject(id: String) {
        if (id == project) return
        project = id
        base = null
        picked = null
        bases = emptyMap()
    }
    // A project added from here: picked once the computer has it.
    LaunchedEffect(overview?.projects?.map { it.id }, awaiting) {
        val folder = awaiting ?: return@LaunchedEffect
        val added = overview?.projects?.firstOrNull { it.name == folder && it.host == null } ?: return@LaunchedEffect
        chooseProject(added.id)
        awaiting = null
    }
    // Words or images alone: a screenshot is a request too.
    val ready = (prompt.isNotBlank() || images.isNotEmpty()) && !sending && chosen != null && writerKind.isNotEmpty() && model.preparingImages == 0

    Column(
        Modifier.fillMaxSize().background(palette.bg).statusBarsPadding().imePadding().navigationBarsPadding()
            .swipeDownHidesKeyboard(keyboard) {
                focusManager.clearFocus()
                keyboardController?.hide()
            },
    ) {
        Row(Modifier.fillMaxWidth().padding(start = 4.dp, end = 16.dp, top = 4.dp), verticalAlignment = Alignment.CenterVertically) {
            IconButton(R.drawable.ic_x, t("common.cancel"), onClick = close)
            Spacer(Modifier.weight(1f))
            Box(
                // Dimmed as a whole, its green too, when it can't send yet.
                Modifier.defaultMinSize(minHeight = 44.dp).alpha(if (ready) 1f else 0.45f).clip(RoundedCornerShape(22.dp)).background(palette.green).clickable(ready, role = Role.Button) {
                    val target = chosen ?: return@clickable
                    sending = true
                    val named = branch.trim()
                    val others = if (mainRepo == null) emptyList() else ticked.drop(1)
                    // The first repository's base goes as the task's; the others' only to a computer that takes them.
                    val mainBase = if (mainRepo != null) bases[mainRepo] else base
                    val command = Command.CreateTask(
                        target.id, prompt.trim(), base = mainBase.takeIf { hasGit }, writer = selectedWriter,
                        reviewer = selectedReviewer.takeUnless { overview?.reviewsDisabled == true }, images = images,
                        account = account.takeIf { accounts != null }, repo = mainRepo,
                        branch = named.takeIf { multi && hasGit && it.isNotEmpty() },
                        repos = others, model = chosenModel.takeIf { takesModel },
                        effort = (if (persistent) "persistent" else effort)?.takeIf { tuning?.efforts?.contains(it) == true },
                        fast = fast.takeIf { tuning?.defaultFast != null },
                        bases = if (eachBase) bases.filterKeys { it in others } else emptyMap(),
                    )
                    model.submit(command) { ok ->
                        sending = false
                        if (ok) {
                            if (mainRepo != null) model.rememberRepos(target.id, ticked)
                            // Showing one project: go to the new task's; showing all of them: stay.
                            if (model.currentProject != null) model.choose(target.id)
                            close()
                        }
                    }
                }.padding(horizontal = 20.dp, vertical = 10.dp),
                Alignment.Center,
            ) { Label(t("newTask.startButton"), weight = FontWeight.Medium, color = palette.onGreen) }
        }
        Column(Modifier.verticalScroll(rememberScrollState()).padding(start = 24.dp, end = 24.dp, top = 16.dp, bottom = 24.dp)) {
            if (quickProject != null) {
                val isQuick = chosen?.quick == true
                Segmented(listOf(false to t("newTask.modeProject"), true to t("newTask.modeQuick")), isQuick, Modifier.padding(bottom = 12.dp)) { on ->
                    if (on == isQuick) return@Segmented
                    if (on) {
                        chooseProject(quickProject.id)
                    } else {
                        // Back to the one the list shows picked, else the first.
                        val other = model.currentProject?.takeIf { !it.quick } ?: overview?.projects?.firstOrNull { !it.quick }
                        other?.let { chooseProject(it.id) }
                    }
                }
            }
            BasicTextField(
                prompt, { prompt = it }, Modifier.fillMaxWidth().defaultMinSize(minHeight = 120.dp).focusRequester(focus),
                textStyle = LocalTextStyle.current.copy(fontSize = 17.sp, lineHeight = 26.sp, color = palette.text), cursorBrush = SolidColor(palette.green),
            ) { field ->
                if (prompt.isEmpty()) Label(t("mobile.new.prompt"), size = 17.sp, color = palette.muted)
                field()
            }
            if (images.isNotEmpty() || model.preparingImages > 0) DraftImages(images) { gone -> images = images - gone }
            Row(verticalAlignment = Alignment.CenterVertically) {
                Spacer(Modifier.weight(1f))
                if (model.takesImages(null)) ImageButton(images) { images = images + it }
                VoiceButton { said, _ -> prompt = if (prompt.isEmpty()) said else "$prompt\n$said" }
            }
            CardHeading(t("newTask.where"))
            Column(Modifier.clip(RoundedCornerShape(14.dp)).background(palette.raised).padding(horizontal = 16.dp)) {
                OptionRow(t("newTask.project"), chosen?.let(model::label).orEmpty(), icon = if (chosen?.quick == true) R.drawable.ic_file_directory else R.drawable.ic_repo) {
                    sheet = Pick.Project
                }
                overview?.adding?.takeIf { it.isNotEmpty() }?.let { adding ->
                    Column(Modifier.padding(bottom = 8.dp), Arrangement.spacedBy(4.dp)) { adding.forEach { AddingLine(it) } }
                }
                if (repos.isNotEmpty()) {
                    OptionDivider()
                    OptionRow(t("newTask.scopeRepos"), ticked.joinToString(", ")) { sheet = Pick.Repos }
                } else if (hasGit) {
                    // A window's overview doesn't carry them: read for the project picked.
                    LaunchedEffect(chosen?.id) { chosen?.id?.let { model.loadBranches(it) } }
                    OptionDivider()
                    OptionRow(t("newTask.baseBranch"), base ?: projectBase ?: chosen?.branch?.ifEmpty { null } ?: t("model.default")) { sheet = Pick.Base }
                }
                if (hasGit && multi) {
                    OptionDivider()
                    val naming = remember { FocusRequester() }
                    // The whole row takes a tap, its label too.
                    Row(
                        Modifier.fillMaxWidth().defaultMinSize(minHeight = 52.dp)
                            .clickable(interactionSource = null, indication = null) { runCatching { naming.requestFocus() } },
                        Arrangement.spacedBy(12.dp), Alignment.CenterVertically,
                    ) {
                        val label = t("newTask.taskBranch")
                        Label(label, color = palette.muted, size = 15.sp, maxLines = 1)
                        BasicTextField(
                            branch, { branch = it }, Modifier.weight(1f).focusRequester(naming).semantics { contentDescription = label },
                            singleLine = true, cursorBrush = SolidColor(palette.green),
                            textStyle = LocalTextStyle.current.copy(fontSize = 15.sp, color = palette.text, textAlign = TextAlign.End),
                            keyboardOptions = KeyboardOptions(capitalization = KeyboardCapitalization.None, autoCorrectEnabled = false, imeAction = ImeAction.Done),
                        ) { field ->
                            Box(contentAlignment = Alignment.CenterEnd) {
                                if (branch.isEmpty()) Label(t("newTask.branchAuto"), size = 15.sp, color = palette.dim, maxLines = 1, align = TextAlign.End)
                                field()
                            }
                        }
                    }
                }
            }
            CardHeading(t("newTask.who"))
            Column(Modifier.clip(RoundedCornerShape(14.dp)).background(palette.raised).padding(horizontal = 16.dp)) {
                OptionRow(t("newTask.writerTitle"), model.agentName(writerKind), agent = agent(writerKind)) { sheet = Pick.Writer }
                if (takesModel) {
                    LaunchedEffect(writerKind) { model.loadModels(writerKind) }
                    OptionDivider()
                    val shown = chosenModel?.let { id -> models?.firstOrNull { it.id == id }?.label ?: id } ?: t("model.default")
                    OptionRow(t("model.title"), shown) { sheet = Pick.Model }
                    if (tuningPanel != null) {
                        OptionDivider()
                        tuningPanel()
                    }
                }
                val reviews = overview?.reviewsDisabled != true
                if (accounts != null || reviews) {
                    OptionDivider()
                    // What the settings folded away are, beside their row.
                    val at = accounts?.indexOfFirst { it.id == account } ?: -1
                    val summary = listOfNotNull(
                        accounts?.takeIf { at >= 0 }?.let { model.accountName(it[at], at) },
                        t("mobile.new.reviewedBy", "name" to model.agentName(reviewerKind)).takeIf { reviews },
                    ).joinToString(" · ").ifEmpty { t("accountPick.auto") }
                    Row(
                        Modifier.fillMaxWidth().clickable(role = Role.Button) { more = !more }.defaultMinSize(minHeight = 52.dp),
                        Arrangement.spacedBy(10.dp), Alignment.CenterVertically,
                    ) {
                        Label(t("newTask.moreSettings"), color = palette.muted, size = 15.sp, maxLines = 1)
                        Box(Modifier.weight(1f), Alignment.CenterEnd) {
                            if (!more) Label(summary, size = 15.sp, color = palette.dim, maxLines = 1, align = TextAlign.End)
                        }
                        Icon(R.drawable.ic_chevron_down, Modifier.rotate(if (more) 180f else 0f), 12.dp, palette.dim)
                    }
                    if (more) {
                        if (accounts != null) {
                            OptionDivider()
                            OptionRow(t("accountPick.title"), if (at < 0) t("accountPick.auto") else model.accountName(accounts[at], at)) { sheet = Pick.Account }
                            if (account != null) Label(t("accountPick.hint"), Modifier.padding(bottom = 8.dp), size = 13.sp, color = palette.muted)
                        }
                        if (reviews) {
                            OptionDivider()
                            OptionRow(t("newTask.reviewerTitle"), model.agentName(reviewerKind), agent = agent(reviewerKind)) { sheet = Pick.Reviewer }
                        }
                    }
                }
            }
            if (!model.computerOnline) Label(t("mobile.new.queued"), Modifier.padding(top = 8.dp), size = 14.sp, color = palette.muted)
        }
    }

    val dismiss = { sheet = null }
    when (sheet) {
        Pick.Project -> {
            ChoiceSheet(
                t("newTask.project"), overview?.projects.orEmpty().filter { !it.quick || quicks.size > 1 }.map {
                    ChoiceItem(it.id, model.label(it), it.repos.takeIf { r -> r.isNotEmpty() }?.joinToString(", "), if (it.quick) R.drawable.ic_file_directory else R.drawable.ic_repo)
                },
                chosen?.id, dismiss, search = t("newTask.searchProjects"),
                // Greyed out with why when the computer can't, not hidden: else it looks like there is no way to add one.
                pinned = {
                    val adds = model.availability(Feature.CREATE_PROJECT)
                    val color = if (adds.isAvailable) palette.greenText else palette.dim
                    Row(
                        Modifier.fillMaxWidth().clickable(adds.isAvailable, role = Role.Button) { sheet = Pick.AddProject }.defaultMinSize(minHeight = 52.dp),
                        Arrangement.spacedBy(10.dp), Alignment.CenterVertically,
                    ) {
                        Icon(R.drawable.ic_plus, size = 16.dp, tint = color)
                        Column {
                            Label(t("addProject.title"), weight = FontWeight.Medium, color = color)
                            adds.explanation(t)?.let { Label(it, size = 13.sp, color = palette.muted) }
                        }
                    }
                },
            ) { chooseProject(it) }
        }
        Pick.Repos -> chosen?.let { target ->
            ReposSheet(target, repos, eachBase, ticked, bases, dismiss, { picked = it }) { repo, picked -> bases = bases + (repo to picked) }
        }
        Pick.Base -> ChoiceSheet(
            t("newTask.baseBranch"), chosen?.let { model.branches(it) }.orEmpty().map { ChoiceItem(it, it) },
            base ?: projectBase ?: chosen?.branch, dismiss, search = t("newTask.searchBranches"), typed = { it },
        ) { base = it }
        Pick.Writer -> ChoiceSheet(t("newTask.writerTitle"), agents.map { ChoiceItem(it.kind, it.name, agent = it) }, writerKind, dismiss) { picked ->
            if (picked != writerKind) {
                account = null
                chosenModel = null
            }
            writer = picked
        }
        Pick.Model -> ChoiceSheet(
            t("model.title"),
            listOf(ChoiceItem("", t("model.default"))) + models.orEmpty().map { ChoiceItem(it.id, it.label, it.description.ifEmpty { null }) },
            chosenModel.orEmpty(), dismiss, search = t("model.search"), typed = { t("model.use", "model" to it) },
            note = when {
                models == null -> t("model.loading")
                models.isEmpty() -> t("model.hintNoList")
                else -> null
            },
            pinned = tuningPanel, staysOpen = true,
        ) { chosenModel = it.ifEmpty { null } }
        Pick.Account -> ChoiceSheet(
            t("accountPick.title"),
            listOf(ChoiceItem(AUTO, t("accountPick.auto"))) + accounts.orEmpty().mapIndexed { i, a -> ChoiceItem(a.id, model.accountName(a, i)) },
            account ?: AUTO, dismiss,
        ) { account = it.takeUnless { it == AUTO } }
        Pick.Reviewer -> ChoiceSheet(t("newTask.reviewerTitle"), agents.map { ChoiceItem(it.kind, it.name, agent = it) }, reviewerKind, dismiss) { reviewer = it }
        Pick.AddProject -> AddProjectSheet(dismiss) { awaiting = it }
        null -> {}
    }
}

/** A card's title above it. */
@Composable
private fun CardHeading(title: String) =
    Label(title.uppercase(), Modifier.padding(start = 4.dp, top = 20.dp, bottom = 8.dp).semantics { heading() }, size = 13.sp, weight = FontWeight.SemiBold, color = palette.muted)

/** One of a few, side by side. */
@Composable
private fun <T> Segmented(options: List<Pair<T, String>>, chosen: T, modifier: Modifier = Modifier, choose: (T) -> Unit) =
    Row(modifier.fillMaxWidth().clip(RoundedCornerShape(10.dp)).background(palette.raised).padding(3.dp)) {
        options.forEach { (value, label) ->
            val on = chosen == value
            Box(
                Modifier.weight(1f).clip(RoundedCornerShape(8.dp)).background(if (on) palette.bg else palette.raised)
                    .clickable(role = Role.Tab) { choose(value) }.semantics { selected = on }.defaultMinSize(minHeight = 40.dp),
                Alignment.Center,
            ) { Label(label, size = 14.sp, weight = if (on) FontWeight.Medium else FontWeight.Normal, maxLines = 1) }
        }
    }


@Composable
private fun ModelControls(
    t: Localizer, info: ModelOverview, effort: String?, fast: Boolean?, persistent: Boolean,
    pick: (String) -> Unit, speed: (Boolean) -> Unit, toggle: () -> Unit, reset: () -> Unit,
) {
    val steps = info.efforts.filterNot { it == "persistent" }
    val level = if (persistent) "persistent" else effort ?: info.defaultEffort
    val label = level?.let {
        val key = "model.effort.$it"
        t(key).takeUnless { name -> name == key } ?: it
    } ?: t("model.default")
    Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
        info.defaultFast?.let { inherited ->
            Label(t("model.fast"), size = 15.sp)
            Switch(fast ?: inherited, speed, Modifier.padding(start = 6.dp).semantics { contentDescription = t("model.fastHint") })
        }
        Spacer(Modifier.weight(1f))
        if (steps.isNotEmpty()) Label(label, color = palette.muted, size = 15.sp)
        Spacer(Modifier.weight(1f))
        TextButton(onClick = reset, modifier = Modifier.semantics { contentDescription = t("model.effort.reset") }) {
            Text("↺", fontSize = 22.sp)
        }
    }
    Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
        if (steps.size > 1) {
            Slider(
                value = (if (persistent) steps.lastIndex else steps.indexOfFirst { it == level }.coerceAtLeast(0)).toFloat(),
                onValueChange = { pick(steps[it.roundToInt()]) }, steps = steps.size - 2,
                valueRange = 0f..steps.lastIndex.toFloat(),
                modifier = Modifier.weight(1f).semantics { contentDescription = t("model.effort"); stateDescription = label },
            )
        } else if (steps.isNotEmpty()) {
            TextButton(onClick = { pick(steps.first()) }) { Text(t("model.effort")) }
        }
        if ("persistent" in info.efforts) {
            TextButton(onClick = toggle, modifier = Modifier.semantics { contentDescription = t("model.effort.persistent"); selected = persistent }) {
                Text("∞", fontSize = 22.sp, color = if (persistent) palette.green else palette.muted)
            }
        }
    }
}

/** "Auto" in the account picker: no account is the empty id (the default account's). */
private const val AUTO = "\u0000auto"

@Composable
private fun OptionDivider() = Box(Modifier.fillMaxWidth().height(1.dp).background(palette.line))

/** One choice: what it is on the left, what is chosen on the right, the whole row opening its sheet. */
@Composable
private fun OptionRow(label: String, value: String, icon: Int? = null, agent: AgentOption? = null, open: () -> Unit) = Row(
    Modifier.fillMaxWidth().clickable(role = Role.Button, onClick = open).defaultMinSize(minHeight = 52.dp),
    Arrangement.spacedBy(10.dp),
    Alignment.CenterVertically,
) {
    Label(label, color = palette.muted, size = 15.sp, maxLines = 1)
    // The values line up on the right, before the chevrons.
    Row(Modifier.weight(1f), Arrangement.spacedBy(8.dp, Alignment.End), Alignment.CenterVertically) {
        if (agent != null) AgentMark(agent, 16.dp)
        if (icon != null) Icon(icon, size = 14.dp, tint = palette.dim)
        Label(value, Modifier.weight(1f, fill = false), size = 15.sp, maxLines = 1, align = TextAlign.End)
    }
    Icon(R.drawable.ic_chevron_right, size = 12.dp, tint = palette.dim)
}

/** One thing to choose in a [ChoiceSheet]. */
private data class ChoiceItem(val id: String, val title: String, val detail: String? = null, val icon: Int? = null, val agent: AgentOption? = null)

/**
 * A list to choose one from: searchable when long, or when what is wanted may be typed ([typed] words the row that uses the
 * words searched for).
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun ChoiceSheet(
    title: String,
    items: List<ChoiceItem>,
    chosen: String?,
    dismiss: () -> Unit,
    search: String? = null,
    typed: ((String) -> String)? = null,
    note: String? = null,
    /** An action kept in view above the list however long it is, such as adding a project. */
    pinned: (@Composable () -> Unit)? = null,
    staysOpen: Boolean = false,
    choose: (String) -> Unit,
) {
    val t = LocalModel.current.t
    var query by remember { mutableStateOf("") }
    val words = query.trim()
    val shown = if (words.isEmpty()) items else items.filter { it.title.contains(words, ignoreCase = true) || it.id.contains(words, ignoreCase = true) }
    val searchable = search != null && (items.size > 7 || typed != null)
    val searching = remember { FocusRequester() }
    // Nothing listed to choose: what is wanted is typed, so the keyboard is up already.
    // Asked only once the list had a moment to arrive, so a list on its way isn't covered by the keyboard.
    LaunchedEffect(items.size) {
        if (searchable && typed != null && items.size <= 1) {
            delay(700)
            runCatching { searching.requestFocus() }
        }
    }
    val focus = LocalFocusManager.current
    val pick = { id: String ->
        choose(id)
        if (staysOpen) {
            query = ""
            focus.clearFocus()
        } else dismiss()
    }
    DuoloSheet(dismiss, sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = items.size > 7 || typed != null)) {
        Row(Modifier.fillMaxWidth().padding(start = 24.dp, end = 8.dp), verticalAlignment = Alignment.CenterVertically) {
            Label(title, Modifier.weight(1f).semantics { heading() }, size = 18.sp, weight = FontWeight.SemiBold)
            if (staysOpen) {
                TextButton(onClick = dismiss) { Text(t("common.done")) }
            } else {
                IconButton(R.drawable.ic_x, t("common.cancel"), onClick = dismiss)
            }
        }
        if (pinned != null) {
            Box(Modifier.padding(horizontal = 24.dp)) { pinned() }
            Box(Modifier.padding(horizontal = 24.dp).fillMaxWidth().height(1.dp).background(palette.line))
        }
        if (searchable && search != null) {
            Row(
                // The whole box takes a tap, not just its line of text.
                Modifier.padding(horizontal = 16.dp, vertical = 8.dp).fillMaxWidth().clip(RoundedCornerShape(10.dp)).background(palette.raised)
                    .clickable(interactionSource = null, indication = null) { runCatching { searching.requestFocus() } }
                    .defaultMinSize(minHeight = 44.dp).padding(horizontal = 12.dp),
                Arrangement.spacedBy(8.dp), Alignment.CenterVertically,
            ) {
                Icon(R.drawable.ic_search, size = 16.dp, tint = palette.dim)
                BasicTextField(
                    query, { query = it }, Modifier.weight(1f).focusRequester(searching).semantics { contentDescription = search }, singleLine = true,
                    textStyle = LocalTextStyle.current.copy(fontSize = 16.sp, color = palette.text), cursorBrush = SolidColor(palette.green),
                    keyboardOptions = KeyboardOptions(autoCorrectEnabled = false, imeAction = ImeAction.Done),
                    keyboardActions = KeyboardActions(onDone = {
                        if (typed != null && words.isNotEmpty() && shown.isEmpty()) pick(words) else if (shown.size == 1) pick(shown[0].id)
                    }),
                ) { field ->
                    if (query.isEmpty()) Label(search, color = palette.dim, maxLines = 1)
                    field()
                }
            }
        }
        LazyColumn(Modifier.fillMaxWidth().padding(horizontal = 24.dp), contentPadding = androidx.compose.foundation.layout.PaddingValues(bottom = 24.dp)) {
            if (note != null) item { Label(note, Modifier.padding(vertical = 8.dp), size = 14.sp, color = palette.muted) }
            if (typed != null && words.isNotEmpty() && items.none { it.id == words }) {
                item { ChoiceLine(ChoiceItem(words, typed(words), icon = R.drawable.ic_pencil), false) { pick(words) } }
            }
            items(shown, key = { it.id }) { item -> ChoiceLine(item, item.id == chosen) { pick(item.id) } }
        }
    }
}

@Composable
private fun ChoiceLine(item: ChoiceItem, on: Boolean, pick: () -> Unit) = Row(
    Modifier.fillMaxWidth().clickable(role = Role.RadioButton, onClick = pick).semantics { selected = on }.defaultMinSize(minHeight = 52.dp),
    Arrangement.spacedBy(12.dp),
    Alignment.CenterVertically,
) {
    if (item.agent != null) AgentMark(item.agent, 20.dp)
    if (item.icon != null) Icon(item.icon, size = 16.dp, tint = palette.dim)
    Column(Modifier.weight(1f).padding(vertical = 6.dp)) {
        Label(item.title, maxLines = 2)
        if (item.detail != null) Label(item.detail, size = 13.sp, color = palette.muted, maxLines = 2)
    }
    if (on) Icon(R.drawable.ic_check, size = 16.dp, tint = palette.greenText)
}

/** The repositories a new task changes, ticked, the first one first; each with the branch it starts from. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun ReposSheet(
    project: ProjectOverview,
    repos: List<String>,
    eachBase: Boolean,
    ticked: List<String>,
    bases: Map<String, String>,
    dismiss: () -> Unit,
    change: (List<String>) -> Unit,
    chooseBase: (String, String) -> Unit,
) {
    val model = LocalModel.current
    val t = model.t
    // The repository whose base is being picked.
    var picking by remember { mutableStateOf<String?>(null) }
    // The ticked ones first, in their order, then the others as the project lists them.
    val shown = ticked + repos.filter { it !in ticked }
    fun base(repo: String) = bases[repo] ?: project.repoBases[repo] ?: t("model.default")
    DuoloSheet(dismiss, sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true)) {
        Row(Modifier.fillMaxWidth().padding(start = 24.dp, end = 12.dp), verticalAlignment = Alignment.CenterVertically) {
            Label(t("newTask.scopeRepos"), Modifier.weight(1f).semantics { heading() }, size = 18.sp, weight = FontWeight.SemiBold)
            Box(Modifier.clip(RoundedCornerShape(22.dp)).clickable(role = Role.Button, onClick = dismiss).defaultMinSize(minHeight = 44.dp).padding(horizontal = 12.dp), Alignment.Center) {
                Label(t("common.done"), weight = FontWeight.Medium, color = palette.greenText)
            }
        }
        LazyColumn(Modifier.fillMaxWidth().padding(horizontal = 24.dp), contentPadding = androidx.compose.foundation.layout.PaddingValues(bottom = 24.dp)) {
            items(shown, key = { it }) { repo ->
                val on = repo in ticked
                val first = ticked.firstOrNull() == repo
                Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    Row(
                        // The last one ticked stays: a task changes at least one.
                        Modifier.weight(1f).clickable(enabled = !(on && ticked.size == 1), role = Role.Checkbox) { change(if (on) ticked - repo else ticked + repo) }
                            .semantics { selected = on }.defaultMinSize(minHeight = 52.dp),
                        Arrangement.spacedBy(12.dp), Alignment.CenterVertically,
                    ) {
                        Icon(if (on) R.drawable.ic_check_circle_fill else R.drawable.ic_circle, size = 20.dp, tint = if (on) palette.greenText else palette.dim)
                        Label(repo, Modifier.weight(1f, fill = false), maxLines = 1)
                        if (first && ticked.size > 1) {
                            Label(
                                t("newTask.scopeFirst"), Modifier.clip(RoundedCornerShape(10.dp)).background(palette.raised).padding(horizontal = 6.dp, vertical = 2.dp),
                                size = 12.sp, weight = FontWeight.Medium, color = palette.muted,
                            )
                        }
                    }
                    if (on && (first || eachBase)) {
                        val label = t("newTask.repoBaseBranch", "repo" to repo)
                        Row(
                            Modifier.clickable(role = Role.Button) { picking = repo; model.loadBranches(project.id, repo) }
                                .semantics { contentDescription = "$label: ${base(repo)}" }.defaultMinSize(minHeight = 44.dp),
                            Arrangement.spacedBy(4.dp), Alignment.CenterVertically,
                        ) {
                            Label(base(repo), size = 14.sp, color = palette.muted, maxLines = 1)
                            Icon(R.drawable.ic_chevron_right, size = 12.dp, tint = palette.dim)
                        }
                    }
                    if (on && !first) IconButton(R.drawable.ic_arrow_up, t("newTask.moveFirst")) { change(listOf(repo) + (ticked - repo)) }
                }
            }
            item {
                Label(
                    if (ticked.size > 1) t("newTask.scopeResult", "repos" to ticked.joinToString(", ")) else t("mobile.new.firstHint"),
                    Modifier.padding(top = 12.dp), size = 14.sp, color = palette.muted,
                )
            }
        }
    }
    picking?.let { repo ->
        ChoiceSheet(
            t("newTask.repoBaseBranch", "repo" to repo), model.branches(project, repo).map { ChoiceItem(it, it) },
            bases[repo] ?: project.repoBases[repo], { picking = null }, search = t("newTask.searchBranches"), typed = { it },
        ) { chooseBase(repo, it) }
    }
}

/** How a project is added from the phone. */
private enum class Source { Folder, Clone, Create }

/**
 * Adds a project on the computer: a folder already on it (browsed from here), a clone of one repository or several (one
 * project), or a new empty folder. [added] gets the folder it goes to.
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun AddProjectSheet(dismiss: () -> Unit, added: (String) -> Unit) {
    val model = LocalModel.current
    val t = model.t
    // More ways than a single clone or an empty folder.
    val more = model.availability(Feature.PROJECT_SOURCES).isAvailable
    val sources = if (more) listOf(Source.Folder, Source.Clone, Source.Create) else listOf(Source.Clone, Source.Create)
    var source by rememberSaveable { mutableStateOf<Source?>(null) }
    val picked = source ?: sources[0]
    var urls by rememberSaveable { mutableStateOf(listOf("")) }
    var folder by rememberSaveable { mutableStateOf("") }
    var sending by remember { mutableStateOf(false) }
    val focus = remember { FocusRequester() }
    LaunchedEffect(picked) { if (picked != Source.Folder) runCatching { focus.requestFocus() } }
    val list = urls.map { it.trim() }.filter { it.isNotEmpty() }
    val ready = !sending && model.computerOnline && if (picked == Source.Clone) list.isNotEmpty() else folder.isNotBlank()
    fun submit(command: Command, goesTo: String) {
        // Once: a second tap while the first is on its way would add it twice.
        if (sending) return
        sending = true
        model.submit(command) { ok ->
            sending = false
            if (ok) {
                added(goesTo)
                dismiss()
            }
        }
    }
    DuoloSheet(dismiss, sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true)) {
        // The forms scroll, so their button stays reachable above the keyboard; the folder list scrolls on its own.
        val scroll = if (picked == Source.Folder) Modifier else Modifier.verticalScroll(rememberScrollState())
        Column(Modifier.imePadding().then(scroll).padding(start = 24.dp, end = 24.dp, bottom = 24.dp), Arrangement.spacedBy(16.dp)) {
            Label(t("addProject.title"), Modifier.semantics { heading() }, size = 18.sp, weight = FontWeight.SemiBold)
            val titles = mapOf(Source.Folder to t("mobile.addProject.sourceFolder"), Source.Clone to t("addProject.sourceClone"), Source.Create to t("addProject.sourceScratch"))
            Segmented(sources.map { it to titles.getValue(it) }, picked) { source = it }
            when (picked) {
                Source.Folder -> FolderBrowser(adds = !sending && model.computerOnline) { path ->
                    val name = path.split('/', '\\').lastOrNull { it.isNotEmpty() } ?: path
                    submit(Command.CreateProject(path = path), name)
                }
                Source.Clone -> {
                    // One for each address after the first: the one added takes the typing.
                    val fields = remember(urls.size) { List(urls.size) { FocusRequester() } }
                    LaunchedEffect(urls.size) { if (urls.size > 1) runCatching { fields.last().requestFocus() } }
                    urls.forEachIndexed { at, url ->
                        Row(verticalAlignment = Alignment.CenterVertically) {
                            Field(t("addProject.repoUrl"), url, Modifier.weight(1f).focusRequester(if (at == 0) focus else fields[at]), KeyboardType.Uri) { typed ->
                                // Several addresses pasted at once go one to a line.
                                val lines = typed.lines().map { it.trim() }.filter { it.isNotEmpty() }
                                urls = if (more && lines.size > 1) urls.take(at) + lines + urls.drop(at + 1) else urls.toMutableList().also { it[at] = typed }
                            }
                            if (urls.size > 1) IconButton(R.drawable.ic_x, t("addProject.removeUrl")) { urls = urls.filterIndexed { i, _ -> i != at } }
                        }
                    }
                    if (more) {
                        Row(
                            Modifier.clickable(role = Role.Button) { urls = urls + "" }.defaultMinSize(minHeight = 44.dp),
                            Arrangement.spacedBy(8.dp), Alignment.CenterVertically,
                        ) {
                            Icon(R.drawable.ic_plus, size = 14.dp, tint = palette.greenText)
                            Label(t("addProject.addUrl"), size = 15.sp, weight = FontWeight.Medium, color = palette.greenText)
                        }
                    }
                    Field(t(if (list.size > 1) "addProject.name" else "mobile.addProject.nameOptional"), folder) { folder = it }
                    Label(t("mobile.addProject.where"), size = 14.sp, color = palette.muted)
                    BigButton(if (list.size > 1) t("mobile.addProject.cloneCount", "count" to list.size.toString()) else t("addProject.cloneAction"), enabled = ready) {
                        val name = folder.trim().ifEmpty { null }
                        if (list.size > 1) {
                            // As the computer names the folder of several: the name given, else after the first one.
                            submit(Command.CreateProject(name, urls = list), name ?: list.first().let(::repoName)?.let { "$it-workspace" }.orEmpty())
                        } else {
                            submit(Command.CreateProject(name, list.first()), name ?: repoName(list.first()).orEmpty())
                        }
                    }
                }
                Source.Create -> {
                    Field(t("addProject.folderName"), folder, Modifier.focusRequester(focus)) { folder = it }
                    Label(t("mobile.addProject.where"), size = 14.sp, color = palette.muted)
                    BigButton(t("addProject.createAction"), enabled = ready) {
                        val name = folder.trim()
                        submit(Command.CreateProject(name), name)
                    }
                }
            }
        }
    }
}

/** The folders of the computer, browsed one at a time, from the user's home folder: one is added as a project, when
 *  [adds] (the computer is online and nothing is being added yet). */
@Composable
private fun FolderBrowser(adds: Boolean, add: (String) -> Unit) {
    val model = LocalModel.current
    val t = model.t
    LaunchedEffect(Unit) { model.browseFolders() }
    val listing = model.folderListing
    if (listing == null) {
        Row(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalAlignment = Alignment.CenterVertically) {
            CircularProgressIndicator(Modifier.size(14.dp), color = palette.muted, strokeWidth = 1.5.dp)
            Label(t(if (model.computerOnline) "mobile.addProject.reading" else "error.computerOffline"), size = 14.sp, color = palette.muted)
        }
        return
    }
    Column {
        // Cut at the start, as on iOS: the end names the folder being looked at.
        Text(
            listing.path, Modifier.padding(bottom = 4.dp), color = palette.muted, fontSize = 13.sp, lineHeight = 19.5.sp, maxLines = 1,
            overflow = TextOverflow.StartEllipsis,
        )
        // Another folder starts at its top, not where the one before was scrolled to.
        val scroll = remember(listing.path) { ScrollState(0) }
        Column(Modifier.heightIn(max = 420.dp).verticalScroll(scroll)) {
            listing.parent?.let { parent ->
                Row(
                    Modifier.fillMaxWidth().clickable(role = Role.Button) { model.browseFolders(parent) }.defaultMinSize(minHeight = 52.dp),
                    Arrangement.spacedBy(12.dp), Alignment.CenterVertically,
                ) {
                    Icon(R.drawable.ic_arrow_up, size = 16.dp, tint = palette.dim)
                    Label(t("mobile.addProject.up"))
                }
            }
            val error = listing.error
            if (error != null) {
                Label(t("error.$error", "path" to listing.path), Modifier.padding(vertical = 8.dp), size = 14.sp, color = palette.bad)
            } else if (listing.folders.isEmpty()) {
                Label(t("mobile.addProject.noFolders"), Modifier.padding(vertical = 8.dp), size = 14.sp, color = palette.muted)
            }
            listing.folders.forEach { entry ->
                Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    Row(
                        // A repository is added as it is (nothing in it to browse); any other folder opens.
                        Modifier.weight(1f).clickable(!entry.repo || adds, role = Role.Button) { if (entry.repo) add(entry.path) else model.browseFolders(entry.path) }.defaultMinSize(minHeight = 52.dp),
                        Arrangement.spacedBy(12.dp), Alignment.CenterVertically,
                    ) {
                        Icon(if (entry.repo) R.drawable.ic_repo else R.drawable.ic_file_directory, size = 16.dp, tint = palette.dim)
                        Label(entry.name, Modifier.weight(1f), maxLines = 1)
                        if (!entry.repo) Icon(R.drawable.ic_chevron_right, size = 12.dp, tint = palette.dim)
                    }
                    if (entry.repo) {
                        val label = t("mobile.addProject.addNamed", "name" to entry.name)
                        BigButton(t("mobile.addProject.add"), Modifier.width(96.dp).semantics { contentDescription = label }, primary = false, small = true, enabled = adds) { add(entry.path) }
                    }
                }
            }
        }
        if (listing.error == null && listing.parent != null) {
            BigButton(t("mobile.addProject.addThis"), Modifier.padding(top = 12.dp), enabled = adds) { add(listing.path) }
        }
    }
}


/** The repository's name in a clone URL, as git names the folder (`…/shop.git` → `shop`). */
internal fun repoName(url: String): String? =
    url.trim().trimEnd('/').split('/', ':').lastOrNull().orEmpty().removeSuffix(".git").ifEmpty { null }

@Composable
private fun Field(placeholder: String, value: String, modifier: Modifier = Modifier, type: KeyboardType = KeyboardType.Text, change: (String) -> Unit) =
    BasicTextField(
        value, change,
        modifier.fillMaxWidth().clip(RoundedCornerShape(12.dp)).background(palette.raised).defaultMinSize(minHeight = 50.dp)
            .padding(horizontal = 14.dp, vertical = 14.dp).semantics { contentDescription = placeholder },
        singleLine = true, cursorBrush = SolidColor(palette.green),
        textStyle = LocalTextStyle.current.copy(fontSize = 16.sp, color = palette.text),
        keyboardOptions = KeyboardOptions(capitalization = KeyboardCapitalization.None, autoCorrectEnabled = false, keyboardType = type, imeAction = ImeAction.Done),
    ) { field ->
        if (value.isEmpty()) Label(placeholder, color = palette.dim, maxLines = 1)
        field()
    }

/** A project being added on the computer: how far its clone is, or why it couldn't be. */
@Composable
internal fun AddingLine(adding: AddingProject) {
    val t = LocalModel.current.t
    Row(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalAlignment = Alignment.CenterVertically) {
        val error = adding.error
        if (error != null) {
            Icon(R.drawable.ic_alert, size = 14.dp, tint = palette.bad)
            Label(t("mobile.adding.failed", "name" to adding.name, "error" to error), size = 13.sp, color = palette.bad)
        } else {
            CircularProgressIndicator(Modifier.size(12.dp), color = palette.muted, strokeWidth = 1.5.dp)
            val percent = adding.percent
            Label(
                if (percent != null) t("mobile.adding.percent", "name" to adding.name, "percent" to percent.toString()) else t("mobile.adding.cloning", "name" to adding.name),
                size = 13.sp, color = palette.muted,
            )
        }
    }
}
