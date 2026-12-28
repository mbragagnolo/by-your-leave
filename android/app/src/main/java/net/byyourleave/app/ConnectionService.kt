package net.byyourleave.app

import android.app.NotificationManager
import android.app.Service
import android.content.Context
import android.content.Intent
import android.content.pm.ServiceInfo
import android.net.ConnectivityManager
import android.net.Network
import android.os.IBinder
import org.json.JSONObject
import java.io.BufferedInputStream
import java.io.ByteArrayOutputStream
import java.io.InputStream
import java.net.InetSocketAddress
import java.net.Socket
import java.net.URI
import java.net.URLEncoder
import java.util.concurrent.ExecutorService
import java.util.concurrent.Executors
import java.util.concurrent.LinkedBlockingQueue
import java.util.concurrent.TimeUnit

/** The waiting escalations in the status read (`StatusView.escalations`). */
object Escalations {
    fun views(status: JSONObject): Map<String, JSONObject> {
        val a = status.optJSONArray("escalations") ?: return emptyMap()
        return (0 until a.length()).map { a.getJSONObject(it) }.associateBy { it.getString("id") }
    }

    fun ids(status: JSONObject): Set<String> = views(status).keys

    /**
     * When and until when [view] waits: raised as the log dates its event
     * (found among the view's `events`, else [seenAt]), failing at its
     * `fails_at_ms` (D-109), if it has one.
     */
    fun waiting(view: JSONObject, seenAt: Long): Waiting {
        val id = view.getString("id")
        val events = view.optJSONArray("events")
        val raised = events?.let { a ->
            (0 until a.length()).map { a.getJSONObject(it) }.firstOrNull { it.optString("id") == id }?.optLong("time_ms")
        } ?: seenAt
        val fails = if (view.has("fails_at_ms") && !view.isNull("fails_at_ms")) view.getLong("fails_at_ms") else null
        return Waiting(raised, fails)
    }
}

/**
 * Keeps the dashboard's event stream open over the mesh and raises the
 * notifications itself, with no push server and no Google component
 * (#141, D-119). A foreground service of type `specialUse`: `dataSync` is
 * stopped by Android 15+ after 6 hours in any 24.
 *
 * The connection: no byte for 60 s → reconnect, with backoff 1 s doubling
 * to 60 s, which a connect resets; a new network reconnects at once. No
 * wake lock: the 60 s count the app's awake time. A clean end of the
 * chunked stream, or a 401, means the phone was removed: unpaired.
 */
class ConnectionService : Service() {
    @Volatile private var running = false
    @Volatile private var socket: Socket? = null
    /** A kick waiting: a new network, which ends the pause before a connect. */
    private val kicks = LinkedBlockingQueue<Unit>(1)
    private var loop: Thread? = null
    private lateinit var work: ExecutorService
    private lateinit var state: NotifyState
    private var network: ConnectivityManager.NetworkCallback? = null
    /** The connection's state now, and what the permanent notification last showed. */
    @Volatile private var link: Link = Link.RECONNECTING
    private var shown: Link? = null

    override fun onBind(intent: Intent?): IBinder? = null

    override fun onCreate() {
        super.onCreate()
        Notifier.channels(this)
        state = NotifyState.of(this)
        work = Executors.newSingleThreadExecutor()
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        // Each start posts the state as it is now: a start after notifications
        // were allowed posts what Android dropped while they were not (#141).
        val now = link
        startForeground(Notifier.PERMANENT_ID, Notifier.permanent(this, now), ServiceInfo.FOREGROUND_SERVICE_TYPE_SPECIAL_USE)
        shown = now
        if (loop == null) {
            running = true
            watchNetwork()
            loop = Thread(::run, "byleave-connection").apply { start() }
        }
        return START_STICKY
    }

    override fun onDestroy() {
        running = false
        network?.let { getSystemService(ConnectivityManager::class.java).unregisterNetworkCallback(it) }
        network = null
        closeSocket()
        loop?.interrupt()
        work.shutdownNow()
        super.onDestroy()
    }

    // -- the connection -----------------------------------------------------

    private sealed interface Result {
        /** The stream ended cleanly: the phone was removed. */
        data object Ended : Result

        /** Refused 401: no longer paired. */
        data object Unauthorized : Result

        /** No stream was opened. */
        data object Failed : Result

        /** A stream that was open was cut. */
        data object Dropped : Result
    }

