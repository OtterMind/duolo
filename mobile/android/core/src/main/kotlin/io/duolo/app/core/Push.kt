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
) {
    /** 通知上显示的标题和正文，样例在 mobile/contract/behavior.json 的 `notifications`。 */
    fun display(t: Localizer): Pair<String, String> {
        val title = if (untitled) t("task.untitled") else title
        val state = t("state.${TaskRow.State.of(state, issues).code}", "count" to issues)
        val line = Excerpt.first(text)
        return title to if (line.isEmpty()) state else t("mobile.push.body", "state" to state, "text" to line)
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
