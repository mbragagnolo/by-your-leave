package net.byyourleave.app

import android.hardware.biometrics.BiometricPrompt
import android.os.CancellationSignal
import androidx.activity.compose.BackHandler
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Button
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.TopAppBar
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.json.JSONArray
import org.json.JSONObject

/** Where the deciding screens are (#143): over the pages, until closed. */
sealed interface Deciding {
    data class Waiting(val notice: String? = null) : Deciding
    data object Revoking : Deciding
    data class Decide(val target: Target) : Deciding
}

/** What a decision is about: an escalation, the kill switch, a device. */
sealed interface Target {
    data class Escalation(val id: String) : Target
    data object Release : Target
    data class Revoke(val name: String) : Target
}

/** How often "Waiting for you" reads the escalations again while it shows. */
private const val WAITING_POLL_MS = 5_000L

/**
 * "Waiting for you": one row per escalation the escalations read reports
 * as waiting, with "Release the kill switch" when it is engaged, and
 * "Revoke a device".
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun WaitingScreen(origin: String, session: String, notice: String?, onBack: () -> Unit, go: (Deciding) -> Unit) {
    BackHandler(onBack = onBack)
    var status by remember { mutableStateOf<JSONObject?>(null) }
    var read by remember { mutableStateOf(false) }
    LaunchedEffect(Unit) {
        while (true) {
            status = withContext(Dispatchers.IO) { Dashboard.read(origin, session, "/api/status") }
            read = true
            delay(WAITING_POLL_MS)
        }
    }
    Scaffold(
        topBar = {
            TopAppBar(
                title = { Text("Waiting for you") },
                navigationIcon = { TextButton(onClick = onBack) { Text("Back") } },
            )
        },
    ) { inner ->
        Column(
            Modifier.padding(inner).verticalScroll(rememberScrollState()).padding(24.dp),
            verticalArrangement = Arrangement.spacedBy(16.dp),
        ) {
            notice?.let { Text(it, color = MaterialTheme.colorScheme.error) }
            val s = status
            when {
                s == null && read -> Text("The computer could not be reached.", color = MaterialTheme.colorScheme.error)
                s == null -> Text("Reading…", color = MaterialTheme.colorScheme.onSurfaceVariant)
                else -> {
                    val rows = Decisions.rows(s, System.currentTimeMillis())
                    if (rows.isEmpty()) Text("Nothing waits for you", color = MaterialTheme.colorScheme.onSurfaceVariant)
                    rows.forEach { row ->
                        Column(
                            Modifier.fillMaxWidth().clickable { go(Deciding.Decide(Target.Escalation(row.id))) }.padding(vertical = 8.dp),
                            verticalArrangement = Arrangement.spacedBy(4.dp),
                        ) {
                            Text(row.title, style = MaterialTheme.typography.titleMedium)
                            Text(row.pack, color = MaterialTheme.colorScheme.onSurfaceVariant)
                            Text(listOfNotNull(row.age.ifEmpty { null }, row.left).joinToString(" · "), color = MaterialTheme.colorScheme.onSurfaceVariant)
                        }
                        HorizontalDivider()
                    }
                    if (s.has("kill_switch") && !s.isNull("kill_switch")) {
                        Text("The kill switch is engaged: no action runs.", color = MaterialTheme.colorScheme.error)
                        Button(onClick = { go(Deciding.Decide(Target.Release)) }) { Text("Release the kill switch") }
                    }
                }
            }
            OutlinedButton(onClick = { go(Deciding.Revoking) }) { Text("Revoke a device") }
        }
    }
}

/** "Revoke a device": the devices read's devices not revoked; the one chosen is revoked through prepare, sign and send. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun RevokeScreen(origin: String, session: String, onBack: () -> Unit, go: (Deciding) -> Unit) {
    BackHandler(onBack = onBack)
    var devices by remember { mutableStateOf<JSONArray?>(null) }
    var read by remember { mutableStateOf(false) }
    LaunchedEffect(Unit) {
        devices = withContext(Dispatchers.IO) { Dashboard.devices(origin, session) }
        read = true
    }
    Scaffold(
        topBar = {
            TopAppBar(
                title = { Text("Revoke a device") },
                navigationIcon = { TextButton(onClick = onBack) { Text("Back") } },
            )
        },
    ) { inner ->
        Column(
            Modifier.padding(inner).verticalScroll(rememberScrollState()).padding(24.dp),
            verticalArrangement = Arrangement.spacedBy(16.dp),
        ) {
            Text(
                "A revoked device's signature is no longer taken. Choose one; you confirm what is signed on the next screen.",
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
            val d = devices
            when {
                d == null && read -> Text("The computer could not be reached.", color = MaterialTheme.colorScheme.error)
                d == null -> Text("Reading…", color = MaterialTheme.colorScheme.onSurfaceVariant)
                else -> Decisions.revocable(d).forEach { name ->
                    OutlinedButton(onClick = { go(Deciding.Decide(Target.Revoke(name))) }) { Text(name) }
                }
            }
        }
    }
}

/** A prepared decision: the statement as the kernel wrote it, its challenge, and the parts drawn from it. */
private data class Prepared(
    val request: JSONObject,
    val statement: String,
    val challenge: String,
    val parts: List<ApprovalView.Part>,
    val device: String,
)

