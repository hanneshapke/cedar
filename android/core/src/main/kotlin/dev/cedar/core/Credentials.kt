package dev.cedar.core

import kotlinx.serialization.SerialName
import kotlinx.serialization.Serializable
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.put
import kotlinx.serialization.json.putJsonObject
import java.text.Normalizer

// The API keys, logins, cards and bank details the person keeps for Cedar to use
// (docs/credentials.md), as `/api/credentials` has them. Times are in milliseconds here.

/** Where and how a credential may be used. */
@Serializable
data class CredentialPolicy(
    val hosts: List<String> = emptyList(),
    /** `type`, `request`, `env`. */
    val uses: List<String> = emptyList(),
    /** `always`, `first` or `never`. */
    val approval: String = "first",
    /** `"basic"`, `{"header":{name,prefix}}` or `{"query":{name}}`. */
    val inject: JsonElement? = null,
)

/** A credential without its values: cedar lists only which fields hold one. */
@Serializable
data class Credential(
    val id: String,
    /** `mine`, or `server` for one every user's runs may use. */
    val scope: String = "mine",
    val kind: String,
    /** What Cedar calls it. */
    val name: String,
    val label: String = "",
    val about: Map<String, JsonElement> = emptyMap(),
    val fields: List<String> = emptyList(),
    val policy: CredentialPolicy = CredentialPolicy(),
    @SerialName("last_used_at") val lastUsedAt: Long? = null,
    @SerialName("expires_at") val expiresAt: Long? = null,
) {
    val title: String get() = label.ifBlank { name }
    val isServers: Boolean get() = scope == "server"
}

/** What a server says about one kind. */
@Serializable
data class CredentialKindInfo(
    val id: String,
    /** Only kept while encryption at rest is on. */
    @SerialName("needs_encryption") val needsEncryption: Boolean = false,
    val uses: List<String> = emptyList(),
    val approval: String = "first",
)

/** `GET /api/credentials`; `supported` is false on a cedar from before credentials. */
@Serializable
data class CredentialsList(
    val supported: Boolean = false,
    /** False while the server has no key to encrypt them with: nothing can be kept. */
    val available: Boolean = false,
    /** Encryption at rest is on, so every kind is kept and values can be read back. */
    val encrypted: Boolean = false,
    /** Why some kinds are refused, in the server's words (English), while encryption is off. */
    @SerialName("encryption_required") val encryptionRequired: String? = null,
    val kinds: List<CredentialKindInfo> = emptyList(),
    @SerialName("can_manage_server") val canManageServer: Boolean = false,
    val credentials: List<Credential> = emptyList(),
) {
    fun kind(id: String): CredentialKindInfo? = kinds.firstOrNull { it.id == id }

    /** Whether `kind` is refused until encryption is turned on. */
    fun locks(kind: String): Boolean = !encrypted && kind(kind)?.needsEncryption == true

    fun mayChange(credential: Credential): Boolean = !credential.isServers || canManageServer
}

/** One line of the activity log: a credential saved, changed, used, refused… */
@Serializable
data class CredentialEvent(
    val seq: Long,
    val at: Long,
    val credential: String = "",
    val event: String,
    val detail: JsonElement? = null,
) {
    /** The tool and the site, or why it was refused. */
    val summary: String
        get() {
            val where = listOfNotNull(detail["tool"].str, detail["host"].str).filter { it.isNotEmpty() }.joinToString(" → ")
            return if (event == "refused") detail["why"].str ?: where else where
        }
}

@Serializable
data class CredentialLog(
    val entries: List<CredentialEvent> = emptyList(),
    @SerialName("next_before") val nextBefore: Long? = null,
)

/** `POST /api/credentials/{id}/reveal`: the values, read back once. Never written anywhere. */
@Serializable
class RevealedCredential(val fields: Map<String, String> = emptyMap())

/** One secret a kind has. */
data class CredentialField(val name: String, val required: Boolean = false, val long: Boolean = false)

/** The kinds, in the order they are offered, and what each keeps: [about] is shown, [fields] are secret. */
enum class CredentialKind(val id: String, val about: List<String>, val fields: List<CredentialField>) {
    API_KEY("api_key", emptyList(), listOf(CredentialField("value", required = true))),
    LOGIN("login", listOf("username"), listOf(CredentialField("password", required = true), CredentialField("totp"))),
    CARD("card", listOf("holder"), listOf(CredentialField("number", required = true), CredentialField("expiry"), CredentialField("cvc"))),
    BANK("bank", listOf("holder", "bank"), listOf(CredentialField("iban"), CredentialField("account"), CredentialField("pin"))),
    NOTE("note", emptyList(), listOf(CredentialField("value", required = true, long = true)));

    companion object {
        fun of(id: String): CredentialKind? = entries.firstOrNull { it.id == id }
    }
}

