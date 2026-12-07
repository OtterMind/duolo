package io.duolo.app

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.defaultMinSize
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Text
import androidx.compose.material3.pulltorefresh.PullToRefreshBox
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextDecoration
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import io.duolo.app.core.ChangesOverview
import io.duolo.app.core.DiffLineOverview
import io.duolo.app.core.FileChangeOverview
import io.duolo.app.core.FileDiffOverview

/**
 * A task's changes (docs/mobile.md): the files it changed against where it branched off, and a file's diff a tap away
 * (back returns to the list). Asked of the computer each time it opens, like the desktop's Changes panel. The same as
 * iOS's ChangesSheet.swift.
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun ChangesScreen(task: Long, initialPath: String? = null, close: () -> Unit) {
    val model = LocalModel.current
    val t = model.t
    // The file whose diff is open, by its path.
    var open by rememberSaveable { mutableStateOf(initialPath) }
    val loaded = model.changes[task]
    val changes = (loaded as? Loaded.Ready)?.value
    val file = changes?.files?.firstOrNull { it.path == open }
    LaunchedEffect(task) { model.loadChanges(task) }
    BackHandler(open != null) { open = null }
    Column(Modifier.fillMaxSize().background(palette.bg).statusBarsPadding().navigationBarsPadding()) {
        Row(Modifier.fillMaxWidth().padding(horizontal = 4.dp, vertical = 2.dp), verticalAlignment = Alignment.CenterVertically) {
            IconButton(R.drawable.ic_chevron_left, t("mobile.back")) { if (open != null) open = null else close() }
            Label(
                file?.name ?: t("changes.title"), Modifier.weight(1f).semantics { heading() }, weight = FontWeight.SemiBold, maxLines = 1,
                align = TextAlign.Center,
            )
            Spacer(Modifier.size(48.dp))
        }
        when {
            file != null && changes != null -> FileDiff(task, changes, file)
            changes != null -> {
                var refreshing by remember { mutableStateOf(false) }
                LaunchedEffect(loaded) { refreshing = false }
                PullToRefreshBox(refreshing, onRefresh = {
                    refreshing = true
                    model.loadChanges(task)
                }, Modifier.weight(1f).fillMaxWidth()) {
                    FileList(changes) { open = it.path }
                }
            }
            loaded is Loaded.Failed -> Problem(t.error(loaded.code)) { model.loadChanges(task) }
            else -> Loading()
        }
    }
}

@Composable
private fun FileList(changes: ChangesOverview, pick: (FileChangeOverview) -> Unit) {
    val t = LocalModel.current.t
    LazyColumn(Modifier.fillMaxSize()) {
        if (changes.files.isEmpty() && changes.more == 0) {
            item { Label(t("mobile.changes.none"), Modifier.padding(20.dp), size = 15.sp, color = palette.muted) }
        } else {
            item {
                val count = changes.files.size + changes.more
                val summary = listOfNotNull(t("changes.files", "count" to count), if (changes.uncommitted) t("changes.uncommitted") else null)
                Label(summary.joinToString(" · "), Modifier.padding(start = 20.dp, end = 20.dp, top = 8.dp, bottom = 4.dp), size = 13.sp, color = palette.muted)
            }
        }
        items(changes.files, key = { it.path }) { file ->
            FileRow(file) { pick(file) }
            HorizontalDivider(Modifier.padding(start = 20.dp), color = palette.line)
        }
        if (changes.more > 0) {
            item { Label(t("changes.more", "count" to changes.more), Modifier.padding(20.dp), size = 13.sp, color = palette.muted) }
        }
    }
}

/** A changed file: its name, the folder it's in, how it changed, and the lines added and taken away. */
@Composable
private fun FileRow(file: FileChangeOverview, open: () -> Unit) {
    val t = LocalModel.current.t
    val deleted = file.kind == "deleted"
    Row(
        Modifier.fillMaxWidth().clickable(role = Role.Button, onClick = open).defaultMinSize(minHeight = 56.dp)
            .padding(horizontal = 20.dp, vertical = 8.dp),
        Arrangement.spacedBy(10.dp),
        Alignment.CenterVertically,
    ) {
        Column(Modifier.weight(1f)) {
            Text(
                file.name, color = if (deleted) palette.muted else palette.text, fontSize = 15.sp, fontWeight = FontWeight.Medium, maxLines = 1,
                overflow = TextOverflow.Ellipsis, textDecoration = if (deleted) TextDecoration.LineThrough else null,
            )
            val under = listOfNotNull(
                file.folder.ifEmpty { null },
                if (file.kind == "added" || deleted) t("changes.kind.${file.kind}") else null,
                file.oldPath?.let { t("changes.renamedFrom", "path" to it) },
            )
            if (under.isNotEmpty()) Label(under.joinToString(" · "), size = 12.sp, color = palette.muted, maxLines = 2)
        }
        if (!file.binary) {
            Text("+${file.insertions}", color = palette.greenText, fontSize = 13.sp, fontWeight = FontWeight.Medium)
            Text("−${file.deletions}", color = palette.bad, fontSize = 13.sp, fontWeight = FontWeight.Medium)
        }
        Icon(R.drawable.ic_chevron_right, size = 14.dp, tint = palette.dim)
    }
}

