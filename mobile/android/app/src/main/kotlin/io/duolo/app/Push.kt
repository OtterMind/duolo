package io.duolo.app

import io.duolo.app.core.Localizer
import io.duolo.app.core.Notice
import io.duolo.app.core.PushEnvelope
import io.duolo.app.core.TaskOverview
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.Context
import android.content.Intent
import androidx.core.app.NotificationCompat
import androidx.core.app.NotificationManagerCompat
import androidx.core.os.bundleOf
import com.google.firebase.FirebaseApp
import com.google.firebase.FirebaseOptions
import com.google.firebase.messaging.FirebaseMessaging
import com.google.firebase.messaging.FirebaseMessagingService
import com.google.firebase.messaging.RemoteMessage
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.runBlocking

// 推送通知（FCM）。电脑把要显示的东西加密好，服务器原样交给 FCM 发一条 data 消息，这里解开后自己显示，
// 谷歌和服务器都看不到内容。见 docs/mobile.md「推送通知」。
//
// Firebase 不用 google-services 插件：配置在构建时从本机不提交的 google-services.json 或环境变量读进 BuildConfig，
// 没有配置的构建照常能打包，只是不启用推送。

object Push {
    const val EXTRA_COMPUTER = "io.duolo.app.computer"
    const val EXTRA_TASK = "io.duolo.app.task"
    const val EXTRA_PLAN = "io.duolo.app.plan"
    /** The state a notification was about: once the task has moved on, it is cleared (see [clear]). */
    private const val EXTRA_STATE = "io.duolo.app.state"
    private const val EXTRA_AT = "io.duolo.app.noticeAt"
    private const val EXTRA_KEYS = "io.duolo.app.keys"

    /** What needs the user now (heads-up and sound), and what is done (quieter); the user tunes each in the system settings. */
    private const val CHANNEL_NEEDS_YOU = "needs_you"
    private const val CHANNEL_DONE = "done"
    /** The one channel of earlier versions. */
    private const val LEGACY_CHANNEL = "tasks"

    /** 这个构建配置了 Firebase 没有。 */
    val configured get() = BuildConfig.FIREBASE_APP_ID.isNotEmpty() && BuildConfig.FIREBASE_PROJECT_ID.isNotEmpty()

    /** 启动 Firebase（应用启动时调用一次）。没配置时什么也不做，返回 false。 */
    fun start(context: Context): Boolean {
        if (!configured) return false
        if (FirebaseApp.getApps(context).isEmpty()) {
            val options = FirebaseOptions.Builder()
                .setApplicationId(BuildConfig.FIREBASE_APP_ID)
                .setProjectId(BuildConfig.FIREBASE_PROJECT_ID)
                .setApiKey(BuildConfig.FIREBASE_API_KEY)
                .setGcmSenderId(BuildConfig.FIREBASE_SENDER_ID)
                .build()
            FirebaseApp.initializeApp(context, options)
        }
        return true
    }

    /** 要当前的推送令牌，拿到后交给 `onToken`。 */
    fun token(onToken: (String) -> Unit) {
        if (!configured) return
        runCatching { FirebaseMessaging.getInstance().token.addOnSuccessListener { it?.let(onToken) } }
    }

    /**
     * The channels, named in the user's language (created again when it changes). Made in place of the earlier single
     * one, they keep what the user had set on it: blocked or quieter, its sound and vibration.
     */
    private fun channels(manager: NotificationManager, t: Localizer) {
        val legacy = manager.getNotificationChannel(LEGACY_CHANNEL)
        fun channel(id: String, name: String, importance: Int) {
            val channel = NotificationChannel(id, name, minOf(importance, legacy?.importance ?: importance))
            if (legacy != null) {
                channel.setSound(legacy.sound, legacy.audioAttributes)
                channel.enableVibration(legacy.shouldVibrate())
                channel.vibrationPattern = legacy.vibrationPattern
            }
            manager.createNotificationChannel(channel)
        }
        channel(CHANNEL_NEEDS_YOU, t("mobile.push.channelNeedsYou"), NotificationManager.IMPORTANCE_HIGH)
        channel(CHANNEL_DONE, t("mobile.push.channelDone"), NotificationManager.IMPORTANCE_DEFAULT)
        manager.deleteNotificationChannel(LEGACY_CHANNEL)
    }

