package io.duolo.app.core

import kotlinx.serialization.Serializable

// 推送通知：电脑加密好、经服务器交给 FCM 的内容，手机解开后自己显示。规则和 iOS 一致，样例在 mobile/contract/。

/** 和 crates/duolo-core/src/wire.rs 的 `Notice` 一致。 */
@Serializable
data class Notice(
    val task: Long,
    val project: String = "",
    val title: String = "",
    val untitled: Boolean = false,
    /** 状态码（`TaskState`），文案是 `state.<code>`。 */
    val state: String = "not_started",
    val issues: Int = 0,
    val text: String = "",
    /** Why it was sent (`prompt`, `plan`, `ask`, `decide`, `crashed`, `reviewFailed`, `written`, `reviewed`, `summary`); empty from
     *  old computers. */
    val reason: String = "",
    /** The plan waiting for approval (`reason` is `plan`). */
    val plan: Long? = null,
    val planSafe: Boolean = false,
    /** What waits for the user on that computer. */
    val badge: Int? = null,
    /** When the computer wrote it (Unix milliseconds). */
    val at: Long = 0,
    /** The review round it is about. */
    val round: Int = 0,
    /** A summary: how many tasks are done and how many wait for the user. */
    val done: Int = 0,
    val waiting: Int = 0,
    /** What it is about ([TaskOverview.waiting]); empty for a plain state change. */
    val keys: List<String> = emptyList(),
) {
    val isSummary: Boolean get() = reason == "summary"

    /** Wants the user now (the "Needs you" channel): a choice, a plan, the bot's question, an agent that stopped with an error.
     *  Old computers don't say why: then by the state (mobile/contract/behavior.json `pushLevels`). */
    val isUrgent: Boolean
        get() = when (reason) {
            "prompt", "plan", "ask", "crashed" -> true
            "" -> state == "needs_you" || state == "crashed"
            "summary" -> waiting > 0
            else -> false
        }

    /** 通知上显示的标题和正文，样例在 mobile/contract/behavior.json 的 `notifications`。 */
    fun display(t: Localizer): Pair<String, String> {
        if (isSummary) {
            val body = when {
                done == 0 -> t("mobile.push.summaryWaiting", "count" to waiting)
                waiting == 0 -> t("mobile.push.summaryDone", "count" to done)
                else -> t("mobile.push.summaryBoth", "waiting" to waiting, "done" to done)
            }
            return "Duolo" to body
        }
        val title = if (untitled) t("task.untitled") else title
        val state = t("state.${TaskRow.State.of(state, issues).code}", "count" to issues)
        val line = Excerpt.first(text)
        return title to if (line.isEmpty()) state else t("mobile.push.body", "state" to state, "text" to line)
    }

    companion object {
        /**
         * Whether a delivered notification (its task's [state] and [keys] then) no longer says what's true, by the task's state
         * and waiting keys ([now], null when gone) in an overview the computer sent after it (docs/design/mobile-architecture-rules.md, rule 4): none
         * of the things it named still waits, whatever the task's state; or, naming none, the task's state changed
         * (contract `withdraw`). Same as iOS's `Notice.isStale`.
         */
        fun isStale(state: String?, keys: List<String>, now: Pair<String, List<String>>?): Boolean = when {
            now == null -> true
            keys.isNotEmpty() -> keys.none { it in now.second }
            else -> now.first != state
        }
    }
}

/** 推送里带的东西（server/src/push.ts）：编号、发送的电脑、密文。 */
data class PushEnvelope(val id: String, val from: String, val body: String) {
    /** 用和这台电脑之间的密钥解开；不是通知、解不开的返回空。`device` 是这台手机的设备编号。 */
    fun open(channel: SecureChannel, device: String): Notice? = runCatching {
        val plaintext = channel.open(body, id, from, device)
        (DesktopMessage.parse(WireJson.parseToJsonElement(plaintext.decodeToString())) as? DesktopMessage.Notify)?.notice
    }.getOrNull()

    companion object {
        /** 从 FCM 的 data 里取；缺了哪一项都返回空。 */
        fun of(data: Map<String, String>): PushEnvelope? {
            val id = data["id"] ?: return null
            val from = data["from"] ?: return null
            val body = data["body"] ?: return null
            return PushEnvelope(id, from, body)
        }
    }
}
