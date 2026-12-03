package io.duolo.app

import io.duolo.app.core.Command
import io.duolo.app.core.OutboxItem
import io.duolo.app.core.SyncEngine
import io.duolo.app.core.TaskRow
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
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
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.LocalTextStyle
import androidx.compose.material3.Text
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
import androidx.compose.ui.semantics.selected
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

/** 首页：默认看全部项目的任务，按要处理、进行中、完成分组；顶上一排项目标签，点一下只看那个项目。 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun TaskListScreen(open: (Long) -> Unit, newTask: (String) -> Unit, addComputer: () -> Unit, settings: () -> Unit) {
    val model = LocalModel.current
    val t = model.t
    val scope = rememberCoroutineScope()
    var searching by rememberSaveable { mutableStateOf(false) }
    var query by rememberSaveable { mutableStateOf("") }
    var menu by rememberSaveable { mutableStateOf(false) }
    var refreshing by remember { mutableStateOf(false) }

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
            ProjectTabs()
            LinkNotice()
            if (!searching) WaitingBanner(open)
            if (model.overview == null) {
                Box(Modifier.fillMaxSize(), Alignment.Center) { CircularProgressIndicator(color = palette.green) }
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
                    Modifier.fillMaxSize(),
                ) {
                    LazyColumn(Modifier.fillMaxSize(), contentPadding = PaddingValues(bottom = 120.dp)) {
                        // 调度 bot 置顶；电脑上还没打开过调度时点一下让电脑建好。
                        if (query.isEmpty()) item("bot") {
                            val bot = model.botRow
                            BotRowView { if (bot != null) open(bot.id) else model.submit(Command.OpenBot) }
                        }
                        items(waiting, { it.id }) { PendingRow(it) }
                        for ((group, rows) in sections) {
                            item(group) {
                                Label(
                                    "${t(group.key)} · ${rows.size}", Modifier.fillMaxWidth().padding(start = 16.dp, end = 16.dp, top = 16.dp, bottom = 2.dp)
                                        .semantics { heading() },
                                    size = 13.sp, weight = FontWeight.Medium, color = palette.muted,
                                )
                            }
                            items(rows, { it.id }) { row -> TaskRowView(row, showProject = project == null) { open(row.id) } }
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
        }
        model.defaultProject?.let { target ->
            VoiceButton(Modifier.align(Alignment.BottomEnd).navigationBarsPadding().padding(16.dp), floating = true) { text, edit ->
                // 看全部时不知道要建在哪个项目，先打开新任务页确认。
                if (edit || (project == null && model.projects.size > 1)) newTask(text) else model.submit(Command.CreateTask(target.id, text))
            }
        }
        Menu(menu, { menu = false }, addComputer, settings)
    }
}

@Composable
private fun Header(openMenu: () -> Unit, search: () -> Unit, newTask: () -> Unit) {
    val model = LocalModel.current
    val t = model.t
    Row(Modifier.fillMaxWidth().padding(horizontal = 4.dp, vertical = 4.dp), verticalAlignment = Alignment.CenterVertically) {
        Box {
            IconButton(R.drawable.ic_three_bars, t("mobile.menu.title"), onClick = openMenu)
            if (model.othersNeedYou) Box(Modifier.align(Alignment.TopEnd).padding(10.dp).size(8.dp).clip(CircleShape).background(palette.wait))
        }
        val name = model.current?.name ?: "Duolo"
        Row(
            Modifier.weight(1f).padding(start = 4.dp)
                .semantics(mergeDescendants = true) { contentDescription = "$name, ${t(if (model.computerOnline) "mobile.online" else "mobile.offline")}" },
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Label(name, Modifier.weight(1f, fill = false), size = 17.sp, weight = FontWeight.SemiBold, maxLines = 1)
            Spacer(Modifier.width(8.dp))
            Box(Modifier.size(7.dp).clip(CircleShape).background(if (model.computerOnline) palette.green else palette.dim))
        }
        IconButton(R.drawable.ic_search, t("sidebar.search"), onClick = search)
        val enabled = model.defaultProject != null
        Box(
            Modifier.size(48.dp).clip(CircleShape).clickable(enabled, role = Role.Button, onClick = newTask)
                .semantics { contentDescription = t("sidebar.newTask") },
            Alignment.Center,
        ) {
            Box(Modifier.size(36.dp).clip(CircleShape).background(palette.greenSoft), Alignment.Center) {
                Icon(R.drawable.ic_plus, tint = palette.greenText)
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

/** 一排项目标签：全部，然后是各个项目（和电脑侧边栏同样的顺序）；有任务在等你的项目带一个点。只有一个项目时不显示。 */
@Composable
private fun ProjectTabs() {
    val model = LocalModel.current
    val projects = model.projects
    if (projects.size < 2) return
    Row(
        Modifier.horizontalScroll(rememberScrollState()).padding(horizontal = 16.dp, vertical = 2.dp),
        Arrangement.spacedBy(8.dp),
        Alignment.CenterVertically,
    ) {
        Chip(model.t("mobile.filter.all"), false, model.currentProject == null) { model.choose(null) }
        for (p in projects) {
            val waiting = model.rowsIn(p.id).any { it.group == TaskRow.Group.Attention }
            Chip(p.name, waiting, model.currentProject?.id == p.id) { model.choose(p.id) }
        }
    }
}

