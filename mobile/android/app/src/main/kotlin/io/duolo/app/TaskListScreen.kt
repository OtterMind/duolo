package io.duolo.app

import io.duolo.app.core.Command
import io.duolo.app.core.Feature
import io.duolo.app.core.Fold
import io.duolo.app.core.OutboxItem
import io.duolo.app.core.SyncEngine
import io.duolo.app.core.TaskOverview
import io.duolo.app.core.TaskRow
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.defaultMinSize
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.LocalTextStyle
import androidx.compose.material3.SwipeToDismissBox
import androidx.compose.material3.SwipeToDismissBoxValue
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.rememberSwipeToDismissBoxState
import androidx.compose.material3.pulltorefresh.PullToRefreshBox
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableLongStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch

/** The heading of the group in the task list and the tasks at work. */
val TaskRow.Group.key
    get() = when (this) {
        TaskRow.Group.Attention -> "mobile.filter.attention"
        TaskRow.Group.Active -> "mobile.filter.active"
        TaskRow.Group.Done -> "mobile.filter.done"
    }

/**
 * The task list: every project's tasks by default, grouped into needs you, in progress and done; the title picks one
 * project. It is the Tasks tab of the home screen ([HomeScreen]). Swipe a row left to close the task, right to answer it
 * when it waits for your choice.
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun TaskListScreen(open: (Long) -> Unit, newTask: () -> Unit) {
    val model = LocalModel.current
    val t = model.t
    val scope = rememberCoroutineScope()
    var searching by rememberSaveable { mutableStateOf(false) }
    var query by rememberSaveable { mutableStateOf("") }
    var refreshing by remember { mutableStateOf(false) }
    // 右滑要回答的任务；左滑要关闭的任务，确认后关闭。
    var answering by rememberSaveable { mutableStateOf<Long?>(null) }
    var closing by remember { mutableStateOf<TaskOverview?>(null) }
    var addingProject by remember { mutableStateOf(false) }
    /** The folder of a project being added from here: shown once it is in. */
    var awaiting by rememberSaveable { mutableStateOf<String?>(null) }
    /** The automations whose folded tasks are shown ([Fold.id]). */
    var openFolds by rememberSaveable { mutableStateOf(listOf<String>()) }
    if (addingProject) AddProjectSheet({ addingProject = false }) { awaiting = it }
    // A project added from here: its tasks are shown once the computer has it.
    LaunchedEffect(model.projects.map { it.id }, awaiting) {
        val folder = awaiting ?: return@LaunchedEffect
        val added = model.projects.firstOrNull { it.name == folder && it.host == null } ?: return@LaunchedEffect
        model.choose(added.id)
        awaiting = null
    }

    val project = model.currentProject
    val all = model.rowsIn(project?.id)
    val q = query.trim()
    val visible = all.filter { row ->
        q.isEmpty() || listOf(model.title(row.task), row.detail, row.task.branch, model.project(row.task.project)?.name.orEmpty())
            .any { it.contains(q, ignoreCase = true) }
    }
    // The tasks automations started are folded, one fold per automation; searching shows every match as it is.
    val (unfolded, folds) = if (q.isEmpty()) TaskRow.fold(all) else visible to emptyList()
    // Grouped tasks: the order of the groups and within each group is the one TaskRow.rows sorted.
    val sections = TaskRow.Group.entries.map { group -> group to unfolded.filter { it.group == group } }.filter { it.second.isNotEmpty() }
    // 电脑还没收到的新任务，也要看得到。
    val waiting = model.outbox.filter { item ->
        val create = item.command as? Command.CreateTask
        q.isEmpty() && create != null && (project == null || create.project == project.id)
    }

    Box(Modifier.fillMaxSize().background(palette.bg)) {
        Column(Modifier.fillMaxSize().statusBarsPadding()) {
            if (searching) {
                SearchBar(query, { query = it }) {
                    query = ""
                    searching = false
                }
            } else {
                Header(search = { searching = true }, newTask = newTask, addProject = { addingProject = true })
            }
            model.overview?.adding?.takeIf { it.isNotEmpty() }?.let { adding ->
                Column(Modifier.padding(horizontal = 20.dp).padding(bottom = 8.dp), Arrangement.spacedBy(4.dp)) { adding.forEach { AddingLine(it) } }
            }
            LinkNotice()
            if (model.overview == null) {
                Box(Modifier.weight(1f).fillMaxWidth(), Alignment.Center) { CircularProgressIndicator(color = palette.green) }
            } else {
                PullToRefreshBox(
                    refreshing,
                    onRefresh = {
                        refreshing = true
                        scope.launch {
                            model.refresh()
                            refreshing = false
                        }
                    },
                    Modifier.weight(1f).fillMaxWidth(),
                ) {
                    LazyColumn(Modifier.fillMaxSize(), contentPadding = PaddingValues(bottom = 16.dp + LocalTabBarInset.current)) {
                        items(waiting, { it.id }) { PendingRow(it) }
                        @Composable
                        fun taskRow(row: TaskRow, indent: Boolean = false) = SwipeRow(
                            canAnswer = row.state == TaskRow.State.NeedsYou && row.task.prompt != null,
                            answer = { answering = row.id },
                            close = { closing = row.task },
                        ) { TaskRowView(row, showProject = project == null, indent = indent) { open(row.id) } }
                        for ((group, rows) in sections) {
                            item(group) { GroupHeading(t(group.key), rows.size) }
                            items(rows, { it.id }) { taskRow(it) }
                        }
                        if (folds.isNotEmpty()) item("folds") { GroupHeading(t("automation.title"), folds.size) }
                        for (fold in folds) {
                            val shown = fold.id in openFolds
                            item("fold:" + fold.id) {
                                FoldRowView(fold, shown, showProject = project == null) {
                                    openFolds = if (shown) openFolds - fold.id else openFolds + fold.id
                                }
                            }
                            if (shown) items(fold.rows, { it.id }) { taskRow(it, indent = true) }
                        }
                        // The computer sends the tasks that need you, are at work or changed lately; older ones a page at a time.
                        if (model.hasOlderTasks) item("older") {
                            Row(
                                Modifier.fillMaxWidth().heightIn(min = 48.dp).clickable(enabled = !model.loadingOlder, role = Role.Button) {
                                    model.loadOlderTasks()
                                },
                                Arrangement.spacedBy(8.dp, Alignment.CenterHorizontally), Alignment.CenterVertically,
                            ) {
                                if (model.loadingOlder) CircularProgressIndicator(Modifier.size(16.dp), color = palette.green, strokeWidth = 2.dp)
                                Label(t("mobile.olderTasks"), size = 15.sp, weight = FontWeight.Medium, color = palette.greenText)
                            }
                        }
                        if (visible.isEmpty() && waiting.isEmpty() && !model.hasOlderTasks) item {
                            Column(Modifier.fillMaxWidth().padding(40.dp), Arrangement.spacedBy(6.dp), Alignment.CenterHorizontally) {
                                Label(t(if (all.isEmpty()) "sidebar.noTasks" else "mobile.empty.filtered"), weight = FontWeight.Medium)
                                if (all.isEmpty()) Label(t("mobile.empty.hint"), size = 14.sp, color = palette.muted, align = TextAlign.Center)
                                // No project yet: adding one is the first thing to do.
                                if (model.projects.all { it.quick } && model.availability(Feature.CREATE_PROJECT).isAvailable) {
                                    BigButton(t("addProject.title"), Modifier.padding(top = 10.dp).width(200.dp), small = true) { addingProject = true }
                                }
                            }
                        }
                    }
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

@Composable
private fun GroupHeading(title: String, count: Int) = Label(
    "$title · $count", Modifier.fillMaxWidth().padding(start = 16.dp, end = 16.dp, top = 16.dp, bottom = 2.dp).semantics { heading() },
    size = 13.sp, weight = FontWeight.Medium, color = palette.muted,
)

/** An automation's folded tasks: its name, how many and how many are at work; tapping shows or hides them. As on iOS. */
@Composable
private fun FoldRowView(fold: Fold, open: Boolean, showProject: Boolean, toggle: () -> Unit) {
    val model = LocalModel.current
    val t = model.t
    val count = fold.rows.size.toString()
    Column(Modifier.fillMaxWidth().clickable(role = Role.Button, onClick = toggle).padding(horizontal = 16.dp).semantics(mergeDescendants = true) {}) {
        Row(Modifier.padding(vertical = 12.dp), Arrangement.spacedBy(12.dp), Alignment.CenterVertically) {
            Column(Modifier.weight(1f), Arrangement.spacedBy(3.dp)) {
                Row(horizontalArrangement = Arrangement.spacedBy(6.dp), verticalAlignment = Alignment.CenterVertically) {
                    Icon(R.drawable.ic_clock, size = 15.dp, tint = palette.muted)
                    Label(fold.name, Modifier.weight(1f, fill = false), weight = FontWeight.SemiBold, maxLines = 1)
                    // Looking at every project: the project next to the name, as on task rows.
                    if (showProject) model.project(fold.project)?.let { RepoTag(model.label(it)) }
                }
                Label(
                    if (fold.active > 0) t("mobile.fold.active", "count" to count, "active" to fold.active.toString()) else t("mobile.fold.count", "count" to count),
                    size = 14.sp, color = palette.muted, maxLines = 1,
                )
            }
            // Writing or reviewing, the spinner alone: the line above says how many are at work.
            if (fold.active > 0) Box(Modifier.clearAndSetSemantics {}) { StatusBadge(statusStyle(TaskRow.State.Writing, t), 18.dp) }
            Icon(if (open) R.drawable.ic_chevron_down else R.drawable.ic_chevron_right, size = 14.dp, tint = palette.muted)
        }
        HorizontalDivider(color = palette.line)
    }
}

/** Swipe a task row left to close (with confirmation) or right to answer when it waits for input; snaps back after triggering. */
@Composable
internal fun SwipeRow(canAnswer: Boolean, answer: () -> Unit, close: () -> Unit, content: @Composable () -> Unit) {
    val t = LocalModel.current.t
    val state = rememberSwipeToDismissBoxState()
    val scope = rememberCoroutineScope()
    SwipeToDismissBox(
        state,
        backgroundContent = {
            when (state.dismissDirection) {
                SwipeToDismissBoxValue.EndToStart -> Box(
                    Modifier.fillMaxSize().background(palette.bad).padding(horizontal = 20.dp),
                    Alignment.CenterEnd,
                ) { Label(t("confirm.closeAction"), weight = FontWeight.Medium, color = palette.onGreen) }
                SwipeToDismissBoxValue.StartToEnd -> Box(
                    Modifier.fillMaxSize().background(palette.wait).padding(horizontal = 20.dp),
                    Alignment.CenterStart,
                ) { Label(t("mobile.swipe.answer"), weight = FontWeight.Medium, color = palette.onGreen) }
                SwipeToDismissBoxValue.Settled -> Box(Modifier.fillMaxSize())
            }
        },
        enableDismissFromStartToEnd = canAnswer,
        onDismiss = { value ->
            when (value) {
                SwipeToDismissBoxValue.EndToStart -> close()
                SwipeToDismissBoxValue.StartToEnd -> answer()
                SwipeToDismissBoxValue.Settled -> {}
            }
            scope.launch { state.reset() }
        },
    ) {
        Box(Modifier.background(palette.bg)) { content() }
    }
}

@Composable
private fun Header(search: () -> Unit, newTask: () -> Unit, addProject: () -> Unit) {
    val model = LocalModel.current
    val t = model.t
    Row(Modifier.fillMaxWidth().padding(horizontal = 4.dp, vertical = 4.dp), verticalAlignment = Alignment.CenterVertically) {
        ProjectPicker(Modifier.weight(1f).padding(start = 12.dp), addProject)
        IconButton(R.drawable.ic_search, t("sidebar.search"), onClick = search)
        IconButton(R.drawable.ic_plus, t("sidebar.newTask"), enabled = model.defaultProject != null, onClick = newTask)
    }
}

/** 标题：全部或正在看的项目，有好几个项目时点了下拉选（和电脑侧边栏同样的顺序）；有任务在等你的项目下面写一行"等你"。 */
@Composable
private fun ProjectPicker(modifier: Modifier, addProject: () -> Unit) {
    val model = LocalModel.current
    val t = model.t
    val projects = model.projects
    var open by remember { mutableStateOf(false) }
    Box(modifier) {
        Row(
            // Always a menu: adding a project is in it too.
            Modifier.defaultMinSize(minHeight = 48.dp).clickable(model.overview != null, role = Role.Button) { open = true },
            Arrangement.spacedBy(6.dp),
            Alignment.CenterVertically,
        ) {
            Label(model.currentProject?.let(model::label) ?: t("mobile.filter.all"), Modifier.weight(1f, fill = false), size = 17.sp, weight = FontWeight.SemiBold, maxLines = 1)
            if (model.overview != null) Icon(R.drawable.ic_chevron_down, size = 14.dp, tint = palette.muted)
        }
        DropdownMenu(open, { open = false }, containerColor = palette.bg) {
            val adds = model.availability(Feature.CREATE_PROJECT)
            DropdownMenuItem(
                {
                    // Greyed out with why, not hidden: else it looks like there is no way to add one.
                    Column {
                        Label(t("addProject.title"), maxLines = 1, color = if (adds.isAvailable) palette.text else palette.dim)
                        adds.explanation(t)?.let { Label(it, size = 13.sp, color = palette.muted) }
                    }
                },
                {
                    open = false
                    addProject()
                },
                enabled = adds.isAvailable,
                trailingIcon = { Icon(R.drawable.ic_plus, size = 14.dp, tint = palette.muted) },
            )
            HorizontalDivider(color = palette.line)
            val choices = listOf(null to t("mobile.filter.all")) + projects.map { it.id to model.label(it) }
            choices.forEach { (id, name) ->
                val waiting = id != null && model.rowsIn(id).any { it.group == TaskRow.Group.Attention }
                DropdownMenuItem(
                    {
                        Column {
                            Label(name, maxLines = 1)
                            if (waiting) Label(t("mobile.filter.attention"), size = 13.sp, color = palette.muted)
                        }
                    },
                    {
                        open = false
                        model.choose(id)
                    },
                    trailingIcon = { if (model.currentProject?.id == id) Icon(R.drawable.ic_check, size = 14.dp, tint = palette.text) },
                )
            }
        }
    }
}

@Composable
private fun SearchBar(query: String, change: (String) -> Unit, cancel: () -> Unit) {
    val t = LocalModel.current.t
    val focus = remember { FocusRequester() }
    val manager = LocalFocusManager.current
    LaunchedEffect(Unit) { focus.requestFocus() }
    Row(Modifier.fillMaxWidth().padding(start = 16.dp, end = 4.dp, top = 4.dp, bottom = 4.dp), verticalAlignment = Alignment.CenterVertically) {
        Row(
            Modifier.weight(1f).defaultMinSize(minHeight = 48.dp).clip(RoundedCornerShape(24.dp)).background(palette.raised).padding(horizontal = 14.dp),
            Arrangement.spacedBy(8.dp),
            Alignment.CenterVertically,
        ) {
            Icon(R.drawable.ic_search, size = 16.dp, tint = palette.muted)
            BasicTextField(
                query, change, Modifier.weight(1f).focusRequester(focus), singleLine = true, textStyle = LocalTextStyle.current,
                cursorBrush = SolidColor(palette.green), keyboardOptions = KeyboardOptions(imeAction = ImeAction.Search),
                keyboardActions = KeyboardActions { manager.clearFocus() },
            ) { field ->
                if (query.isEmpty()) Label(t("sidebar.search"), color = palette.muted, maxLines = 1)
                field()
            }
        }
        IconButton(R.drawable.ic_x, t("common.cancel"), onClick = cancel)
    }
}

/** 每 30 秒变一次，让"几分钟前"跟着走。 */
@Composable
fun rememberTick(): Long {
    var tick by remember { mutableLongStateOf(0L) }
    LaunchedEffect(Unit) {
        while (true) {
            delay(30_000)
            tick++
        }
    }
    return tick
}

@Composable
private fun TaskRowView(row: TaskRow, showProject: Boolean, indent: Boolean = false, onClick: () -> Unit) {
    val model = LocalModel.current
    val t = model.t
    // 名字旁边的小标签：项目（看全部时）和仓库。
    val projectName = if (showProject) model.project(row.task.project)?.let(model::label).orEmpty() else ""
    val tag = listOf(projectName, row.task.repo.takeIf { it != projectName }.orEmpty()).filter { it.isNotEmpty() }.joinToString(" / ")
    val style = statusStyle(row.state, t)
    // 第二行：分支（去掉 Duolo 加的前缀）；直接在项目文件夹里运行的没有分支，写状态。
    // Being closed: says so, and whether it waits for the computer to come back.
    val closing = model.pending(row.id).any { it.command is Command.CloseTask }
    val branch = when {
        closing -> t(if (model.computerOnline) "mobile.closing" else "mobile.closeQueued")
        else -> row.task.branch.removePrefix("duolo/").ifEmpty { style.label }
    }
    val diff = row.task.diff?.takeIf { it.files > 0 }
    // 和电脑侧边栏一样：左边两行（写代码的模型图标和名字；分支和改了多少），右边状态。
    // 模型图标放在名字前面、和名字一样高，两行文字都顶到左边，不单独占一列。
    Column(
        Modifier.fillMaxWidth().clickable(onClick = onClick).padding(start = if (indent) 32.dp else 16.dp, end = 16.dp)
            .semantics(mergeDescendants = true) {},
    ) {
        Row(Modifier.padding(vertical = 12.dp), Arrangement.spacedBy(12.dp), Alignment.CenterVertically) {
            Column(Modifier.weight(1f), Arrangement.spacedBy(3.dp)) {
                Row(horizontalArrangement = Arrangement.spacedBy(6.dp), verticalAlignment = Alignment.CenterVertically) {
                    AgentMark(row.task.writer, 15.dp)
                    Label(model.title(row.task), Modifier.weight(1f, fill = false), weight = FontWeight.SemiBold, maxLines = 1)
                    // 定时任务建的：名字后面一个时钟。
                    if (row.task.automation != null) {
                        Icon(R.drawable.ic_clock, Modifier.semantics { contentDescription = t("automation.taskTag") }, size = 13.dp, tint = palette.muted)
                    }
                    if (tag.isNotEmpty()) RepoTag(tag)
                }
                val second = buildAnnotatedString {
                    append(branch)
                    if (diff != null) {
                        append("  ")
                        withStyle(SpanStyle(color = palette.greenText)) { append("+${diff.insertions}") }
                        append(" ")
                        withStyle(SpanStyle(color = palette.bad)) { append("−${diff.deletions}") }
                    }
                }
                Text(second, color = palette.muted, fontSize = 14.sp, lineHeight = 21.sp, maxLines = 1, overflow = TextOverflow.Ellipsis)
            }
            StatusBadge(style, 18.dp)
        }
        HorizontalDivider(color = palette.line)
    }
}

/** 还没送到电脑的新任务。 */
@Composable
private fun PendingRow(item: OutboxItem) {
    val model = LocalModel.current
    val t = model.t
    val command = item.command as? Command.CreateTask ?: return
    val failed = item.state == OutboxItem.State.failed
    val color = if (failed) palette.bad else palette.gray
    Row(
        Modifier.fillMaxWidth().clickable(failed) { model.retry(item) }.padding(start = 16.dp, top = 12.dp, bottom = 12.dp, end = 4.dp),
        Arrangement.spacedBy(12.dp),
        Alignment.CenterVertically,
    ) {
        // 和任务行一样：名字前面一个小图标（这里是时钟），第二行是状态。
        Column(Modifier.weight(1f), Arrangement.spacedBy(3.dp)) {
            Row(horizontalArrangement = Arrangement.spacedBy(6.dp), verticalAlignment = Alignment.CenterVertically) {
                Icon(R.drawable.ic_clock, size = 15.dp, tint = color)
                Label(command.prompt, weight = FontWeight.SemiBold, maxLines = 1)
            }
            Label(
                if (failed) t.error(item.error ?: "internal") else model.waiting(item, rememberNow()), size = 14.sp,
                color = if (failed) palette.bad else palette.muted,
            )
        }
        if (failed) IconButton(R.drawable.ic_x, t("common.cancel")) { model.discard(item) }
    }
}

/** 连接有问题时一行说明；正常时什么都不显示。`answering`：正有提示要回答，回答不排队，离线时说清楚。 */
@Composable
fun LinkNotice(answering: Boolean = false) {
    val model = LocalModel.current
    val t = model.t
    val link = model.link
    // 刚断开不马上显示，免得一闪一闪。
    var settled by remember { mutableStateOf(false) }
    LaunchedEffect(link) {
        settled = false
        delay(if (link == SyncEngine.Link.Connecting) 1_000 else 3_000)
        settled = true
    }
    val text = when (link) {
        // 连上之前列表是上次存下的：连得慢时说一声，别当成最新的。
        SyncEngine.Link.Connecting -> if (settled) t("mobile.banner.connecting") else null
        SyncEngine.Link.Connected(false) -> t(if (answering) "error.computerOffline" else "mobile.banner.offline")
        SyncEngine.Link.Waiting -> if (settled) t("mobile.banner.network") else null
        SyncEngine.Link.Unlinked -> t("mobile.banner.unlinked")
        else -> null
    }
    if (text != null) Label(text, Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 6.dp), size = 14.sp, color = palette.muted)
}

@Composable
fun VSpace(height: Int) = Spacer(Modifier.height(height.dp))
