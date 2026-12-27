package net.byyourleave.spike141

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.content.pm.ServiceInfo
import android.net.ConnectivityManager
import android.net.Network
import android.os.BatteryManager
import android.os.IBinder
import android.os.PowerManager
import org.json.JSONObject
import java.io.EOFException
import java.net.HttpURLConnection
import java.net.URL
import java.text.SimpleDateFormat
import java.util.Date
import java.util.Locale

/**
 * The spike's foreground service: keeps one server-sent-events stream open to
 * the desktop, with the brief's rules (no byte for 60 s -> reconnect; backoff
 * 1 s doubling to 60 s; a network change reconnects at once) and no wake lock.
 * Logs every connect, disconnect, keepalive, test event, screen, idle and
 * power change.
 */
class SpikeService : Service() {
    @Volatile private var running = false
    @Volatile private var kicked = false
    @Volatile private var conn: HttpURLConnection? = null
    @Volatile private var connectedNet: Network? = null
    private var worker: Thread? = null
    private val wake = Object()
    private var startedAt = 0L
    private lateinit var nm: NotificationManager
    private lateinit var pm: PowerManager
    private lateinit var cm: ConnectivityManager
    private var received = 0

    private fun log(ev: String, vararg extra: Pair<String, Any?>) = SpikeLog.write(this, ev, *extra)

    private val receiver = object : BroadcastReceiver() {
        override fun onReceive(context: Context, intent: Intent) {
            when (intent.action) {
                Intent.ACTION_SCREEN_ON -> log("screen_on")
                Intent.ACTION_SCREEN_OFF -> log("screen_off")
                Intent.ACTION_POWER_CONNECTED -> log("power_connected")
                Intent.ACTION_POWER_DISCONNECTED -> log("power_disconnected")
                PowerManager.ACTION_DEVICE_IDLE_MODE_CHANGED ->
                    log(if (pm.isDeviceIdleMode) "idle_on" else "idle_off")
                PowerManager.ACTION_DEVICE_LIGHT_IDLE_MODE_CHANGED ->
                    log(if (pm.isDeviceLightIdleMode) "light_idle_on" else "light_idle_off")
                PowerManager.ACTION_POWER_SAVE_MODE_CHANGED ->
                    log(if (pm.isPowerSaveMode) "power_save_on" else "power_save_off")
            }
        }
    }

    private val netCallback = object : ConnectivityManager.NetworkCallback() {
        override fun onAvailable(network: Network) {
            log("net_available", "net" to network.toString())
            // The first callback comes with registering: not a change.
            if (System.currentTimeMillis() - startedAt > 3000 && network != connectedNet) kick("net_available")
        }

        override fun onLost(network: Network) {
            log("net_lost", "net" to network.toString())
        }
    }

    override fun onBind(intent: Intent?): IBinder? = null

    override fun onCreate() {
        super.onCreate()
        nm = getSystemService(NotificationManager::class.java)
        pm = getSystemService(PowerManager::class.java)
        cm = getSystemService(ConnectivityManager::class.java)
        nm.createNotificationChannel(
            NotificationChannel(CONNECTION, "Connection", NotificationManager.IMPORTANCE_MIN)
        )
        nm.createNotificationChannel(
            NotificationChannel(TEST, "Test events", NotificationManager.IMPORTANCE_DEFAULT)
        )
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        val dataSync = intent?.getStringExtra("type") == "dataSync"
        val type = if (dataSync) ServiceInfo.FOREGROUND_SERVICE_TYPE_DATA_SYNC
        else ServiceInfo.FOREGROUND_SERVICE_TYPE_SPECIAL_USE
        startForeground(ONGOING_ID, ongoing("Starting…"), type)
        log(
            "start",
            "type" to if (dataSync) "dataSync" else "specialUse",
            "sticky_restart" to (intent == null),
            "exempt" to pm.isIgnoringBatteryOptimizations(packageName),
            "notifications" to nm.areNotificationsEnabled(),
            "battery" to battery(),
        )
        if (!running) {
            running = true
            startedAt = System.currentTimeMillis()
            registerReceiver(receiver, IntentFilter().apply {
                addAction(Intent.ACTION_SCREEN_ON)
                addAction(Intent.ACTION_SCREEN_OFF)
                addAction(Intent.ACTION_POWER_CONNECTED)
                addAction(Intent.ACTION_POWER_DISCONNECTED)
                addAction(PowerManager.ACTION_DEVICE_IDLE_MODE_CHANGED)
                addAction(PowerManager.ACTION_DEVICE_LIGHT_IDLE_MODE_CHANGED)
                addAction(PowerManager.ACTION_POWER_SAVE_MODE_CHANGED)
            }, RECEIVER_NOT_EXPORTED)
            cm.registerDefaultNetworkCallback(netCallback)
            worker = Thread({ loop() }, "stream").also { it.start() }
        }
        return START_STICKY
    }

    /** Android 15+: a capped type (dataSync) ran out of time. */
    override fun onTimeout(startId: Int, fgsType: Int) {
        log("fgs_timeout", "type" to fgsType)
        stopSelf()
    }

