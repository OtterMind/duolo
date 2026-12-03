//! 推送通知的内容：截短到推送装得下。什么时候提醒由 `duolo_engine::notify` 决定（电脑上的系统通知用同一套规则）。

use duolo_core::wire::Notice;

/// 推送里的标题、正文最多多少个字符：APNs、FCM 一条推送不到 4 KB，加密后还会大三分之一。
const MAX_TITLE: usize = 120;
const MAX_TEXT: usize = 240;

/// 截短标题和正文，免得超过推送的上限。
pub fn shorten(mut notice: Notice) -> Notice {
    fn cut(text: &mut String, max: usize) {
        if let Some((end, _)) = text.char_indices().nth(max) {
            text.truncate(end);
            text.push('…');
        }
    }
    cut(&mut notice.title, MAX_TITLE);
    cut(&mut notice.text, MAX_TEXT);
    notice
}

#[cfg(test)]
mod tests {
    use duolo_core::wire::TaskState;
    use duolo_core::TaskId;

    use super::*;

    const T: TaskId = TaskId(1);

    #[test]
    fn shortens_long_text_to_fit_a_push() {
        let notice = Notice {
            task: T,
            project: "shop".into(),
            title: "t".repeat(500),
            untitled: false,
            state: TaskState::NeedsYou,
            issues: 0,
            text: "字".repeat(1_000),
        };
        let short = shorten(notice);
        assert_eq!(short.title.chars().count(), MAX_TITLE + 1);
        assert!(short.text.ends_with('…') && short.text.chars().count() == MAX_TEXT + 1);
        // 加密前不到 1 KB 多一点，服务器的上限是加密后 2 KB。
        let size = crate::desk::encode(duolo_core::wire::DesktopMessage::Notify(short)).len();
        assert!(size < 1_400, "{size}");
    }
}