/** Where the approval screen is. */
private sealed interface Step {
    data object Reading : Step
    data class Choosing(val escalation: JSONObject) : Step
    data object Gone : Step
    data object Preparing : Step
    data class Drawn(val prepared: Prepared, val prompting: Boolean = false) : Step
    data object Sending : Step
    data object Done : Step

    /** What went wrong; [again] offers "Prepare again", [check] offers to read the outcome again. */
    data class Failed(val message: String, val request: JSONObject?, val again: Boolean, val check: Boolean = false) : Step
}

/**
 * The approval screen (#143): the escalation as the read gives it and its
 * options; then, once an option is chosen, the statement the kernel
 * prepared, drawn by the approval view, and "Confirm with fingerprint or
 * PIN", which opens the system's prompt. The statement's exact bytes are
 * signed, and the signature sent once: never again, whatever happens.
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun DecideScreen(origin: String, session: String, target: Target, onClose: (String?) -> Unit) {
    val context = LocalContext.current
    val key = remember { SigningKey(context) }
    val scope = rememberCoroutineScope()
    var step by remember { mutableStateOf<Step>(Step.Reading) }
    // The escalation's title, kept once read, for the steps after choosing.
    var heading by remember { mutableStateOf<String?>(null) }
    BackHandler { onClose(null) }

    fun prepare(request: JSONObject) {
        step = Step.Preparing
        scope.launch {
            val r = withContext(Dispatchers.IO) { Dashboard.prepare(origin, session, request) }
            step = when {
                r is Dashboard.Sent.Answered && r.status == 200 && r.body != null -> {
                    val statement = r.body.getString("statement")
                    val view = r.body.optJSONObject("view")
                    val device = runCatching { JSONObject(statement).optString("device") }.getOrDefault("")
                    Step.Drawn(Prepared(request, statement, r.body.getString("challenge"), ApprovalView.parts(view, statement), device))
                }
                r is Dashboard.Sent.Answered -> Step.Failed(r.error ?: "The computer refused it (${r.status}).", request, again = true)
                else -> Step.Failed("The computer could not be reached: nothing was prepared.", request, again = true)
            }
        }
    }

    /** What came of a decision sent with no answer: read, never sent again. */
    fun check(request: JSONObject) {
        step = Step.Sending
        scope.launch {
            val taken = withContext(Dispatchers.IO) {
                val status = Dashboard.read(origin, session, "/api/status")
                val devices = if (request.optString("op") == "revoke_device") Dashboard.devices(origin, session) else null
                Decisions.taken(request, status, devices)
            }
            step = when (taken) {
                true -> Step.Done
                false -> Step.Failed("It was not taken.", request, again = true)
                null -> Step.Failed(
                    "The computer did not answer, and whether it was taken is not known.",
                    request,
                    again = false,
                    check = true,
                )
            }
        }
    }

    fun send(prepared: Prepared, signature: String) {
        step = Step.Sending
        scope.launch {
            val r = withContext(Dispatchers.IO) { Dashboard.send(origin, session, prepared.challenge, signature) }
            when (r) {
                is Dashboard.Sent.Answered -> if (r.status in 200..299) {
                    step = Step.Done
                } else {
                    val refusal = r.error ?: "The computer refused it (${r.status})."
                    val after = withContext(Dispatchers.IO) {
                        val status = Dashboard.read(origin, session, "/api/status")
                        val enrolled = Dashboard.enrolled(origin, session)
                        val devices = if (prepared.request.optString("op") == "revoke_device") Dashboard.devices(origin, session) else null
                        Decisions.afterRefusal(prepared.request, status, enrolled, devices)
                    }
                    when (after) {
                        Decisions.After.CLOSE -> onClose(refusal)
                        Decisions.After.APPROVALS_OFF -> {
                            key.enrolled = false
                            step = Step.Failed("$refusal\nApprovals are off on this phone.", null, again = false)
                        }
                        Decisions.After.PREPARE_AGAIN -> step = Step.Failed(refusal, prepared.request, again = true)
                    }
                }
                Dashboard.Sent.Unreached -> step = Step.Failed("The computer could not be reached: nothing was sent.", prepared.request, again = true)
                Dashboard.Sent.Lost -> check(prepared.request)
            }
        }
    }

    fun confirm(drawn: Step.Drawn) {
        val signer = key.signer()
        if (signer == null) {
            step = Step.Failed("This phone's key cannot sign: Android retired it. Make a new one in Settings.", null, again = false)
            return
        }
        val bytes = drawn.prepared.statement.toByteArray(Charsets.UTF_8)
        step = drawn.copy(prompting = true)
        val builder = BiometricPrompt.Builder(context)
            .setTitle("Confirm the decision")
            .setSubtitle("This signs what the screen shows.")
            .setAllowedAuthenticators(key.authenticators)
        if (key.usesFingerprint) {
            builder.setNegativeButton("Cancel", context.mainExecutor) { _, _ -> step = drawn.copy(prompting = false) }
        }
        builder.build().authenticate(
            BiometricPrompt.CryptoObject(signer),
            CancellationSignal(),
            context.mainExecutor,
            object : BiometricPrompt.AuthenticationCallback() {
                override fun onAuthenticationSucceeded(result: BiometricPrompt.AuthenticationResult) {
                    val s = result.cryptoObject?.signature ?: return
                    s.update(bytes)
                    send(drawn.prepared, Approvals.hex(s.sign()))
                }

                // Cancelled or failed: nothing is sent, and no decision is assumed.
                override fun onAuthenticationError(errorCode: Int, errString: CharSequence) {
                    step = drawn.copy(prompting = false)
                }
            },
        )
    }

    LaunchedEffect(target) {
        when (target) {
            is Target.Escalation -> {
                val status = withContext(Dispatchers.IO) { Dashboard.read(origin, session, "/api/status") }
                val e = status?.let { Decisions.find(it, target.id) }
                step = when {
                    status == null -> Step.Failed("The computer could not be reached.", null, again = false)
                    e == null -> Step.Gone
                    else -> Step.Choosing(e).also { heading = Decisions.title(e.optString("kind")) }
                }
            }
            Target.Release -> prepare(Decisions.release())
            is Target.Revoke -> prepare(Decisions.revoke(target.name))
        }
    }

    Scaffold(
        topBar = {
            TopAppBar(
                title = { Text(titleOf(target, heading)) },
                navigationIcon = { TextButton(onClick = { onClose(null) }) { Text("Back") } },
            )
        },
        // Who signs, until when, and the button stay in view however long the statement is.
        bottomBar = {
            val s = step
            if (s is Step.Drawn) Signing(s.prepared, enabled = !s.prompting) { confirm(s) }
        },
    ) { inner ->
        Column(
            Modifier.padding(inner).verticalScroll(rememberScrollState()).padding(24.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            when (val s = step) {
                Step.Reading, Step.Preparing -> Text("Reading…", color = MaterialTheme.colorScheme.onSurfaceVariant)
                Step.Gone -> Text("This no longer waits for you.", color = MaterialTheme.colorScheme.onSurfaceVariant)
                is Step.Choosing -> Choosing(s.escalation, key.state() == Approvals.State.ON) { option ->
                    prepare(Decisions.answer(s.escalation.getString("id"), option))
                }
                is Step.Drawn -> Statement(s.prepared)
                Step.Sending -> Text("Sending…", color = MaterialTheme.colorScheme.onSurfaceVariant)
                Step.Done -> {
                    Text("Done", style = MaterialTheme.typography.titleMedium)
                    Button(onClick = { onClose(null) }) { Text("Close") }
                }
                is Step.Failed -> {
                    Text(s.message, color = MaterialTheme.colorScheme.error)
                    if (s.again && s.request != null) Button(onClick = { prepare(s.request) }) { Text("Prepare again") }
                    if (s.check && s.request != null) Button(onClick = { check(s.request) }) { Text("Check again") }
                }
            }
        }
    }
}

