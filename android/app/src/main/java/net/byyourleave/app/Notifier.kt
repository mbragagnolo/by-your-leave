package net.byyourleave.app

import android.app.AlarmManager
import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.net.Uri

/**
 * The phone's notifications (#141). They carry no content (FR-NTF-3): the
 * distribution's name as the title and fixed words, nothing of a goal, an
 * action or a result, on the lock screen too.
 */
object Notifier {
    const val CONNECTION = "connection"
    const val NEEDS_YOU = "needs_you"
    const val FINISHED = "finished"

    /** The foreground service's notification. */
    const val PERMANENT_ID = 1
    private const val NEEDS_YOU_ID = 2
    private const val FINISHED_ID = 3

    fun channels(context: Context) {
        val nm = context.getSystemService(NotificationManager::class.java)
        nm.createNotificationChannel(
            NotificationChannel(CONNECTION, "Connection", NotificationManager.IMPORTANCE_MIN).apply {
                description = "Shows while the app keeps its connection to the computer."
                setShowBadge(false)
            },
        )
        nm.createNotificationChannel(
            NotificationChannel(NEEDS_YOU, "Needs you", NotificationManager.IMPORTANCE_HIGH).apply {
                description = "Something waits for your answer: an approval, a question, a hold."
            },
        )
        nm.createNotificationChannel(
            NotificationChannel(FINISHED, "Finished", NotificationManager.IMPORTANCE_LOW).apply {
                description = "A piece of work finished."
            },
        )
    }

    private fun name(context: Context) = Designs.parse(Pairings(context).design).name

    /**
     * A tap opens the app afresh on the pages, whose default route is the
     * overview with the escalations (#141), not on whatever screen or page
     * it last showed. Its own action keeps it apart from a PendingIntent an
     * earlier build left with other flags.
     */
    private fun open(context: Context): PendingIntent = PendingIntent.getActivity(
        context,
        0,
        Intent(context, MainActivity::class.java)
            .setAction("net.byyourleave.app.OPEN_PAGES")
            .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_CLEAR_TASK),
        PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
    )

    /** The action of a "Needs you" tap: the app opens afresh on "Waiting for you" (#143). */
    const val OPEN_WAITING = "net.byyourleave.app.OPEN_WAITING"

    private fun openWaiting(context: Context): PendingIntent = PendingIntent.getActivity(
        context,
        1,
        Intent(context, MainActivity::class.java)
            .setAction(OPEN_WAITING)
            .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_CLEAR_TASK),
        PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
    )

    private fun fixed(context: Context, channel: String, text: String, tap: PendingIntent = open(context)): Notification {
        val title = name(context)
        val public = Notification.Builder(context, channel)
            .setSmallIcon(R.drawable.ic_notification)
            .setContentTitle(title)
            .setContentText(text)
            .build()
        return Notification.Builder(context, channel)
            .setSmallIcon(R.drawable.ic_notification)
            .setContentTitle(title)
            .setContentText(text)
            .setContentIntent(tap)
            .setAutoCancel(true)
            .setVisibility(Notification.VISIBILITY_PUBLIC)
            .setPublicVersion(public)
            .build()
    }

    /** "Needs you" for the escalation [id]; posting it again is its reminder. */
    fun needsYou(context: Context, id: String) {
        context.getSystemService(NotificationManager::class.java)
            .notify(id, NEEDS_YOU_ID, fixed(context, NEEDS_YOU, "Something needs you", openWaiting(context)))
    }

    fun cancelNeedsYou(context: Context, id: String) {
        context.getSystemService(NotificationManager::class.java).cancel(id, NEEDS_YOU_ID)
    }

    /** "Finished" for the event [id] that ended a root goal. */
    fun finished(context: Context, id: String) {
        context.getSystemService(NotificationManager::class.java)
            .notify(id, FINISHED_ID, fixed(context, FINISHED, "Work finished"))
    }

    /** The permanent notification's words, by the connection's state. */
    fun permanent(context: Context, state: Link): Notification {
        val n = name(context)
        val text = when (state) {
            Link.CONNECTED -> "Connected to $n"
            Link.RECONNECTING -> "Reconnecting…"
            Link.UNREACHABLE -> "Can't reach $n. Is Tailscale on, in this phone user?"
        }
        return Notification.Builder(context, CONNECTION)
            .setSmallIcon(R.drawable.ic_notification)
            .setContentTitle(text)
            .setContentIntent(open(context))
            .setOngoing(true)
            .setOnlyAlertOnce(true)
            .build()
    }

    fun showPermanent(context: Context, state: Link) {
        context.getSystemService(NotificationManager::class.java).notify(PERMANENT_ID, permanent(context, state))
    }
}

/** The connection as the permanent notification tells it. */
enum class Link { CONNECTED, RECONNECTING, UNREACHABLE }

/**
 * An escalation's reminders, set with AlarmManager so they fire with the
 * connection down (#141). Inexact, and allowed while the phone is idle.
 */
object ReminderAlarms {
    private fun intent(context: Context, id: String, n: Int): PendingIntent? = PendingIntent.getBroadcast(
        context,
        0,
        Intent(context, ReminderReceiver::class.java)
            .setData(Uri.parse("byleave-reminder://escalation/${Uri.encode(id)}/$n"))
            .putExtra(ReminderReceiver.ESCALATION, id),
        PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
    )

    fun schedule(context: Context, id: String, w: Waiting) {
        val fails = w.failsAtMs ?: return
        val am = context.getSystemService(AlarmManager::class.java)
        Reminders.times(w.raisedAtMs, fails, System.currentTimeMillis()).forEachIndexed { n, at ->
            intent(context, id, n)?.let { am.setAndAllowWhileIdle(AlarmManager.RTC_WAKEUP, at, it) }
        }
    }

    fun cancel(context: Context, id: String) {
        val am = context.getSystemService(AlarmManager::class.java)
        for (n in 0..1) intent(context, id, n)?.let { am.cancel(it) }
    }
}

/**
 * A reminder's alarm. At fire time it asks the computer whether the
 * escalation still waits, and skips one answered meanwhile; when it cannot
 * ask, it reminds anyway [default].
 */
class ReminderReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        val id = intent.getStringExtra(ESCALATION) ?: return
        val pending = goAsync()
        Thread {
            try {
                remind(context.applicationContext, id)
            } finally {
                pending.finish()
            }
        }.start()
    }

    private fun remind(context: Context, id: String) {
        val pairings = Pairings(context)
        val origin = pairings.origin ?: return
        val session = pairings.session ?: return
        val state = NotifyState.of(context)
        if (id !in state.waiting()) return // answered, or of another pairing
        val status = Dashboard.read(origin, session, "/api/status")
        if (status != null && !Escalations.ids(status).contains(id)) {
            state.stopWaiting(id)
            ReminderAlarms.cancel(context, id)
            Notifier.cancelNeedsYou(context, id)
            return
        }
        Notifier.needsYou(context, id)
    }

    companion object {
        const val ESCALATION = "escalation"
    }
}

/** With "Start at boot" on, the service starts when the phone does. */
class BootReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        if (intent.action != Intent.ACTION_BOOT_COMPLETED) return
        val settings = NotifySettings(context)
        val pairings = Pairings(context)
        if (settings.notifications && settings.startAtBoot && pairings.origin != null && pairings.session != null) {
            ConnectionService.start(context)
        }
    }
}
