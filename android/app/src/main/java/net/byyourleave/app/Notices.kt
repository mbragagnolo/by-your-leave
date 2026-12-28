package net.byyourleave.app

import org.json.JSONObject
import java.io.EOFException
import java.io.IOException
import java.io.InputStream

/** One server-sent event: its `event:` name, none for a bare one, and its data. */
data class Frame(val event: String?, val data: String)

/**
 * Reads the dashboard's event stream line by line (#141). A blank line ends
 * a frame; a line starting `:` is a comment, as the keepalives are.
 */
class SseParser {
    private var event: String? = null
    private val data = mutableListOf<String>()

    /** Feed one line, without its line end: the frame it ends, if any. */
    fun feed(line: String): Frame? {
        when {
            line.isEmpty() -> {
                val frame = if (event != null || data.isNotEmpty()) Frame(event, data.joinToString("\n")) else null
                event = null
                data.clear()
                return frame
            }
            line.startsWith(":") -> {}
            line.startsWith("event:") -> event = line.removePrefix("event:").trim()
            line.startsWith("data:") -> data += line.removePrefix("data:").removePrefix(" ")
        }
        return null
    }
}

/** What an event of the log does to the phone's notifications. */
enum class Kind {
    /** An escalation waits for the owner: "Needs you". */
    NEEDS_YOU,

    /** A goal ended: "Finished", when it is a root. */
    FINISHED,

    /** An escalation was answered: cancel what is no longer waiting. */
    ANSWERED,
}

/** A `log` frame's data (`lib.rs` `log_frame`). */
data class LogEvent(val seq: Long, val id: String, val type: String, val goal: String?) {
    val kind: Kind?
        get() = when (type) {
            // An action over the approval threshold logs `action.escalated`;
            // a question, a review or a hold `escalation.raised`.
            "escalation.raised", "action.escalated" -> Kind.NEEDS_YOU
            "goal.completed", "goal.failed" -> Kind.FINISHED
            "escalation.answered" -> Kind.ANSWERED
            else -> null
        }
}

object Frames {
    /** The log event a frame carries: only `event: log` frames carry one. */
    fun read(frame: Frame): LogEvent? {
        if (frame.event != "log") return null
        return try {
            val o = JSONObject(frame.data)
            LogEvent(
                seq = o.getLong("seq"),
                id = o.getString("id"),
                type = o.getString("type"),
                goal = if (o.isNull("goal")) null else o.optString("goal"),
            )
        } catch (_: Exception) {
            null
        }
    }
}

object Reminders {
    private const val HOUR = 3_600_000L

    /**
     * When an escalation raised at [raisedAtMs] and failing at [failsAtMs]
     * is reminded: at half its deadline, and one hour before the deadline
     * when that is later than the half; only times still to come.
     */
    fun times(raisedAtMs: Long, failsAtMs: Long, now: Long): List<Long> {
        val half = raisedAtMs + (failsAtMs - raisedAtMs) / 2
        val hourBefore = failsAtMs - HOUR
        return listOfNotNull(half, hourBefore.takeIf { it > half }).filter { it > now && it < failsAtMs }
    }
}

/** The wait before the next connect: 1 s, doubling, up to 60 s; a connect resets it. */
class Backoff {
    private var next = FIRST

    fun failed(): Long = next.also { next = (next * 2).coerceAtMost(LAST) }

    fun reset() {
        next = FIRST
    }

    private companion object {
        const val FIRST = 1_000L
        const val LAST = 60_000L
    }
}

/** The ids of the events already notified, the last [MAX] kept. */
class Ids(initial: List<String> = emptyList()) {
    private val ids = LinkedHashSet(initial.takeLast(MAX))

    /** Remember [id]; whether it was new. */
    fun add(id: String): Boolean {
        if (!ids.add(id)) return false
        while (ids.size > MAX) ids.remove(ids.first())
        return true
    }

    fun toList(): List<String> = ids.toList()

    private companion object {
        const val MAX = 500
    }
}

/**
 * A chunked body (`Transfer-Encoding: chunked`). The last chunk
 * (`0\r\n\r\n`) is a clean end: reads give -1. A connection that closes
 * before it is a cut: [EOFException]. The phone's stream ends cleanly only
 * when the phone is removed (`lib.rs` `stream`).
 */
class ChunkedInput(private val raw: InputStream) : InputStream() {
    private var left = 0L
    private var ended = false

    override fun read(): Int {
        if (ended) return -1
        if (left == 0L) {
            left = chunkSize()
            if (left == 0L) {
                line() // the blank line after the last chunk
                ended = true
                return -1
            }
        }
        val b = raw.read()
        if (b < 0) throw EOFException("the stream was cut in a chunk")
        left -= 1
        if (left == 0L) line() // the line end after the chunk's data
        return b
    }

    private fun chunkSize(): Long {
        val l = line()
        return l.substringBefore(';').trim().toLongOrNull(16) ?: throw IOException("not a chunk size: $l")
    }

    private fun line(): String {
        val sb = StringBuilder()
        while (true) {
            val b = raw.read()
            if (b < 0) throw EOFException("the stream was cut")
            if (b == '\n'.code) return sb.toString().removeSuffix("\r")
            sb.append(b.toChar())
        }
    }
}

/** An HTTP response's status line and headers, the names lower-cased. */
data class Head(val status: Int, val headers: Map<String, String>) {
    companion object {
        /** Read the head off [input], leaving the body; null when the connection closed first. */
        fun read(input: InputStream): Head? {
            val lines = mutableListOf<String>()
            val sb = StringBuilder()
            while (true) {
                val b = input.read()
                if (b < 0) return null
                if (b == '\n'.code) {
                    val l = sb.toString().removeSuffix("\r")
                    sb.clear()
                    if (l.isEmpty()) break
                    lines += l
                } else {
                    sb.append(b.toChar())
                    if (sb.length > 16 * 1024) throw IOException("a header line too long")
                }
            }
            val status = lines.firstOrNull()?.split(" ")?.getOrNull(1)?.toIntOrNull() ?: throw IOException("not HTTP")
            val headers = lines.drop(1).filter { ':' in it }.associate {
                it.substringBefore(':').trim().lowercase() to it.substringAfter(':').trim()
            }
            return Head(status, headers)
        }
    }
}
