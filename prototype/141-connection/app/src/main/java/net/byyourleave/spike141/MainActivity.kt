package net.byyourleave.spike141

import android.Manifest
import android.app.Activity
import android.app.NotificationManager
import android.content.Intent
import android.net.Uri
import android.os.Bundle
import android.os.PowerManager
import android.provider.Settings
import android.text.InputType
import android.view.ViewGroup
import android.view.WindowInsets
import android.widget.Button
import android.widget.EditText
import android.widget.LinearLayout
import android.widget.ScrollView
import android.widget.TextView
import android.widget.Toast
import org.json.JSONObject
import java.net.HttpURLConnection
import java.net.URL

/** One plain screen: the desktop's address, the two permissions, start/stop, send the log. */
class MainActivity : Activity() {
    private lateinit var address: EditText
    private lateinit var status: TextView

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        val prefs = getSharedPreferences("spike", MODE_PRIVATE)
        val column = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            setPadding(48, 48, 48, 48)
        }
        fun button(text: String, action: () -> Unit) = column.addView(
            Button(this).apply { this.text = text; setOnClickListener { action() } },
            LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT),
        )
        column.addView(TextView(this).apply { text = "Connection test (#141)\n\nThe desktop's address"; textSize = 18f })
        address = EditText(this).apply {
            inputType = InputType.TYPE_TEXT_VARIATION_URI
            hint = "http://100.64.0.7:8124"
            setText(prefs.getString("address", ""))
        }
        column.addView(address)
        button("1. Allow notifications") {
            requestPermissions(arrayOf(Manifest.permission.POST_NOTIFICATIONS), 1)
        }
        button("2. Battery exemption") {
            startActivity(
                Intent(Settings.ACTION_REQUEST_IGNORE_BATTERY_OPTIMIZATIONS, Uri.parse("package:$packageName"))
            )
        }
        button("3. Start the test") { start(null) }
        button("Stop the test") {
            SpikeLog.write(this, "stop_pressed")
            stopService(Intent(this, SpikeService::class.java))
            refresh()
        }
        button("Send the log to the desktop") { sendLog() }
        button("Refresh") { refresh() }
        status = TextView(this).apply { setPadding(0, 32, 0, 0) }
        column.addView(status)
        // Drawn edge to edge (Android 15+): kept clear of the system bars.
        setContentView(ScrollView(this).apply {
            addView(column)
            setOnApplyWindowInsetsListener { v, insets ->
                val bars = insets.getInsets(WindowInsets.Type.systemBars())
                v.setPadding(bars.left, bars.top, bars.right, bars.bottom)
                insets
            }
        })
        // For the emulator only: adb shell am start -n <pkg>/.MainActivity --es type dataSync
        intent.getStringExtra("type")?.let { start(it) }
    }

    override fun onResume() {
        super.onResume()
        refresh()
    }

    private fun start(type: String?) {
        val value = address.text.toString().trim()
        if (!value.startsWith("http://")) {
            Toast.makeText(this, "Type the address first, starting http://", Toast.LENGTH_LONG).show()
            return
        }
        getSharedPreferences("spike", MODE_PRIVATE).edit().putString("address", value).apply()
        SpikeLog.write(this, "start_pressed", "type" to type)
        startForegroundService(Intent(this, SpikeService::class.java).putExtra("type", type))
        refresh()
    }

    private fun sendLog() {
        val base = address.text.toString().trim().trimEnd('/')
        val file = SpikeLog.file(this)
        Thread {
            val result = runCatching {
                val c = URL("$base/log").openConnection() as HttpURLConnection
                c.requestMethod = "POST"
                c.doOutput = true
                c.connectTimeout = 15_000
                c.outputStream.use { it.write(file.readBytes()) }
                "HTTP ${c.responseCode}: ${c.inputStream.bufferedReader().readText()}"
            }.getOrElse { "Failed: ${it.message}" }
            runOnUiThread { Toast.makeText(this, result, Toast.LENGTH_LONG).show() }
        }.start()
    }

    private fun refresh() {
        val pm = getSystemService(PowerManager::class.java)
        val nm = getSystemService(NotificationManager::class.java)
        val lines = SpikeLog.file(this).takeIf { it.exists() }?.readLines().orEmpty()
        fun count(ev: String) = lines.count { runCatching { JSONObject(it).getString("ev") == ev }.getOrDefault(false) }
        val delays = lines.mapNotNull { runCatching { JSONObject(it) }.getOrNull() }
            .filter { it.optString("ev") == "test" }
            .map { it.getLong("delay_ms") / 1000.0 }
        status.text = buildString {
            appendLine("Notifications allowed: ${if (nm.areNotificationsEnabled()) "yes" else "NO"}")
            appendLine("Battery exemption: ${if (pm.isIgnoringBatteryOptimizations(packageName)) "yes" else "NO"}")
            appendLine()
            appendLine("Test events received: ${delays.size}")
            if (delays.isNotEmpty()) {
                appendLine("  slowest: %.1f s, last: %.1f s".format(delays.max(), delays.last()))
            }
            appendLine("Connections made: ${count("connected")}, failures: ${count("disconnect")}")
            appendLine("Log lines: ${lines.size}")
        }
    }
}
