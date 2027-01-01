package net.byyourleave.app

import org.json.JSONArray
import org.json.JSONObject

/**
 * What the phone is about to sign, as the desktop shows it (#143, D-91):
 * `by-your-leave-approval`'s `relayed` view, in Rust, through JNI. What
 * decides comes from the statement alone, so the dashboard in between
 * cannot change it; who asked for it, the kernel's question and a role's
 * words come from the prepare's view, each under its own label.
 */
object ApprovalView {
    /** One part of the view: its key, the label a person reads, its text, and whether it names what is decided. */
    data class Part(val key: String, val label: String, val text: String, val decides: Boolean)

    init {
        System.loadLibrary("byleave_approval")
    }

    /** The parts as JSON (`[{ key, label, text, decides }]`), from the prepare's view (JSON text) and the statement. */
    @JvmStatic
    external fun relayed(view: String, statement: String): String

    fun parts(view: JSONObject?, statement: String): List<Part> {
        val a = JSONArray(relayed(view?.toString() ?: "null", statement))
        return (0 until a.length()).map { i ->
            val p = a.getJSONObject(i)
            Part(p.getString("key"), p.getString("label"), p.getString("text"), p.getBoolean("decides"))
        }
    }
}
