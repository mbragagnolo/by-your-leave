package net.byyourleave.app

import org.json.JSONArray
import org.json.JSONObject
import java.io.BufferedInputStream
import java.io.InputStream
import java.io.OutputStream
import java.net.InetAddress
import java.net.InetSocketAddress
import java.net.ServerSocket
import java.net.Socket
import java.net.SocketTimeoutException
import java.net.URLDecoder
import java.util.UUID

/**
 * A stand-in for the network dashboard (D-104) as a paired phone meets it,
 * on this device's loopback address, for #141's functional tests. It keeps
 * a log of its own and answers the dashboard's real read routes from it,
 * in the shapes the real server gives:
 *
 * - `GET /api/events`: the phone's stream, chunked, opening with the state
 *   frame and then one `event: log` frame per event appended, data
 *   `{seq,id,type,goal}` (`lib.rs` `stream`, `log_frame`); a keepalive
 *   `: keepalive\n\n` while nothing else is sent, as #141 makes the real
 *   one do; the last chunk `0\r\n\r\n` when the phone is removed.
 * - `GET /api/status` (`StatusView`: goals, the waiting escalations with
 *   `fails_at_ms`, `last_seq`), `GET /api/tree?goal=` (the goal tree of
 *   `console.rs` `goal_tree`), `GET /api/search` (`search_log`: `type`
 *   with a trailing `*`, `goal`, `after`, `before`, `limit`),
 *   `GET /api/trace?event=` (`trace`), `GET /api/me`, `POST /api/reconnect`
 *   and `GET /design.json`.
 * - For #142's functional tests: `POST /api/phone/key { public_key }`, the
 *   phone's offer of its key, kept in [offers] and answered 202; and
 *   `GET /api/me`'s `enrolled`, from [enrolled] (settled as `[default]` on
 *   #142: what the app polls for "Approvals on").
 * - For #143's functional tests: the two relays, `POST /api/sign/prepare
 *   { request }` and `POST /api/sign/send { challenge, signature }`
 *   ([prepares], [sends]), the kill switch in the status ([killSwitch]),
 *   the devices read for the phone (`GET /api/devices`, [devices]), and
 *   pages of a test's own ([extraPages]). A prepare answers a statement
 *   written as the kernel's is, by [statementFor], with its challenge, its
 *   expiry and the kernel's `view` beside it, by [viewFor]; a send is checked
 *   against [signer], the phone's public key, and then does what the
 *   kernel would ([sendMode]).
 * - Every `/api/` route wants `Authorization: Bearer <session>`; 401
 *   otherwise, and for everything once the phone is removed.
 *
 * The words of goals, escalations and results all hold [CANARY], so a test
 * can tell whether any reached a notification.
 */
class FakeDashboard(val session: String, val name: String = DESIGN_NAME) : AutoCloseable {
    /** How the stream route answers a connection. */
    enum class StreamMode {
        /** Opens the stream. */
        ACCEPT,

        /** Accepts the TCP connection and closes it without a byte: a failed connect. */
        DROP,

        /** Answers 401, as for a phone that is no longer paired. */
        UNAUTHORIZED,

        /** Accepts the TCP connection and never answers: a connect still under way. */
        HANG,
    }

    /** One connection to `/api/events`, when it came and how it was answered. */
    data class Attempt(val atMs: Long, val mode: StreamMode)

    private val lock = Any()
    private var server: ServerSocket? = null
    val port: Int
    val origin: String get() = "http://127.0.0.1:$port"

    @Volatile var streamMode = StreamMode.ACCEPT

    /** How often an open stream with nothing else to send gets a keepalive; null for none. */
    @Volatile var keepaliveMs: Long? = 20_000

    /**
     * The reads fail, as they do when the server cannot reach the kernel
     * (503): status, tree, search and trace. The stream stays up.
     */
    @Volatile var readsFail = false

    /**
     * Keep each connection alive after a read is answered, as the real
     * server (tiny_http) does, with its per-read limit (`READ_LIMIT`, 5 s,
     * `lib.rs` `listen`, #126): a connection that sends nothing for this
     * long is answered `408 Request Timeout`, unasked, and closed. Null
     * (the default): every answer says `Connection: close` and closes its
     * connection. Set it before the app connects.
     */
    @Volatile var keepAliveIdleMs: Long? = null

    /**
     * Serve a stand-in for the dashboard's pages at `GET /` ([PAGES]): the
     * real pages' overview, their default route, headed "Escalations
     * waiting for you", and their "Log" view behind the nav's "Log", the
     * route held in the page's memory as the real `app.js` holds it. Off
     * (the default): `/` is a 404, as before.
     */
    @Volatile var pages = false

    /** Whether `GET /api/me` reports this phone's device enrolled (#142). */
    @Volatile var enrolled = false

    private val offers = mutableListOf<String>()

    // -- #143: the signing relays ---------------------------------------------

    /** How `POST /api/sign/send` answers. */
    enum class SendMode {
        /** As the kernel: the signature checked against [signer], then the decision taken, 200. */
        ACCEPT,

        /** 400 with [refusal], the kernel's words, after [onRefuse]. */
        REFUSE,

        /** The decision taken, then the connection closed with no answer: lost after the send. */
        TAKEN_UNANSWERED,
    }

    @Volatile var sendMode = SendMode.ACCEPT

    /** The kernel's refusal [SendMode.REFUSE] answers with. */
    @Volatile var refusal = "the challenge expired: prepare the operation again"

    /** What happens in the kernel as it refuses ([SendMode.REFUSE]): an answer from elsewhere, a revocation. */
    @Volatile var onRefuse: (() -> Unit)? = null

