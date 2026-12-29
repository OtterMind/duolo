package io.duolo.app.core

import kotlinx.serialization.EncodeDefault
import kotlinx.serialization.ExperimentalSerializationApi
import kotlinx.serialization.KSerializer
import kotlinx.serialization.SerialName
import kotlinx.serialization.Serializable
import kotlinx.serialization.builtins.nullable
import kotlinx.serialization.descriptors.SerialDescriptor
import kotlinx.serialization.encoding.Decoder
import kotlinx.serialization.encoding.Encoder
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonDecoder
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonNull
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.booleanOrNull
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.contentOrNull
import kotlinx.serialization.json.decodeFromJsonElement
import kotlinx.serialization.json.encodeToJsonElement
import kotlinx.serialization.json.int
import kotlinx.serialization.json.intOrNull
import kotlinx.serialization.json.jsonArray
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import kotlinx.serialization.json.long
import kotlinx.serialization.json.longOrNull
import kotlinx.serialization.json.put

// 电脑和手机之间的消息，和 crates/duolo-core/src/wire.rs、event.rs 一致。

/** 消息格式的版本。 */
const val WIRE_VERSION = 1

/** 多出来的字段忽略、缺了的用默认值，新旧版本可以互通。 */
val WireJson = Json {
    ignoreUnknownKeys = true
    encodeDefaults = true
    explicitNulls = true
}

/** `color` is the icon's color (the plugin's `icon_color`, `#rrggbb`); the text's color without one.`reviews`: whether it can review in the
 *  background; null from computers that don't say. */
@Serializable
data class AgentOption(
    val kind: String,
    val name: String,
    val color: String? = null,
    val reviews: Boolean? = null,
    /** In [Overview.agents]: installed only on a remote host, not on the computer; never offered for the computer's tasks. */
    val elsewhere: Boolean = false,
    /** For an agent added in the computer's Settings: the hash of its icon ([AgentIcon]), which the app hasn't built in. */
    val icon: String? = null,
)

/** An agent's icon from the computer, for an agent added in its Settings (the app has only the built-in agents' icons): plain
 *  shapes in a [width] × [height] box, drawn in the agent's color. [icon] is the hash [AgentOption.icon] gives. */
@Serializable
data class AgentIcon(val kind: String, val icon: String, val width: Double, val height: Double, val paths: List<IconPath>)

/** One shape of an [AgentIcon]: SVG path data, stroked [stroke] wide with [cap] ends, else filled. */
@Serializable
data class IconPath(val d: String, val stroke: Double? = null, val cap: String? = null, val evenOdd: Boolean = false)

@Serializable
data class ProjectOverview(
    val id: String,
    val name: String,
    val branch: String = "",
    val branches: List<String> = emptyList(),
    /** The remote host it is on, by name (a WSL distro, "Ubuntu"); null for the computer itself. */
    val host: String? = null,
    /** Features the computer has ([Overview.features]) but this project's host doesn't yet. */
    val missing: List<String> = emptyList(),
    /** The agents installed on its remote host; empty for the computer's own projects and from old computers. */
    val agents: List<AgentOption>? = null,
    /** Its repositories by their folder in it, when it holds several ([Feature.MULTI_REPO]): a new task's main one and the
     *  others it changes too. */
    val repos: List<String> = emptyList(),
    /** Quick tasks (no project, no git): listed after the others and named in the phone's language. */
    val quick: Boolean = false,
    /** The branch a new task starts from in each of [repos], by name, when the project sets one ([Feature.REPO_BASES]). */
    val repoBases: Map<String, String> = emptyMap(),
) {
    /** What the lists show: the name, and the host for a remote project ("shop · Ubuntu"). */
    val label: String get() = host?.let { "$name · $it" } ?: name
}

/** A project being added from a phone ([Overview.adding]): a clone's progress, or why it failed. */
@Serializable
data class AddingProject(
    /** The folder it goes to on the computer. */
    val name: String,
    /** What is cloned; null for a new empty folder. */
    val url: String? = null,
    /** How far the clone is (0–100), when known. */
    val percent: Int? = null,
    /** Why it failed, in the computer's words; null while it runs. */
    val error: String? = null,
)

/** A folder on the computer ([DesktopMessage.Folders]). */
@Serializable
data class FolderEntry(
    val name: String,
    /** Its whole path, sent back to browse into it or to add it ([Command.CreateProject.path]). */
    val path: String,
    /** It is a git repository. */
    val repo: Boolean = false,
)

/** A model an agent offers ([DesktopMessage.Models]). */
@Serializable
data class ModelOverview(
    /** What the agent takes to pick it ([Command.CreateTask.model]). */
    val id: String,
    /** The agent's name for it; empty when it gives none. */
    val name: String = "",
    val description: String = "",
    /** The one used when none is chosen. */
    val default: Boolean = false,
) {
    /** What the lists show. */
    val label: String get() = name.ifEmpty { id }
}

/** Return the prompt event number `seq` with the answer. Submit all `questions` together via [Command.AnswerForm]. */
@Serializable
data class PromptOverview(
    val seq: Long,
    val question: String,
    val detail: String = "",
    val options: List<String>,
    @EncodeDefault(EncodeDefault.Mode.NEVER) val questions: List<FormQuestion> = emptyList(),
)

/** One question of a form an agent asks in chat mode (`Question` in crates/duolo-core/src/event.rs). */
@Serializable
data class FormQuestion(
    /** A short name for it, may be empty. */
    val header: String = "",
    val question: String,
    /** May be empty: then only the user's own words answer it. */
    val options: List<FormOption> = emptyList(),
    /** Any number of options may be picked; otherwise one. */
    val multi: Boolean = false,
    /** The user may answer in their own words. */
    val other: Boolean = false,
    /** What the user writes is a secret: not shown as it is typed. */
    val secret: Boolean = false,
    @EncodeDefault(EncodeDefault.Mode.NEVER) val textInput: FormTextInput? = null,
) {
    /** Words may be written for it. */
    val takesWords: Boolean get() = other || options.isEmpty()
}

@Serializable
data class FormTextInput(val multiline: Boolean, val prefill: String, val placeholder: String)

@Serializable
data class FormOption(val label: String, val description: String = "")

/**
 * The answer to one [FormQuestion]: the options picked (from 0) and the user's own words, either may be empty. The
 * rules are the contract's (`forms` in mobile/contract/behavior.json); same as iOS (`FormAnswer` in DuoloKit).
 */
@Serializable
data class FormAnswer(
    @EncodeDefault(EncodeDefault.Mode.NEVER) val picked: List<Int> = emptyList(),
    @EncodeDefault(EncodeDefault.Mode.NEVER) val text: String = "",
) {
    /** It answers [question]: the options exist, no repeats, at most one unless multi-select, words only where taken, and something is answered. */
    fun fits(question: FormQuestion): Boolean {
        val words = text.isNotBlank()
        val optionsFit = picked.toSet().size == picked.size && picked.all { it in question.options.indices } && (question.multi || picked.size <= 1)
        return optionsFit && (!words || question.takesWords) && (words || picked.isNotEmpty() || question.textInput != null)
    }

    /** Tapping option [i]: ticks or unticks it in a multi-select; in a single choice picks it (again: unpicks it) and drops the words written. */
    fun toggled(i: Int, question: FormQuestion): FormAnswer =
        if (question.multi) copy(picked = if (i in picked) picked - i else (picked + i).sorted())
        else FormAnswer(picked = if (picked.firstOrNull() == i) emptyList() else listOf(i))

    /** Words written: in a single choice they stand instead of the picked option; in a multi-select they go with the ticked ones. */
    fun written(words: String, question: FormQuestion): FormAnswer =
        if (question.multi) copy(text = words) else FormAnswer(picked = if (words.isBlank()) picked else emptyList(), text = words)

    fun sent(question: FormQuestion): FormAnswer = if (question.textInput != null) this else copy(text = text.trim())
}

@Serializable
data class ReviewOverview(
    val truncated: Boolean = false,
    val finishedAt: Long,
    val ok: Boolean,
    val verdict: String,
    val issues: Int = 0,
    val summary: String = "",
    /** 第几轮，旧的电脑不发时是 1。 */
    val round: Int = 1,
    /** 谁审的（Agent 的种类）、为什么审。 */
    val reviewer: String? = null,
    val reason: String? = null,
    /** 逐条问题；结论没照格式写时为空，只显示整段结论。 */
    val findings: List<FindingOverview> = emptyList(),
    /** What the user asked the reviewer to look at. */
    val focus: String? = null,
    /** Earlier rounds the computer still keeps, oldest first ([PhoneMessage.ReviewRound]). */
    val earlier: List<Int> = emptyList(),
    /**
     * The base branch this round compared with, when the task has been based on another since: its verdict is not
     * about the current change. Older computers don't send it.
     */
    val staleBase: String? = null,
    /** In a window the findings are left out and only counted here; they are read with [PhoneMessage.ReviewRound] for
     *  [round] ([SyncEngine] fills them in). */
    val brief: ReviewBrief? = null,
) {
    /** Findings waiting for the user's decision, as counted in a window ([brief]: the findings read for it may be a little
     *  behind), else as they are here. */
    val waitingCount: Int get() = brief?.waiting ?: findings.count { it.awaitsYou }

    /** Of those, the ones not looked at as they are now. */
    val unlookedCount: Int get() = brief?.unlooked ?: findings.count { it.awaitsYou && !it.looked }

    /** The writer answered some findings: reviewing again is a recheck. */
    val answered: Boolean get() = brief?.answered ?: findings.any { it.fixed != null }

    /** The version of the findings a window left out, the task's `v` from a computer that doesn't give one. */
    fun findingsVersion(task: TaskOverview): String = brief?.v?.takeIf { it.isNotEmpty() } ?: task.v

    /** Its findings were left out of the overview and aren't here yet. */
    val findingsLeftOut: Boolean get() = findings.isEmpty() && (brief?.findings ?: 0) > 0
}