    private fun run() {
        val pairings = Pairings(this)
        val origin = pairings.origin
        val session = pairings.session
        if (origin == null || session == null) return unpaired()
        state.pairedWith(origin).forEach { ReminderAlarms.cancel(this, it) }
        // Android drops the app's alarms on a restart, a force-stop or an
        // update, and keeps its saved state: schedule the reminders of the
        // escalations still waiting again (#141). Scheduling one again
        // replaces it.
        work.execute { state.waiting().forEach { (id, w) -> ReminderAlarms.schedule(this, id, w) } }
        Dashboard.design(origin)?.let { pairings.design = it }
        val backoff = Backoff()
        var failures = 0
        while (running) {
            val r = try {
                connect(origin, session) {
                    failures = 0
                    backoff.reset()
                    show(Link.CONNECTED)
                }
            } catch (_: Exception) {
                if (socket == null) Result.Failed else Result.Dropped
            } finally {
                closeSocket()
            }
            if (!running) return
            when (r) {
                Result.Ended, Result.Unauthorized -> return unpaired()
                Result.Failed -> {
                    failures += 1
                    show(if (failures >= 3 && online()) Link.UNREACHABLE else Link.RECONNECTING)
                }
                Result.Dropped -> show(Link.RECONNECTING)
            }
            pause(backoff.failed())
        }
    }

    /** One connect and, when the stream opens, its frames until it ends. */
    private fun connect(origin: String, session: String, opened: () -> Unit): Result {
        val uri = URI(origin)
        val host = uri.host
        val port = if (uri.port > 0) uri.port else 80
        val s = Socket()
        s.connect(InetSocketAddress(host, port), CONNECT_MS)
        s.soTimeout = SILENCE_MS
        socket = s
        if (!running) return Result.Failed
        s.getOutputStream().apply {
            write(
                ("GET /api/events HTTP/1.1\r\nHost: $host:$port\r\nAuthorization: Bearer $session\r\n" +
                    "Accept: text/event-stream\r\nCache-Control: no-store\r\n\r\n").toByteArray(Charsets.UTF_8),
            )
            flush()
        }
        val input = BufferedInputStream(s.getInputStream())
        val head = try {
            Head.read(input)
        } catch (_: Exception) {
            null
        } ?: return Result.Failed
        if (head.status == 401) return Result.Unauthorized
        if (head.status != 200) return Result.Failed
        opened()
        val since = state.lastSeq
        work.execute { catchUp(origin, session, since) }
        val chunked = head.headers["transfer-encoding"]?.contains("chunked") == true
        val body: InputStream = if (chunked) ChunkedInput(input) else input
        return try {
            frames(body, chunked, origin, session)
        } catch (_: Exception) {
            Result.Dropped
        }
    }

    /** The stream's frames, each log event handed to [work], until the body ends. */
    private fun frames(body: InputStream, chunked: Boolean, origin: String, session: String): Result {
        val parser = SseParser()
        while (true) {
            val line = readLine(body) ?: return if (chunked) Result.Ended else Result.Dropped
            val e = parser.feed(line)?.let(Frames::read) ?: continue
            work.execute { onEvent(origin, session, e) }
        }
    }

    /** A line of the body without its end; null at the body's end. */
    private fun readLine(input: InputStream): String? {
        val buf = ByteArrayOutputStream()
        while (true) {
            val b = input.read()
            if (b < 0) return if (buf.size() == 0) null else buf.toString(Charsets.UTF_8.name())
            if (b == '\n'.code) return buf.toString(Charsets.UTF_8.name()).removeSuffix("\r")
            buf.write(b)
        }
    }

    private fun pause(ms: Long) {
        try {
            kicks.poll(ms, TimeUnit.MILLISECONDS)
        } catch (_: InterruptedException) {
        }
    }

    private fun closeSocket() {
        val s = socket
        socket = null
        try {
            s?.close()
        } catch (_: Exception) {
        }
    }

    /** A new network: reconnect at once, cutting a stream that may be dead. */
    private fun kick() {
        kicks.offer(Unit)
        closeSocket()
    }

    private fun watchNetwork() {
        val cm = getSystemService(ConnectivityManager::class.java)
        var current: Network? = cm.activeNetwork
        val cb = object : ConnectivityManager.NetworkCallback() {
            override fun onAvailable(n: Network) {
                if (n == current) return
                current = n
                kick()
            }

            override fun onLost(n: Network) {
                if (n == current) current = null
            }
        }
        cm.registerDefaultNetworkCallback(cb)
        network = cb
    }

