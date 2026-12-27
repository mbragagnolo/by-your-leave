package net.byyourleave.spike141

import android.content.Context
import org.json.JSONObject
import java.io.File

/** One JSON line per thing that happened, "t" in ms since the epoch (phone clock). */
object SpikeLog {
    private val lock = Any()

    fun file(context: Context) = File(context.filesDir, "spike.jsonl")

    fun write(context: Context, ev: String, vararg extra: Pair<String, Any?>) {
        val line = JSONObject().put("t", System.currentTimeMillis()).put("ev", ev)
        for ((k, v) in extra) line.put(k, v ?: JSONObject.NULL)
        synchronized(lock) { file(context).appendText(line.toString() + "\n") }
    }
}