/** The findings a window's review left out, counted. */
@Serializable
data class ReviewBrief(
    val findings: Int = 0,
    /** The writer declined to fix them and the user hasn't decided (`awaitsYou`). */
    val waiting: Int = 0,
    /** Of [waiting], the ones not looked at as they are now. */
    val unlooked: Int = 0,
    /** The writer answered some: reviewing again is a recheck. */
    val answered: Boolean = false,
    /** The findings' version: changes when any of them does, and only then. */
    val v: String = "",
)

/** A review finding as the user saw it: its number and revision. */
@Serializable
data class FindingRevision(val item: Int, val revision: Long)

/** 审阅的一条问题，和写代码的 Agent 的回应、你的决定。 */
@Serializable
data class FindingOverview(
    val revision: Long = 0,
    val id: Int,
    /** `critical`、`suggestion` 或 `style`: P0, P1 and P2. */
    val severity: String = "suggestion",
    val location: String? = null,
    val text: String = "",
    /** 改了（true）、不改（false，理由在 `note`）；还没回应时为空。 */
    val fixed: Boolean? = null,
    val note: String = "",
    /** `accepted`（同意不改）或 `must_fix`（还是要改）。 */
    val decision: String? = null,
    /** 还要处理：没改，也没有被同意不改。 */
    val open: Boolean = false,
    /** Handed to an agent to fix already. */
    val sent: Boolean = false,
    /** Handed back and waiting on the computer to reach the agent: not handed back again meanwhile. Older computers
     *  leave it out. */
    val queued: Boolean = false,
    /** Goes back to be fixed by default: P0, or an unverified possible blocker. Older computers leave it out. */
    val blocking: Boolean? = null,
    /** Looked at as it is now, the review closed ([Command.FindingsLooked]): it no longer waits in Duolo Bot's list. */
    val looked: Boolean = false,
) {
    /** 等你决定：它说不改，你还没表态。 */
    val awaitsYou: Boolean get() = open && fixed == false

    /** Still for the writer to handle, and not sent back already (a "fix it anyway" went back on its own) nor waiting
     *  to be. */
    val toSend: Boolean get() = open && fixed == null && decision != "must_fix" && !sent && !queued

    /** Goes back to be fixed by default; on an older computer that doesn't say, only P0 does. */
    val goesBack: Boolean get() = blocking ?: (severity == "critical")
}

/** What goes back to be fixed unless the user picks otherwise: the P0 ones and unverified possible blockers not sent
 *  yet; none when the reviewer says the approach itself needs rethinking (mobile/contract/behavior.json `findingPicks`).
 *  Same as iOS. */
val ReviewOverview.defaultPicks: Set<Int>
    get() = if (verdict == "rework") emptySet() else findings.filter { it.toSend && it.goesBack }.map { it.id }.toSet()

/** 调度 bot 拆出来的方案；`status` 是 `proposed`（等你批准）、`approved`、`discarded`。 */
@Serializable
data class PlanOverview(
    val id: Long,
    val title: String = "",
    /** Unix 毫秒。 */
    val createdAt: Long = 0,
    val items: List<PlanItemOverview> = emptyList(),
    /** 新建、删除的定时任务。 */
    val automations: List<PlanAutomationOverview> = emptyList(),
    /** Generic actions (clean, archive…), after tasks and automations. */
    val actions: List<PlanActionOverview> = emptyList(),
    /** Actions Duolo Bot ran on its own under the settings, not a plan waiting for approval. */
    val direct: Boolean = false,
    /** Started without approval because the autonomy setting allowed it. */
    val auto: Boolean = false,
    val agreement: String? = null,
    val conflicts: List<String> = emptyList(),
    val status: String = "proposed",
)

/** `task` 是接着做的已有任务，`created` 是批准后建好的任务。 */
@Serializable
data class PlanItemOverview(
    val title: String = "",
    val project: String? = null,
    val task: Long? = null,
    val writer: AgentOption,
    val reviewer: AgentOption,
    val review: Boolean = true,
    val files: List<String> = emptyList(),
    val created: Long? = null,
    /** 交给写代码的 Agent 的需求，只在等批准时有。 */
    val prompt: String? = null,
    /** 为什么（不）审阅，只在等批准时有。 */
    val reviewNote: String? = null,
    /** Unticked when approved. */
    val skipped: Boolean = false,
)

/** One action in a plan: the title and detail the desktop wrote (translated), shown as is. */
@Serializable
data class PlanActionOverview(
    val kind: String = "",
    val title: String = "",
    val detail: String = "",
    /** The task it concerns. */
    val task: Long? = null,
    /** `read`, `reversible`, `hard`, `external`; null for an unknown action. */
    val risk: String? = null,
    val reason: String? = null,
    /** Once run: `done`, `failed`, `skipped`; null before. */
    val status: String? = null,
    /** What was done, or why it failed. */
    val note: String = "",
)

/** 方案里的一个定时任务：新建，或者删除（`remove`，这时名字和时间表是它现在的）。 */
@Serializable
data class PlanAutomationOverview(
    val remove: Boolean = false,
    val name: String = "",
    /** 5 段的 cron，按电脑的时区。 */
    val cron: String = "",
    val project: String? = null,
    val task: Long? = null,
    /** 接下来几次的时间（Unix 毫秒）。 */
    val nextRuns: List<Long> = emptyList(),
    /** 每次交给 Agent 的需求，只在等批准时有。 */
    val prompt: String? = null,
    /** 批准后建好的定时任务编号。 */
    val created: Long? = null,
    /** Unticked when approved. */
    val skipped: Boolean = false,
)

/** 一个定时任务和最近几次的结果（新的在前）。 */
@Serializable
data class AutomationOverview(
    val id: Long,
    val name: String = "",
    /** 5 段的 cron，按电脑的时区。 */
    val cron: String = "",
    val enabled: Boolean = true,
    /** 连续失败好几次被自动暂停的。 */
    val autoPaused: Boolean = false,
    /** 下一次（Unix 毫秒）。 */
    val nextRunAt: Long? = null,
    /** 每次在哪个项目里新建任务（项目名）；不针对哪个项目的没有。 */
    val project: String? = null,
    val task: Long? = null,
    val prompt: String = "",
    val runs: List<AutomationRunOverview> = emptyList(),
)

/**
 * 定时任务的一次执行。`status`：`ok`、`attention`、`failed`、`waiting`、还在做的 `running`、
 * 没执行的 `skipped`（原因在 `reason`）、没建成任务的 `error`。
 */
@Serializable
data class AutomationRunOverview(
    /** Unix 毫秒。 */
    val at: Long,
    val task: Long? = null,
    val status: String = "running",
    val reason: String? = null,
    val summary: String = "",
)

@Serializable
data class DiffOverview(val files: Int, val insertions: Int, val deletions: Int)

/** A message of the user's an agent in chat mode has not read yet: not in the conversation ([TaskOverview.unread]). */
@Serializable
data class UnreadMessage(
    /** Which one, for [Command.WithdrawMessage] and [Command.SendMessageNow]. */
    val id: Long,
    /** Its beginning ([LIMIT] characters). */
    val text: String = "",
    val images: Int = 0,
    /** It doesn't go by itself: the user stopped the agent since. */
    val held: Boolean = false,
    val removable: Boolean = false,
) {
    /** Whether this is the message [sent] from here, whose words may be longer. */
    fun says(sent: String): Boolean {
        val words = sent.trim()
        val cut = if (words.codePointCount(0, words.length) <= LIMIT) words else words.substring(0, words.offsetByCodePoints(0, LIMIT))
        return cut.trim() == text.trim()
    }

    companion object {
        /** As much of a long one as the computer sends, in code points. */
        private const val LIMIT = 500

        /** Which of the messages [sent] from here to a task, in that order, are among its [unread] ones: from then on the
         *  computer shows them, and one it no longer lists was read or taken back. Each is a message of its own;
         *  [counted]: those an earlier one was, kept for the next time. */
        fun listed(sent: List<String>, unread: List<UnreadMessage>, counted: MutableSet<Long>): Set<Int> {
            counted.retainAll(unread.map { it.id }.toSet())
            return sent.indices.filterTo(mutableSetOf()) { at ->
                val message = unread.firstOrNull { it.id !in counted && it.says(sent[at]) }
                message != null && counted.add(message.id)
            }
        }
    }
}

