package net.byyourleave.app

import android.Manifest
import android.annotation.SuppressLint
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.os.Build
import android.os.PowerManager
import android.provider.Settings
import android.graphics.Bitmap
import android.net.Uri
import android.os.Bundle
import android.webkit.WebResourceRequest
import android.webkit.WebResourceResponse
import android.webkit.WebStorage
import android.webkit.WebView
import android.webkit.WebViewClient
import androidx.activity.ComponentActivity
import androidx.activity.compose.BackHandler
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.compose.setContent
import androidx.activity.result.contract.ActivityResultContracts
import androidx.activity.enableEdgeToEdge
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawingPadding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Surface
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.TopAppBar
import androidx.compose.material3.TopAppBarDefaults
import androidx.compose.material3.lightColorScheme
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.unit.dp
import androidx.compose.ui.viewinterop.AndroidView
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LifecycleEventEffect
import androidx.webkit.WebViewCompat
import androidx.webkit.WebViewFeature
import com.journeyapps.barcodescanner.ScanContract
import com.journeyapps.barcodescanner.ScanOptions
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import org.json.JSONObject

/**
 * The phone app's one activity (D-123, #140): the pairing screen, the
 * dashboard's pages in a WebView, and settings. Its native screens are
 * named and coloured by the dashboard's design file.
 */
class MainActivity : ComponentActivity() {
    private lateinit var pairings: Pairings

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        enableEdgeToEdge()
        pairings = Pairings(this)
        // A "Needs you" notification opens "Waiting for you" (#143).
        val waiting = intent?.action == Notifier.OPEN_WAITING
        setContent { App(pairings, waiting) }
    }
}

@Composable
private fun App(pairings: Pairings, waiting: Boolean) {
    var screen by remember { mutableStateOf(Flow.start(pairings.origin, pairings.session)) }
    var design by remember { mutableStateOf(Designs.parse(pairings.design)) }
    var settings by remember { mutableStateOf(false) }
    // The deciding screens (#143), over the pages while open.
    var deciding by remember { mutableStateOf<Deciding?>(if (waiting) Deciding.Waiting() else null) }
    val context = LocalContext.current

    fun happen(h: Happening) {
        val before = screen
        val after = Flow.next(before, h)
        if (after is Screen.Paired && before !is Screen.Paired) pairings.pair(after.origin, after.session)
        if (after is Screen.Unpaired && before is Screen.Paired) {
            // No longer paired: the notifications stop with it (#141).
            ConnectionService.stop(context)
            NotifyState.of(context).clear().forEach { ReminderAlarms.cancel(context, it) }
            pairings.forget()
            // Its key is the device the computer revokes with the removal
            // (#142): a new pairing makes a new one.
            SigningKey(context).delete()
            WebStorage.getInstance().deleteAllData()
            settings = false
            deciding = null
        }
        screen = after
    }

    // The generic app takes the design of the dashboard it is paired with,
    // read again at each start (#140).
    val origin = (screen as? Screen.Paired)?.origin
    LaunchedEffect(origin) {
        // Paired, with "Notifications" on: the connection is kept (#141).
        if (origin != null && NotifySettings(context).notifications) ConnectionService.start(context)
        if (origin != null) {
            val text = withContext(Dispatchers.IO) { Dashboard.design(origin) }
            if (text != null) {
                pairings.design = text
                design = Designs.parse(text)
            }
        }
    }

    Themed(design) {
        when (val s = screen) {
            is Screen.Unpaired -> PairingScreen(design, s.notice) { happen(Happening.Link(it)) }
            is Screen.Pairing -> PairingPages(s, ::happen)
            is Screen.Paired -> {
                OfferOnReturn(s.origin, s.session)
                val d = deciding
                if (d != null) {
                    when (d) {
                        is Deciding.Waiting -> WaitingScreen(s.origin, s.session, d.notice, onBack = { deciding = null }) { deciding = it }
                        Deciding.Revoking -> RevokeScreen(s.origin, s.session, onBack = { deciding = Deciding.Waiting() }) { deciding = it }
                        is Deciding.Decide -> key(d) {
                            DecideScreen(s.origin, s.session, d.target) { notice -> deciding = Deciding.Waiting(notice) }
                        }
                    }
                } else if (settings) {
                    SettingsScreen(design, s.origin, s.session, onBack = { settings = false }, onForget = { happen(Happening.Forget) })
                } else {
                    PagedScreen(
                        design,
                        s,
                        pairings,
                        onSettings = { settings = true },
                        onWaiting = { id -> deciding = if (id == null) Deciding.Waiting() else Deciding.Decide(Target.Escalation(id)) },
                        happen = ::happen,
                    )
                    AskAfterPairing()
                }
            }
        }
    }
}