private fun titleOf(target: Target, heading: String?): String = when (target) {
    Target.Release -> "Release the kill switch"
    is Target.Revoke -> "Revoke a device"
    is Target.Escalation -> heading ?: "Decide"
}

/** The escalation as the escalations read gives it, and its options. */
@Composable
private fun Choosing(e: JSONObject, approvalsOn: Boolean, choose: (String) -> Unit) {
    val muted = MaterialTheme.colorScheme.onSurfaceVariant
    Text(if (e.isNull("pack")) "The kernel's own" else "Pack: ${e.optString("pack")}", color = muted)
    Text("The kernel asks", color = muted, style = MaterialTheme.typography.labelMedium)
    Text(e.optString("question"))
    val quoted = e.optJSONArray("quoted")
    if (quoted != null && quoted.length() > 0) {
        Text("A role's words, quoted", color = muted, style = MaterialTheme.typography.labelMedium)
        for (i in 0 until quoted.length()) Text(quoted.optString(i))
    }
    if (!e.isNull("tool") && e.has("tool")) {
        Text("Tool", color = muted, style = MaterialTheme.typography.labelMedium)
        Text(e.optString("tool") + if (e.has("class") && !e.isNull("class")) " (class ${e.opt("class")})" else "")
    }
    if (e.has("arguments") && !e.isNull("arguments")) {
        Text("Arguments", color = muted, style = MaterialTheme.typography.labelMedium)
        val args = e.opt("arguments")
        Text(if (args is JSONObject) args.toString(2) else args.toString(), fontFamily = FontFamily.Monospace)
    }
    val options = e.optJSONArray("options") ?: JSONArray()
    when {
        options.length() == 0 -> Text("It has no options to choose from: answer it on the computer, with byleave answer.", color = muted)
        !approvalsOn -> Text(
            "Approvals are not on for this phone: decide on the computer, or turn them on in Settings, \"Approve from this phone\".",
            color = muted,
        )
        else -> for (i in 0 until options.length()) {
            val option = options.getString(i)
            Button(onClick = { choose(option) }) { Text(option) }
        }
    }
}