@Serializable
data class TaskOverview(
    val id: Long,
    val project: String,
    val title: String,
    val untitled: Boolean = false,
    val branch: String = "",
    val status: String,
    /** 列表上显示的状态，电脑按 crates/duolo-core/src/wire.rs 的 `TaskState` 算好；不认识的当作未启动。 */
    val state: String = "not_started",
    /** 改的是项目里的哪个仓库；项目本身就是仓库时为空。 */
    val repo: String = "",
    /** The remote host it runs on, by name; null for the computer itself. Its number is the computer's for it. */
    val host: String? = null,
    val writer: AgentOption,
    val reviewer: AgentOption,
    val updatedAt: Long,
    val since: Long = 0,
    val last: String = "",
    val prompt: PromptOverview? = null,
    val reviewingSince: Long? = null,
    /** The running review, by its `review_started` event ([Command.CancelReview] names it). */
    val reviewRun: Long? = null,
    val review: ReviewOverview? = null,
    val diff: DiffOverview? = null,
    val seq: Long = 0,
    /** 在等用户、可是电脑认不出要选什么时，终端底部的画面：照着它按键回答（[Command.PressKeys]）。 */
    val screen: String? = null,
    /** 由哪个定时任务建的（定时任务的名字）。 */
    val automation: String? = null,
    /** Runs in the project folder itself: it can only be relayed, not reviewed or forked. */
    val inPlace: Boolean = false,
    /** Agents that worked on it before and would pick their own conversation back up when relayed to. */
    val resumable: List<String> = emptyList(),
    /** The account its writer uses ([AccountOverview.id]); null when its agent has no accounts to pick from. */
    val account: String? = null,
    /** The writer has a saved account for its next launch. */
    val accountPinned: Boolean = false,
    /** The saved account token can differ from the live one. Older computers only send the flag. */
    val pinnedAccount: String? = null,
    /** How many times its writer was given work since the computer's Duolo started; a relay names the one the user saw. */
    val turn: Long = 0,
    /** What it waits on the user for, one key per thing with its version (a push's [Notice.keys]); empty from old computers. */
    val waiting: List<String> = emptyList(),
    /** The computer can't read what its writer says (an agent in the terminal whose record it doesn't read): the
     *  conversation has only what was sent to it. False from old computers. */
    val repliesUnseen: Boolean = false,
    /** The user's messages its writer has not read yet (chat mode), in the order they go; empty from old computers. */
    val unread: List<UnreadMessage> = emptyList(),
    /** Its version in a window: changes whenever anything of the task does, what was cut from the row included. Empty
     *  in a whole overview. */
    val v: String = "",
)

/** Tokens by kind (crates/duolo-core/src/tokens.rs `Tokens`): [input] is what wasn't read from the cache. */
@Serializable
data class Tokens(
    val input: Long = 0,
    val cacheRead: Long = 0,
    val cacheWrite: Long = 0,
    val output: Long = 0,
) {
    val total: Long get() = input + cacheRead + cacheWrite + output
}

/** The tokens a computer's agents used in a period (`TokenReport`), as the token tab shows it. */
@Serializable
data class TokenReport(
    /** When the computer put it together (Unix milliseconds). */
    val at: Long = 0,
    val days: Int = 0,
    /** The buckets are hours (the last 24), not days. */
    val hourly: Boolean = false,
    val total: Tokens = Tokens(),
    val sessions: Int = 0,
    /** The most first. */
    val agents: List<AgentTokens> = emptyList(),
    /** The most first. */
    val models: List<ModelTokens> = emptyList(),
    /** Oldest first, each with every agent's total in [agents]' order. */
    val buckets: List<TokenBucket> = emptyList(),
    /** The request it answers ([PhoneMessage.TokenUsage.request]). */
    val request: String? = null,
)

@Serializable
data class AgentTokens(
    val agent: String,
    val name: String = agent,
    /** Its brand color (`#d97757`), when its plugin says. */
    val color: String? = null,
    val tokens: Tokens = Tokens(),
    val sessions: Int = 0,
)

@Serializable
data class ModelTokens(val model: String, val agent: String, val tokens: Tokens = Tokens())

@Serializable
data class TokenBucket(
    /** Its start (Unix seconds). */
    val start: Long,
    val agents: List<Long> = emptyList(),
)

/** The accounts of a computer's agents and their usage (crates/duolo-core/src/wire.rs `AccountsOverview`). */
@Serializable
data class AccountsOverview(
    /** When the computer put it together (Unix milliseconds): the latest wins. */
    val at: Long,
    val autoSwitch: Boolean = false,
    val agents: List<AgentAccounts> = emptyList(),
    /** The request it answers ([PhoneMessage.Accounts.request]); null from old computers. */
    val request: String? = null,
    /** The answer once sign-ins and usage were checked, the last to its request; false for the one from what the
     *  computer knew at once. */
    val checked: Boolean = false,
)

@Serializable
data class AgentAccounts(
    val agent: AgentOption,
    /** Whether usage can be read for this agent. */
    val usage: Boolean = false,
    val accounts: List<AccountOverview> = emptyList(),
)

/** One account; its folder stays on the computer ([id] is a hash of it, empty for the default account). */
@Serializable
data class AccountOverview(
    val id: String,
    /** `default`, `duolo`, or the other app's name. */
    val source: String = "",
    /** The name the user gave it on the computer, shown instead of the email; empty for none. */
    val name: String = "",
    /** Its number when neither is known ("Account 2"); null from an older computer: its place in the list then. */
    val number: Int? = null,
    /** The user left it out of switching automatically. */
    val paused: Boolean = false,
    val email: String = "",
    val signedIn: Boolean? = null,
    val chosen: Boolean = false,
    /** Running agents that use it now. */
    val inUse: Int = 0,
    /** When it ran out (Unix milliseconds); auto-switching skips it for an hour. */
    val exhaustedAt: Long? = null,
    val plan: String? = null,
    val windows: List<UsageWindowOverview> = emptyList(),
    val extra: ExtraUsageOverview? = null,
    val resetCredits: Int? = null,
    /** When the subscription renews (Unix milliseconds). */
    val renewsAt: Long? = null,
    /** When the usage shown was read (Unix milliseconds); null while it is being checked. */
    val checkedAt: Long? = null,
    /** `signedOut` or `failed`. */
    val problem: String? = null,
)

/** A usage window as the computer worked it out (level and pace included). */
@Serializable
data class UsageWindowOverview(
    /** 300 is five hours, 10080 a week. */
    val minutes: Int,
    /** Counts only this model; null for all models together. */
    val model: String? = null,
    /** 0–100. */
    val percent: Double,
    val resetsAt: Long? = null,
    /** `normal`, `warning` or `critical`. */
    val level: String = "normal",
    /** At this pace it runs out then, before it resets. */
    val runsOutAt: Long? = null,
)

/** Usage paid for beyond the plan: [kind] `spend` (this month, and the cap), `credits`, or `balance` (money paid in ahead). */
@Serializable
data class ExtraUsageOverview(
    val kind: String,
    val currency: String = "",
    val spent: Double = 0.0,
    val limit: Double? = null,
    val balance: Double = 0.0,
    val unlimited: Boolean = false,
)

@Serializable
data class Overview(
    val rev: Long,
    val projects: List<ProjectOverview> = emptyList(),
    val tasks: List<TaskOverview> = emptyList(),
    val agents: List<AgentOption> = emptyList(),
    val writer: String = "",
    val reviewer: String = "",
    /** 电脑上的语音设置，手机说话时照着用。 */
    val voice: VoiceOverview = VoiceOverview(),
    /** 调度 bot 的任务：置顶，不放进任务列表。 */
    val bot: Long? = null,
    /** bot 拆出来的方案，按提出的先后。 */
    val plans: List<PlanOverview> = emptyList(),
    val automations: List<AutomationOverview> = emptyList(),
    /** Legacy payload retained for older computers and cached overviews. Never applied to the UI. */
    @Serializable(with = PhoneThemeSerializer::class)
    val theme: PhoneTheme? = null,
    val reviewsDisabled: Boolean = false,
    val automationsDisabled: Boolean = false,
    val dispatchDisabled: Boolean = false,
    /** What the bot can do and its follow-ups, for the + by its input; null from computers that don't send it. */
    val botHome: BotHomeOverview? = null,
    /** The bot asks you to pick one of a few options (contract `botAsk`). */
    val botAsk: BotAskOverview? = null,
    /** What the computer can do beyond the first version ([Feature]); empty from old computers. */
    val features: List<String> = emptyList(),
    /** What waits for the user on the computer and its hosts, as the computer counts it; null from old computers. [badgeAt]:
     *  when it was counted (the computer's clock). */
    val badge: Int? = null,
    val badgeAt: Long = 0,
    val noticeAt: Long = 0,
    /** A window ([PhoneFeature.OVERVIEW_WINDOW]): how many tasks of each project (by id) were left out of it, read with
     *  [PhoneMessage.TaskPage]. Null in a whole overview. */
    val older: Map<String, Int>? = null,
    /** A window: how many plans were left out of it, read with [PhoneMessage.PlanHistory]. */
    val olderPlans: Int = 0,
    /** Projects being added from a phone ([Command.CreateProject]); one that is in leaves the list. */
    val adding: List<AddingProject> = emptyList(),
)

/** A task in the window this phone has, and its version there ([TaskOverview.v]). */
@Serializable
data class RowVersion(val id: Long, val v: String)

/** Where a page of older tasks starts: after the task [id] last updated at [at], newest first. */
@Serializable
data class TaskCursor(val at: Long, val id: Long)

/** The bot's question with its options; [at] (Unix milliseconds) tells one question from the next. */
@Serializable
data class BotAskOverview(val at: Long = 0, val question: String = "", val options: List<String> = emptyList())

