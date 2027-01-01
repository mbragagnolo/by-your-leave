package net.byyourleave.app

import android.accessibilityservice.AccessibilityServiceInfo
import android.graphics.Rect
import android.os.Build
import android.view.accessibility.AccessibilityNodeInfo
import net.byyourleave.app.Device.await

/**
 * What is on the phone's screen, as a person reads it, through the
 * instrumentation's UiAutomation: every window's texts (the app's native
 * screens, the WebView's pages, the notification shade), and taps on them
 * with the shell's `input tap`, as a finger does.
 */
object Ui {
    private val ui get() = Device.instrumentation.uiAutomation

    private fun roots(): List<AccessibilityNodeInfo> {
        val info = ui.serviceInfo
        if (info.flags and AccessibilityServiceInfo.FLAG_RETRIEVE_INTERACTIVE_WINDOWS == 0) {
            info.flags = info.flags or AccessibilityServiceInfo.FLAG_RETRIEVE_INTERACTIVE_WINDOWS
            ui.serviceInfo = info
        }
        // UiAutomation caches the nodes it read, and a WebView's page that
        // changes can leave them stale: read afresh each time.
        if (Build.VERSION.SDK_INT >= 34) ui.clearCache()
        val all = ui.windows.mapNotNull { it.root }
        return all.ifEmpty { listOfNotNull(ui.rootInActiveWindow) }
    }

    private fun nodes(root: AccessibilityNodeInfo): Sequence<AccessibilityNodeInfo> = sequence {
        yield(root)
        for (i in 0 until root.childCount) root.getChild(i)?.let { yieldAll(nodes(it)) }
    }

    private fun words(n: AccessibilityNodeInfo): List<String> =
        listOfNotNull(n.text?.toString(), n.contentDescription?.toString()).map { it.trim() }.filter { it.isNotEmpty() }

    /** Every text on screen in the windows of [pkg] (all windows when null). */
    fun texts(pkg: String? = null): List<String> =
        roots().filter { pkg == null || it.packageName?.toString() == pkg }
            .flatMap { root -> nodes(root).flatMap { words(it) }.toList() }

    /** The app's own screen's texts: its native screens and its WebView's pages. */
    fun appTexts(): List<String> = texts(Device.pkg)

    /** Every text on screen in windows that are not the app's: the system's prompts, the shade (#143). */
    fun otherTexts(): List<String> =
        roots().filter { it.packageName?.toString() != Device.pkg }
            .flatMap { root -> nodes(root).flatMap { words(it) }.toList() }

    /** Whether the app's screen shows [text], as a whole text. */
    fun appShows(text: String): Boolean = appTexts().any { it == text }

    private fun find(text: String, pkg: String?): AccessibilityNodeInfo? =
        roots().filter { pkg == null || it.packageName?.toString() == pkg }
            .firstNotNullOfOrNull { root -> nodes(root).firstOrNull { n -> words(n).any { it == text } && n.isVisibleToUser } }

    /** Tap the middle of the text [text] once it shows in [pkg]'s windows (any when null), up to [ms]. */
    fun tap(text: String, pkg: String? = null, ms: Long = 15_000) {
        var node: AccessibilityNodeInfo? = null
        await(ms, { "setup: \"$text\" never showed on screen; it shows ${texts(pkg)}" }) {
            node = find(text, pkg)
            node != null
        }
        val r = Rect()
        node!!.getBoundsInScreen(r)
        Device.shell("input tap ${r.centerX()} ${r.centerY()}")
    }
}
