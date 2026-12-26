package io.duolo.app

import android.Manifest
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.net.Uri
import android.os.Build
import android.provider.Settings
import androidx.activity.compose.LocalActivity
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.clickable
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.ui.draw.clip
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.core.content.ContextCompat
import androidx.lifecycle.compose.LifecycleResumeEffect
import io.duolo.app.core.PermissionAction

private fun Context.granted(permission: String) =
    ContextCompat.checkSelfPermission(this, permission) == PackageManager.PERMISSION_GRANTED

private fun Context.manageAccess(notification: Boolean = false) {
    val details = Intent(Settings.ACTION_APPLICATION_DETAILS_SETTINGS, Uri.parse("package:$packageName"))
    val intent = if (notification) Intent(Settings.ACTION_APP_NOTIFICATION_SETTINGS)
        .putExtra(Settings.EXTRA_APP_PACKAGE, packageName) else details
    runCatching { startActivity(intent) }.recoverCatching { startActivity(details) }
}

/** Used at the point of capture, including when the OS no longer shows a request. */
@Composable
fun capturePermission(permission: String, granted: () -> Unit): () -> Unit {
    val context = LocalContext.current
    val activity = LocalActivity.current
    val t = LocalModel.current.t
    var denied by rememberSaveable { mutableStateOf(false) }
    val request = rememberLauncherForActivityResult(ActivityResultContracts.RequestPermission()) {
        if (it) granted() else denied = true
    }
    if (denied) {
        AlertDialog(
            onDismissRequest = { denied = false },
            text = { Label(t(if (permission == Manifest.permission.CAMERA) "mobile.perm.camera" else "mobile.voice.permission")) },
            confirmButton = {
                TextButton({ denied = false; context.manageAccess() }) { Label(t("mobile.openSettings")) }
            },
            dismissButton = { TextButton({ denied = false }) { Label(t("common.cancel")) } },
        )
    }
    return {
        val prefs = context.getSharedPreferences("settings", Context.MODE_PRIVATE)
        val key = "asked.$permission"
        val action = PermissionAction.resolve(context.granted(permission), prefs.getBoolean(key, false),
            activity?.shouldShowRequestPermissionRationale(permission) == true)
        when (action) {
            PermissionAction.Granted -> granted()
            PermissionAction.Settings -> denied = true
            PermissionAction.Request -> {
                prefs.edit().putBoolean(key, true).apply()
                request.launch(permission)
            }
        }
    }
}

@Composable
fun AccessGuide(close: () -> Unit) {
    val t = LocalModel.current.t
    AlertDialog(
        onDismissRequest = close,
        title = { Label(t("access.title"), size = 20.sp, weight = FontWeight.SemiBold) },
        text = {
            Column(Modifier.verticalScroll(rememberScrollState())) {
                Label(t("onboard.skipNote"), size = 14.sp, color = palette.muted)
                SystemAccess()
            }
        },
        confirmButton = { TextButton(close) { Label(t("onboard.next"), color = palette.greenText) } },
    )
}