/** The bot's home (crates/duolo-core/src/wire.rs `BotHomeOverview`): capabilities by group, shortcuts, follow-ups. */
@Serializable
data class BotHomeOverview(
    val groups: List<BotGroupOverview> = emptyList(),
    val quick: List<String> = emptyList(),
    val wakes: List<BotWakeOverview> = emptyList(),
)

@Serializable
data class BotGroupOverview(val id: String = "", val title: String = "", val entries: List<BotEntryOverview> = emptyList())

/** Picking it fills the input with [say], or sends it when [send]. */
@Serializable
data class BotEntryOverview(
    val id: String = "",
    val icon: String = "",
    val title: String = "",
    val body: String = "",
    val say: String = "",
    val send: Boolean = false,
)

@Serializable
data class BotWakeOverview(val id: Long, val message: String = "", val `when`: String = "")

/**
 * The computer's theme as phone colors (docs/plugin-p0.md 五.6): name → `#rrggbb`, one set per appearance.
 * Names are the ones in `Palette` (bg, raised, text, green, wait…); unknown names and unreadable values are ignored.
 */
@Serializable
data class PhoneTheme(val light: Map<String, String> = emptyMap(), val dark: Map<String, String> = emptyMap()) {
    /** The readable colors for one appearance, as `0xRRGGBB`. */
    fun colors(dark: Boolean): Map<String, Long> =
        (if (dark) this.dark else light).mapNotNull { (name, hex) -> rgb(hex)?.let { name to it } }.toMap()

    companion object {
        /** `#rrggbb` → `0xRRGGBB`; anything else is null. */
        fun rgb(hex: String): Long? =
            if (hex.length == 7 && hex.startsWith('#') && hex.drop(1).all { it in '0'..'9' || it in 'a'..'f' || it in 'A'..'F' })
                hex.drop(1).toLong(16)
            else null
    }
}

/**
 * Keeps only the string entries of `light` and `dark`, so a broken theme never breaks the overview. A theme that is
 * not an object at all (`3`, `"x"`, `[]`) is no theme, as on iOS.
 */
object PhoneThemeSerializer : KSerializer<PhoneTheme?> {
    override val descriptor: SerialDescriptor = PhoneTheme.serializer().nullable.descriptor

    override fun deserialize(decoder: Decoder): PhoneTheme? {
        val theme = (decoder as JsonDecoder).decodeJsonElement() as? JsonObject ?: return null
        fun strings(set: JsonElement?): Map<String, String> =
            (set as? JsonObject).orEmpty().mapNotNull { (name, value) ->
                (value as? JsonPrimitive)?.takeIf { it.isString }?.let { name to it.content }
            }.toMap()
        return PhoneTheme(strings(theme["light"]), strings(theme["dark"]))
    }

    @OptIn(ExperimentalSerializationApi::class)
    override fun serialize(encoder: Encoder, value: PhoneTheme?) {
        if (value == null) encoder.encodeNull() else encoder.encodeSerializableValue(PhoneTheme.serializer(), value)
    }
}

/** 语音设置：要认准的词、说完后是否整理成指令（电脑端设置 → 语音）。 */
@Serializable
data class VoiceOverview(val organize: Boolean = false, val words: List<String> = emptyList(), val disabled: Boolean = false)

/** 任务里发生的一件事。`raw` 是收到时的原样，保存的是它，升级之后能重新读出以前不认识的。 */
data class TaskEvent(val task: Long, val seq: Long, val at: Long, val kind: Kind, val raw: JsonObject) {
    @Serializable
    data class PromptTransform(val sent: String, val plugins: List<String>)
    val transform: PromptTransform?
        get() = raw["transform"]?.let { runCatching { WireJson.decodeFromJsonElement<PromptTransform>(it) }.getOrNull() }

    /** The images the user sent with a message. */
    val images: List<MessageImage>
        get() = raw["images"]?.let { runCatching { WireJson.decodeFromJsonElement<List<MessageImage>>(it) }.getOrNull() }.orEmpty()

    sealed interface Kind {
        data class TaskCreated(val title: String, val branch: String) : Kind
        data class TaskRenamed(val title: String, val branch: String) : Kind
        data object TaskClosed : Kind
        data class Message(val fromUser: Boolean, val text: String) : Kind
        data class Tool(val name: String, val target: String) : Kind
        data class Status(val status: String) : Kind
        data class Prompt(val question: String, val detail: String, val options: List<String>) : Kind
        data class ReviewStarted(val reviewer: String) : Kind
        data class ReviewFinished(val ok: Boolean, val verdict: String, val issues: Int, val summary: String) : Kind
        data class Diff(val stat: DiffOverview) : Kind

        /** 换了写代码的 Agent（或者接回了换账号前的会话）。 */
        data object WriterChanged : Kind

        /** 换账号时上下文太大，开了新会话接着做：原来会话的上下文和模型窗口（token）。 */
        data class FreshSession(val tokens: Long, val window: Long) : Kind

        /**
         * An account ran out and the agent went on with [to] (tokens, "" is the default account); [from] == [to] when it
         * waited for that account's usage. [fresh]: in a new session. [resumed]: false when it couldn't start. [signedOut]:
         * [from] didn't run out, its sign-in expired.
         */
        data class AccountSwitched(
            val from: String,
            val to: String,
            val fresh: Boolean,
            val resumed: Boolean,
            val signedOut: Boolean,
        ) : Kind

        /**
         * Every account ran out: it waits for usage and goes on by itself. [resetsAt]: Unix ms, when known. [signedOut]:
         * the sign-in of the one it used expired, the others ran out.
         */
        data class NoAccountLeft(val resetsAt: Long?, val signedOut: Boolean) : Kind

        /** Duolo Bot started over in a new conversation: what came before is an earlier one. */
        data object ConversationStarted : Kind

        /** Something Duolo told Duolo Bot on its own (a task stopped, a summary, a patrol), not the user. */
        data class Notice(val text: String) : Kind

        /** The agent couldn't do the user's turn, in its own words (a missing API key, a refused request). */
        data class AgentError(val text: String) : Kind

        /** The chat went back to before the event [to]: what was said and done from there on is undone. */
        data class Rewound(val to: Long) : Kind

        /** 更新版本的电脑发来的、这个版本还不认识的事件，或者字段对不上的。 */
        data object Unknown : Kind
    }

    companion object {
        fun parse(raw: JsonObject) = TaskEvent(
            task = raw.getValue("task").jsonPrimitive.long,
            seq = raw.getValue("seq").jsonPrimitive.long,
            at = raw["at"]?.jsonPrimitive?.long ?: 0,
            kind = runCatching { kind(raw) }.getOrDefault(Kind.Unknown),
            raw = raw,
        )

        private fun kind(o: JsonObject): Kind {
            fun text(key: String) = o.getValue(key).jsonPrimitive.also { require(it.isString) }.content
            return when (text("type")) {
                "task_created" -> Kind.TaskCreated(text("title"), text("branch"))
                "task_renamed" -> Kind.TaskRenamed(text("title"), text("branch"))
                "task_closed" -> Kind.TaskClosed
                "conversation_started" -> Kind.ConversationStarted
                "notice" -> Kind.Notice(text("text"))
                "message" -> Kind.Message(text("speaker") == "user", text("text"))
                "tool" -> Kind.Tool(text("tool"), text("target"))
                "status" -> Kind.Status(text("status"))
                "prompt" -> Kind.Prompt(text("question"), text("detail"), o.getValue("options").jsonArray.map { it.jsonPrimitive.content })
                "review_started" -> Kind.ReviewStarted(text("reviewer"))
                "writer_changed" -> Kind.WriterChanged
                "fresh_session" -> Kind.FreshSession(o.getValue("tokens").jsonPrimitive.long, o.getValue("window").jsonPrimitive.long)
                "account_switched" -> Kind.AccountSwitched(
                    text("from"),
                    text("to"),
                    o["fresh"]?.jsonPrimitive?.booleanOrNull ?: false,
                    o["resumed"]?.jsonPrimitive?.booleanOrNull ?: true,
                    o["signed_out"]?.jsonPrimitive?.booleanOrNull ?: false,
                )
                "agent_error" -> Kind.AgentError(text("text"))
                "rewound" -> Kind.Rewound(o.getValue("to").jsonPrimitive.long)
                "no_account_left" -> Kind.NoAccountLeft(
                    o["resets_at"]?.takeIf { it != JsonNull }?.jsonPrimitive?.long,
                    o["signed_out"]?.jsonPrimitive?.booleanOrNull ?: false,
                )
                "review_finished" -> Kind.ReviewFinished(
                    o.getValue("ok").jsonPrimitive.content.toBooleanStrict(),
                    text("verdict"),
                    o.getValue("issues").jsonPrimitive.int,
                    text("summary"),
                )
                "diff" -> Kind.Diff(WireJson.decodeFromJsonElement<DiffOverview>(o))
                else -> Kind.Unknown
            }
        }
    }
}

/** The command's name on the wire (`create_task`, `answer`…), for logs: says what was sent without its content. */
val Command.wireName: String
    get() = runCatching { WireJson.encodeToJsonElement(Command.serializer(), this).jsonObject["type"]?.jsonPrimitive?.content }.getOrNull() ?: "?"

/**
 * An image sent with a message (crates/duolo-core/src/event.rs `Image`, docs/design/attachments.md). The phone seals a copy
 * onto the server with [key], which goes only inside the end-to-end encrypted command; the computer keeps the image and the
 * task's events name it without the key.
 */
