package net.byyourleave.app

/** Where the app is (#140). */
sealed interface Screen {
    /** Not paired: the pairing screen, with why when it came back here. */
    data class Unpaired(val notice: String? = null) : Screen

    /** Loading a pairing link; [refused] once the dashboard refused it. */
    data class Pairing(val link: String, val origin: String, val refused: Boolean = false) : Screen

    /** Paired with the dashboard at [origin]: its pages. */
    data class Paired(val origin: String, val session: String) : Screen
}

/** What happens to the app. */
sealed interface Happening {
    data class Link(val typed: String) : Happening
    data class Visited(val url: String) : Happening
    data class Refused(val status: Int) : Happening
    data object TryAgain : Happening
    data object Unauthorized : Happening
    data object Forget : Happening
}

object Flow {
    const val BAD_LINK = "That is not a pairing link. It starts with http:// and comes from the desktop's Add phone."
    const val UNPAIRED = "This phone is no longer paired. Pair it again from the desktop: Phones, then Add phone."

    /** The first screen: the stored pairing, or the pairing screen. */
    fun start(origin: String?, session: String?): Screen =
        if (origin != null && session != null) Screen.Paired(origin, session) else Screen.Unpaired()

    /** The screen after [h] happens on [s]. */
    fun next(s: Screen, h: Happening): Screen = when {
        h is Happening.Forget -> Screen.Unpaired()
        s is Screen.Unpaired && h is Happening.Link -> {
            val link = Links.pairing(h.typed)
            val origin = link?.let { Links.origin(it.toString()) }
            if (link == null || origin == null) Screen.Unpaired(BAD_LINK) else Screen.Pairing(link.toString(), origin)
        }
        // Only the dashboard the link named may hand the phone a session.
        s is Screen.Pairing && h is Happening.Visited -> {
            val session = Links.session(h.url)
            if (session != null && Links.sameOrigin(h.url, s.origin)) Screen.Paired(s.origin, session) else s
        }
        s is Screen.Pairing && h is Happening.Refused -> s.copy(refused = true)
        s is Screen.Pairing && h is Happening.TryAgain -> Screen.Unpaired()
        s is Screen.Paired && h is Happening.Unauthorized -> Screen.Unpaired(UNPAIRED)
        else -> s
    }
}