    override fun onDestroy() {
        running = false
        conn?.disconnect()
        synchronized(wake) { wake.notifyAll() }
        runCatching { unregisterReceiver(receiver) }
        runCatching { cm.unregisterNetworkCallback(netCallback) }
        log("destroy", "battery" to battery())
        super.onDestroy()
    }

    private fun kick(why: String) {
        log("kick", "why" to why)
        kicked = true
        conn?.disconnect()
        synchronized(wake) { wake.notifyAll() }
    }

    private fun loop() {
        var backoff = 1000L
        while (running) {
            try {
                connectOnce()
            } catch (e: Exception) {
                if (!running) break
                log("disconnect", "reason" to "${e.javaClass.simpleName}: ${e.message}")
            }
            if (!running) break
            if (connectedNet != null) backoff = 1000L // it had connected: start again from 1 s
            connectedNet = null
            setOngoing("Reconnecting…")
            if (kicked) {
                kicked = false
                backoff = 1000L
                continue
            }
            log("backoff", "ms" to backoff)
            synchronized(wake) { if (!kicked && running) wake.wait(backoff) }
            backoff = if (kicked) 1000L else minOf(backoff * 2, 60_000L)
            kicked = false
        }
    }

    private fun connectOnce() {
        val prefs = getSharedPreferences("spike", MODE_PRIVATE)
        val base = prefs.getString("address", "")!!.trimEnd('/')
        val last = prefs.getInt("last", 0)

        // Clock offset against the desktop, so delays use one clock: the best
        // of three samples (the first pays for the connection's setup).
        var offset = 0L
        var rtt = Long.MAX_VALUE
        repeat(3) {
            val t0 = System.currentTimeMillis()
            val time = URL("$base/time").openConnection() as HttpURLConnection
            time.connectTimeout = 15_000
            time.readTimeout = 15_000
            val serverMs = JSONObject(time.inputStream.bufferedReader().readText()).getLong("ms")
            val t1 = System.currentTimeMillis()
            if (t1 - t0 < rtt) {
                rtt = t1 - t0
                offset = serverMs - (t0 + t1) / 2
            }
        }
        prefs.edit().putLong("offset", offset).apply()
        log("clock", "offset_ms" to offset, "rtt_ms" to rtt)

        val c = URL("$base/events?last=$last").openConnection() as HttpURLConnection
        c.connectTimeout = 15_000
        c.readTimeout = 60_000 // the brief: no byte for 60 s -> reconnect
        conn = c
        log("connect", "last" to last)
        val code = c.responseCode
        if (code != 200) throw IllegalStateException("HTTP $code")
        connectedNet = cm.activeNetwork
        log("connected", "net" to connectedNet.toString())
        setOngoing("Connected")
        val reader = c.inputStream.bufferedReader()
        var event = ""
        var data = ""
        while (running) {
            val line = reader.readLine() ?: throw EOFException("stream ended")
            when {
                line.startsWith(":") -> {
                    val sent = line.substringAfter("keepalive ", "").trim().toLongOrNull()
                    val now = System.currentTimeMillis()
                    log("keepalive", "lag_ms" to sent?.let { now + offset - it })
                }
                line.startsWith("event:") -> event = line.substringAfter(":").trim()
                line.startsWith("data:") -> data = line.substringAfter(":").trim()
                line.isEmpty() && event == "test" -> {
                    onTest(JSONObject(data), offset)
                    event = ""
                    data = ""
                }
            }
        }
    }

    private fun onTest(e: JSONObject, offset: Long) {
        val now = System.currentTimeMillis()
        val id = e.getInt("id")
        val sent = e.getLong("sent_ms")
        val delay = now + offset - sent
        received++
        getSharedPreferences("spike", MODE_PRIVATE).edit().putInt("last", id).apply()
        log(
            "test",
            "id" to id,
            "sent_ms" to sent,
            "delay_ms" to delay,
            "replay" to e.optBoolean("replay"),
            "screen_on" to pm.isInteractive,
            "idle" to pm.isDeviceIdleMode,
        )
        val at = SimpleDateFormat("HH:mm:ss", Locale.ROOT).format(Date(sent - offset))
        nm.notify(
            TEST_ID,
            Notification.Builder(this, TEST)
                .setSmallIcon(android.R.drawable.stat_notify_chat)
                .setContentTitle("Test event $id")
                .setContentText("Sent $at, arrived ${delay / 1000} s later ($received this run)")
                .setContentIntent(openApp())
                .setAutoCancel(true)
                .build(),
        )
    }

    private fun setOngoing(text: String) = nm.notify(ONGOING_ID, ongoing(text))

    private fun ongoing(text: String): Notification =
        Notification.Builder(this, CONNECTION)
            .setSmallIcon(android.R.drawable.stat_notify_sync)
            .setContentTitle("Connection test")
            .setContentText(text)
            .setOngoing(true)
            .setContentIntent(openApp())
            .build()

    private fun openApp() = PendingIntent.getActivity(
        this, 0, Intent(this, MainActivity::class.java), PendingIntent.FLAG_IMMUTABLE,
    )

    private fun battery() =
        getSystemService(BatteryManager::class.java).getIntProperty(BatteryManager.BATTERY_PROPERTY_CAPACITY)

    companion object {
        const val CONNECTION = "connection"
        const val TEST = "test"
        const val ONGOING_ID = 1
        const val TEST_ID = 2
    }
}