    /** The phone's public key, DER, that a signature is checked against. */
    @Volatile var signer: ByteArray? = null

    /** The reason the kill switch is engaged, while it is; the status gives it. */
    @Volatile var killSwitch: String? = null

    /** The kernel's devices, as `devices` gives them (`{ name, key, enrolled, revoked }`). */
    val devices = mutableListOf<JSONObject>()

    /** Pages of a test's own, by path, served to anyone as the dashboard's pages are; `/` before [PAGES]. */
    val extraPages = mutableMapOf<String, String>()

    /**
     * The statement a prepare of `request` answers, as the kernel writes
     * it. Null for the default, [statement].
     */
    @Volatile var statementFor: ((request: JSONObject, challenge: String) -> String)? = null

    /**
     * The kernel's `view` a prepare of `request` answers beside `statement`.
     * Null for the default, [view].
     */
    @Volatile var viewFor: ((request: JSONObject, statement: String) -> JSONObject)? = null

    /** One prepare the app asked for, and the statement and challenge it was given. */
    data class Prepared(val body: JSONObject, val statement: String, val challenge: String)

    /** One send: its body, and whether its signature verifies over its statement's exact bytes with [signer]. */
    data class Sent(val body: JSONObject, val verified: Boolean)

    private val prepares = mutableListOf<Prepared>()
    private val sends = mutableListOf<Sent>()

    private val log = mutableListOf<JSONObject>()
    private var seq = 100L
    private val goals = linkedMapOf<String, JSONObject>()
    private val waiting = linkedMapOf<String, JSONObject>()
    private val streams = mutableListOf<Open>()
    private val attempts = mutableListOf<Attempt>()
    private val requests = mutableListOf<String>()
    private val timeouts = mutableListOf<Long>()
    private var removed = false
    private val hanging = mutableListOf<Socket>()

    init {
        val s = ServerSocket()
        s.reuseAddress = true
        s.bind(InetSocketAddress(InetAddress.getByName("127.0.0.1"), 0))
        port = s.localPort
        server = s
        serve(s)
    }

    // -- the scenario ---------------------------------------------------------

    /** A root goal, working. */
    fun rootGoal(): String = goal(parent = null)

    /** A goal the orchestrator submitted beneath [parent], working. */
    fun subGoal(parent: String): String = goal(parent)

    private fun goal(parent: String?): String {
        val id = UUID.randomUUID().toString()
        synchronized(lock) {
            val view = JSONObject()
                .put("id", id)
                .put("pack", CANARY_PACK)
                .put("description", "$CANARY goal: publish the quarterly numbers to the board")
                .put("status", "working")
                .put("detail", JSONObject.NULL)
            if (parent != null) {
                view.put("parent", parent).put("root", rootOf(parent))
            }
            goals[id] = view
        }
        append("goal.submitted", id, JSONObject().put("description", "$CANARY goal description"))
        return id
    }

    private fun rootOf(goal: String): String {
        var g = goal
        while (true) {
            val p = goals[g]?.optString("parent", "")?.takeIf { it.isNotEmpty() } ?: return g
            g = p
        }
    }

    /**
     * An escalation raised in [goal], logged at [raisedAtMs], failing at
     * [failsAtMs] if nobody answers (none: no deadline). [kind] as the
     * escalation reads give it: `question`, `budget`, `repeat`, ...
     * Returns its id: the `escalation.raised` event's.
     */
    fun raise(
        goal: String,
        failsAtMs: Long? = null,
        kind: String = "question",
        raisedAtMs: Long = System.currentTimeMillis(),
    ): String {
        val payload = JSONObject()
            .put("question", "$CANARY question: may the writer mail the numbers to the board?")
            .put("options", JSONArray(listOf("answer", "stop")))
            .put("quoted", JSONArray(listOf("$CANARY quoted words of a role")))
        if (kind == "budget" || kind == "repeat") {
            payload.put("hold", JSONObject().put("role", CANARY_ROLE).put("reason", "$CANARY hold reason"))
        }
        val event = append("escalation.raised", goal, payload, timeMs = raisedAtMs)
        return wait(event, goal, kind, payload.getString("question"), payload.getJSONArray("quoted"), payload.getJSONArray("options"), failsAtMs)
    }

    /**
     * An action in [goal] over its pack's approval threshold, waiting for
     * the owner: `action.proposed`, then `action.escalated` logged at
     * [raisedAtMs] (`kernel.rs`, `Decision::Escalate`), failing at
     * [failsAtMs] if nobody answers (none: no deadline). The escalations
     * read gives it with kind `action`, its tool and arguments. Returns its
     * id: the `action.escalated` event's, which `EscalationView.id` names.
     */
    fun escalateAction(
        goal: String,
        failsAtMs: Long? = null,
        raisedAtMs: Long = System.currentTimeMillis(),
    ): String {
        val proposed = append(
            "action.proposed",
            goal,
            JSONObject().put("tool", "$CANARY_PACK.mail").put("arguments", actionArguments()),
            timeMs = raisedAtMs,
        )
        val event = append(
            "action.escalated",
            goal,
            JSONObject().put("reason", "class 3 is over the threshold 2"),
            causedBy = proposed.getString("id"),
            timeMs = raisedAtMs,
        )
        return wait(
            event,
            goal,
            "action",
            "May $CANARY_ROLE run $CANARY_PACK.mail?",
            JSONArray(),
            JSONArray(listOf("approve", "reject")),
            failsAtMs,
            klass = 3,
        )
    }

    private fun actionArguments() = JSONObject().put("to", "board@$CANARY_PACK.invalid").put("body", "$CANARY numbers")

