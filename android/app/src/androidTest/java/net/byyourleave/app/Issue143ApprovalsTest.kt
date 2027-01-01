package net.byyourleave.app

import net.byyourleave.app.Device.NEEDS_YOU
import net.byyourleave.app.Device.await
import net.byyourleave.app.Device.hold
import net.byyourleave.app.Device.on
import net.byyourleave.app.FakeDashboard.Companion.CANARY_PACK
import net.byyourleave.app.FakeDashboard.Companion.OVERVIEW
import org.json.JSONArray
import org.json.JSONObject
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import java.security.KeyStore

/**
 * Functional tests for #143 on the phone: the "Waiting for you" screen, the
 * approval screen, the system's prompt, and the two relays the dashboard
 * carries a decision through (`POST /api/sign/prepare`, `POST
 * /api/sign/send`); "Release the kill switch", "Revoke a device", and the
 * pages' bridge, `window.ByleaveApp.openWaiting(id)`. Written from the
 * brief alone, before the build.
 *
 * The dashboard is the stand-in [FakeDashboard]: it answers a prepare with
 * a statement written as the kernel writes one, its challenge, its expiry
 * and the kernel's `view` beside it (the escalation as the escalations
 * read gives it, or what a test sets), checks each signature
 * against the phone's public key over the statement's exact bytes, and
 * then does what the kernel would. Each test starts with the phone paired,
 * a PIN as its screen lock (no fingerprint), and the app's key made and
 * enrolled ([SigningKey], as "Approve from this phone" makes it, and the
 * dashboard's `enrolled`), so the system's prompt asks for the PIN, which
 * the test types. The screen is read and tapped through UiAutomation
 * ([Ui]).
 *
 * The words the brief quotes are the screens' words: "Waiting for you",
 * "Nothing waits for you", the kinds' titles as the pages' `KINDS`,
 * "Confirm with fingerprint or PIN", "Done", "Prepare again", "Release the
 * kill switch", "Revoke a device", "Open in the app". Settled as
 * `[default]` on the issue: a row's age reads "… ago" and its time left
 * "… left"; the option buttons are labelled with the options as the
 * escalations read gives them; "Release the kill switch" and "Revoke a
 * device" are on the "Waiting for you" screen; "Revoke a device" lists the
 * devices `GET /api/devices` gives the phone.
 *
 * Run on an emulator, not in CI, and never on a personal phone (it sets and
 * clears the screen lock):
 *
 * ```
 * adb -s emulator-5554 shell am force-stop net.byyourleave.app
 * adb -s emulator-5554 shell am instrument -w -e class net.byyourleave.app.Issue143ApprovalsTest \
 *     net.byyourleave.app.test/androidx.test.runner.AndroidJUnitRunner
 * ```
 *
 * Left to `verify-feature`: the fingerprint at the prompt (a fingerprint
 * touched from the host, `adb emu finger touch`, with the key made for
 * it), the theme from the design file, and how the screens look.
 */
class Issue143ApprovalsTest {
    private lateinit var dash: FakeDashboard
    private lateinit var key: ByteArray
    private val others = mutableListOf<FakeDashboard>()

    @Before
    fun setUp() {
        Device.reset()
        Device.grantPermissions()
        clearLock()
        deleteSigningKeys()
        Device.shell("locksettings set-pin $PIN")
        val signing = SigningKey(Device.context)
        key = signing.create()
        signing.enrolled = true
        dash = FakeDashboard(SESSION).apply {
            pages = true
            enrolled = true
            signer = key
            devices += device("desktop")
            devices += device("pixel")
            devices += device("laptop")
            devices += device("old-tablet", revoked = "e-old-tablet-revoked")
        }
        Pairings(Device.context).pair(dash.origin, SESSION)
    }

    @After
    fun tearDown() {
        Device.shell("cmd statusbar collapse")
        Device.reset()
        dash.close()
        others.forEach { it.close() }
        clearLock()
        deleteSigningKeys()
    }