@Composable
private fun Themed(design: Design, content: @Composable () -> Unit) {
    val c = design.colors
    fun k(v: Long) = Color(v.toInt())
    val scheme = lightColorScheme(
        primary = k(c.accent),
        onPrimary = k(c.onAccent),
        background = k(c.background),
        onBackground = k(c.text),
        surface = k(c.background),
        onSurface = k(c.text),
        surfaceVariant = k(c.surface),
        onSurfaceVariant = k(c.muted),
        outline = k(c.muted),
        error = k(c.danger),
    )
    MaterialTheme(colorScheme = scheme) {
        Surface(modifier = Modifier.fillMaxSize(), color = scheme.background, content = content)
    }
}

@Composable
private fun PairingScreen(design: Design, notice: String?, onLink: (String) -> Unit) {
    var typed by remember { mutableStateOf("") }
    val scan = androidx.activity.compose.rememberLauncherForActivityResult(ScanContract()) { result ->
        result.contents?.let(onLink)
    }
    Column(
        modifier = Modifier.fillMaxSize().padding(24.dp),
        verticalArrangement = Arrangement.spacedBy(16.dp, Alignment.CenterVertically),
    ) {
        Text(design.name, style = MaterialTheme.typography.headlineMedium)
        Text("Pair with a computer", style = MaterialTheme.typography.titleMedium)
        Text(
            "On the computer's dashboard: Phones, then Add phone. Scan the code it shows, or type its link.",
            color = MaterialTheme.colorScheme.onSurfaceVariant,
        )
        if (notice != null) Text(notice, color = MaterialTheme.colorScheme.error)
        Button(
            onClick = {
                scan.launch(
                    ScanOptions()
                        .setDesiredBarcodeFormats(ScanOptions.QR_CODE)
                        .setPrompt("Scan the code on the computer's screen")
                        .setBeepEnabled(false)
                        .setOrientationLocked(false),
                )
            },
            modifier = Modifier.fillMaxWidth(),
        ) { Text("Scan") }
        OutlinedTextField(
            value = typed,
            onValueChange = { typed = it },
            label = { Text("Type the link") },
            singleLine = true,
            modifier = Modifier.fillMaxWidth(),
        )
        OutlinedButton(onClick = { onLink(typed) }, enabled = typed.isNotBlank(), modifier = Modifier.fillMaxWidth()) {
            Text("Pair")
        }
    }
}

/** The pairing link loading: the dashboard's redirect pairs, its refusal offers to try again. */
@Composable
private fun PairingPages(s: Screen.Pairing, happen: (Happening) -> Unit) {
    // The app draws edge to edge: kept clear of the system bars, which take
    // the taps over them.
    Column(Modifier.fillMaxSize().safeDrawingPadding()) {
        if (s.refused) {
            Row(
                Modifier.fillMaxWidth().padding(12.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.SpaceBetween,
            ) {
                Text("The computer refused this link.", color = MaterialTheme.colorScheme.error)
                Button(onClick = { happen(Happening.TryAgain) }) { Text("Try again") }
            }
        }
        Pages(url = s.link, origin = s.origin, session = null, happen = happen, modifier = Modifier.weight(1f))
    }
}

@OptIn(ExperimentalMaterial3Api::class)
/**
 * Each return of the paired app to the foreground, on whichever screen, a
 * key not yet enrolled is offered again: the network dashboard keeps offers
 * only until it restarts (#142).
 */
@Composable
private fun OfferOnReturn(origin: String, session: String) {
    val context = LocalContext.current
    var returns by remember { mutableStateOf(0) }
    LifecycleEventEffect(Lifecycle.Event.ON_RESUME) { returns++ }
    LaunchedEffect(returns) {
        if (returns > 0) withContext(Dispatchers.IO) { Dashboard.offerIfWaiting(SigningKey(context), origin, session) }
    }
}

@Composable
private fun PagedScreen(
    design: Design,
    s: Screen.Paired,
    pairings: Pairings,
    onSettings: () -> Unit,
    onWaiting: (String?) -> Unit,
    happen: (Happening) -> Unit,
) {
    // Each return to the app, the app's own request says whether the phone
    // is still paired (#140); the service may have found it removed (#141).
    var checks by remember { mutableStateOf(0) }
    val context = LocalContext.current
    LifecycleEventEffect(Lifecycle.Event.ON_RESUME) {
        if (pairings.session == null) {
            happen(Happening.Unauthorized)
        } else {
            checks++
            // A return to the app, the permission question's answer included,
            // has the service post its permanent notification again (#141).
            if (NotifySettings(context).notifications) ConnectionService.start(context)
        }
    }
    LaunchedEffect(checks) {
        val status = withContext(Dispatchers.IO) { Dashboard.me(s.origin, s.session) }
        if (status == 401) happen(Happening.Unauthorized)
    }
    Scaffold(
        topBar = {
            TopAppBar(
                title = { Text(design.name) },
                actions = {
                    TextButton(onClick = { onWaiting(null) }) { Text("Waiting") }
                    TextButton(onClick = onSettings) { Text("Settings") }
                },
                colors = TopAppBarDefaults.topAppBarColors(
                    containerColor = MaterialTheme.colorScheme.surfaceVariant,
                    titleContentColor = MaterialTheme.colorScheme.onSurface,
                ),
            )
        },
    ) { inner ->
        Box(Modifier.padding(inner).fillMaxSize()) {
            Pages(
                url = "${s.origin}/",
                origin = s.origin,
                session = s.session,
                happen = { h -> if (h is Happening.Visited) checks++ else happen(h) },
                modifier = Modifier.fillMaxSize(),
                openWaiting = { id -> onWaiting(id) },
            )
        }
    }
}

/** Whether the app may post notifications (asked at run time from Android 13). */
private fun notificationsAllowed(context: Context): Boolean =
    Build.VERSION.SDK_INT < Build.VERSION_CODES.TIRAMISU ||
        context.checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) == PackageManager.PERMISSION_GRANTED

