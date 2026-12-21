package io.duolo.app

import android.content.Intent
import android.net.Uri
import androidx.compose.foundation.border
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.text.withStyle
import io.duolo.app.core.AppError
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.wrapContentHeight
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.InlineTextContent
import androidx.compose.foundation.text.appendInlineContent
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.HorizontalDivider
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.Placeholder
import androidx.compose.ui.text.PlaceholderVerticalAlign
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import io.duolo.app.core.ComposerHint
import io.duolo.app.core.Feature
import io.duolo.app.core.Localizer
import io.duolo.app.core.TaskOverview

/** What the task panel behind the input's apps button opens. */
enum class TaskPanelPick { HANDOFF, TERMINAL, CHANGES, PULL_REQUEST, MERGE }

/**
 * The apps button by a task's input: what can be done with the task (hand it to another agent, its terminal, its
 * changes), delivering them (a pull request, a merge), then adding photos. Each greyed out, with why, when it can't be
 * done now. Same as iOS's.
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun TaskPanelSheet(task: TaskOverview, changesWhy: String?, close: () -> Unit, photos: ImagePicker? = null, pick: (TaskPanelPick) -> Unit) {
    val model = LocalModel.current
    val t = model.t
    DuoloSheet(close, containerColor = palette.bg, contentColor = palette.text) {
        Column(Modifier.navigationBarsPadding().padding(bottom = 16.dp).verticalScroll(rememberScrollState())) {
            SheetTitle(t("mobile.taskPanel"))
            Group {
                PanelRow(R.drawable.ic_person, t("handoff.button"), model.availability(Feature.HANDOFF, task).explanation(t), {
                    close()
                    pick(TaskPanelPick.HANDOFF)
                }) {
                    AgentMark(task.writer, 14.dp)
                    Label(task.writer.name, size = 15.sp, color = palette.muted, maxLines = 1)
                }
                HorizontalDivider(Modifier.padding(start = 57.dp), color = palette.line)
                PanelRow(R.drawable.ic_terminal, t("mobile.terminal.open"), model.availability(Feature.TERMINAL, task).explanation(t), {
                    close()
                    pick(TaskPanelPick.TERMINAL)
                }) {}
                HorizontalDivider(Modifier.padding(start = 57.dp), color = palette.line)
                PanelRow(R.drawable.ic_diff, t("changes.title"), changesWhy, {
                    close()
                    pick(TaskPanelPick.CHANGES)
                }) {
                    task.diff?.takeIf { it.files > 0 }?.let {
                        Label("+${it.insertions}", size = 15.sp, color = palette.greenText)
                        Label("−${it.deletions}", size = 15.sp, color = palette.bad)
                    }
                }
            }
            val deliver = model.deliverUnavailable(task)
            Group {
                PanelRow(R.drawable.ic_git_pull_request, t("mobile.deliver.pr"), deliver, {
                    close()
                    pick(TaskPanelPick.PULL_REQUEST)
                }) {}
                HorizontalDivider(Modifier.padding(start = 57.dp), color = palette.line)
                PanelRow(R.drawable.ic_git_merge, t("mobile.deliver.merge"), deliver, {
                    close()
                    pick(TaskPanelPick.MERGE)
                }) {}
            }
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
        }
    }
}

/** One thing to do with the task: what it is now on the right, or why it can't be done. */
@Composable
private fun PanelRow(icon: Int, title: String, why: String?, onClick: () -> Unit, value: @Composable () -> Unit) {
    Row(
        Modifier.fillMaxWidth().heightIn(min = 52.dp).clickable(role = Role.Button, enabled = why == null, onClick = onClick)
            .padding(horizontal = 14.dp, vertical = 8.dp),
        Arrangement.spacedBy(14.dp), Alignment.CenterVertically,
    ) {
        Box(Modifier.size(29.dp).clip(RoundedCornerShape(7.dp)).background(if (why == null) palette.text else palette.dim), Alignment.Center) {
            Icon(icon, size = 16.dp, tint = palette.bg)
        }
        Column(Modifier.weight(1f)) {
            Label(title, color = if (why == null) palette.text else palette.dim, maxLines = 1)
            why?.let { Label(it, size = 13.sp, color = palette.muted, maxLines = 2) }
        }
        if (why == null) {
            Row(horizontalArrangement = Arrangement.spacedBy(4.dp), verticalAlignment = Alignment.CenterVertically) { value() }
            Icon(R.drawable.ic_chevron_right, size = 13.dp, tint = palette.dim)
        }
    }
}

