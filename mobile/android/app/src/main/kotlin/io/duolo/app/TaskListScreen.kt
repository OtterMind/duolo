package io.duolo.app

import io.duolo.app.core.Command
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
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.defaultMinSize
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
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

/** 分组标题的文案。 */
private val TaskRow.Group.key
    get() = when (this) {
        TaskRow.Group.Attention -> "mobile.filter.attention"
        TaskRow.Group.Active -> "mobile.filter.active"
        TaskRow.Group.Done -> "mobile.filter.done"
    }

/**
 * 首页：默认看全部项目的任务，按要处理、进行中、完成分组；点标题下拉选只看哪个项目。头部黑白为主，
 * 连着哪台电脑在左边菜单里看、切换。
 * 等你拍板的事汇总在顶上一条；底部常驻和 Duolo Bot 说话的输入条。任务行左滑关闭，在等你选时右滑回答。
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun TaskListScreen(open: (Long) -> Unit, newTask: (String) -> Unit, addComputer: () -> Unit, settings: () -> Unit, automations: () -> Unit) {
    val model = LocalModel.current
    val t = model.t
    val scope = rememberCoroutineScope()
    var searching by rememberSaveable { mutableStateOf(false) }
    var query by rememberSaveable { mutableStateOf("") }
    var menu by rememberSaveable { mutableStateOf(false) }
    var refreshing by remember { mutableStateOf(false) }
    // 右滑要回答的任务；左滑要关闭的任务，确认后关闭。
    var answering by rememberSaveable { mutableStateOf<Long?>(null) }
    var closing by remember { mutableStateOf<TaskOverview?>(null) }

    val project = model.currentProject
    val all = model.rowsIn(project?.id)
    val q = query.trim()
    val visible = all.filter { row ->
        q.isEmpty() || listOf(model.title(row.task), row.detail, row.task.branch, model.project(row.task.project)?.name.orEmpty())
            .any { it.contains(q, ignoreCase = true) }
    }
    // 分好组的任务：组的顺序和组内顺序都是 TaskRow.rows 排好的。
    val sections = TaskRow.Group.entries.map { group -> group to visible.filter { it.group == group } }.filter { it.second.isNotEmpty() }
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
                Header(openMenu = { menu = true }, search = { searching = true }, newTask = { newTask("") })
            }
            LinkNotice()
            if (!searching) DecisionBanner(open)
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
                    LazyColumn(Modifier.fillMaxSize(), contentPadding = PaddingValues(bottom = 16.dp)) {
                        items(waiting, { it.id }) { PendingRow(it) }
                        for ((group, rows) in sections) {
                            item(group) {
                                Label(
                                    "${t(group.key)} · ${rows.size}", Modifier.fillMaxWidth().padding(start = 16.dp, end = 16.dp, top = 16.dp, bottom = 2.dp)
                                        .semantics { heading() },
                                    size = 13.sp, weight = FontWeight.Medium, color = palette.muted,
                                )
                            }
                            items(rows, { it.id }) { row ->
                                SwipeRow(
                                    canAnswer = row.state == TaskRow.State.NeedsYou && row.task.prompt != null,
                                    answer = { answering = row.id },
                                    close = { closing = row.task },
                                ) { TaskRowView(row, showProject = project == null) { open(row.id) } }
                            }
                        }
                        if (visible.isEmpty() && waiting.isEmpty()) item {
                            Column(Modifier.fillMaxWidth().padding(40.dp), Arrangement.spacedBy(6.dp), Alignment.CenterHorizontally) {
                                Label(t(if (all.isEmpty()) "sidebar.noTasks" else "mobile.empty.filtered"), weight = FontWeight.Medium)
                                if (all.isEmpty()) Label(t("mobile.empty.hint"), size = 14.sp, color = palette.muted, align = TextAlign.Center)
                            }
                        }
                    }
                }
            }
            // 和 Duolo Bot 说话的输入条一直在底部。
            if (!searching && model.overview?.dispatchDisabled == false) BotDock()
        }
        Menu(menu, { menu = false }, addComputer, settings, automations)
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

/** 任务行的左滑、右滑：左滑关闭（先确认），在等你选时右滑回答。滑过去只是触发，行会弹回原位。 */
@Composable
private fun SwipeRow(canAnswer: Boolean, answer: () -> Unit, close: () -> Unit, content: @Composable () -> Unit) {
    val t = LocalModel.current.t
    val state = rememberSwipeToDismissBoxState()
    val scope = rememberCoroutineScope()
    SwipeToDismissBox(
        state,
        backgroundContent = {
            val end = state.dismissDirection == SwipeToDismissBoxValue.EndToStart
            Box(
                Modifier.fillMaxSize().background(if (end) palette.bad else palette.wait).padding(horizontal = 20.dp),
                if (end) Alignment.CenterEnd else Alignment.CenterStart,
            ) {
                Label(t(if (end) "confirm.closeAction" else "mobile.swipe.answer"), weight = FontWeight.Medium, color = palette.onGreen)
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
private fun Header(openMenu: () -> Unit, search: () -> Unit, newTask: () -> Unit) {
    val model = LocalModel.current
    val t = model.t
    Row(Modifier.fillMaxWidth().padding(horizontal = 4.dp, vertical = 4.dp), verticalAlignment = Alignment.CenterVertically) {
        IconButton(R.drawable.ic_three_bars, t("mobile.menu.title"), onClick = openMenu)
        ProjectPicker(Modifier.weight(1f).padding(start = 4.dp))
        IconButton(R.drawable.ic_search, t("sidebar.search"), onClick = search)
        IconButton(R.drawable.ic_plus, t("sidebar.newTask"), enabled = model.defaultProject != null, onClick = newTask)
    }
}

/** 标题：全部或正在看的项目，有好几个项目时点了下拉选（和电脑侧边栏同样的顺序）；有任务在等你的项目下面写一行"等你"。 */
@Composable
private fun ProjectPicker(modifier: Modifier) {
    val model = LocalModel.current
    val t = model.t
    val projects = model.projects
    var open by remember { mutableStateOf(false) }
    Box(modifier) {
        Row(
            Modifier.defaultMinSize(minHeight = 48.dp).clickable(projects.size > 1, role = Role.Button) { open = true },
            Arrangement.spacedBy(6.dp),
            Alignment.CenterVertically,
        ) {
            Label(model.currentProject?.name ?: t("mobile.filter.all"), Modifier.weight(1f, fill = false), size = 17.sp, weight = FontWeight.SemiBold, maxLines = 1)
            if (projects.size > 1) Icon(R.drawable.ic_chevron_down, size = 14.dp, tint = palette.muted)
        }
        DropdownMenu(open, { open = false }, containerColor = palette.bg) {
            val choices = listOf(null to t("mobile.filter.all")) + projects.map { it.id to it.name }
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
private fun TaskRowView(row: TaskRow, showProject: Boolean, onClick: () -> Unit) {
    val model = LocalModel.current
    val t = model.t
    // 名字旁边的小标签：项目（看全部时）和仓库。
    val projectName = if (showProject) model.project(row.task.project)?.name.orEmpty() else ""
    val tag = listOf(projectName, row.task.repo.takeIf { it != projectName }.orEmpty()).filter { it.isNotEmpty() }.joinToString(" / ")
    val style = statusStyle(row.state, t)
    // 第二行：分支（去掉 Duolo 加的前缀）；直接在项目文件夹里运行的没有分支，写状态。
    val branch = row.task.branch.removePrefix("duolo/").ifEmpty { style.label }
    val diff = row.task.diff?.takeIf { it.files > 0 }
    // 和电脑侧边栏一样：左边两行（写代码的模型图标和名字；分支和改了多少），右边状态。
    // 模型图标放在名字前面、和名字一样高，两行文字都顶到左边，不单独占一列。
    Column(Modifier.fillMaxWidth().clickable(onClick = onClick).padding(horizontal = 16.dp).semantics(mergeDescendants = true) {}) {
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
                if (failed) t.error(item.error ?: "internal") else t("mobile.pending"), size = 14.sp,
                color = if (failed) palette.bad else palette.muted,
            )
        }
        if (failed) IconButton(R.drawable.ic_x, t("common.cancel")) { model.discard(item) }
    }
}

/** 所有项目里等你拍板的事汇成一条（方案等批准、任务等你选、审阅等你定），第二行是下一件；点了打开下一件。 */
@Composable
private fun DecisionBanner(open: (Long) -> Unit) {
    val model = LocalModel.current
    val t = model.t
    val decisions = model.decisions
    val next = decisions.firstOrNull() ?: return
    val text = when (next) {
        is AppModel.Decision.Plan -> t("mobile.decide.plan", "title" to next.title)
        is AppModel.Decision.Waiting -> t("mobile.decide.waiting", "title" to model.title(next.task))
        is AppModel.Decision.Review -> t("mobile.decide.review", "title" to model.title(next.task))
    }
    Row(
        Modifier.padding(horizontal = 16.dp, vertical = 4.dp).fillMaxWidth().defaultMinSize(minHeight = 52.dp).clip(RoundedCornerShape(12.dp))
            .background(palette.wait.copy(alpha = 0.1f))
            .clickable(role = Role.Button) {
                when (next) {
                    is AppModel.Decision.Plan -> model.openBot(AppModel.BotIntent(pending = "plan-${next.id}"))
                    is AppModel.Decision.Waiting -> open(next.task.id)
                    is AppModel.Decision.Review -> open(next.task.id)
                }
            }
            .padding(horizontal = 14.dp, vertical = 8.dp),
        Arrangement.spacedBy(10.dp),
        Alignment.CenterVertically,
    ) {
        Box(Modifier.size(8.dp).clip(CircleShape).background(palette.wait))
        Column(Modifier.weight(1f), Arrangement.spacedBy(2.dp)) {
            Label(t("bot.metaDecide", "n" to decisions.size), size = 14.sp, weight = FontWeight.Medium, maxLines = 1)
            Label(text, size = 13.sp, color = palette.muted, maxLines = 1)
        }
        Icon(R.drawable.ic_chevron_right, size = 14.dp, tint = palette.muted)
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