@OptIn(ExperimentalSerializationApi::class)
@Serializable
data class MessageImage(
    val id: String,
    val mime: String,
    val width: Int = 0,
    val height: Int = 0,
    val bytes: Long = 0,
    /** SHA-256 (hex) of the image itself, checked by the computer. */
    @EncodeDefault(EncodeDefault.Mode.NEVER) val sha256: String = "",
    /** Base64, 32 bytes: opens the copy sealed onto the server. Null once the computer has it. */
    @EncodeDefault(EncodeDefault.Mode.NEVER) val key: String? = null,
) {
    /** The file extension the computer and this phone keep it under; null for a type Duolo doesn't take. */
    val fileExtension: String?
        get() = when (mime) {
            "image/jpeg" -> "jpg"
            "image/png" -> "png"
            "image/webp" -> "webp"
            "image/gif" -> "gif"
            else -> null
        }

    /** Its file's name, when its id and type are ones Duolo makes (`Image::valid_id`): an id from an event can't name a
     *  file anywhere else. */
    val fileName: String?
        get() {
            val allowed = id.length in 16..64 && id.all { it in 'a'..'z' || it in 'A'..'Z' || it in '0'..'9' || it == '-' || it == '_' }
            return fileExtension?.takeIf { allowed }?.let { "$id.$it" }
        }

    companion object {
        /** Most images in one message, as the computer takes (`Image::MAX`). */
        const val MAX = 9
    }
}

/** 让电脑做的事。 */
@OptIn(ExperimentalSerializationApi::class)
@Serializable
sealed interface Command {
    @Serializable
    @SerialName("create_task")
    data class CreateTask(
        val project: String,
        val prompt: String,
        /** The main repository of a project of several (by its name in [ProjectOverview.repos]); null: the computer's
         *  default. With [branch] (the new branch's name) and [repos], needs [Feature.MULTI_REPO]. */
        @EncodeDefault val repo: String? = null,
        @EncodeDefault val base: String? = null,
        @EncodeDefault val branch: String? = null,
        @EncodeDefault val writer: String? = null,
        @EncodeDefault val reviewer: String? = null,
        /** Need [Feature.IMAGES], like those of [SendMessage]. */
        @EncodeDefault(EncodeDefault.Mode.NEVER) override val images: List<MessageImage> = emptyList(),
        /** The writer's own account ([AccountOverview.id]), only that one; needs [Feature.TASK_ACCOUNT]. */
        @EncodeDefault(EncodeDefault.Mode.NEVER) val account: String? = null,
        /** The project's other repositories the task changes too; needs [Feature.MULTI_REPO]. */
        @EncodeDefault(EncodeDefault.Mode.NEVER) val repos: List<String> = emptyList(),
        /** The writer's model ([ModelOverview.id]); null: its default. Needs [Feature.TASK_MODEL]. */
        @EncodeDefault(EncodeDefault.Mode.NEVER) val model: String? = null,
        /** The branch each of [repos] starts from, by name; one not here starts from the project's default. Needs
         *  [Feature.REPO_BASES]. */
        @EncodeDefault(EncodeDefault.Mode.NEVER) val bases: Map<String, String> = emptyMap(),
    ) : Command

    /** Adds a project to the computer's projects folder: a clone of [url] (into a folder [name], else named after it), or
     *  an empty repository [name]. A clone's progress is in [Overview.adding]. Needs [Feature.CREATE_PROJECT]; [urls]
     *  (cloned one after another into the folder [name], one project) and [path] (a folder on the computer, as
     *  [DesktopMessage.Folders] names it) need [Feature.PROJECT_SOURCES]. */
    @Serializable
    @SerialName("create_project")
    data class CreateProject(
        @EncodeDefault(EncodeDefault.Mode.NEVER) val name: String? = null,
        @EncodeDefault(EncodeDefault.Mode.NEVER) val url: String? = null,
        @EncodeDefault(EncodeDefault.Mode.NEVER) val urls: List<String> = emptyList(),
        @EncodeDefault(EncodeDefault.Mode.NEVER) val path: String? = null,
    ) : Command

    /** The text may be empty when images go with it; those need [Feature.IMAGES]. */
    @Serializable
    @SerialName("send_message")
    data class SendMessage(
        override val task: Long,
        val text: String,
        @EncodeDefault(EncodeDefault.Mode.NEVER) override val images: List<MessageImage> = emptyList(),
    ) : Command

    @Serializable
    @SerialName("answer")
    data class Answer(override val task: Long, val option: Int, val prompt: Long) : Command

    /** Answers a form ([PromptOverview.questions]): one answer for each question, in their order. */
    @Serializable
    @SerialName("answer_form")
    data class AnswerForm(override val task: Long, val prompt: Long, val answers: List<FormAnswer>) : Command

    /** 照着电脑终端的画面按键；`screen` 是按的时候看到的画面，电脑上的已经变了就不按。 */
    @Serializable
    @SerialName("press_keys")
    data class PressKeys(override val task: Long, val keys: List<String>, val screen: String) : Command

    @Serializable
    @SerialName("interrupt")
    data class Interrupt(
        override val task: Long,
        /** The messages the agent has not read stay, on hold. Needs [Feature.WAITING_MESSAGES]. */
        @EncodeDefault(EncodeDefault.Mode.NEVER) val keep: Boolean = false,
    ) : Command

    /** Takes back a message the agent has not read ([TaskOverview.unread]). Needs [Feature.WAITING_MESSAGES]. */
    @Serializable
    @SerialName("withdraw_message")
    data class WithdrawMessage(override val task: Long, val message: Long) : Command

    /** Stops the agent, if it works, so that it reads this message now. Needs [Feature.WAITING_MESSAGES]. */
    @Serializable
    @SerialName("send_message_now")
    data class SendMessageNow(override val task: Long, val message: Long) : Command

    @Serializable
    @SerialName("start_review")
    data class StartReview(override val task: Long) : Command

    /** Changes the task's reviewer (the agent kind), as the computer's own screen does. */
    @Serializable
    @SerialName("set_reviewer")
    data class SetReviewer(override val task: Long, val agent: String) : Command

    @Serializable
    @SerialName("close_task")
    data class CloseTask(override val task: Long) : Command

    /** 换账号时开了新会话（`fresh_session`）后，改为接回原来的会话。 */
    @Serializable
    @SerialName("resume_session")
    data class ResumeSession(override val task: Long) : Command

    /** 打开调度：电脑上还没有 bot 时新建。 */
    @Serializable
    @SerialName("open_bot")
    data object OpenBot : Command

    /** Start Duolo Bot over in a new conversation. */
    @Serializable
    @SerialName("new_bot_conversation")
    data object NewBotConversation : Command

    /** [items]: only the ticked items (from 1: tasks, automations, actions); null means all. */
    @Serializable
    @SerialName("approve_plan")
    data class ApprovePlan(val plan: Long, @EncodeDefault(EncodeDefault.Mode.NEVER) val items: List<Int>? = null) : Command

    @Serializable
    @SerialName("discard_plan")
    data class DiscardPlan(val plan: Long) : Command

    /** Cancel a wake-up the bot set for itself. */
    @Serializable
    @SerialName("cancel_wake")
    data class CancelWake(val wake: Long) : Command

    /** 写代码的 Agent 不改的那条：`accepted` 同意不改，`must_fix` 还是要改。 */
    @Serializable
    @SerialName("decide_finding")
    data class DecideFinding(override val task: Long, val item: Int, val decision: String) : Command

    /** 暂停、恢复定时任务。 */
    @Serializable
    @SerialName("set_automation_enabled")
    data class SetAutomationEnabled(val automation: Long, val enabled: Boolean) : Command

    /** 立即运行一次定时任务。 */
    @Serializable
    @SerialName("run_automation")
    data class RunAutomation(val automation: Long) : Command

    /** Review with [reviewer] (remembered; the task's own when null); [focus] is what it should look at. Needs [Feature.REVIEW_WITH]. */
    @Serializable
    @SerialName("review_with")
    data class ReviewWith(
        override val task: Long,
        @EncodeDefault(EncodeDefault.Mode.NEVER) val reviewer: String? = null,
        @EncodeDefault(EncodeDefault.Mode.NEVER) val focus: String? = null,
    ) : Command

    /** Stops the review that started with event [run] ([TaskOverview.reviewRun]). Needs [Feature.CANCEL_REVIEW]. */
    @Serializable
    @SerialName("cancel_review")
    data class CancelReview(override val task: Long, val run: Long) : Command

    /**
     * Sends review round [round]'s open P0 findings (or only [items]) to the writer, worded by the computer. Needs
     * [Feature.SEND_FINDINGS]; with a [fixer], that agent takes the task over to fix them ([Feature.SEND_FINDINGS_TO]).
     */
    @Serializable
    @SerialName("send_findings")
    data class SendFindings(
        override val task: Long,
        val round: Int,
        @EncodeDefault(EncodeDefault.Mode.NEVER) val items: List<Int>? = null,
        @EncodeDefault(EncodeDefault.Mode.NEVER) val fixer: String? = null,
    ) : Command

    /**
     * Hands the task to agent [to] like `duolo handoff`; [request] is the user's note (the reviewer's focus for a review).
     * [seen] is the writer the user saw when confirming a relay: the computer refuses (`taskChanged`) when it changed.
     * Needs [Feature.HANDOFF].
     */
    @Serializable
    @SerialName("handoff")
    data class Handoff(
        override val task: Long,
        val to: String,
        val mode: HandoffMode,
        @EncodeDefault(EncodeDefault.Mode.NEVER) val request: String = "",
        @EncodeDefault(EncodeDefault.Mode.NEVER) val seen: HandoffSeen? = null,
    ) : Command