    /** [event] waits for the owner: the escalations read gives it from now on, with its deadline's `timer.set`. */
    private fun wait(
        event: JSONObject,
        goal: String,
        kind: String,
        question: String,
        quoted: JSONArray,
        options: JSONArray,
        failsAtMs: Long?,
        klass: Int = 2,
    ): String {
        val id = event.getString("id")
        synchronized(lock) {
            val events = JSONArray()
            log.filter { it.optJSONObject("goal")?.optString("goal_id") == goal && it.getLong("seq") <= event.getLong("seq") }
                .forEach { events.put(it) }
            val view = JSONObject()
                .put("id", id)
                .put("kind", kind)
                .put("goal", goal)
                .put("pack", CANARY_PACK)
                .put("role", CANARY_ROLE)
                .put("question", question)
                .put("quoted", quoted)
                .put("options", options)
                .put("tool", "$CANARY_PACK.mail")
                .put("arguments", actionArguments())
                .put("class", klass)
                .put("basis", JSONObject.NULL)
                .put("events", events)
            if (failsAtMs != null) view.put("fails_at_ms", failsAtMs)
            waiting[id] = view
        }
        if (failsAtMs != null) {
            append("timer.set", goal, JSONObject().put("fires_at_ms", failsAtMs).put("purpose", "escalation"), causedBy = id)
        }
        return id
    }

    /**
     * The owner answers [escalation] from elsewhere: it stops waiting, and
     * `escalation.answered` is logged, caused by it. An action's answer is
     * followed by the kernel's `action.approved`, as the real one does.
     */
    fun answer(escalation: String) {
        val view = synchronized(lock) { waiting.remove(escalation) }
        val goal = view?.optString("goal")
        val answered = append(
            "escalation.answered",
            goal,
            JSONObject().put("answer", if (view?.optString("kind") == "action") "approve" else "answer").put("note", "$CANARY note"),
            causedBy = escalation,
        )
        if (view?.optString("kind") == "action") {
            append("action.approved", goal, JSONObject().put("by", "human"), causedBy = answered.getString("id"))
        }
    }

    /**
     * [escalation] stops waiting with no `escalation.answered`: the
     * escalations read no longer gives it, and the log gets only a
     * `timer.fired` caused by it, a frame that notifies nothing.
     */
    fun stopWaiting(escalation: String) {
        val goal = synchronized(lock) { waiting.remove(escalation)?.optString("goal") }
        append("timer.fired", goal, JSONObject().put("purpose", "escalation"), causedBy = escalation)
    }

    /** [goal] completes: `goal.completed`. */
    fun complete(goal: String) = finish(goal, "completed")

    /** [goal] fails: `goal.failed`. */
    fun fail(goal: String) = finish(goal, "failed")

    private fun finish(goal: String, status: String) {
        synchronized(lock) {
            goals[goal]?.put("status", status)?.put("detail", "$CANARY result: the numbers were wrong")
        }
        val payload = if (status == "failed") {
            JSONObject().put("reason", "$CANARY result: the numbers were wrong")
        } else {
            JSONObject().put("work", UUID.randomUUID().toString())
        }
        append("goal.$status", goal, payload)
    }

    /**
     * Log an event of [type] in [goal], and send its frame on every open
     * stream. Returns the event, as `event_json` gives it.
     */
    fun append(
        type: String,
        goal: String?,
        payload: JSONObject = JSONObject(),
        causedBy: String? = null,
        timeMs: Long = System.currentTimeMillis(),
    ): JSONObject {
        val event: JSONObject
        synchronized(lock) {
            seq += 1
            val ctx = goal?.let {
                JSONObject().put("root_goal_id", rootOf(it)).put("goal_id", it).put("task_id", JSONObject.NULL)
            }
            event = JSONObject()
                .put("id", UUID.randomUUID().toString())
                .put("seq", seq)
                .put("time_ms", timeMs)
                .put("event_type", type)
                .put("schema_version", 1)
                .put("goal", ctx ?: JSONObject.NULL)
                .put("caused_by", causedBy ?: JSONObject.NULL)
                .put("scope", if (goal != null) CANARY_PACK else "kernel")
                .put("actor", JSONObject().put("kind", if (type == "escalation.answered") "human" else "kernel"))
                .put("trust", "authoritative")
                .put("payload", payload)
                .put("prev_hash", JSONObject.NULL)
                .put("hash", JSONObject.NULL)
            log += event
        }
        sendFrame(logFrame(event))
        return event
    }

    /** A log frame, as `log_frame` writes it. */
    fun logFrame(event: JSONObject): String {
        val g = event.optJSONObject("goal")?.optString("goal_id")
        val data = JSONObject()
            .put("seq", event.getLong("seq"))
            .put("id", event.getString("id"))
            .put("type", event.getString("event_type"))
            .put("goal", g ?: JSONObject.NULL)
        return "event: log\ndata: $data\n\n"
    }

    /** Send [frame] as it is, as one chunk, on every open stream. */
    fun sendFrame(frame: String) {
        val open = synchronized(lock) { streams.toList() }
        open.forEach { it.write(frame) }
    }

    /** Cut every open stream as a network drop does: the connection closes, with no last chunk. */
    fun cut() {
        val open = synchronized(lock) { streams.toList().also { streams.clear() } }
        open.forEach { it.close() }
        val held = synchronized(lock) { hanging.toList().also { hanging.clear() } }
        held.forEach { runCatching { it.close() } }
    }