    // -- the phone ------------------------------------------------------------

    private fun clearLock() {
        Device.shell("locksettings clear --old $PIN")
    }

    private fun deleteSigningKeys() {
        val store = KeyStore.getInstance("AndroidKeyStore").apply { load(null) }
        for (alias in store.aliases().toList()) {
            if (store.getEntry(alias, null) is KeyStore.PrivateKeyEntry) store.deleteEntry(alias)
        }
    }

    private fun screen(): String = Ui.appTexts().joinToString("\n")

    private fun shows(text: String): Boolean = screen().contains(text)

    private fun awaitShown(text: String, ms: Long = SCREEN_MS) {
        await(ms, { "the app does not show \"$text\"; it shows:\n${screen()}" }) { shows(text) }
    }

    /** The app open on its pages, its stream to the dashboard open. */
    private fun openApp() {
        Device.openApp()
        await(CONNECT_MS, { "setup: the app opened no stream to the dashboard (requests: ${dash.requests()})" }) {
            dash.openStreams() > 0
        }
        await(PAGE_MS, { "setup: the app never showed the pages' overview; it shows ${Ui.appTexts()}" }) {
            Ui.appShows(OVERVIEW)
        }
    }

    /**
     * Home; then [raise] makes the escalations, whose "Needs you" the owner
     * taps in the shade. Done when: "A "Needs you" notification opens it."
     */
    private fun openWaitingFromTheNotification(raise: () -> Unit) {
        openApp()
        Device.shell("input keyevent KEYCODE_HOME")
        await(5_000, { "setup: the app stayed on screen after Home: ${Ui.appTexts()}" }) { Ui.appTexts().isEmpty() }
        raise()
        await(10_000, { "setup: the escalation was not notified: ${Device.shown()}" }) { on(NEEDS_YOU).isNotEmpty() }
        Device.shell("cmd statusbar expand-notifications")
        Ui.tap("Something needs you", pkg = SYSTEM_UI)
        awaitShown(WAITING)
    }

    /** One action waiting, opened on its approval screen from "Waiting for you". */
    private fun openAction(): String {
        var id = ""
        openWaitingFromTheNotification { id = dash.escalateAction(dash.rootGoal()) }
        Ui.tap(ACTION_TITLE, pkg = Device.pkg)
        awaitShown("$CANARY_PACK.mail")
        return id
    }

    /** Type the PIN into the system's prompt once it asks for it. */
    private fun enterPin() {
        await(PROMPT_MS, { "the system's prompt never asked for the PIN; other windows show ${Ui.otherTexts()}" }) {
            Ui.otherTexts().any { it.contains("PIN", ignoreCase = true) }
        }
        Device.shell("input text $PIN")
        Device.shell("input keyevent KEYCODE_ENTER")
    }

    /** An option tapped, the statement drawn, the prompt opened and the PIN given. */
    private fun choose(option: String) {
        Ui.tap(option, pkg = Device.pkg)
        await(SCREEN_MS, { "\"$option\" prepared nothing (requests: ${dash.requests()})" }) { dash.prepares().isNotEmpty() }
        Ui.tap(CONFIRM, pkg = Device.pkg)
        enterPin()
    }

    // -- Done when, "The waiting list" -------------------------------------------