    /** Agents of kind [agent] started from now on use this account ([AccountOverview.id]). Needs [Feature.ACCOUNTS]. */
    @Serializable
    @SerialName("change_account")
    data class ChangeAccount(val agent: String, val account: String, val previous: String, val version: String, val expected: String? = null) : Command

    @Serializable
    @SerialName("decide_finding_seen")
    data class DecideFindingSeen(override val task: Long, val item: Int, val decision: String, val round: Int, val revision: Long) : Command

    /** The user looked at these findings of review round [round] (each at the revision seen) and closed the review: they
     *  leave Duolo Bot's list until they change. Needs [Feature.FINDINGS_LOOKED]. */
    @Serializable
    @SerialName("findings_looked")
    data class FindingsLooked(override val task: Long, val round: Int, val items: List<FindingRevision>) : Command

    @Serializable
    @SerialName("choose_account")
    data class ChooseAccount(val agent: String, val account: String) : Command

    /** Switch accounts when usage runs out. Needs [Feature.ACCOUNTS]. */
    @Serializable
    @SerialName("set_auto_switch_account")
    data class SetAutoSwitchAccount(val on: Boolean) : Command

    /** Spends one of the account's usage-limit resets ([AccountOverview.id]). Needs [Feature.RESET_LIMITS]; nothing to
     *  reset now and none left come back as errors (`usageResetNothing`, `usageResetNoCredit`). */
    @Serializable
    @SerialName("reset_usage_limit")
    data class ResetUsageLimit(val agent: String, val account: String) : Command

    /** The account the task's writer uses ([AccountOverview.id]; null: the one chosen for the agent), from its next
     *  start or now ([restart]). Needs [Feature.TASK_ACCOUNT]. */
    @Serializable
    @SerialName("set_task_account")
    data class SetTaskAccount(
        override val task: Long,
        @EncodeDefault(EncodeDefault.Mode.NEVER) val account: String? = null,
        val restart: Boolean = false,
    ) : Command

    /** The task's agent waiting for usage, or that couldn't start after switching accounts, goes on now. Needs
     *  [Feature.RESTART_AGENT]. */
    @Serializable
    @SerialName("restart_agent")
    data class RestartAgent(override val task: Long) : Command

    /** Runs the task's writer in its terminal (`terminal`) or its chat mode (`chat`), going on with the same
     *  conversation. Needs [Feature.SET_SURFACE]: the terminal on the phone switches a chat over to mirror it. */
    @Serializable
    @SerialName("set_surface")
    data class SetSurface(override val task: Long, val surface: String) : Command

    /** Commits what is uncommitted, pushes the task's branch and opens a pull request into the remote's default branch,
     *  with the task's title and request; the result's `url` is the pull request's. Needs [Feature.DELIVER]. */
    @Serializable
    @SerialName("create_pr")
    data class CreatePr(override val task: Long, val draft: Boolean = false) : Command

    /** Commits what is uncommitted and merges the task's branch into its base, a merge commit only with [mergeCommit]
     *  (asked for after `mergeNotFastForward`); [push] then pushes the branch and the merge. Needs [Feature.DELIVER]. */
    @Serializable
    @SerialName("merge_task")
    data class MergeTask(
        override val task: Long,
        @SerialName("merge_commit") val mergeCommit: Boolean = false,
        val push: Boolean = false,
    ) : Command

    val task: Long? get() = null

    /** The computer feature it needs ([Overview.features]); null for what every computer knows. */
    val feature: String?
        get() = when (this) {
            is ReviewWith -> Feature.REVIEW_WITH
            is CancelReview -> Feature.CANCEL_REVIEW
            is SendFindings -> if (fixer == null) Feature.SEND_FINDINGS else Feature.SEND_FINDINGS_TO
            is Handoff -> Feature.HANDOFF
            is ChooseAccount, is ChangeAccount, is SetAutoSwitchAccount -> Feature.ACCOUNTS
            is ResetUsageLimit -> Feature.RESET_LIMITS
            is DecideFindingSeen -> Feature.DECIDE_SEEN
            is FindingsLooked -> Feature.FINDINGS_LOOKED
            is SetTaskAccount -> Feature.TASK_ACCOUNT
            is RestartAgent -> Feature.RESTART_AGENT
            is SetSurface -> Feature.SET_SURFACE
            is WithdrawMessage, is SendMessageNow -> Feature.WAITING_MESSAGES
            is Interrupt -> Feature.WAITING_MESSAGES.takeIf { keep }
            is CreatePr, is MergeTask -> Feature.DELIVER
            is SendMessage -> Feature.IMAGES.takeIf { images.isNotEmpty() }
            is CreateTask -> when {
                account != null -> Feature.TASK_ACCOUNT
                images.isNotEmpty() -> Feature.IMAGES
                bases.isNotEmpty() -> Feature.REPO_BASES
                repo != null || branch != null || repos.isNotEmpty() -> Feature.MULTI_REPO
                model != null -> Feature.TASK_MODEL
                else -> null
            }
            is CreateProject -> if (urls.isNotEmpty() || path != null) Feature.PROJECT_SOURCES else Feature.CREATE_PROJECT
            else -> null
        }

    /** The images that go with it. */
    val images: List<MessageImage> get() = emptyList()

    /**
     * A decision on what the user sees now (docs/design/mobile-architecture-rules.md, rule 1): sent only while the computer
     * is online, waiting for its result, never queued; a late "allow" could approve something else. The rest are intents
     * that still hold later. New commands are decisions (contract `commands`).
     */
    val isLive: Boolean get() = !(this is CreateTask || this is SendMessage || this is CloseTask || this is OpenBot || this is NewBotConversation)

    /** An intent that once is enough: asked again before its result, it isn't sent again (docs/design/realtime-sync.md, D6). */
    val isOnce: Boolean get() = this is CloseTask || this is OpenBot || this is NewBotConversation
}

/** How [Command.Handoff] hands a task over. */
@Serializable
enum class HandoffMode {
    /** The agent takes over in the same folder; the writer stops. */
    @SerialName("relay") RELAY,

    /** A new task on a copy of the current code; the original goes on. The result's `task` is the new one. */
    @SerialName("fork") FORK,

    /** The agent reviews the task (and becomes its reviewer). */
    @SerialName("review") REVIEW,
}

/** The writer a relay was confirmed for: its kind and when its status began ([TaskOverview.since]). */
@Serializable
data class HandoffSeen(val writer: String, val since: Long, val turn: Long = 0) {
    constructor(task: TaskOverview) : this(task.writer.kind, task.since, task.turn)
}

@Serializable
data class CommandResult(
    val ok: Boolean,
    val task: Long? = null,
    val error: String? = null,
    /** A pull request's address ([Command.CreatePr]). */
    @EncodeDefault(EncodeDefault.Mode.NEVER) val url: String? = null,
    /** What the error's text names (`{base}`, `{files}`), for [Localizer.error]. */
    @EncodeDefault(EncodeDefault.Mode.NEVER) val params: Map<String, String> = emptyMap(),
)

/** 手机发给电脑的。 */
@Serializable
sealed interface PhoneMessage {
    @Serializable
    @SerialName("sync")
    @OptIn(ExperimentalSerializationApi::class)
    data class Sync(
        @EncodeDefault(EncodeDefault.Mode.NEVER) val rev: Long? = null,
        /** What this phone can read ([PhoneFeature.ALL]); old computers ignore it. */
        @EncodeDefault(EncodeDefault.Mode.NEVER) val features: List<String> = emptyList(),
        /** The tasks whose new events this phone wants pushed (docs/design/realtime-sync.md, A3b); without it, every task's come. */
        @EncodeDefault(EncodeDefault.Mode.NEVER) val watching: List<Long>? = null,
        /** The version of each task in the window this phone has ([TaskOverview.v]), so a computer that doesn't know what
         *  it sent can send only what differs. */
        @EncodeDefault(EncodeDefault.Mode.NEVER) val rows: List<RowVersion> = emptyList(),
        /** The tasks this phone keeps outside the window and their versions, the latest first: the computer patches them by
         *  it (docs/design/push-pacing.md, P5); null when it doesn't say (the heartbeat's). */
        @EncodeDefault(EncodeDefault.Mode.NEVER) val older: List<RowVersion>? = null,
        /** The tasks the plan history gave this phone only the states of, by id. */
        @EncodeDefault(EncodeDefault.Mode.NEVER) val olderStates: Map<String, String> = emptyMap(),
        /** How many issues those of them found, by id (those that found any). */
        @EncodeDefault(EncodeDefault.Mode.NEVER) val olderIssues: Map<String, Int> = emptyMap(),
    ) : PhoneMessage

    /** Tasks left out of the overview's window, newest first, after [before] (the oldest this phone has); only
     *  [project]'s when given. Only to computers that send windows ([Overview.older]). [request] names it for its answer. */
    @Serializable
    @SerialName("task_page")
    @OptIn(ExperimentalSerializationApi::class)
    data class TaskPage(
        @EncodeDefault(EncodeDefault.Mode.NEVER) val project: String? = null,
        @EncodeDefault(EncodeDefault.Mode.NEVER) val before: TaskCursor? = null,
        @EncodeDefault(EncodeDefault.Mode.ALWAYS) val limit: Int = 0,
        @EncodeDefault(EncodeDefault.Mode.NEVER) val request: String? = null,
    ) : PhoneMessage