    /**
     * The phone is removed on the desktop: every open stream gets its last
     * chunk and ends cleanly. With [refuseAfter], every request after is
     * answered 401, as the real server does; without, the routes keep
     * answering, so only the clean end tells the app.
     */
    fun removePhone(refuseAfter: Boolean = true) {
        if (refuseAfter) synchronized(lock) { removed = true }
        val open = synchronized(lock) { streams.toList().also { streams.clear() } }
        open.forEach { it.end() }
    }

    /** Stop listening, as a computer the phone cannot reach. */
    fun unreachable() {
        cut()
        synchronized(lock) {
            server?.close()
            server = null
        }
    }

    /** Listen again, on the same port. */
    fun reachable() {
        synchronized(lock) {
            if (server != null) return
            val s = ServerSocket()
            s.reuseAddress = true
            s.bind(InetSocketAddress(InetAddress.getByName("127.0.0.1"), port))
            server = s
            serve(s)
        }
    }

    // -- what the app did -----------------------------------------------------

    fun attempts(): List<Attempt> = synchronized(lock) { attempts.toList() }

    fun accepted(): List<Attempt> = attempts().filter { it.mode == StreamMode.ACCEPT }

    fun openStreams(): Int = synchronized(lock) { streams.size }

    /** The event of the log with [id]. */
    fun event(id: String): JSONObject = synchronized(lock) { log.first { it.getString("id") == id } }

    /** Each request's method and path, in order. */
    fun requests(): List<String> = synchronized(lock) { requests.toList() }

    /** Each `public_key` the phone offered on `POST /api/phone/key`, in order (#142). */
    fun offers(): List<String> = synchronized(lock) { offers.toList() }

    /** Each `POST /api/sign/prepare` the app made, with what it was answered, in order (#143). */
    fun prepares(): List<Prepared> = synchronized(lock) { prepares.toList() }

    /** Each `POST /api/sign/send` the app made, in order (#143). */
    fun sends(): List<Sent> = synchronized(lock) { sends.toList() }

    /** The ids of the escalations waiting now, as the escalations read gives them. */
    fun waitingIds(): List<String> = synchronized(lock) { waiting.keys.toList() }

    /** A device, as the kernel's `devices` gives it; [revoked] its revocation's event, or none. */
    fun device(name: String, revoked: String? = null): JSONObject = JSONObject()
        .put("name", name)
        .put("key", "%064x".format(name.hashCode()))
        .put("enrolled", UUID.randomUUID().toString())
        .put("revoked", revoked ?: JSONObject.NULL)

    /**
     * The statement the kernel prepares for [request] (#143), as it writes
     * one: for an answer, the escalation's event, its kind and, for an
     * action, the tool, arguments, class and pack the escalations read
     * gives; for a release, the kill switch's event; for a revocation, the
     * device's enrolment. Written as text the way a JSON writer other than
     * the app's would: keys in an order of their own and an `a` escaped as
     * `\u0061`, so any re-serialisation of it changes its bytes.
     */
    fun statement(request: JSONObject, challenge: String): String {
        val op = request.optString("op")
        val subject = when (op) {
            "answer" -> {
                val id = request.optString("escalation")
                val view = synchronized(lock) { waiting[id] }
                val kind = view?.optString("kind") ?: "question"
                val action = if (kind == "action" && view != null) {
                    val args = view.getJSONObject("arguments")
                    ",\"action\":{\"tool\":${JSONObject.quote(view.getString("tool"))}," +
                        "\"arguments\":{\"to\":${JSONObject.quote(args.getString("to"))}," +
                        "\"body\":${JSONObject.quote(args.getString("body")).replace("a", "\\u0061")}}," +
                        "\"class\":${view.getInt("class")},\"pack\":${JSONObject.quote(view.getString("pack"))}}"
                } else {
                    ""
                }
                "{\"event\":${JSONObject.quote(id)},\"hash\":\"9f2c\",\"kind\":${JSONObject.quote(kind)}$action}"
            }
            "release_kill_switch" -> "{\"event\":\"${UUID.randomUUID()}\",\"hash\":\"aa11\"}"
            else -> "{\"event\":\"${UUID.randomUUID()}\",\"hash\":\"bb22\"}"
        }
        val expires = System.currentTimeMillis() + 5 * 60_000
        return "{\"purpose\":\"prospero authority statement 1\",\"operation\":${JSONObject.quote(op)}," +
            "\"subject\":$subject,\"request\":$request,\"device\":\"pixel\"," +
            "\"key\":\"8bc61489471d176f8bc61489471d176f8bc61489471d176f8bc61489471d176f\"," +
            "\"challenge\":${JSONObject.quote(challenge)},\"expires_ms\":$expires,\"log\":{\"seq\":$seq,\"hash\":\"c0ffee\"}}"
    }

    /** Whether [signatureHex] is [signer]'s RSASSA-PKCS1-v1_5 over SHA-256 of [statement]'s UTF-8 bytes. */
    private fun verifies(statement: String, signatureHex: String): Boolean = try {
        val key = java.security.KeyFactory.getInstance("RSA")
            .generatePublic(java.security.spec.X509EncodedKeySpec(signer ?: return false))
        val sig = ByteArray(signatureHex.length / 2) { signatureHex.substring(2 * it, 2 * it + 2).toInt(16).toByte() }
        java.security.Signature.getInstance("SHA256withRSA").run {
            initVerify(key)
            update(statement.toByteArray(Charsets.UTF_8))
            verify(sig)
        }
    } catch (_: Exception) {
        false
    }