/** Where a hint names the apps button, it is drawn ([composerHints]). */
const val APPS_ICON = "apps"

/** The task page's empty-input hints ([ComposerHint]), with the apps button drawn where a line names it. */
fun composerHints(order: List<ComposerHint>, t: Localizer): List<AnnotatedString> = order.map { hint ->
    appsText(
        when (hint) {
            ComposerHint.SAY -> t("mobile.composer")
            ComposerHint.TERMINAL -> t("mobile.hint.terminal", "icon" to APPS_MARK)
            ComposerHint.HANDOFF -> t("mobile.hint.handoff", "icon" to APPS_MARK)
            ComposerHint.CHANGES -> t("mobile.hint.changes", "icon" to APPS_MARK)
            ComposerHint.DELIVER -> t("mobile.hint.deliver", "icon" to APPS_MARK)
            ComposerHint.IMAGES -> t("mobile.hint.images", "icon" to APPS_MARK)
        },
    )
}

/** Stands for the apps button in a translated line (its `{icon}`), until [appsText] draws the button there. */
const val APPS_MARK = "\uFFFC"

/** A line naming the apps button ([APPS_MARK]), with the button drawn there ([appsInline]). */
fun appsText(text: String): AnnotatedString = buildAnnotatedString {
    text.split(APPS_MARK).forEachIndexed { i, part ->
        if (i > 0) appendInlineContent(APPS_ICON, "⊞")
        append(part)
    }
}

/** The apps button inside a hint line, in the hint's color. */
fun appsInline(color: Color) = mapOf(
    APPS_ICON to InlineTextContent(Placeholder(16.sp, 16.sp, PlaceholderVerticalAlign.TextCenter)) {
        Icon(R.drawable.ic_apps, size = 15.dp, tint = color)
    },
)

/** The base moved on since the task started: merging needs a merge commit. [error] names the base. */
data class MergeCommitAsk(val error: AppError, val push: Boolean)