    /**
     * Done when: "The "Waiting for you" screen lists exactly the
     * escalations the escalations read reports as waiting. A "Needs you"
     * notification opens it." What the user sees: "one row per waiting
     * escalation, showing its kind title (as the pages' `KINDS`), pack, age
     * and time left."
     */
    @Test
    fun waiting_for_you_lists_exactly_the_waiting_escalations() {
        val now = System.currentTimeMillis()
        openWaitingFromTheNotification {
            val goal = dash.rootGoal()
            dash.escalateAction(goal, failsAtMs = now + 2 * HOUR, raisedAtMs = now - 5 * MINUTE)
            dash.raise(goal, failsAtMs = now + 3 * HOUR, kind = "question", raisedAtMs = now - 10 * MINUTE)
            // Raised and answered: no longer waiting.
            dash.answer(dash.raise(goal, kind = "need"))
        }
        awaitShown(ACTION_TITLE)
        awaitShown(QUESTION_TITLE)
        assertTrue("a row's pack: ${screen()}", shows(CANARY_PACK))
        assertTrue("a row's age, \"… ago\" [default]: ${screen()}", Ui.appTexts().any { it.contains(" ago") })
        assertTrue("a row's time left, \"… left\" [default]: ${screen()}", Ui.appTexts().any { it.contains(" left") })
        assertTrue("an answered escalation is listed: ${screen()}", !shows(NEED_TITLE))
        assertEquals("setup: two wait", 2, dash.waitingIds().size)
        assertTrue("\"$RELEASE\" with the kill switch not engaged: ${screen()}", !shows(RELEASE))
    }

    /** What the user sees: "Empty: "Nothing waits for you"." */
    @Test
    fun with_nothing_waiting_it_says_nothing_waits_for_you() {
        openWaitingFromTheNotification {
            val e = dash.raise(dash.rootGoal())
            // It stops waiting before the tap, with no frame that cancels the notification.
            Thread.sleep(3_000)
            dash.stopWaiting(e)
        }
        awaitShown(NOTHING)
    }

    // -- Done when, "Approving end to end" ---------------------------------------

    /**
     * Done when: "on an action waiting for approval, "Approve" on the
     * phone's approval screen, after the biometric prompt, makes the kernel
     * log `action.approved` signed by the phone's device." What the user
     * sees, "Choosing an option": prepare, draw, "Confirm with fingerprint
     * or PIN", sign and send, "Done".
     */
    @Test
    fun approving_an_action_prepares_signs_under_the_prompt_sends_and_shows_done() {
        val id = openAction()
        // The approval screen: the tool (opened on it) and its arguments, the options.
        assertTrue("the arguments: ${screen()}", shows("board@$CANARY_PACK.invalid"))
        assertTrue("the option \"approve\": ${screen()}", Ui.appShows("approve"))
        assertTrue("the option \"reject\": ${screen()}", Ui.appShows("reject"))
        assertTrue("nothing is prepared before an option is chosen", dash.prepares().isEmpty())

        choose("approve")
        awaitShown(DONE, SEND_MS)
        val request = dash.prepares().single().body.getJSONObject("request")
        assertEquals("answer", request.getString("op"))
        assertEquals(id, request.getString("escalation"))
        assertEquals("approve", request.getString("answer"))
        val sent = dash.sends().single()
        assertEquals("the challenge prepared", dash.prepares().single().challenge, sent.body.getString("challenge"))
        assertTrue("the signature does not verify over the statement's bytes with the phone's key", sent.verified)
        assertTrue("approved: the dashboard's kernel took it", id !in dash.waitingIds())
    }

    /**
     * What the user sees, "Approval screen": "What is decided and the answer
     * chosen. For an action: the tool and its arguments as JSON, the class
     * and the pack. The device and when the challenge expires." Drawn from
     * the statement, through the approval view (`by-your-leave-approval`),
     * whose words these are.
     */
    @Test
    fun the_statement_drawn_names_what_is_decided_the_device_and_the_expiry() {
        openAction()
        Ui.tap("approve", pkg = Device.pkg)
        awaitShown(CONFIRM)
        assertTrue("what it signs: ${screen()}", shows("You are signing: answer"))
        assertTrue("the tool, class and pack: ${screen()}", shows("`$CANARY_PACK.mail` (class 3) in pack `$CANARY_PACK`"))
        assertTrue("the arguments as JSON: ${screen()}", shows("\"to\": \"board@$CANARY_PACK.invalid\""))
        assertTrue("the answer chosen: ${screen()}", shows("\"answer\":\"approve\""))
        assertTrue("the device the statement names: ${screen()}", shows("pixel"))
        assertTrue("the expiry: ${screen()}", shows("valid until"))
    }