/** What is about to be signed: the approval view's parts, each under its label; the expiry is in [Signing]. */
@Composable
private fun Statement(p: Prepared) {
    val muted = MaterialTheme.colorScheme.onSurfaceVariant
    p.parts.filter { it.key != EXPIRY }.forEach { part ->
        if (part.key != "operation") Text(part.label, color = muted, style = MaterialTheme.typography.labelMedium)
        Text(
            part.text.lines().joinToString("\n") { it.removePrefix("  ") },
            fontFamily = if (part.decides && part.key != "operation") FontFamily.Monospace else FontFamily.Default,
            style = if (part.key == "operation") MaterialTheme.typography.titleMedium else MaterialTheme.typography.bodySmall,
        )
    }
}

/** The approval view's key of the statement's expiry. */
private const val EXPIRY = "expiry"

/** The foot of the approval screen: the device the statement names, its expiry, and the button that signs. */
@Composable
private fun Signing(p: Prepared, enabled: Boolean, confirm: () -> Unit) {
    val muted = MaterialTheme.colorScheme.onSurfaceVariant
    Surface(tonalElevation = 3.dp) {
        Column(Modifier.fillMaxWidth().navigationBarsPadding().padding(horizontal = 24.dp, vertical = 12.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
            if (p.device.isNotEmpty()) Text("Device: ${p.device}", color = muted)
            p.parts.firstOrNull { it.key == EXPIRY }?.let { Text(it.text.trim(), color = muted) }
            Button(enabled = enabled, onClick = confirm, modifier = Modifier.fillMaxWidth()) { Text("Confirm with fingerprint or PIN") }
        }
    }
}