/** Confirming a pull request or a merge of [task]'s changes ([ask]), then what came of it. Same as iOS's. */
@Composable
fun DeliverDialogs(
    task: TaskOverview,
    ask: TaskPanelPick?,
    closeAsk: () -> Unit,
    prOpened: String?,
    closePr: () -> Unit,
    mergedText: String?,
    closeMerged: () -> Unit,
    mergeCommitAsk: MergeCommitAsk?,
    closeMergeCommit: () -> Unit,
    openPr: (Boolean) -> Unit,
    merge: (mergeCommit: Boolean, push: Boolean) -> Unit,
) {
    val t = LocalModel.current.t
    val context = LocalContext.current
    fun title(text: String) = @Composable { Label(text, size = 18.sp, weight = FontWeight.SemiBold) }
    fun body(text: String) = @Composable { Label(text, size = 14.sp, color = palette.muted) }
    @Composable
    fun Action(text: String, onClick: () -> Unit) = TextButton(onClick) { Label(text, weight = FontWeight.Medium) }
    if (ask == TaskPanelPick.PULL_REQUEST || ask == TaskPanelPick.MERGE) {
        val merging = ask == TaskPanelPick.MERGE
        AlertDialog(
            onDismissRequest = closeAsk,
            title = title(t(if (merging) "mobile.deliver.mergeTitle" else "mobile.deliver.prTitle", "branch" to task.branch)),
            text = body(t(if (merging) "mobile.deliver.mergeBody" else "mobile.deliver.prBody")),
            confirmButton = {
                Column(horizontalAlignment = Alignment.End) {
                    if (merging) {
                        Action(t("mobile.deliver.mergePush")) { closeAsk(); merge(false, true) }
                        Action(t("mobile.deliver.mergeOnly")) { closeAsk(); merge(false, false) }
                    } else {
                        Action(t("changes.prAction")) { closeAsk(); openPr(false) }
                        Action(t("changes.prDraft")) { closeAsk(); openPr(true) }
                    }
                    Action(t("common.cancel"), closeAsk)
                }
            },
        )
    }
    prOpened?.let { url ->
        AlertDialog(
            onDismissRequest = closePr,
            title = title(t("changes.prCreated")),
            text = body(url),
            confirmButton = {
                if (url.isNotEmpty()) {
                    Action(t("mobile.deliver.openPr")) {
                        closePr()
                        context.startActivity(Intent(Intent.ACTION_VIEW, Uri.parse(url)).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
                    }
                }
            },
            dismissButton = { Action(t("common.done"), closePr) },
        )
    }
    mergedText?.let {
        AlertDialog(onDismissRequest = closeMerged, title = title(it), confirmButton = { Action(t("common.done"), closeMerged) })
    }
    mergeCommitAsk?.let { asked ->
        val params = asked.error.params.toList().toTypedArray()
        AlertDialog(
            onDismissRequest = closeMergeCommit,
            title = title(t("changes.notFastForwardTitle", *params)),
            text = body(t("changes.notFastForwardBody", *params)),
            confirmButton = { Action(t("changes.mergeCommitAction")) { closeMergeCommit(); merge(true, asked.push) } },
            dismissButton = { Action(t("common.cancel"), closeMergeCommit) },
        )
    }
}

/** Above a task's input once the agent is done: what changed, and opening a pull request; closed, it stays away until
 *  the changes change. While delivering: what is under way. Same as iOS's. */
@Composable
fun NextStepBar(
    task: TaskOverview, delivering: TaskPanelPick?, modifier: Modifier = Modifier, openChanges: () -> Unit = {}, openPr: () -> Unit,
) {
    val model = LocalModel.current
    val t = model.t
    Row(
        modifier.fillMaxWidth().clip(RoundedCornerShape(14.dp)).background(palette.raised)
            .border(1.dp, palette.line, RoundedCornerShape(14.dp)).padding(start = 14.dp, end = 6.dp, top = 6.dp, bottom = 6.dp)
            .heightIn(min = 36.dp),
        Arrangement.spacedBy(10.dp), Alignment.CenterVertically,
    ) {
        Icon(R.drawable.ic_diff, size = 14.dp, tint = palette.muted)
        if (delivering != null) {
            Label(
                t(if (delivering == TaskPanelPick.MERGE) "mobile.deliver.merging" else "mobile.deliver.pushing"),
                Modifier.weight(1f), size = 14.sp, color = palette.muted, maxLines = 1,
            )
            CircularProgressIndicator(Modifier.size(16.dp), color = palette.muted, strokeWidth = 2.dp)
            Box(Modifier.size(6.dp))
        } else {
            val diff = task.diff
            Text(
                buildAnnotatedString {
                    if (diff != null) {
                        append(t("changes.files", "count" to diff.files))
                        withStyle(SpanStyle(color = palette.greenText)) { append("  +${diff.insertions}") }
                        withStyle(SpanStyle(color = palette.bad)) { append(" −${diff.deletions}") }
                    }
                },
                // The summary of what changed opens the changes.
                Modifier.weight(1f).clickable(role = Role.Button, onClickLabel = t("changes.title"), onClick = openChanges)
                    .heightIn(min = 32.dp).wrapContentHeight(Alignment.CenterVertically),
                color = palette.text, fontSize = 14.sp, maxLines = 1, overflow = TextOverflow.Ellipsis,
            )
            Box(
                Modifier.clip(CircleShape).background(palette.text).clickable(role = Role.Button, onClick = openPr)
                    .padding(horizontal = 12.dp, vertical = 6.dp),
            ) { Label(t("mobile.nextStep.prShort"), size = 14.sp, weight = FontWeight.SemiBold, color = palette.bg, maxLines = 1) }
            Box(
                Modifier.size(28.dp).clip(CircleShape).clickable(role = Role.Button) { model.closeNextStep(task) }
                    .semantics { contentDescription = t("mobile.nextStep.hide") },
                Alignment.Center,
            ) { Icon(R.drawable.ic_x, size = 12.dp, tint = palette.muted) }
        }
    }
}