/** What the form has typed in it: a new credential, or a change to [current]. */
data class CredentialDraft(
    val kind: CredentialKind,
    val current: Credential? = null,
    val label: String = "",
    val about: Map<String, String> = emptyMap(),
    /** The secrets typed. One left empty keeps what is saved. */
    val values: Map<String, String> = emptyMap(),
    val hosts: String = "",
    val uses: Set<String> = emptySet(),
    val approval: String = "first",
    val injectQuery: Boolean = false,
    val injectName: String = "Authorization",
    val injectPrefix: String = "Bearer ",
    val forServer: Boolean = false,
) {
    sealed interface Problem {
        data object NoLabel : Problem
        data class Missing(val field: String) : Problem
        data object NoValue : Problem
        data object NoHosts : Problem
    }

    /** HTTP Basic is set elsewhere (the API); the form leaves it as it is. */
    val keepsInject: Boolean get() = current?.policy?.inject.str == "basic"

    private val typed: Map<String, String>
        get() = kind.fields.mapNotNull { field ->
            val text = values[field.name].orEmpty()
            if (text.isBlank()) null else field.name to if (field.long) text else text.trim()
        }.toMap()

    private val hostList: List<String> get() = hosts.split(Regex("[\\s,]+")).filter { it.isNotEmpty() }

    /** What is wrong with it, or `null` when it can be sent. */
    fun problem(): Problem? {
        if (current == null) {
            if (nameFrom(label).isEmpty()) return Problem.NoLabel
            kind.fields.firstOrNull { it.required && it.name !in typed }?.let { return Problem.Missing(it.name) }
            if (typed.isEmpty()) return Problem.NoValue
        }
        if (uses.isNotEmpty() && hostList.isEmpty()) return Problem.NoHosts
        return null
    }

    /** The request's body without the secrets. */
    fun body(): JsonObject = buildJsonObject {
        put("label", label.trim())
        // What the form doesn't show (an import's address and notes) stays.
        val kept = current?.about.orEmpty().filterKeys { it !in kind.about }
        put("about", JsonObject(kept + kind.about.mapNotNull { key ->
            about[key]?.trim()?.takeIf { it.isNotEmpty() }?.let { key to JsonPrimitive(it) }
        }))
        putJsonObject("policy") {
            put("hosts", JsonArray(hostList.map(::JsonPrimitive)))
            // Likewise a use the form doesn't offer.
            val others = current?.policy?.uses.orEmpty().filter { it !in FORM_USES }
            put("uses", JsonArray((FORM_USES.filter { it in uses } + others).map(::JsonPrimitive)))
            put("approval", approval)
            val name = injectName.trim()
            if (kind == CredentialKind.API_KEY && !keepsInject && name.isNotEmpty()) {
                putJsonObject("inject") {
                    if (injectQuery) {
                        putJsonObject("query") { put("name", name) }
                    } else {
                        putJsonObject("header") {
                            put("name", name)
                            put("prefix", injectPrefix)
                        }
                    }
                }
            }
        }
        if (current == null) {
            put("kind", kind.id)
            put("name", nameFrom(label))
            if (forServer) put("scope", "server")
        }
    }

    /** The secrets, as they are sealed (or sent): `{name: value}`, empty when none was typed. */
    fun secrets(): JsonObject = JsonObject(typed.mapValues { JsonPrimitive(it.value) })

    /** Without the values: a data class prints its fields, and these must not reach a log. */
    override fun toString(): String = "CredentialDraft(${kind.id})"

    companion object {
        /** The uses the form offers. */
        val FORM_USES = listOf("type", "request")

        fun new(kind: CredentialKind, list: CredentialsList): CredentialDraft {
            val defaults = list.kind(kind.id)
            return CredentialDraft(kind, uses = defaults?.uses.orEmpty().filter { it in FORM_USES }.toSet(), approval = defaults?.approval ?: "first")
        }

        /** The form for `credential`, or `null` for a kind this app doesn't know. */
        fun edit(credential: Credential): CredentialDraft? {
            val kind = CredentialKind.of(credential.kind) ?: return null
            val inject = credential.policy.inject
            return CredentialDraft(
                kind,
                current = credential,
                label = credential.label,
                about = credential.about.mapValues { it.value.str.orEmpty() },
                hosts = credential.policy.hosts.joinToString(", "),
                uses = credential.policy.uses.filter { it in FORM_USES }.toSet(),
                approval = credential.policy.approval,
                injectQuery = inject["query"] != null,
                injectName = inject["header"]["name"].str ?: inject["query"]["name"].str ?: "Authorization",
                injectPrefix = if (inject == null) "Bearer " else inject["header"]["prefix"].str.orEmpty(),
            )
        }

        /** The name Cedar calls a credential by, from what the person called it. */
        fun nameFrom(label: String): String =
            Normalizer.normalize(label.lowercase(), Normalizer.Form.NFKD)
                .replace(Regex("[^a-z0-9]+"), "-").trim('-').take(48)
    }
}

/** What proves that the person may read a value back: as for unlocking Cedar. */
sealed interface CredentialProof {
    /** The password, or the recovery key. */
    class Password(val text: String) : CredentialProof
    class RecoveryKey(val text: String) : CredentialProof
    class Device(val id: String, val secret: String) : CredentialProof

    fun toJson(): JsonObject = buildJsonObject {
        when (this@CredentialProof) {
            is Password -> put("password", text)
            is RecoveryKey -> put("recovery_key", text)
            is Device -> {
                put("device_id", id)
                put("device_secret", secret)
            }
        }
    }

    companion object {
        /** Whether `text` has a recovery key's shape: 52 letters and digits of base32, however grouped. */
        fun looksLikeRecoveryKey(text: String): Boolean {
            val compact = text.filter { it in 'a'..'z' || it in 'A'..'Z' || it in '0'..'9' }
            return compact.length == 52 && compact.none { it in "0189" }
        }
    }
}