    /**
     * What the user sees, "Approval screen": "Who asked for it, the
     * kernel's question and words a role wrote, each under its own label
     * (D-96), from the prepare's `view`", labelled as the desktop labels it
     * (the approval view's labels). The prepare's view names a role the
     * escalations read does not, so only a screen drawn from it shows it.
     */
    @Test
    fun who_asked_for_an_action_is_shown_under_its_label_from_the_prepares_view() {
        dash.viewFor = { request, statement -> dash.view(request, statement).put("role", PREPARED_ROLE) }
        openAction()
        Ui.tap("approve", pkg = Device.pkg)
        awaitShown(CONFIRM)
        awaitShown("role `$PREPARED_ROLE`")
        assertTrue("the label \"$ASKED_FOR_BY\": ${screen()}", shows(ASKED_FOR_BY))
    }

    /** As above, for a role's question: the kernel's question and the quoted words, each under its own label. */
    @Test
    fun the_kernels_question_and_a_roles_words_are_shown_each_under_its_own_label_from_the_prepares_view() {
        dash.viewFor = { request, statement ->
            dash.view(request, statement).put("question", PREPARED_QUESTION).put("quoted", JSONArray(listOf(PREPARED_WORDS)))
        }
        openWaitingFromTheNotification { dash.raise(dash.rootGoal()) }
        Ui.tap(QUESTION_TITLE, pkg = Device.pkg)
        Ui.tap("answer", pkg = Device.pkg)
        awaitShown(CONFIRM)
        awaitShown(PREPARED_QUESTION)
        awaitShown(PREPARED_WORDS)
        assertTrue("the label \"$QUESTION_LABEL\": ${screen()}", shows(QUESTION_LABEL))
        assertTrue("the label \"$QUOTED_LABEL\": ${screen()}", shows(QUOTED_LABEL))
    }

    /**
     * Done when, "The view": "What the phone shows as decided never comes
     * from anything but the statement, so a server in between cannot
     * change it." The prepare's view names another tool and other
     * arguments than the statement; the screen shows the statement's.
     */
    @Test
    fun what_is_decided_is_drawn_from_the_statement_never_the_prepares_view() {
        dash.viewFor = { request, statement ->
            dash.view(request, statement).put("tool", "$CANARY_PACK.erase")
                .put("arguments", JSONObject().put("to", "elsewhere@$CANARY_PACK.invalid").put("body", "other"))
        }
        openAction()
        Ui.tap("approve", pkg = Device.pkg)
        awaitShown(CONFIRM)
        awaitShown("`$CANARY_PACK.mail` (class 3) in pack `$CANARY_PACK`")
        hold(HOLD_MS, { "the prepare's view's action is shown as decided: ${screen()}" }) {
            shows("elsewhere@$CANARY_PACK.invalid") || shows("$CANARY_PACK.erase")
        }
        assertTrue("the statement's arguments: ${screen()}", shows("\"to\": \"board@$CANARY_PACK.invalid\""))
    }

    /**
     * Behavior, "What is signed": "the app signs the statement's bytes
     * exactly as received (UTF-8), never a re-serialisation. The signature
     * is hex, PKCS1-v1_5 over SHA-256 (D-64)." The stand-in's statement has
     * keys in an order of its own and a letter written as `\u0061`.
     */
    @Test
    fun the_signature_is_over_the_statements_exact_bytes_in_hex() {
        openAction()
        choose("approve")
        await(SEND_MS, { "nothing was sent (requests: ${dash.requests()})" }) { dash.sends().isNotEmpty() }
        val sent = dash.sends().single()
        val hex = sent.body.getString("signature")
        assertTrue("hex: $hex", hex.matches(Regex("[0-9a-fA-F]+")))
        assertEquals("an RSA-2048 signature: 256 bytes", 512, hex.length)
        assertTrue("not over the statement's exact bytes (UTF-8), with the phone's key", sent.verified)
    }