    /** What the kernel does once [prepared] is signed: the escalation answered, the switch released, the device revoked. */
    private fun take(prepared: Prepared) {
        val request = prepared.body.getJSONObject("request")
        when (request.optString("op")) {
            "answer" -> answer(request.getString("escalation"))
            "release_kill_switch" -> {
                killSwitch = null
                append("killswitch.released", null, JSONObject().put("reason", request.optString("reason")))
            }
            "revoke_device" -> synchronized(lock) {
                devices.filter { it.getString("name") == request.optString("name") }
                    .forEach { it.put("revoked", UUID.randomUUID().toString()) }
            }
        }
    }

    /**
     * The kernel's `view` beside [statement] (#143), as its `prepare` gives
     * it (`authority_view`): for an answer, the escalation as the
     * escalations read gives it, with its pack, and no tool, arguments or
     * class unless it is an action; for a release or a revocation, the
     * operation, the statement's subject and the events behind it.
     */
    fun view(request: JSONObject, statement: String): JSONObject {
        val subject = JSONObject(statement).opt("subject") ?: JSONObject.NULL
        if (request.optString("op") == "answer") {
            val waited = synchronized(lock) { waiting[request.optString("escalation")] }
            if (waited != null) {
                val view = JSONObject(waited.toString())
                if (view.optString("kind") != "action") {
                    view.put("tool", JSONObject.NULL).put("arguments", JSONObject.NULL).put("class", JSONObject.NULL)
                }
                return view
            }
        }
        return JSONObject().put("operation", request.optString("op")).put("subject", subject).put("events", JSONArray())
    }

    /** `POST /api/sign/prepare`: the statement, its challenge, its expiry and the kernel's view, as `prepare` answers. */
    private fun prepareRoute(r: Request, out: OutputStream, keepAlive: Boolean) {
        val body = try {
            JSONObject(r.body).also { it.getJSONObject("request") }
        } catch (_: Exception) {
            return answer(keepAlive, out, 400, JSONObject().put("error", "the request is one JSON object with `request`"))
        }
        val challenge = UUID.randomUUID().toString().replace("-", "")
        val request = body.getJSONObject("request")
        val statement = statementFor?.invoke(request, challenge) ?: statement(request, challenge)
        val view = viewFor?.invoke(request, statement) ?: view(request, statement)
        synchronized(lock) { prepares += Prepared(body, statement, challenge) }
        answer(
            keepAlive,
            out,
            200,
            JSONObject().put("statement", statement).put("challenge", challenge)
                .put("expires_ms", JSONObject(statement).optLong("expires_ms"))
                .put("view", view),
        )
    }

    /** `POST /api/sign/send`: false when it answers nothing ([SendMode.TAKEN_UNANSWERED]). */
    private fun sendRoute(r: Request, out: OutputStream, keepAlive: Boolean): Boolean {
        val body = try {
            JSONObject(r.body).also { it.getString("challenge"); it.getString("signature") }
        } catch (_: Exception) {
            answer(keepAlive, out, 400, JSONObject().put("error", "the request is one JSON object with `challenge` and `signature`"))
            return true
        }
        val prepared = synchronized(lock) { prepares.lastOrNull { it.challenge == body.getString("challenge") } }
        val verified = prepared != null && verifies(prepared.statement, body.getString("signature"))
        synchronized(lock) { sends += Sent(body, verified) }
        when {
            sendMode == SendMode.REFUSE -> {
                onRefuse?.invoke()
                answer(keepAlive, out, 400, JSONObject().put("error", refusal))
            }
            prepared == null -> answer(keepAlive, out, 400, JSONObject().put("error", "no challenge of that name is waiting"))
            !verified -> answer(keepAlive, out, 400, JSONObject().put("error", "the signature does not verify"))
            sendMode == SendMode.TAKEN_UNANSWERED -> {
                take(prepared)
                return false
            }
            else -> {
                take(prepared)
                answer(keepAlive, out, 200, JSONObject().put("done", true))
            }
        }
        return true
    }

    /** When an idle kept-alive connection was answered 408 ([keepAliveIdleMs]). */
    fun timeouts(): List<Long> = synchronized(lock) { timeouts.toList() }

    override fun close() {
        cut()
        synchronized(lock) {
            server?.close()
            server = null
        }
    }

    // -- the server -------------------------------------------------------------

    private fun serve(s: ServerSocket) {
        Thread({
            while (true) {
                val c = try {
                    s.accept()
                } catch (_: Exception) {
                    return@Thread
                }
                Thread({ handle(c) }, "fake-dashboard-conn").apply { isDaemon = true }.start()
            }
        }, "fake-dashboard").apply { isDaemon = true }.start()
    }

    private class Request(
        val method: String,
        val path: String,
        val query: Map<String, String>,
        val headers: Map<String, String>,
        val body: String = "",
    )

    private fun readRequest(input: InputStream): Request? {
        val head = StringBuilder()
        while (!head.endsWith("\r\n\r\n")) {
            val b = input.read()
            if (b < 0) return null
            head.append(b.toChar())
            if (head.length > 64 * 1024) return null
        }
        val lines = head.toString().split("\r\n")
        val parts = lines[0].split(" ")
        if (parts.size < 2) return null
        val headers = lines.drop(1).filter { it.contains(':') }.associate {
            it.substringBefore(':').trim().lowercase() to it.substringAfter(':').trim()
        }
        val length = headers["content-length"]?.toIntOrNull() ?: 0
        val body = ByteArray(length)
        var got = 0
        while (got < length) {
            val n = input.read(body, got, length - got)
            if (n < 0) return null
            got += n
        }
        val target = parts[1]
        val path = target.substringBefore('?')
        val query = target.substringAfter('?', "").split('&').filter { it.isNotEmpty() }.associate {
            URLDecoder.decode(it.substringBefore('='), "UTF-8") to URLDecoder.decode(it.substringAfter('=', ""), "UTF-8")
        }
        return Request(parts[0], path, query, headers, String(body, Charsets.UTF_8))
    }

