package dev.cedar.core

import java.net.URI

/**
 * Where cedar-chat is and how to talk to it. The app keeps the access token encrypted with an
 * Android Keystore key, the rest in its preferences.
 */
data class ServerSettings(
    /** cedar-chat's address, as the browser reaches it. */
    val serverURL: String = "",
    /** Its `CHAT_ACCESS_TOKEN`; empty when the server runs without one. */
    val accessToken: String = "",
    /** The registry id of the model to use for new messages, or empty for the server's default. */
    val model: String = "",
    /** The reasoning level to ask for, or empty for the model's default. */
    val reasoning: String = "",
    /** Whether messages' runs plan (one of [PLAN_MODES]), or empty for the server's Settings. */
    val plan: String = "",
    /** Which plans a message's run waits on for the go-ahead (one of [PLAN_CONFIRM_MODES]), or empty for the server's Settings. */
    val planConfirm: String = "",
) {
    val isConfigured: Boolean get() = serverURL.isNotBlank()

    /** Whether `other` points at another server, or at it with another token. */
    fun sameServer(other: ServerSettings): Boolean =
        serverURL.trim() == other.serverURL.trim() && accessToken.trim() == other.accessToken.trim()

    /** Why the app can't use `serverURL`, or null; for the app to word in the user's language. */
    enum class UrlProblem { NOT_CONFIGURED, INVALID, NOT_HTTPS }

    /**
     * Why the app can't use `serverURL`, or null. Like the iOS app under App Transport Security, it
     * connects over HTTPS only (Android's default network security config allows no cleartext).
     */
    fun urlIssue(): UrlProblem? {
        val text = serverURL.trim()
        if (text.isEmpty()) return UrlProblem.NOT_CONFIGURED
        val uri = try {
            URI(text)
        } catch (_: Exception) {
            return UrlProblem.INVALID
        }
        return when {
            uri.scheme?.lowercase() == "http" -> UrlProblem.NOT_HTTPS
            uri.scheme?.lowercase() != "https" || uri.host.isNullOrEmpty() -> UrlProblem.INVALID
            else -> null
        }
    }

    /**
     * Whether the phone reaches this server through Tailscale, so the app should have the Tailscale
     * app installed: no usable address yet (the usual setup is `tailscale serve`), a loopback address
     * (the phone's own, never the server's), or a tailnet one ([isTailnetHost]).
     */
    val needsTailscale: Boolean
        get() {
            val host = try {
                URI(serverURL.trim()).host
            } catch (_: Exception) {
                null
            }?.lowercase()?.trimEnd('.')?.removeSurrounding("[", "]")
            return host.isNullOrEmpty() || host == "localhost" || host.startsWith("127.") || host == "::1" ||
                isTailnetHost(host)
        }

    /** [urlIssue] in English. */
    fun urlProblem(): String? = when (urlIssue()) {
        UrlProblem.NOT_CONFIGURED -> ChatException.NotConfigured.message
        UrlProblem.INVALID -> ChatException.InvalidURL.message
        UrlProblem.NOT_HTTPS -> HTTPS_ONLY
        null -> null
    }

    companion object {
        const val HTTPS_ONLY = "Cedar connects over HTTPS only. Use the chat's https:// address, such as the one " +
            "tailscale serve gives it: https://<machine>.<tailnet>.ts.net (no port)."

        /** The Tailscale app's package on Android (Play Store and F-Droid alike). */
        const val TAILSCALE_PACKAGE = "com.tailscale.ipn"

        /**
         * Whether `host` is on a tailnet: a MagicDNS name (`<machine>.<tailnet>.ts.net`), a Tailscale
         * IPv4 address (100.64.0.0/10) or a Tailscale IPv6 one (fd7a:115c:a1e0::/48).
         */
        fun isTailnetHost(host: String): Boolean {
            val h = host.lowercase().trimEnd('.').removeSurrounding("[", "]")
            if (h.endsWith(".ts.net")) return true
            if (h.startsWith("fd7a:115c:a1e0:")) return true
            val octets = h.split('.').map { it.toIntOrNull() ?: return false }
            return octets.size == 4 && octets.all { it in 0..255 } && octets[0] == 100 && octets[1] in 64..127
        }
    }
}

/**
 * The plan modes a message can ask for, with their labels: Cedar decides (`tool`, it proposes a
 * plan with `propose_plan` when a request needs one), for longer requests, always, or never.
 * The empty mode leaves it to the server's Settings.
 */
val PLAN_MODES: List<Pair<String, String>> = listOf(
    "" to "Server setting",
    "tool" to "When Cedar thinks it helps",
    "auto" to "For longer requests",
    "on" to "Always",
    "off" to "Never",
)

/**
 * Which plans Cedar waits on for the go-ahead: those that leave something to decide (`auto`), or
 * every one. The empty mode leaves it to the server's Settings.
 */
val PLAN_CONFIRM_MODES: List<Pair<String, String>> = listOf(
    "" to "Server setting",
    "auto" to "When there's something to decide",
    "always" to "For every plan",
)