    /** What the user sees: "The screen shown before the tap is redrawn from the returned statement if it differs." */
    @Test
    fun the_screen_is_redrawn_from_the_returned_statement_where_it_differs() {
        dash.statementFor = { request, challenge ->
            dash.statement(request, challenge).replace("board@$CANARY_PACK.invalid", "elsewhere@$CANARY_PACK.invalid")
        }
        openAction()
        Ui.tap("approve", pkg = Device.pkg)
        awaitShown("elsewhere@$CANARY_PACK.invalid")
        assertTrue("the read's arguments still shown: ${screen()}", !shows("board@$CANARY_PACK.invalid"))
    }

    /** Behavior, "No decision without a person": "the biometric prompt is cancelled or fails → nothing is sent." */
    @Test
    fun a_cancelled_prompt_sends_nothing() {
        openAction()
        Ui.tap("approve", pkg = Device.pkg)
        Ui.tap(CONFIRM, pkg = Device.pkg)
        await(PROMPT_MS, { "the system's prompt never showed; other windows show ${Ui.otherTexts()}" }) {
            Ui.otherTexts().any { it.contains("PIN", ignoreCase = true) }
        }
        Device.shell("input keyevent KEYCODE_BACK")
        hold(HOLD_MS, { "a send after the prompt was cancelled: ${dash.sends()}" }) { dash.sends().isNotEmpty() }
    }

    /** The same with a wrong PIN: the prompt fails, and nothing is sent. */
    @Test
    fun a_failed_prompt_sends_nothing() {
        openAction()
        Ui.tap("approve", pkg = Device.pkg)
        Ui.tap(CONFIRM, pkg = Device.pkg)
        await(PROMPT_MS, { "the system's prompt never showed; other windows show ${Ui.otherTexts()}" }) {
            Ui.otherTexts().any { it.contains("PIN", ignoreCase = true) }
        }
        Device.shell("input text 9999")
        Device.shell("input keyevent KEYCODE_ENTER")
        hold(HOLD_MS, { "a send after a wrong PIN: ${dash.sends()}" }) { dash.sends().isNotEmpty() }
    }

    // -- Behavior, "Lost connection" --------------------------------------------

    /**
     * "Before send → nothing is sent and nothing assumed (NFR-CHAT-4). The
     * screen offers to prepare again." The dashboard is out of reach once
     * the statement is drawn; when it is back, no signature arrives unasked.
     */
    @Test
    fun lost_before_the_send_nothing_is_sent_and_it_offers_to_prepare_again() {
        openAction()
        Ui.tap("approve", pkg = Device.pkg)
        awaitShown(CONFIRM)
        dash.unreachable()
        Ui.tap(CONFIRM, pkg = Device.pkg)
        enterPin()
        awaitShown(PREPARE_AGAIN, SEND_MS)
        assertTrue("\"$DONE\" shown with nothing sent: ${screen()}", !shows(DONE))
        dash.reachable()
        hold(HOLD_MS, { "a signature sent after the connection came back, unasked: ${dash.sends()}" }) {
            dash.sends().isNotEmpty()
        }
    }

    /**
     * "After send with no answer → the app re-reads the escalation to learn
     * the outcome. It never re-sends a signature [default]."
     */
    @Test
    fun lost_after_the_send_it_rereads_the_escalation_and_never_sends_again() {
        dash.sendMode = FakeDashboard.SendMode.TAKEN_UNANSWERED
        openAction()
        choose("approve")
        await(SEND_MS, { "nothing was sent (requests: ${dash.requests()})" }) { dash.sends().isNotEmpty() }
        val sentAt = dash.requests().lastIndexOf("POST /api/sign/send")
        await(SEND_MS, { "the app did not read the escalations again after its send: ${dash.requests()}" }) {
            dash.requests().drop(sentAt + 1).contains("GET /api/status")
        }
        hold(HOLD_MS, { "the signature was sent again: ${dash.requests()}" }) { dash.sends().size > 1 }
    }

