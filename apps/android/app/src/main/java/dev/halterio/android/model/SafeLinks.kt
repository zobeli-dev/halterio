package dev.halterio.android.model

import java.net.URI

/**
 * Links a computer sends the phone, checked before the browser (or another
 * app) opens them (MB-6). A computer, or someone posing as one, could send
 * `halterio://pair?…` (back into pairing) or another app's scheme behind
 * "Open on GitHub".
 */
object SafeLinks {
    /** `url` when it is an https link with a host, else null. */
    fun https(url: String?): String? {
        val uri = parse(url) ?: return null
        return url.takeIf { uri.scheme.equals("https", ignoreCase = true) && !uri.host.isNullOrEmpty() && uri.userInfo == null }
    }

    /** A pull request's page: https on github.com only, as the hand-off already does. */
    fun pullRequest(url: String?): String? {
        val safe = https(url) ?: return null
        return safe.takeIf { parse(it)?.host.equals("github.com", ignoreCase = true) }
    }

    private fun parse(url: String?): URI? = url?.trim()?.takeIf { it.isNotEmpty() }?.let { runCatching { URI(it) }.getOrNull() }
}