@Composable
fun SystemAccess() {
    val model = LocalModel.current
    val t = model.t
    val context = LocalContext.current
    val activity = LocalActivity.current
    val prefs = remember { context.getSharedPreferences("settings", Context.MODE_PRIVATE) }
    fun key(permission: String) = if (permission == Manifest.permission.POST_NOTIFICATIONS) "askedNotifications" else "asked.$permission"
    fun status(permission: String): PermissionAction {
        val notification = permission == Manifest.permission.POST_NOTIFICATIONS
        return PermissionAction.resolve(
            granted = if (notification) model.notificationsOn else context.granted(permission),
            asked = prefs.getBoolean(key(permission), false),
            canAskAgain = activity?.shouldShowRequestPermissionRationale(permission) == true,
            supportsRequest = !notification || Build.VERSION.SDK_INT >= 33,
        )
    }
    var camera by remember { mutableStateOf(status(Manifest.permission.CAMERA)) }
    var microphone by remember { mutableStateOf(status(Manifest.permission.RECORD_AUDIO)) }
    var alerts by remember { mutableStateOf(status(Manifest.permission.POST_NOTIFICATIONS)) }
    fun refresh() {
        model.refreshNotificationStatus()
        camera = status(Manifest.permission.CAMERA)
        microphone = status(Manifest.permission.RECORD_AUDIO)
        alerts = status(Manifest.permission.POST_NOTIFICATIONS)
    }
    LifecycleResumeEffect(Unit) {
        refresh()
        onPauseOrDispose { }
    }
    val request = rememberLauncherForActivityResult(ActivityResultContracts.RequestPermission()) { refresh() }

    @Composable
    fun entry(name: String, hint: String, permission: String, action: PermissionAction) {
        val allowed = action == PermissionAction.Granted
        val canAsk = action == PermissionAction.Request
        HorizontalDivider(Modifier.padding(vertical = 12.dp), color = palette.line)
        Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
            Label(name, Modifier.weight(1f), weight = FontWeight.Medium)
            Label(t(if (allowed) "mobile.notify.on" else "access.off"), size = 14.sp, color = palette.muted)
        }
        Label(hint, Modifier.padding(top = 4.dp), size = 14.sp, color = palette.muted)
        TextButton({
            if (canAsk) {
                prefs.edit().putBoolean(key(permission), true).apply()
                request.launch(permission)
            } else context.manageAccess(permission == Manifest.permission.POST_NOTIFICATIONS)
        }) { Label(t(if (canAsk) "settings.notifyTurnOn" else "mobile.notify.openSettings"), color = palette.greenText) }
    }

    if (Push.configured) {
        entry(t("mobile.settings.notifications"), t("access.alerts"), Manifest.permission.POST_NOTIFICATIONS, alerts)
    }
    entry(t("access.camera"), t("mobile.perm.camera"), Manifest.permission.CAMERA, camera)
    entry(t("access.microphone"), t("mobile.perm.microphone"), Manifest.permission.RECORD_AUDIO, microphone)
}

@Composable
fun NotificationReminder() {
    val model = LocalModel.current
    if (!Push.configured || model.notificationsOn) return
    val context = LocalContext.current
    val prefs = remember { context.getSharedPreferences("settings", Context.MODE_PRIVATE) }
    var dismissed by remember { mutableStateOf(prefs.getBoolean("dismissedNotificationReminder", false)) }
    if (dismissed) return
    Row(Modifier.fillMaxWidth().padding(horizontal = 16.dp), verticalAlignment = Alignment.CenterVertically) {
        Label(model.t("mobile.notify.off"), Modifier.weight(1f).clickable { context.manageAccess(true) }, size = 13.sp, color = palette.greenText)
        IconButton(R.drawable.ic_x, model.t("common.collapse")) {
            prefs.edit().putBoolean("dismissedNotificationReminder", true).apply()
            dismissed = true
        }
    }
}

/** Over the tab bar while a newer .apk is out, until closed for that version (Settings still offers it). */
@Composable
fun AppUpdateReminder() {
    val model = LocalModel.current
    val offer = model.appUpdateReminder ?: return
    Row(Modifier.fillMaxWidth().padding(horizontal = 16.dp), verticalAlignment = Alignment.CenterVertically) {
        Label(
            model.t("mobile.update.available", "version" to offer.version),
            Modifier.weight(1f).clickable { model.openAppUpdate(offer) },
            size = 13.sp,
            color = palette.greenText,
        )
        Label(model.t("mobile.update.action"), Modifier.clickable { model.openAppUpdate(offer) }.padding(8.dp), size = 13.sp, color = palette.greenText)
        IconButton(R.drawable.ic_x, model.t("mobile.update.dismiss")) { model.dismissAppUpdate(offer) }
    }
}

/** Over the tab bar until answered: errors are reported to Duolo's developers. Nothing is sent before. */
@Composable
fun ErrorReportsNotice() {
    val model = LocalModel.current
    if (!model.errorReportsNotice) return
    val shape = RoundedCornerShape(16.dp)
    Column(
        Modifier.padding(horizontal = 16.dp, vertical = 8.dp).fillMaxWidth().clip(shape).background(palette.raised).border(1.dp, palette.line, shape)
            .padding(start = 12.dp, top = 12.dp, end = 12.dp),
    ) {
        Label(model.t("reports.notice"), size = 13.sp)
        Row(Modifier.align(Alignment.End)) {
            Label(model.t("reports.turnOff"), Modifier.clickable { model.setErrorReports(false) }.padding(12.dp), size = 13.sp, color = palette.muted)
            Label(model.t("notice.ok"), Modifier.clickable { model.toldAboutErrorReports() }.padding(12.dp), size = 13.sp, color = palette.greenText)
        }
    }
}