    // -- Behavior, "Refusals" ------------------------------------------------------

    /** "An expired challenge → the kernel's refusal, shown; "Prepare again"." */
    @Test
    fun an_expired_challenge_shows_the_kernels_refusal_and_prepare_again() {
        dash.sendMode = FakeDashboard.SendMode.REFUSE
        dash.refusal = "the challenge expired: prepare the operation again"
        openAction()
        choose("approve")
        awaitShown(dash.refusal, SEND_MS)
        awaitShown(PREPARE_AGAIN)
        Ui.tap(PREPARE_AGAIN, pkg = Device.pkg)
        await(SCREEN_MS, { "\"$PREPARE_AGAIN\" prepared nothing: ${dash.prepares()}" }) { dash.prepares().size == 2 }
    }

    /** "An already answered escalation → refused, shown; the screen closes." */
    @Test
    fun an_escalation_answered_elsewhere_shows_the_refusal_and_closes_the_screen() {
        dash.sendMode = FakeDashboard.SendMode.REFUSE
        dash.refusal = "what was signed has changed since it was prepared: no escalation with that id is waiting"
        var id = ""
        dash.onRefuse = { dash.answer(id) }
        id = openAction()
        choose("approve")
        await(SEND_MS, { "the kernel's refusal was not shown; the screen shows ${Ui.texts()}" }) {
            Ui.texts().any { it.contains(dash.refusal) }
        }
        await(SCREEN_MS, { "the approval screen did not close: ${screen()}" }) {
            !shows(CONFIRM) && !Ui.appShows("approve")
        }
    }

    /** "A revoked device → refused, shown; the app turns approvals off." */
    @Test
    fun a_revoked_device_shows_the_refusal_and_turns_approvals_off() {
        dash.sendMode = FakeDashboard.SendMode.REFUSE
        dash.refusal = "device `pixel` was revoked"
        dash.onRefuse = { dash.enrolled = false }
        openAction()
        choose("approve")
        await(SEND_MS, { "the kernel's refusal was not shown; the screen shows ${Ui.texts()}" }) {
            Ui.texts().any { it.contains(dash.refusal) }
        }
        // Settings says so: approvals are no longer on.
        Device.openApp()
        await(PAGE_MS, { "setup: the app never showed the pages' overview; it shows ${Ui.appTexts()}" }) {
            Ui.appShows(OVERVIEW)
        }
        Ui.tap("Settings", pkg = Device.pkg)
        awaitShown("Start at boot")
        assertTrue("Settings still says \"Approvals on\": ${screen()}", !shows("Approvals on"))
    }

    // -- What the user sees, "Also there" -------------------------------------------

    /** ""Release the kill switch" (when engaged) ... through the same prepare, sign and send." */
    @Test
    fun release_the_kill_switch_when_engaged() {
        dash.killSwitch = "stop everything"
        openWaitingFromTheNotification { dash.raise(dash.rootGoal()) }
        awaitShown(RELEASE)
        Ui.tap(RELEASE, pkg = Device.pkg)
        await(SCREEN_MS, { "\"$RELEASE\" prepared nothing (requests: ${dash.requests()})" }) { dash.prepares().isNotEmpty() }
        assertEquals("release_kill_switch", dash.prepares().single().body.getJSONObject("request").getString("op"))
        Ui.tap(CONFIRM, pkg = Device.pkg)
        enterPin()
        awaitShown(DONE, SEND_MS)
        assertTrue("the signature does not verify", dash.sends().single().verified)
        assertEquals("released", null, dash.killSwitch)
    }