    private fun handle(c: Socket) {
        try {
            val input = BufferedInputStream(c.getInputStream())
            while (true) {
                val idle = keepAliveIdleMs
                if (idle != null) c.soTimeout = idle.toInt()
                val r = try {
                    readRequest(input)
                } catch (_: SocketTimeoutException) {
                    return timedOut(c)
                } ?: return c.close()
                // Answered and still open: kept alive for the next request.
                if (!respond(c, r, keepAlive = idle != null && r.headers["connection"]?.lowercase() != "close")) return
            }
        } catch (_: Exception) {
            try {
                c.close()
            } catch (_: Exception) {
            }
        }
    }

    /**
     * What tiny_http does when a read of a request times out: it writes
     * `408` with no body and drops the connection (`client.rs`). The phone
     * meets that over a network as the 408's bytes and then the end of the
     * connection, so this sends the end (FIN) and drains what the client
     * still sends, instead of a close that loopback would turn into a reset
     * before the client reads the 408.
     */
    private fun timedOut(c: Socket) {
        synchronized(lock) { timeouts += System.currentTimeMillis() }
        val head = "HTTP/1.1 408 Request Timeout\r\n" +
            "Server: tiny-http (Rust)\r\n" +
            "Date: ${httpDate()}\r\n" +
            "Content-Length: 0\r\n\r\n"
        try {
            c.getOutputStream().apply {
                write(head.toByteArray(Charsets.UTF_8))
                flush()
            }
            c.shutdownOutput()
            c.soTimeout = 10_000
            val input = c.getInputStream()
            while (input.read() >= 0) {
            }
        } catch (_: Exception) {
        }
        try {
            c.close()
        } catch (_: Exception) {
        }
    }

    private fun httpDate(): String {
        val f = java.text.SimpleDateFormat("EEE, dd MMM yyyy HH:mm:ss 'GMT'", java.util.Locale.US)
        f.timeZone = java.util.TimeZone.getTimeZone("GMT")
        return f.format(java.util.Date())
    }

    /**
     * Answer [r] on [c]. True when the connection is kept alive for another
     * request; false when it was closed, or handed to the stream.
     */
    private fun respond(c: Socket, r: Request, keepAlive: Boolean): Boolean {
        synchronized(lock) { requests += "${r.method} ${r.path}" }
        val out = c.getOutputStream()
        val authorized = r.headers["authorization"] == "Bearer $session" && !synchronized(lock) { removed }
        when {
            r.path == "/design.json" -> answer(keepAlive, out, 200, design())
            r.method == "GET" && r.path in extraPages -> answerHtml(keepAlive, out, extraPages.getValue(r.path))
            pages && r.method == "GET" && r.path == "/" -> answerHtml(keepAlive, out, PAGES)
            !r.path.startsWith("/api/") -> answer(keepAlive, out, 404, JSONObject().put("error", "no such page"))
            r.method == "GET" && r.path == "/api/events" -> {
                val mode = if (!authorized) StreamMode.UNAUTHORIZED else streamMode
                synchronized(lock) { attempts += Attempt(System.currentTimeMillis(), mode) }
                // The per-read limit is on reading a request: the stream's
                // reads only watch for the client going.
                c.soTimeout = 0
                when (mode) {
                    StreamMode.DROP -> c.close()
                    StreamMode.UNAUTHORIZED -> answer(out, 401, JSONObject().put("error", "not paired"))
                    StreamMode.ACCEPT -> {
                        stream(c, out)
                        return false
                    }
                    StreamMode.HANG -> {
                        hang(c)
                        return false
                    }
                }
                c.close()
                return false
            }
            !authorized -> answer(keepAlive, out, 401, JSONObject().put("error", "not paired"))
            readsFail && r.path in READS -> answer(keepAlive, out, 503, JSONObject().put("error", "no kernel serves this folder").put("connected", false))
            r.method == "POST" && r.path == "/api/sign/send" -> if (!sendRoute(r, out, keepAlive)) {
                c.close()
                return false
            }
            else -> route(r, out, keepAlive)
        }
        if (keepAlive) return true
        c.close()
        return false
    }

    private fun route(r: Request, out: OutputStream, keepAlive: Boolean) {
        val get = r.method == "GET"
        when {
            get && r.path == "/api/me" ->
                answer(keepAlive, out, 200, JSONObject().put("decisions", false).put("phone", "pixel").put("enrolled", enrolled))
            r.method == "POST" && r.path == "/api/phone/key" -> {
                val key = try {
                    JSONObject(r.body).getString("public_key")
                } catch (_: Exception) {
                    null
                }
                if (key == null) {
                    answer(keepAlive, out, 400, JSONObject().put("error", "the request is one JSON object with `public_key`"))
                } else {
                    synchronized(lock) { offers += key }
                    answer(keepAlive, out, 202, JSONObject().put("offered", true))
                }
            }
            r.method == "POST" && r.path == "/api/reconnect" -> answer(keepAlive, out, 202, JSONObject().put("connected", true))
            r.method == "POST" && r.path == "/api/sign/prepare" -> prepareRoute(r, out, keepAlive)
            get && r.path == "/api/devices" -> answerText(keepAlive, out, 200, synchronized(lock) { JSONArray(devices.toList()) }.toString())
            get && r.path == "/api/status" -> answer(keepAlive, out, 200, status())
            get && r.path == "/api/tree" -> {
                val goal = r.query["goal"]
                when {
                    goal == null -> answer(keepAlive, out, 400, JSONObject().put("error", "which goal: `goal=`"))
                    else -> synchronized(lock) { goals[goal]?.let { tree(it.getString("id")) } }
                        ?.let { answer(keepAlive, out, 200, it) }
                        ?: answer(keepAlive, out, 400, JSONObject().put("error", "there is no goal $goal"))
                }
            }
            get && r.path == "/api/search" -> answer(keepAlive, out, 200, search(r.query))
            get && r.path == "/api/trace" -> {
                val t = r.query["event"]?.let { trace(it) }
                if (t != null) answer(keepAlive, out, 200, t) else answer(keepAlive, out, 400, JSONObject().put("error", "there is no event"))
            }
            else -> answer(keepAlive, out, 404, JSONObject().put("error", "no such route"))
        }
    }