    /** Plans left out of the window, newest first, created before [before] (and with an id below [beforeId] when created
     *  then: plans made in the same millisecond); [request] as [TaskPage]'s. */
    @Serializable
    @SerialName("plan_history")
    @OptIn(ExperimentalSerializationApi::class)
    data class PlanHistory(
        @EncodeDefault(EncodeDefault.Mode.NEVER) val before: Long? = null,
        @EncodeDefault(EncodeDefault.Mode.NEVER) val beforeId: Long? = null,
        @EncodeDefault(EncodeDefault.Mode.ALWAYS) val limit: Int = 0,
        @EncodeDefault(EncodeDefault.Mode.NEVER) val request: String? = null,
    ) : PhoneMessage

    /** A project's branches, for a new task's base: those of its repository [repo] ([ProjectOverview.repos], needs
     *  [Feature.MULTI_REPO]) when given. */
    @Serializable
    @SerialName("branches")
    @OptIn(ExperimentalSerializationApi::class)
    data class Branches(
        val project: String,
        @EncodeDefault(EncodeDefault.Mode.NEVER) val repo: String? = null,
        @EncodeDefault(EncodeDefault.Mode.NEVER) val request: String? = null,
    ) : PhoneMessage

    /** The models [agent] offers, answered with [DesktopMessage.Models]. Needs [Feature.TASK_MODEL]. */
    @Serializable
    @SerialName("models")
    @OptIn(ExperimentalSerializationApi::class)
    data class Models(val agent: String, @EncodeDefault(EncodeDefault.Mode.NEVER) val request: String? = null) : PhoneMessage

    /** The folders in [path] on the computer (its home folder when null), to add one as a project; answered with
     *  [DesktopMessage.Folders], [request] as [TaskPage]'s. Needs [Feature.PROJECT_SOURCES]. */
    @Serializable
    @SerialName("folders")
    data class Folders(
        @EncodeDefault(EncodeDefault.Mode.NEVER) val path: String? = null,
        @EncodeDefault(EncodeDefault.Mode.NEVER) val request: String? = null,
    ) : PhoneMessage

    /** The icon of an agent added in the computer's Settings, answered with [DesktopMessage.AgentIconCame]. [icon] is the
     *  hash wanted ([AgentOption.icon]): the same agent may have another icon on a remote host. */
    @Serializable
    @SerialName("agent_icon")
    @OptIn(ExperimentalSerializationApi::class)
    data class AgentIcon(val kind: String, val icon: String? = null, @EncodeDefault(EncodeDefault.Mode.NEVER) val request: String? = null) : PhoneMessage

    /** This phone has the overview at [rev]: the computer sends the next one only then (docs/design/push-pacing.md, P2).
     *  Only to computers with [Feature.OVERVIEW_ACK]. */
    @Serializable
    @SerialName("overview_ack")
    data class OverviewAck(val rev: Long) : PhoneMessage

    @Serializable
    @SerialName("fetch")
    /** A task's events after the [after]-th; [request] names it, given back on the first page ([DesktopMessage.Events]). */
    data class Fetch(
        val task: Long,
        val after: Long,
        @EncodeDefault(EncodeDefault.Mode.NEVER) val request: String? = null,
    ) : PhoneMessage

    /** An earlier round of a task's review ([ReviewOverview.earlier]). Needs [Feature.REVIEW_ROUNDS]. */
    @Serializable
    @SerialName("review_round")
    @OptIn(ExperimentalSerializationApi::class)
    data class ReviewRound(val task: Long, val round: Int, @EncodeDefault(EncodeDefault.Mode.NEVER) val request: String? = null) : PhoneMessage

    /** The agents' accounts and usage; [force] asks the providers again, [request] names it for its answers
     *  ([AccountsOverview.request]). Needs [Feature.ACCOUNTS]. */
    @Serializable
    @SerialName("accounts")
    @OptIn(ExperimentalSerializationApi::class)
    data class Accounts(
        @EncodeDefault(EncodeDefault.Mode.NEVER) val force: Boolean = false,
        @EncodeDefault(EncodeDefault.Mode.NEVER) val request: String? = null,
    ) : PhoneMessage

    /** The tokens the agents used in the last [days] days, the days starting [offset] minutes from UTC; [request] names
     *  it for its answer. Needs [Feature.TOKEN_USAGE]. */
    @Serializable
    @SerialName("token_usage")
    @OptIn(ExperimentalSerializationApi::class)
    data class TokenUsage(
        val days: Int,
        val offset: Int = 0,
        @EncodeDefault(EncodeDefault.Mode.NEVER) val request: String? = null,
    ) : PhoneMessage

    /** The files a task changed. Needs [Feature.CHANGES]. */
    @Serializable
    @SerialName("changes")
    @OptIn(ExperimentalSerializationApi::class)
    data class Changes(val task: Long, @EncodeDefault(EncodeDefault.Mode.NEVER) val request: String? = null) : PhoneMessage

    /** One file's diff; [from] and [to] are the [ChangesOverview]'s. Needs [Feature.CHANGES]. */
    @Serializable
    @SerialName("file_diff")
    @OptIn(ExperimentalSerializationApi::class)
    data class FileDiff(
        val task: Long,
        val from: String,
        val to: String,
        val path: String,
        @EncodeDefault(EncodeDefault.Mode.NEVER) val oldPath: String? = null,
        @EncodeDefault(EncodeDefault.Mode.NEVER) val request: String? = null,
    ) : PhoneMessage

    @Serializable
    @SerialName("command")
    data class Run(val id: String, val at: Long, val command: Command) : PhoneMessage

    fun toJson(): JsonObject {
        val body = WireJson.encodeToJsonElement<PhoneMessage>(this).jsonObject
        return buildJsonObject {
            put("v", WIRE_VERSION)
            body.forEach { (key, value) -> put(key, value) }
        }
    }
}

/** 电脑发给手机的。 */
sealed interface DesktopMessage {
    data class OverviewChanged(val overview: Overview) : DesktopMessage

    /** What changed since the overview with [OverviewPatch.base] ([PhoneFeature.OVERVIEW_PATCH]). */
    data class OverviewPatched(val patch: OverviewPatch) : DesktopMessage
    /** [request]: the [PhoneMessage.Fetch] this answers; null for events pushed (and from older computers). */
    data class Events(val task: Long, val events: List<TaskEvent>, val latest: Long, val request: String? = null) : DesktopMessage
    data class Review(val task: Long, val finishedAt: Long, val output: String) : DesktopMessage
    data class Result(val id: String, val result: CommandResult) : DesktopMessage

    /** 推送通知的内容（只在推送里出现）。 */
    data class Notify(val notice: Notice) : DesktopMessage

    /** A round of a task's review with its full text; [review] is null when the computer no longer keeps it. */
    /** [unavailable]: the host the task is on couldn't be asked now, not that the round is gone. */
    data class ReviewRound(
        val task: Long, val round: Int, val review: ReviewOverview?, val output: String, val unavailable: Boolean = false,
        val request: String? = null,
    ) : DesktopMessage

    /** The agents' accounts and usage; keep the one with the latest `at`. */
    data class Accounts(val accounts: AccountsOverview) : DesktopMessage

    /** The tokens the agents used ([PhoneMessage.TokenUsage]). */
    data class TokenUsage(val report: TokenReport) : DesktopMessage

    /** The files a task changed, or the error code saying why they couldn't be read. */
    data class Changes(val task: Long, val changes: ChangesOverview?, val error: String?, val request: String? = null) : DesktopMessage

    /** One file's diff ([path] and [to] as asked), or the error code saying why it couldn't be read. */
    data class FileDiff(
        val task: Long, val path: String, val to: String, val diff: FileDiffOverview?, val error: String?, val request: String? = null,
    ) : DesktopMessage

    /** Tasks left out of the window ([PhoneMessage.TaskPage]); [more] when there are older ones still. [rev] is the
     *  overview's they were read from (0 from an older computer): a later patch's word on a task stands over this.
     *  [request] is the request's (null from an older computer). */
    data class TaskPage(
        val project: String?, val tasks: List<TaskOverview>, val more: Boolean, val rev: Long = 0, val request: String? = null,
    ) : DesktopMessage

    /** Plans left out of the window ([PhoneMessage.PlanHistory]), and their tasks the window left out (cut as its rows);
     *  [states] the states of those that didn't fit the page (with how many issues, from `issues`); [rev] and [request]
     *  as [TaskPage]'s. */
    data class PlanHistory(
        val plans: List<PlanOverview>,
        val tasks: List<TaskOverview>,
        val more: Boolean,
        val rev: Long = 0,
        val request: String? = null,
        val states: Map<Long, PlanTaskState> = emptyMap(),
    ) : DesktopMessage

    /** A project's branches ([PhoneMessage.Branches]), of its repository [repo] when asked for those. */
    data class Branches(
        val project: String, val branch: String, val branches: List<String>, val repo: String? = null, val request: String? = null,
    ) : DesktopMessage

    /** The models an agent offers ([PhoneMessage.Models]); none when it lists none. */
    data class Models(val agent: String, val models: List<ModelOverview>, val request: String? = null) : DesktopMessage