    private fun online(): Boolean = getSystemService(ConnectivityManager::class.java).activeNetwork != null

    private fun show(link: Link) {
        this.link = link
        if (link == shown || !running) return
        shown = link
        Notifier.showPermanent(this, link)
    }

    private fun unpaired() {
        running = false
        Pairings(this).forget()
        state.clear().forEach { ReminderAlarms.cancel(this, it) }
        getSystemService(NotificationManager::class.java).cancelAll()
        stopForeground(STOP_FOREGROUND_REMOVE)
        stopSelf()
    }

    // -- the notifications, one at a time on [work] ----------------------------

    /**
     * After each connect: raise what was missed, exactly once. The waiting
     * escalations from the status read, and the goals finished since the
     * last event seen (none before the first connect: the log's past is not
     * notified).
     */
    private fun catchUp(origin: String, session: String, since: Long?) {
        if (!running) return
        val status = Dashboard.read(origin, session, "/api/status")
        if (status != null) {
            reconcile(status)
            if (since == null) state.saw(status.optLong("last_seq"))
        }
        if (since == null) return
        var after: Long = since
        while (running) {
            val page = Dashboard.read(origin, session, "/api/search?type=${enc("goal.*")}&after=$after&limit=1000") ?: return
            val events = page.optJSONArray("events") ?: return
            for (i in 0 until events.length()) {
                val e = events.getJSONObject(i)
                val seq = e.getLong("seq")
                after = maxOf(after, seq)
                state.saw(seq)
                val type = e.getString("event_type")
                if (type == "goal.completed" || type == "goal.failed") {
                    val goal = e.optJSONObject("goal")?.optString("goal_id")
                    finished(origin, session, e.getString("id"), goal)
                }
            }
            if (!page.optBoolean("more")) return
        }
    }

    private fun onEvent(origin: String, session: String, e: LogEvent) {
        if (!running) return
        state.saw(e.seq)
        when (e.kind) {
            Kind.NEEDS_YOU -> {
                if (state.handle(e.id)) Notifier.needsYou(this, e.id)
                // Its deadline, for the reminders, from the escalations read.
                Dashboard.read(origin, session, "/api/status")?.let { reconcile(it) }
            }
            Kind.FINISHED -> finished(origin, session, e.id, e.goal)
            // The frame does not say which escalation: whichever no longer waits.
            Kind.ANSWERED -> Dashboard.read(origin, session, "/api/status")?.let { reconcile(it) }
            null -> {}
        }
    }

    /**
     * Bring the notifications in line with the escalations waiting: raise
     * those not raised yet, keep track of their deadlines, and cancel those
     * no longer waiting, with their reminders.
     */
    private fun reconcile(status: JSONObject) {
        val views = Escalations.views(status)
        val known = state.waiting()
        val now = System.currentTimeMillis()
        for ((id, view) in views) {
            if (state.handle(id)) Notifier.needsYou(this, id)
            if (id !in known) {
                val w = Escalations.waiting(view, now)
                state.wait(id, w)
                ReminderAlarms.schedule(this, id, w)
            }
        }
        for (id in known.keys - views.keys) {
            state.stopWaiting(id)
            ReminderAlarms.cancel(this, id)
            Notifier.cancelNeedsYou(this, id)
        }
    }

    /** A goal ended: "Finished" when it is a root, or when that cannot be read [default]. */
    private fun finished(origin: String, session: String, id: String, goal: String?) {
        if (state.handled(id)) return
        val root = goal == null ||
            Dashboard.read(origin, session, "/api/tree?goal=${enc(goal)}")
                ?.optJSONObject("goal")
                ?.let { !it.has("parent") || it.isNull("parent") }
            ?: true
        if (state.handle(id) && root) Notifier.finished(this, id)
    }

    private fun enc(s: String) = URLEncoder.encode(s, "UTF-8")

    companion object {
        private const val CONNECT_MS = 10_000
        private const val SILENCE_MS = 60_000

        fun start(context: Context) {
            context.startForegroundService(Intent(context, ConnectionService::class.java))
        }

        fun stop(context: Context) {
            context.stopService(Intent(context, ConnectionService::class.java))
        }
    }
}