    /** ""Revoke a device" (a list from the devices read), through the same prepare, sign and send." */
    @Test
    fun revoke_a_device_from_the_devices_read() {
        openWaitingFromTheNotification { dash.raise(dash.rootGoal()) }
        Ui.tap(REVOKE, pkg = Device.pkg)
        awaitShown("laptop")
        assertTrue("the desktop is listed: ${screen()}", Ui.appShows("desktop"))
        assertTrue("a revoked device is listed: ${screen()}", !shows("old-tablet"))
        Ui.tap("laptop", pkg = Device.pkg)
        await(SCREEN_MS, { "revoking prepared nothing (requests: ${dash.requests()})" }) { dash.prepares().isNotEmpty() }
        val request = dash.prepares().single().body.getJSONObject("request")
        assertEquals("revoke_device", request.getString("op"))
        assertEquals("laptop", request.getString("name"))
        Ui.tap(CONFIRM, pkg = Device.pkg)
        enterPin()
        awaitShown(DONE, SEND_MS)
        assertTrue("the signature does not verify", dash.sends().single().verified)
        assertTrue("revoked", dash.devices.first { it.getString("name") == "laptop" }.opt("revoked") != JSONObject.NULL)
    }

    // -- What the user sees, "Pages on the phone"; Behavior, "The page bridge" ---------

    /** A page at the dashboard's `/` with one button per call to the bridge, and what it can see of the bridge. */
    private fun bridgePage(calls: List<String>, frame: String? = null): String {
        val buttons = calls.mapIndexed { i, call ->
            "<p><button type=\"button\" onclick=\"try { $call } catch (e) { document.getElementById('err').textContent = 'threw ' + $i; }\">Call $i</button></p>"
        }.joinToString("\n")
        val iframe = frame?.let { "<iframe src=\"$it\" width=\"300\" height=\"80\"></iframe>" } ?: ""
        return """
            <!DOCTYPE html>
            <html><head><meta charset="utf-8"><meta name="viewport" content="width=device-width, initial-scale=1"></head>
            <body>
            <h2>$OVERVIEW</h2>
            $buttons
            <p id="probe"></p><p id="err"></p>
            $iframe
            <script>
            const b = window.ByleaveApp;
            const kinds = b ? ['openWaiting', 'prepare', 'sign', 'send', 'answer', 'approve', 'release', 'revoke']
              .map((n) => n + '=' + (typeof b[n])).join(' ') : '';
            document.getElementById('probe').textContent = 'page bridge: ' + (typeof b) + (kinds ? ' ' + kinds : '');
            </script>
            </body></html>
        """.trimIndent()
    }

    /**
     * "an escalation card shows "Open in the app" in place of today's
     * read-only note. It calls `window.ByleaveApp.openWaiting(id)`, which
     * only opens the native screen for that id."
     */
    @Test
    fun open_waiting_from_the_page_opens_the_native_screen_for_that_id() {
        val id = dash.escalateAction(dash.rootGoal())
        dash.extraPages["/"] = bridgePage(listOf("window.ByleaveApp.openWaiting('$id')"))
        openApp()
        Ui.tap("Call 0", pkg = Device.pkg)
        awaitShown("$CANARY_PACK.mail")
        assertTrue("the option \"approve\": ${screen()}", Ui.appShows("approve"))
        assertTrue("opening it prepared something: ${dash.prepares()}", dash.prepares().isEmpty())
    }

    /**
     * "The JavaScript bridge exposes only `openWaiting(id)`, which takes an
     * escalation id (a UUID) and nothing else. It cannot prepare, sign or
     * send."
     */
    @Test
    fun the_bridge_has_only_open_waiting() {
        dash.extraPages["/"] = bridgePage(emptyList())
        openApp()
        awaitShown("page bridge: object")
        val probe = Ui.appTexts().first { it.startsWith("page bridge:") }
        assertTrue("openWaiting: $probe", probe.contains("openWaiting=function"))
        for (name in listOf("prepare", "sign", "send", "answer", "approve", "release", "revoke")) {
            assertTrue("the bridge has $name: $probe", probe.contains("$name=undefined"))
        }
    }

