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
)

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
) {
    /** What the lists show: the name, and the host for a remote project ("shop · Ubuntu"). */
    val label: String get() = host?.let { "$name · $it" } ?: name
}

/** `seq` 是这条提示的事件编号，回答时带回去。 */
@Serializable
data class PromptOverview(val seq: Long, val question: String, val detail: String = "", val options: List<String>)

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
    /** Goes back to be fixed by default: P0, or an unverified possible blocker. Older computers leave it out. */
    val blocking: Boolean? = null,
    /** Looked at as it is now, the review closed ([Command.FindingsLooked]): it no longer waits in Duolo Bot's list. */
    val looked: Boolean = false,
) {
    /** 等你决定：它说不改，你还没表态。 */
    val awaitsYou: Boolean get() = open && fixed == false

    /** Still for the writer to handle, and not sent back already (a "fix it anyway" went back on its own). */
    val toSend: Boolean get() = open && fixed == null && decision != "must_fix" && !sent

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
    /** [account] was chosen for this task: only it is used, waiting when it runs out. False from old computers. */
    val accountPinned: Boolean = false,
    /** How many times its writer was given work since the computer's Duolo started; a relay names the one the user saw. */
    val turn: Long = 0,
    /** What it waits on the user for, one key per thing with its version (a push's [Notice.keys]); empty from old computers. */
    val waiting: List<String> = emptyList(),
    /** The computer can't read what its writer says (an agent in the terminal whose record it doesn't read): the
     *  conversation has only what was sent to it. False from old computers. */
    val repliesUnseen: Boolean = false,
    /** Its version in a window: changes whenever anything of the task does, what was cut from the row included. Empty
     *  in a whole overview. */
    val v: String = "",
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

/** Usage paid for beyond the plan: [kind] `spend` (this month, and the cap) or `credits`. */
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
    /** Colors of the theme picked on the computer; null when the computer uses its built-in look. */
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

    /** Readable colors of both appearances. */
    data class Colors(val light: Map<String, Long>, val dark: Map<String, Long>)

    companion object {
        /** The colors the phone draws with: the computer's theme when it sent one and the user follows it, otherwise null (built-in colors). */
        fun colors(theme: PhoneTheme?, follow: Boolean): Colors? =
            if (follow && theme != null) Colors(theme.colors(false), theme.colors(true)) else null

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
         * waited for that account's usage. [fresh]: in a new session. [resumed]: false when it couldn't start.
         */
        data class AccountSwitched(val from: String, val to: String, val fresh: Boolean, val resumed: Boolean) : Kind

        /** Every account ran out: it waits for usage and goes on by itself. [resetsAt]: Unix ms, when known. */
        data class NoAccountLeft(val resetsAt: Long?) : Kind

        /** Duolo Bot started over in a new conversation: what came before is an earlier one. */
        data object ConversationStarted : Kind

        /** Something Duolo told Duolo Bot on its own (a task stopped, a summary, a patrol), not the user. */
        data class Notice(val text: String) : Kind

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
                )
                "no_account_left" -> Kind.NoAccountLeft(o["resets_at"]?.takeIf { it != JsonNull }?.jsonPrimitive?.long)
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
        // 仓库和分支名由电脑按默认值定。
        @EncodeDefault val repo: String? = null,
        @EncodeDefault val base: String? = null,
        @EncodeDefault val branch: String? = null,
        @EncodeDefault val writer: String? = null,
        @EncodeDefault val reviewer: String? = null,
        /** Need [Feature.IMAGES], like those of [SendMessage]. */
        @EncodeDefault(EncodeDefault.Mode.NEVER) override val images: List<MessageImage> = emptyList(),
        /** The writer's own account ([AccountOverview.id]), only that one; needs [Feature.TASK_ACCOUNT]. */
        @EncodeDefault(EncodeDefault.Mode.NEVER) val account: String? = null,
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

    /** 照着电脑终端的画面按键；`screen` 是按的时候看到的画面，电脑上的已经变了就不按。 */
    @Serializable
    @SerialName("press_keys")
    data class PressKeys(override val task: Long, val keys: List<String>, val screen: String) : Command

    @Serializable
    @SerialName("interrupt")
    data class Interrupt(override val task: Long) : Command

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
            is SendMessage -> Feature.IMAGES.takeIf { images.isNotEmpty() }
            is CreateTask -> if (account != null) Feature.TASK_ACCOUNT else Feature.IMAGES.takeIf { images.isNotEmpty() }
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
data class CommandResult(val ok: Boolean, val task: Long? = null, val error: String? = null)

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

    /** A project's branches, for a new task's base. */
    @Serializable
    @SerialName("branches")
    data class Branches(val project: String) : PhoneMessage

    /** This phone has the overview at [rev]: the computer sends the next one only then (docs/design/push-pacing.md, P2).
     *  Only to computers with [Feature.OVERVIEW_ACK]. */
    @Serializable
    @SerialName("overview_ack")
    data class OverviewAck(val rev: Long) : PhoneMessage

    @Serializable
    @SerialName("fetch")
    data class Fetch(val task: Long, val after: Long) : PhoneMessage

    /** An earlier round of a task's review ([ReviewOverview.earlier]). Needs [Feature.REVIEW_ROUNDS]. */
    @Serializable
    @SerialName("review_round")
    data class ReviewRound(val task: Long, val round: Int) : PhoneMessage

    /** The agents' accounts and usage; [force] asks the providers again, [request] names it for its answers
     *  ([AccountsOverview.request]). Needs [Feature.ACCOUNTS]. */
    @Serializable
    @SerialName("accounts")
    @OptIn(ExperimentalSerializationApi::class)
    data class Accounts(
        @EncodeDefault(EncodeDefault.Mode.NEVER) val force: Boolean = false,
        @EncodeDefault(EncodeDefault.Mode.NEVER) val request: String? = null,
    ) : PhoneMessage

    /** The files a task changed. Needs [Feature.CHANGES]. */
    @Serializable
    @SerialName("changes")
    data class Changes(val task: Long) : PhoneMessage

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
    data class Events(val task: Long, val events: List<TaskEvent>, val latest: Long) : DesktopMessage
    data class Review(val task: Long, val finishedAt: Long, val output: String) : DesktopMessage
    data class Result(val id: String, val result: CommandResult) : DesktopMessage

    /** 推送通知的内容（只在推送里出现）。 */
    data class Notify(val notice: Notice) : DesktopMessage

    /** A round of a task's review with its full text; [review] is null when the computer no longer keeps it. */
    /** [unavailable]: the host the task is on couldn't be asked now, not that the round is gone. */
    data class ReviewRound(val task: Long, val round: Int, val review: ReviewOverview?, val output: String, val unavailable: Boolean = false) : DesktopMessage

    /** The agents' accounts and usage; keep the one with the latest `at`. */
    data class Accounts(val accounts: AccountsOverview) : DesktopMessage

    /** The files a task changed, or the error code saying why they couldn't be read. */
    data class Changes(val task: Long, val changes: ChangesOverview?, val error: String?) : DesktopMessage

    /** One file's diff ([path] and [to] as asked), or the error code saying why it couldn't be read. */
    data class FileDiff(val task: Long, val path: String, val to: String, val diff: FileDiffOverview?, val error: String?) : DesktopMessage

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

    /** A project's branches ([PhoneMessage.Branches]). */
    data class Branches(val project: String, val branch: String, val branches: List<String>) : DesktopMessage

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
                "events" -> Events(number("task"), o.getValue("events").jsonArray.map { TaskEvent.parse(it.jsonObject) }, number("latest"))
                "review" -> Review(number("task"), number("finishedAt"), text("output"))
                "result" -> Result(text("id"), WireJson.decodeFromJsonElement(o.getValue("result")))
                "notify" -> Notify(WireJson.decodeFromJsonElement(o))
                "review_round" -> ReviewRound(
                    number("task"), o.getValue("round").jsonPrimitive.int,
                    o["review"]?.takeIf { it is JsonObject }?.let { WireJson.decodeFromJsonElement<ReviewOverview>(it) },
                    (o["output"] as? JsonPrimitive)?.contentOrNull ?: "",
                    (o["unavailable"] as? JsonPrimitive)?.booleanOrNull ?: false,
                )
                "accounts" -> Accounts(WireJson.decodeFromJsonElement(o))
                "changes" -> Changes(
                    number("task"), o["changes"]?.takeIf { it is JsonObject }?.let { WireJson.decodeFromJsonElement<ChangesOverview>(it) },
                    (o["error"] as? JsonPrimitive)?.contentOrNull,
                )
                "file_diff" -> FileDiff(
                    number("task"), text("path"), text("to"),
                    o["diff"]?.takeIf { it is JsonObject }?.let { WireJson.decodeFromJsonElement<FileDiffOverview>(it) },
                    (o["error"] as? JsonPrimitive)?.contentOrNull,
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
                )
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