    /** The folders in a folder of the computer ([PhoneMessage.Folders]): [parent] the one above it (null at the top),
     *  [error] an error code when it can't be read. */
    data class Folders(
        val path: String,
        val parent: String? = null,
        val folders: List<FolderEntry> = emptyList(),
        val error: String? = null,
        val request: String? = null,
    ) : DesktopMessage

    /** An agent's icon ([PhoneMessage.AgentIcon]). */
    data class AgentIconCame(val icon: io.duolo.app.core.AgentIcon, val request: String? = null) : DesktopMessage

    /** The rev the heartbeat's `sync` said isn't the one last sent: sync again, with the rows ([Feature.SYNC_AGAIN]). */
    data object SyncAgain : DesktopMessage

    /** 这个版本还不认识的消息，忽略。 */
    data object Unknown : DesktopMessage

    companion object {
        fun parse(json: JsonElement): DesktopMessage {
            val o = json.jsonObject
            fun number(key: String) = o.getValue(key).jsonPrimitive.long
            fun text(key: String) = o.getValue(key).jsonPrimitive.content
            return when ((o["type"] as? JsonPrimitive)?.contentOrNull) {
                "overview" -> OverviewChanged(WireJson.decodeFromJsonElement(o))
                "overview_patch" -> OverviewPatched(OverviewPatch.parse(o))
                "events" -> Events(
                    number("task"), o.getValue("events").jsonArray.map { TaskEvent.parse(it.jsonObject) }, number("latest"),
                    (o["request"] as? JsonPrimitive)?.contentOrNull,
                )
                "review" -> Review(number("task"), number("finishedAt"), text("output"))
                "result" -> Result(text("id"), WireJson.decodeFromJsonElement(o.getValue("result")))
                "notify" -> Notify(WireJson.decodeFromJsonElement(o))
                "review_round" -> ReviewRound(
                    number("task"), o.getValue("round").jsonPrimitive.int,
                    o["review"]?.takeIf { it is JsonObject }?.let { WireJson.decodeFromJsonElement<ReviewOverview>(it) },
                    (o["output"] as? JsonPrimitive)?.contentOrNull ?: "",
                    (o["unavailable"] as? JsonPrimitive)?.booleanOrNull ?: false, (o["request"] as? JsonPrimitive)?.contentOrNull,
                )
                "accounts" -> Accounts(WireJson.decodeFromJsonElement(o))
                "token_usage" -> TokenUsage(WireJson.decodeFromJsonElement(o))
                "changes" -> Changes(
                    number("task"), o["changes"]?.takeIf { it is JsonObject }?.let { WireJson.decodeFromJsonElement<ChangesOverview>(it) },
                    (o["error"] as? JsonPrimitive)?.contentOrNull, (o["request"] as? JsonPrimitive)?.contentOrNull,
                )
                "file_diff" -> FileDiff(
                    number("task"), text("path"), text("to"),
                    o["diff"]?.takeIf { it is JsonObject }?.let { WireJson.decodeFromJsonElement<FileDiffOverview>(it) },
                    (o["error"] as? JsonPrimitive)?.contentOrNull, (o["request"] as? JsonPrimitive)?.contentOrNull,
                )
                "task_page" -> TaskPage(
                    (o["project"] as? JsonPrimitive)?.contentOrNull,
                    (o["tasks"] as? JsonArray).orEmpty().map { WireJson.decodeFromJsonElement<TaskOverview>(it) },
                    (o["more"] as? JsonPrimitive)?.booleanOrNull ?: false,
                    (o["rev"] as? JsonPrimitive)?.longOrNull ?: 0,
                    (o["request"] as? JsonPrimitive)?.contentOrNull,
                )
                "plan_history" -> PlanHistory(
                    (o["plans"] as? JsonArray).orEmpty().map { WireJson.decodeFromJsonElement<PlanOverview>(it) },
                    (o["tasks"] as? JsonArray).orEmpty().map { WireJson.decodeFromJsonElement<TaskOverview>(it) },
                    (o["more"] as? JsonPrimitive)?.booleanOrNull ?: false,
                    (o["rev"] as? JsonPrimitive)?.longOrNull ?: 0,
                    (o["request"] as? JsonPrimitive)?.contentOrNull,
                    (o["states"] as? JsonObject).orEmpty().mapNotNull { (id, state) ->
                        val issues = ((o["issues"] as? JsonObject)?.get(id) as? JsonPrimitive)?.intOrNull ?: 0
                        id.toLongOrNull()?.let { task ->
                            (state as? JsonPrimitive)?.contentOrNull?.let { task to PlanTaskState(it, issues) }
                        }
                    }.toMap(),
                )
                "branches" -> Branches(
                    text("project"), (o["branch"] as? JsonPrimitive)?.contentOrNull ?: "",
                    (o["branches"] as? JsonArray).orEmpty().mapNotNull { (it as? JsonPrimitive)?.contentOrNull },
                    (o["repo"] as? JsonPrimitive)?.contentOrNull, (o["request"] as? JsonPrimitive)?.contentOrNull,
                )
                "models" -> Models(
                    text("agent"),
                    (o["models"] as? JsonArray).orEmpty().mapNotNull { runCatching { WireJson.decodeFromJsonElement<ModelOverview>(it) }.getOrNull() },
                    (o["request"] as? JsonPrimitive)?.contentOrNull,
                )
                "folders" -> Folders(
                    text("path"), (o["parent"] as? JsonPrimitive)?.contentOrNull,
                    (o["folders"] as? JsonArray).orEmpty().mapNotNull { runCatching { WireJson.decodeFromJsonElement<FolderEntry>(it) }.getOrNull() },
                    (o["error"] as? JsonPrimitive)?.contentOrNull, (o["request"] as? JsonPrimitive)?.contentOrNull,
                )
                "agent_icon" -> AgentIconCame(WireJson.decodeFromJsonElement(o), (o["request"] as? JsonPrimitive)?.contentOrNull)
                "sync_again" -> SyncAgain
                else -> Unknown
            }
        }
    }
}

/** The overview [rev] as a change to the one [base] (docs/design/realtime-sync.md, B1), applied on its JSON: the same rules as
 *  iOS and the computer (mobile/contract/behavior.json `overviewPatch`). */
data class OverviewPatch(
    val rev: Long,
    val base: Long,
    /** The tasks that changed or came, each whole. */
    val tasks: List<JsonObject> = emptyList(),
    val removed: List<Long> = emptyList(),
    /** The tasks' new order, when it changed. */
    val order: List<Long>? = null,
    /** The other fields that changed, each whole; null when it went back to its default. */
    val set: JsonObject = JsonObject(emptyMap()),
    /** Tasks gone from the computer, in the window or not. In a window a task in [removed] only left it; what is kept of
     *  a task (its events, reviews, a page's row) goes for these only. */
    val deleted: List<Long> = emptyList(),
    /** [set] holds every field but the tasks: the ones not in it go. The pages are read again after it, but for
     *  [keepOlder]. */
    val whole: Boolean = false,
    /** With [whole]: what the phone keeps outside the window and its pages stay, as it said what it keeps in its `sync`
     *  (the rows of it that differ are in [olderTasks]). */
    val keepOlder: Boolean = false,
    /** In a window: tasks outside it that changed, for the rows read in pages. */
    val olderTasks: List<TaskOverview> = emptyList(),
) {
    /** The overview this makes of [overview], the JSON of the one with [base]. */
    fun apply(overview: JsonObject): JsonObject {
        val fields = overview.toMutableMap()
        if (whole) fields.keys.retainAll(setOf("tasks"))
        for ((key, value) in set) if (value is JsonNull) fields.remove(key) else fields[key] = value
        fields["rev"] = JsonPrimitive(rev)
        fun id(task: JsonElement) = ((task as? JsonObject)?.get("id") as? JsonPrimitive)?.longOrNull
        val list = (fields["tasks"] as? JsonArray).orEmpty().filter { task -> id(task)?.let { it in removed } != true }.toMutableList()
        for (task in tasks) {
            val i = list.indexOfFirst { id(it) == id(task) }
            if (i >= 0) list[i] = task else list += task
        }
        val ordered = order?.let { o -> list.sortedBy { task -> id(task)?.let { o.indexOf(it) }?.takeIf { it >= 0 } ?: Int.MAX_VALUE } } ?: list
        fields["tasks"] = JsonArray(ordered)
        return JsonObject(fields)
    }

    companion object {
        fun parse(o: JsonObject) = OverviewPatch(
            rev = o.getValue("rev").jsonPrimitive.long,
            base = o.getValue("base").jsonPrimitive.long,
            tasks = (o["tasks"] as? JsonArray).orEmpty().mapNotNull { it as? JsonObject },
            removed = (o["removed"] as? JsonArray).orEmpty().mapNotNull { it.jsonPrimitive.longOrNull },
            order = (o["order"] as? JsonArray)?.mapNotNull { it.jsonPrimitive.longOrNull },
            set = o["set"] as? JsonObject ?: JsonObject(emptyMap()),
            deleted = (o["deleted"] as? JsonArray).orEmpty().mapNotNull { it.jsonPrimitive.longOrNull },
            whole = (o["whole"] as? JsonPrimitive)?.booleanOrNull ?: false,
            keepOlder = (o["keepOlder"] as? JsonPrimitive)?.booleanOrNull ?: false,
            olderTasks = (o["olderTasks"] as? JsonArray).orEmpty().map { WireJson.decodeFromJsonElement<TaskOverview>(it) },
        )
    }
}
