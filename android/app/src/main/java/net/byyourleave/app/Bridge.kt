package net.byyourleave.app

import android.webkit.WebView
import androidx.webkit.WebViewCompat
import androidx.webkit.WebViewFeature

/**
 * The pages' bridge (#143): `window.ByleaveApp.openWaiting(id)`, and
 * nothing else. It opens the app's own approval screen for the escalation
 * `id`, a UUID; it cannot prepare, sign or send. It is given only to the
 * dashboard's own origin, in the top frame: a frame of another origin, or
 * any page elsewhere, has no bridge.
 */
object Bridge {
    /** The channel the page's `ByleaveApp` posts on; the page sees only `ByleaveApp`'s one method. */
    private const val CHANNEL = "ByleaveAppChannel"

    private val SCRIPT = """
        (function () {
          if (window !== window.top) return;
          var channel = window.$CHANNEL;
          if (!channel) return;
          Object.defineProperty(window, 'ByleaveApp', {
            value: Object.freeze({ openWaiting: function (id) { channel.postMessage(String(id)); } }),
          });
        })();
    """.trimIndent()

    /** Whether this phone's WebView can give the bridge to one origin only; else the pages stay read-only. */
    fun supported(): Boolean =
        WebViewFeature.isFeatureSupported(WebViewFeature.WEB_MESSAGE_LISTENER) &&
            WebViewFeature.isFeatureSupported(WebViewFeature.DOCUMENT_START_SCRIPT)

    fun add(view: WebView, origin: String, openWaiting: (String) -> Unit) {
        if (!supported()) return
        WebViewCompat.addWebMessageListener(view, CHANNEL, setOf(origin)) { _, message, sourceOrigin, isMainFrame, _ ->
            val id = message.data ?: return@addWebMessageListener
            if (isMainFrame && Links.sameOrigin(sourceOrigin.toString(), origin) && Decisions.isEscalationId(id)) openWaiting(id)
        }
        WebViewCompat.addDocumentStartJavaScript(view, SCRIPT, setOf(origin))
    }
}
