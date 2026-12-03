package io.duolo.app

import io.duolo.app.core.Notice
import io.duolo.app.core.PushEnvelope
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.Context
import android.content.Intent
import androidx.core.app.NotificationCompat
import androidx.core.app.NotificationManagerCompat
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
    private const val CHANNEL = "tasks"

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

    /** 显示一条通知。同一个任务的新通知顶替旧的；点了打开这个任务。 */
    fun show(context: Context, computer: String, notice: Notice, title: String, body: String, channelName: String) {
        val manager = context.getSystemService(NotificationManager::class.java) ?: return
        manager.createNotificationChannel(NotificationChannel(CHANNEL, channelName, NotificationManager.IMPORTANCE_HIGH))
        val id = "$computer/${notice.task}".hashCode()
        val intent = Intent(context, MainActivity::class.java)
            .setFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_SINGLE_TOP)
            .putExtra(EXTRA_COMPUTER, computer)
            .putExtra(EXTRA_TASK, notice.task)
        val open = PendingIntent.getActivity(context, id, intent, PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT)
        val notification = NotificationCompat.Builder(context, CHANNEL)
            .setSmallIcon(R.drawable.ic_notification)
            .setContentTitle(title)
            .setContentText(body)
            .setStyle(NotificationCompat.BigTextStyle().bigText(body))
            .setContentIntent(open)
            .setAutoCancel(true)
            .setCategory(NotificationCompat.CATEGORY_MESSAGE)
            .build()
        // 用户没允许通知时不发。
        val notifications = NotificationManagerCompat.from(context)
        if (!notifications.areNotificationsEnabled()) return
        try {
            notifications.notify(id, notification)
        } catch (_: SecurityException) {
        }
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
