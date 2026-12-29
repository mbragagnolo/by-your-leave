package net.byyourleave.app

import android.app.Notification
import android.app.NotificationManager
import android.content.ComponentName
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.os.Bundle
import android.os.ParcelFileDescriptor
import android.os.SystemClock
import android.service.notification.StatusBarNotification
import androidx.test.platform.app.InstrumentationRegistry
import org.junit.Assert.fail

/**
 * The phone as #141's functional tests see it from outside the app: the
 * notifications it shows, the alarms the system holds for it, and the
 * shell. The tests run in the app's own process, so the system answers
 * them as it answers the app.
 */
object Device {
    val instrumentation get() = InstrumentationRegistry.getInstrumentation()
    val context: Context get() = instrumentation.targetContext
    val pkg: String get() = context.packageName
    private val nm get() = context.getSystemService(NotificationManager::class.java)

    /** Run [command] in the device's shell, as `adb shell` does; its output. */
    fun shell(command: String): String {
        val pfd: ParcelFileDescriptor = instrumentation.uiAutomation.executeShellCommand(command)
        return ParcelFileDescriptor.AutoCloseInputStream(pfd).use { String(it.readBytes()) }
    }

    /** A notification the app shows, with what a person or the system can read of it. */
    data class Shown(
        val key: String,
        val channelId: String,
        val channelName: String,
        val importance: Int,
        val title: String?,
        val text: String?,
        val postTime: Long,
        val flags: Int,
        /** Every text the notification carries: its extras, ticker and public version. */
        val words: List<String>,
        val sbn: StatusBarNotification,
    )

    /**
     * What the app shows now. Not the summary Android adds on its own once
     * an app shows several notifications (`g:Aggregate_…`, flagged
     * `GROUP_SUMMARY`): the system draws it, the app does not raise it, and
     * the app posts no group summary of its own.
     */
    fun shown(): List<Shown> = nm.activeNotifications.filter {
        it.notification.flags and Notification.FLAG_GROUP_SUMMARY == 0
    }.map { sbn ->
        val n = sbn.notification
        val channel = nm.getNotificationChannel(n.channelId)
        Shown(
            key = sbn.key,
            channelId = n.channelId ?: "",
            channelName = channel?.name?.toString() ?: "",
            importance = channel?.importance ?: -1,
            title = n.extras.getCharSequence(Notification.EXTRA_TITLE)?.toString(),
            text = n.extras.getCharSequence(Notification.EXTRA_TEXT)?.toString(),
            postTime = sbn.postTime,
            flags = n.flags,
            words = words(n),
            sbn = sbn,
        )
    }

    private fun words(n: Notification): List<String> {
        val out = mutableListOf<String>()
        n.tickerText?.let { out += it.toString() }
        bundleWords(n.extras, out)
        n.publicVersion?.let { out += words(it) }
        return out
    }

    @Suppress("DEPRECATION")
    private fun bundleWords(b: Bundle?, out: MutableList<String>) {
        if (b == null) return
        for (k in b.keySet()) {
            when (val v = b.get(k)) {
                null -> {}
                is CharSequence -> out += v.toString()
                is Array<*> -> v.forEach { if (it is CharSequence) out += it.toString() else if (it is Bundle) bundleWords(it, out) }
                is Bundle -> bundleWords(v, out)
                is Notification -> out += words(v)
                else -> out += v.toString()
            }
        }
    }

    /** The app's notifications on the channel named [name]. */
    fun on(name: String): List<Shown> = shown().filter { it.channelName == name }

    /** The permanent notification: the one on the channel "Connection". */
    fun permanent(): Shown? = on(CONNECTION).firstOrNull()

    /** The permanent notification's words a person reads: its title and text. */
    fun permanentReads(): String? = permanent()?.let { listOfNotNull(it.title, it.text).joinToString("\n") }

    /** Every notification but the permanent one. */
    fun raised(): List<Shown> = shown().filter { it.channelName != CONNECTION }

    /** Wait up to [ms] for [done]; false when it never held. */
    fun waitFor(ms: Long, done: () -> Boolean): Boolean {
        val deadline = SystemClock.elapsedRealtime() + ms
        while (SystemClock.elapsedRealtime() < deadline) {
            if (done()) return true
            Thread.sleep(200)
        }
        return done()
    }

    /** Wait up to [ms] for [done], or fail with [what]. */
    fun await(ms: Long, what: () -> String, done: () -> Boolean) {
        if (!waitFor(ms, done)) fail(what())
    }

    /** Hold for [ms], failing at once with [what] if [broken] ever holds. */
    fun hold(ms: Long, what: () -> String, broken: () -> Boolean) {
        val deadline = SystemClock.elapsedRealtime() + ms
        while (SystemClock.elapsedRealtime() < deadline) {
            if (broken()) fail(what())
            Thread.sleep(200)
        }
        if (broken()) fail(what())
    }

