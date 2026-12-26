package io.duolo.app

import io.duolo.app.core.ErrorReport
import io.duolo.app.core.ErrorReportQueue
import android.app.ActivityManager
import android.app.Application
import android.app.ApplicationExitInfo
import android.content.Context
import android.os.Build
import androidx.annotation.RequiresApi
import androidx.core.content.edit
import java.io.File
import java.time.Instant
import java.time.ZoneOffset

/** Crashes of the app, kept on the phone until they are sent (docs/error-reporting.md). */
object Crashes {
    private const val SEEN = "errorReports.exitsSeen"

    fun queue(app: Application) = ErrorReportQueue(File(app.noBackupFilesDir, "reports.json"))

    /** The day it is, or was at [millis], in UTC. */
    fun day(millis: Long = System.currentTimeMillis()): String = Instant.ofEpochMilli(millis).atZone(ZoneOffset.UTC).toLocalDate().toString()

    private val abi get() = Build.SUPPORTED_ABIS.firstOrNull() ?: "unknown"

    /** Records exceptions nothing catches, then lets the system end the app as before. */
    fun watch(queue: ErrorReportQueue) {
        val system = Thread.getDefaultUncaughtExceptionHandler()
        Thread.setDefaultUncaughtExceptionHandler { thread, error ->
            // Whatever goes wrong here, the crash itself must still reach the system.
            runCatching { queue.add(ErrorReport.uncaught(error, BuildConfig.VERSION_NAME, abi), day()) }
            system?.uncaughtException(thread, error)
        }
    }

    /** Records how earlier runs ended where no exception told: native crashes and an app that stopped answering. */
    fun collect(context: Context, queue: ErrorReportQueue) {
        if (Build.VERSION.SDK_INT >= 30) collectExits(context, queue)
    }

    @RequiresApi(30)
    private fun collectExits(context: Context, queue: ErrorReportQueue) {
        val prefs = context.getSharedPreferences("settings", Context.MODE_PRIVATE)
        val seen = prefs.getLong(SEEN, -1)
        val exits = context.getSystemService(ActivityManager::class.java).getHistoricalProcessExitReasons(null, 0, 16)
        prefs.edit { putLong(SEEN, exits.maxOfOrNull { it.timestamp } ?: maxOf(seen, 0)) }
        // The first time: they happened before the app recorded any.
        if (seen < 0) return
        for (exit in exits.filter { it.timestamp > seen }) {
            val what = when (exit.reason) {
                ApplicationExitInfo.REASON_ANR -> "ANR"
                ApplicationExitInfo.REASON_CRASH_NATIVE -> "signal ${exit.status}"
                else -> continue
            }
            queue.add(ErrorReport.ended(what, BuildConfig.VERSION_NAME, abi), day(exit.timestamp))
        }
    }
}