    private fun design() = JSONObject()
        .put("version", 1)
        .put("name", name)
        .put("icon", "icon.png")
        .put(
            "colors",
            JSONObject().put("background", "#101418").put("surface", "#1b2026").put("text", "#e6e6e6")
                .put("muted", "#8a8f98").put("accent", "#3fb68b").put("on_accent", "#08110d").put("danger", "#e5484d"),
        )

    private fun status(): JSONObject = synchronized(lock) {
        JSONObject()
            .put("goals", JSONArray(goals.values.toList()))
            .put("escalations", JSONArray(waiting.values.toList()))
            .put(
                "policy",
                JSONObject().put("pack", CANARY_PACK).put("threshold", 2).put("budget_spend_micros", 1)
                    .put("budget_model_calls", 1).put("budget_actions", 1).put("class3_delay_seconds", 0),
            )
            .put("packs", JSONArray())
            .put("days", JSONArray())
            .put("kill_switch", killSwitch ?: JSONObject.NULL)
            .put("tool_sandbox", JSONObject.NULL)
            .put("adapters", JSONArray())
            .put("open_roots", JSONArray())
            .put("last_seq", seq)
            .put("phone_idle_days", 30)
    }

    private fun tree(id: String): JSONObject {
        val view = goals.getValue(id)
        val status = view.getString("status")
        val children = goals.values.filter { it.optString("parent", "") == id }.map { tree(it.getString("id")) }
        return JSONObject()
            .put("goal", view)
            .put("finished", status == "completed" || status == "failed")
            .put("tasks", JSONArray())
            .put("goals", JSONArray(children))
    }

    private fun beneath(goal: String): Set<String> {
        val tree = mutableSetOf(goal)
        var grew = true
        while (grew) {
            grew = false
            for (g in goals.values) {
                val p = g.optString("parent", "")
                if (p in tree && tree.add(g.getString("id"))) grew = true
            }
        }
        return tree
    }

    private fun search(q: Map<String, String>): JSONObject = synchronized(lock) {
        val type = q["type"]?.takeIf { it.isNotEmpty() }
        val goal = q["goal"]?.takeIf { it.isNotEmpty() }
        val text = q["text"]?.takeIf { it.isNotEmpty() }?.lowercase()
        val after = q["after"]?.toLongOrNull()
        val before = q["before"]?.toLongOrNull()
        if (after != null && before != null) {
            return@synchronized JSONObject().put("error", "page forward (`after_seq`) or backward (`before_seq`), not both")
        }
        val limit = (q["limit"]?.toLongOrNull() ?: 100L).coerceIn(1L, 1000L).toInt()
        val tree = goal?.let { beneath(it) }
        val matching = log.filter { e -> e.getLong("seq") > (after ?: 0L) }
            .takeWhile { e -> before == null || e.getLong("seq") < before }
            .filter { e ->
                val t = e.getString("event_type")
                when {
                    type == null -> true
                    type.endsWith("*") -> t.startsWith(type.dropLast(1))
                    else -> t == type
                }
            }
            .filter { e -> tree == null || e.optJSONObject("goal")?.optString("goal_id") in tree }
            .filter { e -> text == null || "${e.get("payload")} ${e.get("actor")}".lowercase().contains(text) }
        val found = if (before != null) matching.takeLast(limit) else matching.take(limit)
        JSONObject().put("events", JSONArray(found)).put("more", matching.size > found.size)
    }

    private fun trace(id: String): JSONObject? = synchronized(lock) {
        val e = log.firstOrNull { it.getString("id") == id } ?: return@synchronized null
        val causes = mutableListOf<JSONObject>()
        var cause = e.optString("caused_by", "").takeIf { it.isNotEmpty() && it != "null" }
        while (cause != null) {
            val c = log.firstOrNull { it.getString("id") == cause } ?: break
            causes.add(0, c)
            cause = c.optString("caused_by", "").takeIf { it.isNotEmpty() && it != "null" }
        }
        fun effects(of: String): JSONArray = JSONArray(
            log.filter { it.optString("caused_by") == of }
                .map { JSONObject().put("event", it).put("effects", effects(it.getString("id"))) },
        )
        JSONObject().put("event", e).put("causes", JSONArray(causes)).put("effects", effects(id)).put("complete", true)
    }

    /** [answer], kept alive when [keepAlive], as tiny_http keeps an HTTP/1.1 connection: no `Connection` header. */
    private fun answer(keepAlive: Boolean, out: OutputStream, status: Int, body: JSONObject) =
        answer(out, status, body, close = !keepAlive)

    private fun answer(out: OutputStream, status: Int, body: JSONObject, close: Boolean = true) =
        answerText(out, status, body.toString(), close)

    private fun answerText(keepAlive: Boolean, out: OutputStream, status: Int, body: String) =
        answerText(out, status, body, close = !keepAlive)