/**
 * One file's diff: each hunk under the function it's in, lines numbered old and new, added ones on green and taken away
 * ones on red. Long lines wrap rather than scroll sideways.
 */
@Composable
private fun FileDiff(task: Long, changes: ChangesOverview, file: FileChangeOverview) {
    val model = LocalModel.current
    val t = model.t
    LaunchedEffect(task, changes.to, file.path) { model.loadDiff(task, changes, file) }
    when (val loaded = model.diff(task, changes, file)) {
        is Loaded.Ready -> {
            val diff = loaded.value
            if (diff.binary || diff.tooLarge || diff.hunks.isEmpty()) {
                Problem(t(if (diff.binary) "changes.binary" else if (diff.tooLarge) "changes.tooLarge" else "changes.noContent"))
            } else {
                DiffLines(diff)
            }
        }
        is Loaded.Failed -> Problem(t.error(loaded.code)) { model.loadDiff(task, changes, file) }
        else -> Loading()
    }
}

@Composable
private fun DiffLines(diff: FileDiffOverview) {
    val t = LocalModel.current.t
    // Wide enough for the biggest line number on either side.
    val digits = diff.hunks.flatMap { it.lines }.maxOfOrNull { maxOf(it.old ?: 0, it.new ?: 0) }.toString().length
    LazyColumn(Modifier.fillMaxSize()) {
        diff.hunks.forEach { hunk ->
            item {
                Text(
                    "@@ −${hunk.oldStart} +${hunk.newStart} @@ ${hunk.section}", Modifier.fillMaxWidth().background(palette.raised)
                        .padding(horizontal = 12.dp, vertical = 6.dp),
                    color = palette.muted, fontFamily = FontFamily.Monospace, fontSize = 12.sp, maxLines = 1, overflow = TextOverflow.Ellipsis,
                )
            }
            items(hunk.lines) { DiffLine(it, digits) }
        }
        if (diff.truncated) item { Label(t("changes.truncated"), Modifier.padding(16.dp), size = 13.sp, color = palette.muted) }
    }
}

@Composable
private fun DiffLine(line: DiffLineOverview, digits: Int) {
    val (sign, tint) = when (line.kind) {
        "added" -> "+" to palette.green
        "deleted" -> "−" to palette.bad
        else -> " " to null
    }
    Row(Modifier.fillMaxWidth().background(tint?.copy(alpha = 0.14f) ?: Color.Transparent).padding(vertical = 1.dp).padding(end = 8.dp)) {
        val number = @Composable { n: Int? ->
            Text(
                n?.toString().orEmpty(), Modifier.width((digits * 7.5f + 10).dp).padding(end = 4.dp), color = palette.dim,
                fontFamily = FontFamily.Monospace, fontSize = 12.sp, textAlign = TextAlign.End,
            )
        }
        number(line.old)
        number(line.new)
        Text(sign, Modifier.width(14.dp), color = palette.text, fontFamily = FontFamily.Monospace, fontSize = 12.sp, textAlign = TextAlign.Center)
        // Tabs as spaces: a phone's text view jumps far for a tab.
        Text(line.text.replace("\t", "    "), Modifier.weight(1f), color = palette.text, fontFamily = FontFamily.Monospace, fontSize = 12.sp, lineHeight = 17.sp)
    }
}

@Composable
private fun Loading() {
    val t = LocalModel.current.t
    Column(Modifier.fillMaxSize(), Arrangement.Center, Alignment.CenterHorizontally) {
        CircularProgressIndicator(color = palette.green)
        Label(t("changes.loading"), Modifier.padding(top = 12.dp), size = 14.sp, color = palette.muted)
    }
}

/** Why there's nothing to show, with a way to try again when it may work then. */
@Composable
private fun Problem(text: String, retry: (() -> Unit)? = null) {
    val t = LocalModel.current.t
    Column(Modifier.fillMaxSize().padding(24.dp), Arrangement.Center, Alignment.CenterHorizontally) {
        Label(text, size = 15.sp, color = palette.muted, align = TextAlign.Center)
        if (retry != null) {
            Box(Modifier.defaultMinSize(minHeight = 48.dp).clickable(role = Role.Button, onClick = retry).padding(horizontal = 12.dp), Alignment.Center) {
                Label(t("changes.refresh"), size = 15.sp, color = palette.greenText, weight = FontWeight.Medium)
            }
        }
    }
}