/** Whether the app is exempt from battery optimisation, without which notifications can come late. */
private fun batteryExempt(context: Context): Boolean =
    context.getSystemService(PowerManager::class.java).isIgnoringBatteryOptimizations(context.packageName)

@SuppressLint("BatteryLife") // the app's purpose is the owner's own notifications, and it is not on Google Play
private fun askBattery(context: Context) {
    try {
        context.startActivity(
            Intent(Settings.ACTION_REQUEST_IGNORE_BATTERY_OPTIMIZATIONS, Uri.parse("package:${context.packageName}")),
        )
    } catch (_: android.content.ActivityNotFoundException) {
        context.startActivity(Intent(Settings.ACTION_IGNORE_BATTERY_OPTIMIZATION_SETTINGS))
    }
}

/**
 * After pairing, once each: permission to post notifications, then the
 * battery exemption, explained first (#141). Either may be declined;
 * Settings shows what is missing and asks again.
 */
@Composable
private fun AskAfterPairing() {
    val context = LocalContext.current
    val settings = remember { NotifySettings(context) }
    var explainBattery by remember { mutableStateOf(false) }
    val notifications = rememberLauncherForActivityResult(ActivityResultContracts.RequestPermission()) {
        if (!settings.askedBattery && !batteryExempt(context)) explainBattery = true
    }
    LaunchedEffect(Unit) {
        if (!settings.askedNotifications && !notificationsAllowed(context) && Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            settings.askedNotifications = true
            notifications.launch(Manifest.permission.POST_NOTIFICATIONS)
        } else if (!settings.askedBattery && !batteryExempt(context)) {
            explainBattery = true
        }
    }
    if (explainBattery) {
        AlertDialog(
            onDismissRequest = {
                settings.askedBattery = true
                explainBattery = false
            },
            title = { Text("Keep notifications on time") },
            text = {
                Text(
                    "The app keeps its own connection to the computer so that it can tell you when something " +
                        "needs you. Android may slow it down to save battery, and then notifications come late. " +
                        "Exempting the app from battery optimisation keeps them on time.",
                )
            },
            confirmButton = {
                TextButton(onClick = {
                    settings.askedBattery = true
                    explainBattery = false
                    askBattery(context)
                }) { Text("Exempt the app") }
            },
            dismissButton = {
                TextButton(onClick = {
                    settings.askedBattery = true
                    explainBattery = false
                }) { Text("Not now") }
            },
        )
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun SettingsScreen(design: Design, origin: String, session: String, onBack: () -> Unit, onForget: () -> Unit) {
    BackHandler(onBack = onBack)
    val context = LocalContext.current
    val settings = remember { NotifySettings(context) }
    var notifying by remember { mutableStateOf(settings.notifications) }
    var atBoot by remember { mutableStateOf(settings.startAtBoot) }
    var allowed by remember { mutableStateOf(notificationsAllowed(context)) }
    var exempt by remember { mutableStateOf(batteryExempt(context)) }
    LifecycleEventEffect(Lifecycle.Event.ON_RESUME) {
        allowed = notificationsAllowed(context)
        exempt = batteryExempt(context)
    }
    val askNotifications = rememberLauncherForActivityResult(ActivityResultContracts.RequestPermission()) { allowed = it }
    Scaffold(
        topBar = {
            TopAppBar(
                title = { Text("Settings") },
                navigationIcon = { TextButton(onClick = onBack) { Text("Back") } },
            )
        },
    ) { inner ->
        Column(
            Modifier.padding(inner).verticalScroll(rememberScrollState()).padding(24.dp),
            verticalArrangement = Arrangement.spacedBy(16.dp),
        ) {
            Text(design.name, style = MaterialTheme.typography.titleMedium)
            Text("Paired with", color = MaterialTheme.colorScheme.onSurfaceVariant)
            Text(origin)

            Setting("Notifications", "Tells you when something needs you, and when work finishes.", notifying) {
                notifying = it
                settings.notifications = it
                if (it) ConnectionService.start(context) else ConnectionService.stop(context)
            }
            Setting("Start at boot", "Keeps notifications on after the phone restarts.", atBoot) {
                atBoot = it
                settings.startAtBoot = it
            }
            if (!allowed) {
                Missing("Android does not let the app show notifications.") {
                    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
                        askNotifications.launch(Manifest.permission.POST_NOTIFICATIONS)
                    } else {
                        context.startActivity(Intent(Settings.ACTION_APP_NOTIFICATION_SETTINGS).putExtra(Settings.EXTRA_APP_PACKAGE, context.packageName))
                    }
                }
            }
            if (!exempt) {
                Missing("The app is not exempt from battery optimisation: notifications can come late.") { askBattery(context) }
            }

            ApproveFromThisPhone(origin, session)

            Text(
                "Forgetting removes the pairing from this phone only. The computer removes it under Phones.",
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
            OutlinedButton(onClick = onForget) { Text("Forget this computer", color = MaterialTheme.colorScheme.error) }
        }
    }
}

/**
 * "Approve from this phone" (#142): a key in Android's keystore, offered to
 * the dashboard, enrolled on the computer with `byleave` after the owner
 * compares its fingerprint on both screens. While it waits, the dashboard
 * is asked every few seconds whether it is enrolled.
 */
@Composable
private fun ApproveFromThisPhone(origin: String, session: String) {
    val context = LocalContext.current
    val key = remember { SigningKey(context) }
    var state by remember { mutableStateOf(key.state()) }
    var fingerprint by remember { mutableStateOf(key.publicKey()?.let(Fingerprint::of)) }
    var note by remember { mutableStateOf<String?>(null) }
    var making by remember { mutableStateOf(false) }
    var takesOver by remember { mutableStateOf(key.fingerprintTakesOver()) }
    LifecycleEventEffect(Lifecycle.Event.ON_RESUME) {
        state = key.state()
        takesOver = key.fingerprintTakesOver()
    }
    LaunchedEffect(state) {
        while (state == Approvals.State.WAITING || state == Approvals.State.ON) {
            withContext(Dispatchers.IO) { Dashboard.enrolled(origin, session) }?.let { key.enrolled = it }
            state = key.state()
            if (state != Approvals.State.WAITING) break
            kotlinx.coroutines.delay(ENROLLED_POLL_MS)
        }
    }
    LaunchedEffect(making) {
        if (!making) return@LaunchedEffect
        val made = withContext(Dispatchers.IO) {
            val der = key.create()
            Dashboard.offerKey(origin, session, der) to der
        }
        fingerprint = Fingerprint.of(made.second)
        note = if (made.first in 200..299) null else "The computer could not be reached: the key is offered again when the app next starts."
        state = key.state()
        takesOver = key.fingerprintTakesOver()
        making = false
    }
    Text("Approvals", style = MaterialTheme.typography.titleMedium)
    when (state) {
        Approvals.State.ON -> {
            Text("Approvals on")
            fingerprint?.let { Text("Your key: $it", color = MaterialTheme.colorScheme.onSurfaceVariant) }
        }
        Approvals.State.WAITING -> {
            fingerprint?.let { Text("Your key: $it") }
            Text("Waiting to be enrolled")
            Text(
                "On the computer: Phones, then \"Enrol…\" beside this phone. Check that the key it shows is the same as here.",
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
        }
        Approvals.State.OFF, Approvals.State.NONE -> {
            if (state == Approvals.State.OFF) {
                Text(
                    "Approvals are off: a fingerprint was added to this phone, so Android retired its key. Make a new one to approve from this phone again.",
                    color = MaterialTheme.colorScheme.error,
                )
            } else {
                Text(
                    "Approve escalations here, with your fingerprint or screen lock, once this phone's key is enrolled on the computer.",
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
            Button(enabled = !making, onClick = {
                if (key.lockSet()) {
                    note = null
                    making = true
                } else {
                    note = "A screen lock is needed first (a PIN, pattern or password, in Android's Security settings): the key is used only after you unlock."
                }
            }) { Text(if (making) "Making the key…" else "Approve from this phone") }
        }
    }
    if (takesOver) {
        Text(
            "A fingerprint is set up on this phone, but this key is unlocked with the screen lock. Make a new key so the fingerprint approves instead. On the computer, revoke the old key first (byleave device revoke), then \"Enrol…\" again.",
            color = MaterialTheme.colorScheme.onSurfaceVariant,
        )
        OutlinedButton(enabled = !making, onClick = { note = null; making = true }) { Text("Use the fingerprint instead") }
    }
    note?.let { Text(it, color = MaterialTheme.colorScheme.error) }
}

/** How often Settings asks the dashboard whether the key is enrolled, while it waits. */
private const val ENROLLED_POLL_MS = 5_000L

@Composable
private fun Setting(title: String, detail: String, on: Boolean, onChange: (Boolean) -> Unit) {
    Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
        Column(Modifier.weight(1f)) {
            Text(title)
            Text(detail, color = MaterialTheme.colorScheme.onSurfaceVariant, style = MaterialTheme.typography.bodySmall)
        }
        Switch(checked = on, onCheckedChange = onChange)
    }
}

@Composable
private fun Missing(what: String, ask: () -> Unit) {
    Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
        Text(what, color = MaterialTheme.colorScheme.error, modifier = Modifier.weight(1f))
        TextButton(onClick = ask) { Text("Ask again") }
    }
}

/**
 * The dashboard's pages. Only the dashboard's origin loads here; a link
 * elsewhere opens in the system browser. When paired, the pages find the
 * session under their localStorage key, `byleave-session`, before they load.
 */
@SuppressLint("SetJavaScriptEnabled")
@Composable
private fun Pages(
    url: String,
    origin: String,
    session: String?,
    happen: (Happening) -> Unit,
    modifier: Modifier,
    openWaiting: ((String) -> Unit)? = null,
) {
    AndroidView(
        modifier = modifier,
        factory = { context ->
            WebView(context).apply {
                settings.javaScriptEnabled = true
                settings.domStorageEnabled = true
                settings.allowFileAccess = false
                settings.allowContentAccess = false
                if (session != null && WebViewFeature.isFeatureSupported(WebViewFeature.DOCUMENT_START_SCRIPT)) {
                    val script = "localStorage.setItem('byleave-session', ${JSONObject.quote(session)});"
                    WebViewCompat.addDocumentStartJavaScript(this, script, setOf(origin))
                }
                if (session != null && openWaiting != null) Bridge.add(this, origin, openWaiting)
                webViewClient = object : WebViewClient() {
                    override fun shouldOverrideUrlLoading(view: WebView, request: WebResourceRequest): Boolean {
                        val target = request.url.toString()
                        if (Links.sameOrigin(target, origin)) return false
                        if (request.isForMainFrame) {
                            try {
                                context.startActivity(Intent(Intent.ACTION_VIEW, Uri.parse(target)))
                            } catch (_: android.content.ActivityNotFoundException) {
                                // No browser on this profile: the link is not followed.
                            }
                        }
                        return true
                    }

                    override fun onPageStarted(view: WebView, url: String, favicon: Bitmap?) {
                        happen(Happening.Visited(url))
                    }

                    override fun doUpdateVisitedHistory(view: WebView, url: String, isReload: Boolean) {
                        happen(Happening.Visited(url))
                    }

                    override fun onReceivedHttpError(
                        view: WebView,
                        request: WebResourceRequest,
                        response: WebResourceResponse,
                    ) {
                        if (!request.isForMainFrame) return
                        if (response.statusCode == 401) happen(Happening.Unauthorized)
                        if (response.statusCode >= 400) happen(Happening.Refused(response.statusCode))
                    }
                }
                loadUrl(url)
            }
        },
    )
}
