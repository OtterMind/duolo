import DuoloKit
import UserNotifications

/// 通知扩展：推送里是电脑加密好的内容（见 docs/mobile.md「推送通知」），在这里解开，换成任务名和状态。
/// 解不开（密钥没了、不是认识的电脑）就显示服务器给的通用文案，不显示任何内容。
final class NotificationService: UNNotificationServiceExtension {
    private var handler: ((UNNotificationContent) -> Void)?
    private var fallback: UNNotificationContent?

    override func didReceive(_ request: UNNotificationRequest, withContentHandler contentHandler: @escaping (UNNotificationContent) -> Void) {
        handler = contentHandler
        fallback = request.content
        let group = Bundle.main.object(forInfoDictionaryKey: "DuoloKeychainGroup") as? String
        guard let envelope = PushEnvelope(request.content.userInfo),
            let keys = PushKeychain(group: group).load(envelope.from),
            let notice = keys.open(id: envelope.id, from: envelope.from, body: envelope.body),
            let content = request.content.mutableCopy() as? UNMutableNotificationContent
        else {
            return contentHandler(request.content)
        }
        let t = Localizer(code: keys.language, directory: Bundle.main.bundleURL.appending(path: "locales"))
        let shown = notice.display(t)
        content.title = shown.title
        content.body = shown.body
        // 同一个任务的通知归在一起；点了打开这个任务。
        content.threadIdentifier = notice.isSummary ? "\(envelope.from)-summary" : "\(envelope.from)-\(notice.task)"
        content.summaryArgument = shown.title
        // What needs the user now gets through a Focus (when the user lets it); the rest arrives quietly as usual.
        content.interruptionLevel = notice.isUrgent ? .timeSensitive : .active
        if let badge = notice.badge {
            let badges = PushBadges(group: group)
            badges.save(envelope.from, count: badge, at: notice.at)
            content.badge = NSNumber(value: badges.total())
        }
        // What the app needs on a tap, and to clear it once it no longer says what's true.
        var info: [String: Any] = [
            "at": NSNumber(value: notice.at), "computer": envelope.from, "task": NSNumber(value: notice.task), "state": notice.state, "reason": notice.reason,
        ]
        if let plan = notice.plan { info["plan"] = NSNumber(value: plan) }
        if !notice.keys.isEmpty { info["keys"] = notice.keys }
        content.userInfo = info
        contentHandler(content)
    }

    override func serviceExtensionTimeWillExpire() {
        if let handler, let fallback { handler(fallback) }
    }
}
