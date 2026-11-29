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
        content.threadIdentifier = "\(envelope.from)-\(notice.task)"
        content.userInfo = ["computer": envelope.from, "task": NSNumber(value: notice.task)]
        contentHandler(content)
    }

    override func serviceExtensionTimeWillExpire() {
        if let handler, let fallback { handler(fallback) }
    }
}