@Composable
private fun Chip(label: String, waiting: Boolean, selected: Boolean, onClick: () -> Unit) = Box(
    Modifier.defaultMinSize(minHeight = 48.dp).clickable(role = Role.Button, onClick = onClick).semantics { this.selected = selected },
    Alignment.Center,
) {
    val color = if (selected) palette.greenText else palette.muted
    Row(
        Modifier.defaultMinSize(minHeight = 32.dp).clip(RoundedCornerShape(16.dp)).background(if (selected) palette.greenSoft else palette.raised)
            .padding(horizontal = 12.dp, vertical = 5.dp),
        Arrangement.spacedBy(6.dp),
        Alignment.CenterVertically,
    ) {
        Label(label, size = 14.sp, weight = FontWeight.Medium, color = color, maxLines = 1)
        if (waiting) Box(Modifier.size(7.dp).clip(CircleShape).background(palette.wait))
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
    // 和电脑侧边栏一样：左边写代码的模型图标，中间两行（名字；分支和改了多少），右边状态。
    Column(Modifier.fillMaxWidth().clickable(onClick = onClick).padding(horizontal = 16.dp).semantics(mergeDescendants = true) {}) {
        Row(Modifier.padding(vertical = 12.dp), Arrangement.spacedBy(12.dp), Alignment.CenterVertically) {
            Box(Modifier.width(24.dp), Alignment.Center) { AgentMark(row.task.writer, 22.dp) }
            Column(Modifier.weight(1f), Arrangement.spacedBy(3.dp)) {
                Row(horizontalArrangement = Arrangement.spacedBy(6.dp), verticalAlignment = Alignment.CenterVertically) {
                    Label(model.title(row.task), Modifier.weight(1f, fill = false), weight = FontWeight.SemiBold, maxLines = 1)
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
        HorizontalDivider(Modifier.padding(start = 36.dp), color = palette.line)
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
        Modifier.fillMaxWidth().clickable(failed) { model.retry(item) }.padding(start = 16.dp, top = 8.dp, bottom = 8.dp, end = 4.dp),
        Arrangement.spacedBy(14.dp),
        Alignment.CenterVertically,
    ) {
        // 和任务行一样：左边的方块占两行（这里是时钟），右边名字和状态。
        Box(Modifier.size(40.dp).clip(RoundedCornerShape(11.dp)).background(color.copy(alpha = 0.13f)), Alignment.Center) {
            Icon(R.drawable.ic_clock, tint = color)
        }
        Column(Modifier.weight(1f), Arrangement.spacedBy(4.dp)) {
            Label(command.prompt, weight = FontWeight.SemiBold, maxLines = 1)
            Label(
                if (failed) t.error(item.error ?: "internal") else t("mobile.pending"), size = 14.sp,
                color = if (failed) palette.bad else palette.muted,
            )
        }
        if (failed) IconButton(R.drawable.ic_x, t("common.cancel")) { model.discard(item) }
    }
}

/**
 * 只看一个项目时，所有项目里在等你确认的任务，和电脑侧边栏顶上的那条一样；点了打开最近的一个。
 * 看全部时它们已经排在最上面，不用这条。
 */
@Composable
private fun WaitingBanner(open: (Long) -> Unit) {
    val model = LocalModel.current
    if (model.currentProject == null) return
    val waiting = model.rows.filter { it.state == TaskRow.State.NeedsYou }
    val next = waiting.firstOrNull() ?: return
    Row(
        Modifier.padding(horizontal = 16.dp, vertical = 4.dp).fillMaxWidth().defaultMinSize(minHeight = 48.dp).clip(RoundedCornerShape(12.dp))
            .background(palette.wait.copy(alpha = 0.1f)).clickable(role = Role.Button) { open(next.id) }.padding(horizontal = 14.dp),
        Arrangement.spacedBy(10.dp),
        Alignment.CenterVertically,
    ) {
        Box(Modifier.size(8.dp).clip(CircleShape).background(palette.wait))
        Label(model.t("sidebar.waiting", "count" to waiting.size), Modifier.weight(1f), size = 14.sp, weight = FontWeight.Medium)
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