    private fun answerText(out: OutputStream, status: Int, text: String, close: Boolean = true) {
        val bytes = text.toByteArray(Charsets.UTF_8)
        val reason = mapOf(200 to "OK", 202 to "Accepted", 400 to "Bad Request", 401 to "Unauthorized", 404 to "Not Found", 503 to "Service Unavailable")
        val head = "HTTP/1.1 $status ${reason[status] ?: "Status"}\r\n" +
            "Content-Type: application/json; charset=utf-8\r\n" +
            "Cache-Control: no-store\r\n" +
            "Content-Length: ${bytes.size}\r\n" +
            (if (close) "Connection: close\r\n" else "") + "\r\n"
        out.write(head.toByteArray(Charsets.UTF_8))
        out.write(bytes)
        out.flush()
    }

    private fun answerHtml(keepAlive: Boolean, out: OutputStream, html: String) {
        val bytes = html.toByteArray(Charsets.UTF_8)
        val head = "HTTP/1.1 200 OK\r\n" +
            "Content-Type: text/html; charset=utf-8\r\n" +
            "Cache-Control: no-store\r\n" +
            "Content-Length: ${bytes.size}\r\n" +
            (if (!keepAlive) "Connection: close\r\n" else "") + "\r\n"
        out.write(head.toByteArray(Charsets.UTF_8))
        out.write(bytes)
        out.flush()
    }

    // -- the stream ---------------------------------------------------------

    private inner class Open(val socket: Socket, val out: OutputStream) {
        @Volatile var lastWriteMs = System.currentTimeMillis()
        @Volatile var closed = false

        fun write(frame: String): Unit = synchronized(this) {
            if (closed) return
            try {
                val bytes = frame.toByteArray(Charsets.UTF_8)
                out.write("${Integer.toHexString(bytes.size)}\r\n".toByteArray(Charsets.UTF_8))
                out.write(bytes)
                out.write("\r\n".toByteArray(Charsets.UTF_8))
                out.flush()
                lastWriteMs = System.currentTimeMillis()
            } catch (_: Exception) {
                close()
            }
        }

        fun end(): Unit = synchronized(this) {
            if (closed) return
            try {
                out.write("0\r\n\r\n".toByteArray(Charsets.UTF_8))
                out.flush()
            } catch (_: Exception) {
            }
            close()
        }

        fun close() {
            closed = true
            try {
                socket.close()
            } catch (_: Exception) {
            }
            synchronized(lock) { streams.remove(this) }
        }
    }

    /** Hold [c] open, answering nothing, until the client gives up. */
    private fun hang(c: Socket) {
        synchronized(lock) { hanging += c }
        try {
            while (c.getInputStream().read() >= 0) {
            }
        } catch (_: Exception) {
        }
        synchronized(lock) { hanging -= c }
        c.close()
    }

    private fun stream(c: Socket, out: OutputStream) {
        val head = "HTTP/1.1 200 OK\r\n" +
            "X-Content-Type-Options: nosniff\r\n" +
            "Cache-Control: no-store\r\n" +
            "Content-Type: text/event-stream; charset=utf-8\r\n" +
            "Transfer-Encoding: chunked\r\n\r\n"
        out.write(head.toByteArray(Charsets.UTF_8))
        out.flush()
        val open = Open(c, out)
        synchronized(lock) { streams += open }
        open.write("event: connected\ndata: {}\n\n")
        // The keepalives, while nothing else is sent; and the end of the
        // client's side, which closes the stream here too.
        Thread({
            while (!open.closed) {
                Thread.sleep(500)
                val every = keepaliveMs ?: continue
                if (System.currentTimeMillis() - open.lastWriteMs >= every) open.write(": keepalive\n\n")
            }
        }, "fake-dashboard-keepalive").apply { isDaemon = true }.start()
        try {
            val input = c.getInputStream()
            while (input.read() >= 0) {
                // A client sends nothing on a stream; reading tells when it went.
            }
        } catch (_: Exception) {
        }
        open.close()
    }

    companion object {
        /** In every word of a goal, an escalation or a result the dashboard serves. */
        const val CANARY = "Zebracanary"
        const val CANARY_PACK = "zebracanarypack"
        const val CANARY_ROLE = "zebracanarywriter"

        /** The distribution's name, as the design file gives it. */
        const val DESIGN_NAME = "Harbourline"

        /** The overview's heading, as the real pages' `overview()` writes it. */
        const val OVERVIEW = "Escalations waiting for you"

        /** Words only the stand-in's "Log" view shows. */
        const val LOG_VIEW = "Search the log"

        /** The stand-in for the pages [pages] serves. */
        val PAGES = """
            <!DOCTYPE html>
            <html><head><meta charset="utf-8"><meta name="viewport" content="width=device-width, initial-scale=1">
            <title>$DESIGN_NAME</title></head>
            <body>
            <nav><button type="button" id="nav-overview">Overview</button> <button type="button" id="nav-log">Log</button></nav>
            <main id="main"></main>
            <script>
            let route = 'overview';
            function draw() {
              document.getElementById('main').innerHTML = route === 'log'
                ? '<h2>Log</h2><p>$LOG_VIEW</p>'
                : '<h2>$OVERVIEW</h2><p>None.</p>';
            }
            function go(view) { route = view; draw(); }
            document.getElementById('nav-overview').addEventListener('click', () => go('overview'));
            document.getElementById('nav-log').addEventListener('click', () => go('log'));
            draw();
            </script>
            </body></html>
        """.trimIndent()

        /** The read routes [readsFail] fails. */
        val READS = setOf("/api/status", "/api/tree", "/api/search", "/api/trace")
    }
}