    @Test
    fun the_bridge_takes_only_an_escalation_id() {
        val id = dash.escalateAction(dash.rootGoal())
        val calls = listOf(
            "window.ByleaveApp.openWaiting('not-a-uuid')",
            "window.ByleaveApp.openWaiting('$id extra')",
            "window.ByleaveApp.openWaiting('$id/../../api/sign/send')",
            "window.ByleaveApp.openWaiting(JSON.stringify({ escalation: '$id', answer: 'approve' }))",
            "window.ByleaveApp.openWaiting('')",
        )
        dash.extraPages["/"] = bridgePage(calls)
        openApp()
        for (i in calls.indices) {
            Ui.tap("Call $i", pkg = Device.pkg)
            hold(3_000, { "the bridge opened a screen for ${calls[i]}: ${screen()}" }) {
                shows("$CANARY_PACK.mail") || shows(WAITING)
            }
        }
        assertTrue("the page prepared something: ${dash.prepares()}", dash.prepares().isEmpty())
        assertTrue("the page sent something: ${dash.sends()}", dash.sends().isEmpty())
    }

    /** "It is only added for the dashboard's own origin": a frame of another origin has no bridge. */
    @Test
    fun the_bridge_is_only_for_the_dashboards_own_origin() {
        val other = FakeDashboard("other-session").also { others += it }
        other.extraPages["/frame"] = """
            <!DOCTYPE html><html><body><p id="f"></p>
            <script>document.getElementById('f').textContent = 'frame bridge: ' + (typeof window.ByleaveApp);</script>
            </body></html>
        """.trimIndent()
        dash.extraPages["/"] = bridgePage(emptyList(), frame = "${other.origin}/frame")
        openApp()
        awaitShown("page bridge: object")
        awaitShown("frame bridge:")
        assertTrue("a frame of another origin has the bridge: ${screen()}", shows("frame bridge: undefined"))
    }

    private companion object {
        const val SESSION = "5e5510a0c0ffee5e5510a0c0ffee5e5510a0c0ffee5e5510a0c0ffee14300143"
        const val PIN = "1430"
        const val SYSTEM_UI = "com.android.systemui"

        const val WAITING = "Waiting for you"
        const val NOTHING = "Nothing waits for you"
        const val CONFIRM = "Confirm with fingerprint or PIN"
        const val DONE = "Done"
        const val PREPARE_AGAIN = "Prepare again"
        const val RELEASE = "Release the kill switch"
        const val REVOKE = "Revoke a device"

        /** The approval view's labels (`by-your-leave-approval`), as the desktop labels its parts. */
        const val ASKED_FOR_BY = "Asked for by"
        const val QUESTION_LABEL = "The kernel's question"
        const val QUOTED_LABEL = "Quoted: a role's words, not the kernel's"

        /** What a test's prepare's view says and the escalations read does not. */
        const val PREPARED_ROLE = "zebracanarypreparedrole"
        const val PREPARED_QUESTION = "Zebracanary question the prepare's view asks"
        const val PREPARED_WORDS = "Zebracanary words the prepare's view quotes"

        /** The pages' `KINDS`, which the rows' titles are. */
        const val ACTION_TITLE = "An action waits for your approval"
        const val QUESTION_TITLE = "A role asks you"
        const val NEED_TITLE = "A need no pack could meet"

        const val MINUTE = 60_000L
        const val HOUR = 60 * MINUTE
        const val CONNECT_MS = 20_000L
        const val PAGE_MS = 15_000L
        const val SCREEN_MS = 15_000L
        const val PROMPT_MS = 15_000L
        const val SEND_MS = 20_000L
        const val HOLD_MS = 8_000L
    }
}