    /**
     * The alarms the system holds for the app (`dumpsys alarm`), as wall-clock
     * times in milliseconds, whatever clock each was set on.
     */
    fun alarms(): List<Long> {
        val text = shell("dumpsys alarm")
        val nowWall = System.currentTimeMillis()
        val nowElapsed = SystemClock.elapsedRealtime()
        val line = Regex("""Alarm\{\w+ type (\d+) origWhen (-?\d+) whenElapsed (-?\d+) (\S+)\}""")
        return text.lineSequence().mapNotNull { line.find(it) }
            .filter { it.groupValues[4] == pkg }
            .map {
                val type = it.groupValues[1].toInt()
                val whenElapsed = it.groupValues[3].toLong()
                // RTC_WAKEUP 0 and RTC 1 are set on the wall clock; ELAPSED
                // ones on the time since boot.
                if (type == 0 || type == 1) it.groupValues[2].toLong() else nowWall + (whenElapsed - nowElapsed)
            }
            .distinct()
            .toList()
    }

    /** Grant what the app asks after pairing, so no system dialog stands in the way. */
    fun grantPermissions() {
        instrumentation.uiAutomation.grantRuntimePermission(pkg, "android.permission.POST_NOTIFICATIONS")
        shell("cmd deviceidle whitelist +$pkg")
        shell("svc power stayon true")
    }

    /**
     * The app as freshly installed, for what it asks after pairing: no
     * permission to post notifications, never asked for it (the system
     * will show its question), and exempt from battery optimisation (so the
     * app asks nothing after it). Revoked without killing the app's process,
     * in which the tests run: `pm revoke` would kill it.
     */
    fun withholdNotifications() {
        val ui = instrumentation.uiAutomation
        ui.adoptShellPermissionIdentity(
            "android.permission.REVOKE_POST_NOTIFICATIONS_WITHOUT_KILL",
            "android.permission.REVOKE_RUNTIME_PERMISSIONS",
        )
        try {
            // PermissionManager and its test API are not in the public SDK.
            val manager = Class.forName("android.permission.PermissionManager")
            val pm = context.getSystemService(manager)
            manager
                .getMethod("revokePostNotificationPermissionWithoutKillForTest", String::class.java, Int::class.javaPrimitiveType)
                // The user id: the uid over Android's per-user range.
                .invoke(pm, pkg, android.os.Process.myUid() / 100_000)
        } finally {
            ui.dropShellPermissionIdentity()
        }
        shell("pm clear-permission-flags $pkg android.permission.POST_NOTIFICATIONS user-set user-fixed")
        NotifySettings(context).askedNotifications = false
        shell("cmd deviceidle whitelist +$pkg")
        shell("svc power stayon true")
        if (context.checkSelfPermission("android.permission.POST_NOTIFICATIONS") == PackageManager.PERMISSION_GRANTED) {
            fail("setup: POST_NOTIFICATIONS is still granted after revoking it")
        }
    }

    /**
     * Tap "Allow" on the system's question for the permission to post
     * notifications, as the owner does, once it shows (up to [ms]).
     */
    fun allowNotifications(ms: Long = 15_000) {
        val ui = instrumentation.uiAutomation
        var allow: android.view.accessibility.AccessibilityNodeInfo? = null
        await(ms, { "setup: the system never asked for the permission to post notifications" }) {
            allow = ui.rootInActiveWindow
                ?.findAccessibilityNodeInfosByViewId("com.android.permissioncontroller:id/permission_allow_button")
                ?.firstOrNull()
            allow != null
        }
        val r = android.graphics.Rect()
        allow!!.getBoundsInScreen(r)
        shell("input tap ${r.centerX()} ${r.centerY()}")
        await(5_000, { "setup: tapping \"Allow\" did not grant POST_NOTIFICATIONS" }) {
            context.checkSelfPermission("android.permission.POST_NOTIFICATIONS") == PackageManager.PERMISSION_GRANTED
        }
    }

    /** Open the app from the launcher, as the owner does. */
    fun openApp() {
        val launch = context.packageManager.getLaunchIntentForPackage(pkg)
            ?: error("the app has no launcher activity")
        launch.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_CLEAR_TASK)
        context.startActivity(launch)
    }

    /**
     * Leave the app as it was before a test: its services stopped, its
     * notifications gone, the pairing forgotten, the launcher in front.
     */
    @Suppress("DEPRECATION")
    fun reset() {
        val services = context.packageManager
            .getPackageInfo(pkg, PackageManager.GET_SERVICES).services.orEmpty()
        for (s in services) {
            try {
                context.stopService(Intent().setComponent(ComponentName(pkg, s.name)))
            } catch (_: Exception) {
            }
        }
        nm.cancelAll()
        Pairings(context).forget()
        shell("input keyevent KEYCODE_HOME")
    }

    const val CONNECTION = "Connection"
    const val NEEDS_YOU = "Needs you"
    const val FINISHED = "Finished"
}