    /**
     * 显示一条通知。同一个任务的新通知顶替旧的；点了打开这个任务（a plan's reminder opens that plan）. Each computer's
     * notifications are grouped under one summary.
     */
    fun show(context: Context, computer: String, notice: Notice, title: String, body: String, t: Localizer) {
        val manager = context.getSystemService(NotificationManager::class.java) ?: return
        channels(manager, t)
        val id = "$computer/${notice.task}".hashCode()
        val intent = Intent(context, MainActivity::class.java)
            .setFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_SINGLE_TOP)
            .putExtra(EXTRA_COMPUTER, computer)
            .putExtra(EXTRA_TASK, notice.task)
        notice.plan?.let { intent.putExtra(EXTRA_PLAN, it) }
        val open = PendingIntent.getActivity(context, id, intent, PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT)
        val channel = if (notice.isUrgent) CHANNEL_NEEDS_YOU else CHANNEL_DONE
        val notification = NotificationCompat.Builder(context, channel)
            .setSmallIcon(R.drawable.ic_notification)
            .setContentTitle(title)
            .setContentText(body)
            .setStyle(NotificationCompat.BigTextStyle().bigText(body))
            .setContentIntent(open)
            .setAutoCancel(true)
            .setCategory(NotificationCompat.CATEGORY_MESSAGE)
            .setGroup(computer)
            .addExtras(
                bundleOf(
                    EXTRA_COMPUTER to computer, EXTRA_TASK to notice.task, EXTRA_STATE to notice.state,
                    EXTRA_AT to notice.at, EXTRA_KEYS to notice.keys.toTypedArray(),
                ),
            )
            .build()
        val summary = NotificationCompat.Builder(context, channel)
            .setSmallIcon(R.drawable.ic_notification)
            .setContentTitle("Duolo")
            .setGroup(computer)
            .setGroupSummary(true)
            .setGroupAlertBehavior(NotificationCompat.GROUP_ALERT_CHILDREN)
            .setAutoCancel(true)
            .build()
        // 用户没允许通知时不发。
        val notifications = NotificationManagerCompat.from(context)
        if (!notifications.areNotificationsEnabled()) return
        try {
            notifications.notify(id, notification)
            notifications.notify("$computer/group".hashCode(), summary)
        } catch (_: SecurityException) {
        }
    }

    /**
     * Clears [computer]'s notifications that no longer say what's true: about [opened] (the user is looking at it), and,
     * judged by an overview the computer just sent ([tasks], null until one came), those [Notice.isStale] says.
     */
    fun clear(context: Context, computer: String, tasks: Map<Long, TaskOverview>?, opened: Long?, noticeAt: Long = 0) {
        val manager = context.getSystemService(NotificationManager::class.java) ?: return
        val shown = runCatching { manager.activeNotifications }.getOrNull() ?: return
        val mine = shown.filter { it.notification.extras.getString(EXTRA_COMPUTER) == computer }
        for (sbn in mine) {
            val extras = sbn.notification.extras
            val task = extras.getLong(EXTRA_TASK, 0)
            if (task == 0L || sbn.notification.flags and android.app.Notification.FLAG_GROUP_SUMMARY != 0) continue
            val keys = extras.getStringArray(EXTRA_KEYS)?.toList().orEmpty()
            val now = tasks?.get(task)?.let { it.state to it.waiting }
            val at = extras.getLong(EXTRA_AT, 0)
            val stale = tasks != null && at > 0 && noticeAt >= at && Notice.isStale(extras.getString(EXTRA_STATE), keys, now)
            if (task == opened || stale) manager.cancel(sbn.id)
        }
        // The group's summary alone, once every notification in it has gone.
        val left = runCatching { manager.activeNotifications }.getOrNull().orEmpty()
            .count { it.notification.extras.getString(EXTRA_COMPUTER) == computer }
        if (left == 0) manager.cancel("$computer/group".hashCode())
    }
}

/** 收 FCM 的消息：解开后显示；令牌换了就重新上报。 */
class PushService : FirebaseMessagingService() {
    private val model get() = (application as DuoloApplication).model

    override fun onNewToken(token: String) {
        runBlocking(Dispatchers.Main) { model.pushTokenChanged(token) }
    }

    override fun onMessageReceived(message: RemoteMessage) {
        val envelope = PushEnvelope.of(message.data) ?: return
        // 模型只在主线程上用；解开很快，不会超过系统给的时间。
        runBlocking(Dispatchers.Main) { model.showNotification(this@PushService, envelope) }
    }
}
