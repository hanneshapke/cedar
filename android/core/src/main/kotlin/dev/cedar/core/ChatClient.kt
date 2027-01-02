package dev.cedar.core

import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.flow
import kotlinx.coroutines.flow.flowOn
import kotlinx.coroutines.job
import kotlinx.coroutines.suspendCancellableCoroutine
import kotlinx.coroutines.withContext
import kotlinx.serialization.KSerializer
import kotlinx.serialization.SerialName
import kotlinx.serialization.Serializable
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.put
import kotlinx.serialization.json.putJsonArray
import okhttp3.Call
import okhttp3.Callback
import okhttp3.HttpUrl
import okhttp3.HttpUrl.Companion.toHttpUrlOrNull
import okhttp3.MediaType.Companion.toMediaType
import okhttp3.OkHttpClient
import okhttp3.Request
import okhttp3.RequestBody.Companion.toRequestBody
import okhttp3.Response
import java.io.IOException
import java.net.UnknownServiceException
import java.util.concurrent.TimeUnit
import javax.net.ssl.SSLException
import kotlin.coroutines.resume
import kotlin.coroutines.resumeWithException

sealed class ChatException(message: String) : Exception(message) {
    data object NotConfigured : ChatException("Add your cedar-chat server in Settings.")

    data object InvalidURL : ChatException("The server URL is not valid.")

    /** A secret could not be sealed to the server's key, so it was not sent ([ChatClient.saveCredential]). */
    data object NotSealed : ChatException("The value could not be encrypted, so it was not sent.")

    /**
     * `detail` says what went wrong in English; a `hint`, when there is one, is advice the app words
     * itself in the user's language.
     */
    data class Unreachable(val detail: String, val hint: Hint? = null) : ChatException("Could not reach cedar-chat: $detail") {
        sealed interface Hint {
            /** The address is `http://` (refused as cleartext): use the HTTPS one. */
            data object HttpsOnly : Hint

            /** TLS failed on an explicit port, which likely serves plain HTTP; `error` is the TLS error. */
            data class PlainHttpPort(val port: Int, val error: String) : Hint
        }
    }

    data object Unauthorized : ChatException("cedar-chat wants an access token, or rejected this one. Check Settings.")

    data class Api(val status: Int, val code: String, val text: String) : ChatException(text)
    data class BadResponse(val detail: String) : ChatException("Unexpected response from cedar-chat: $detail")

    val httpStatus: Int? get() = (this as? Api)?.status

    /** The server is locked (`423`): show the lock screen. */
    val isLocked: Boolean get() = this is Api && status == 423

    /** The password, recovery key or device secret was wrong. */
    val isWrongCredential: Boolean get() = this is Api && code == "wrong_credential"
}

/**
 * A client for cedar-chat's HTTP API (`/api`), as iOS/Cedar/Networking/ChatClient.swift has it. The
 * browser's page talks to the same routes; the cedar key itself stays on the server.
 */
class ChatClient(val baseURL: HttpUrl, val accessToken: String, private val http: OkHttpClient = defaultHttp) {

    /** Where the web UI shows a conversation, for the "open on the web" links. */
    fun webURL(conversationId: String): String = "${baseURL.toString().trimEnd('/')}/#/c/$conversationId"

    // Server

    suspend fun config(): ServerConfig = decode(request("api/config"), ServerConfig.serializer())

    suspend fun models(): List<ModelInfo> = modelList().models

    /** The models, and whether people choose among them (see [ModelList]). */
    suspend fun modelList(): ModelList = decode(request("api/models"), ModelList.serializer())

    // Memory

    /** What cedar remembers about the user, as `filter` says. A server without the route reads as not supported. */
    suspend fun memory(filter: MemoryFilter = MemoryFilter.ABOUT): MemoryList = try {
        val query = buildMap<String, String> {
            filter.kind?.let { put("kind", it) }
            if (filter.archived) put("archived", "true")
        }
        decode(request("api/memory", query = query), MemoryList.serializer())
    } catch (e: ChatException.Api) {
        if (e.status == 404) MemoryList(supported = false) else throw e
    }

    /**
     * Memory as a network, with the archive when asked. A chat server without the route reads as
     * not supported, as one whose cedar is from before the graph says itself.
     */
    suspend fun memoryGraph(archived: Boolean = false): MemoryGraph = try {
        decode(request("api/memory/graph", query = if (archived) mapOf("archived" to "true") else emptyMap()), MemoryGraph.serializer())
    } catch (e: ChatException.Api) {
        if (e.status == 404) MemoryGraph(supported = false) else throw e
    }

    /** How many active memories there are, of every kind; `null` on a cedar from before memory. */
    suspend fun memoryCount(): Int? = try {
        val list = decode(request("api/memory", query = mapOf("kind" to MemoryFilter.ALL_KINDS)), MemoryList.serializer())
        if (list.supported) list.items.size else null
    } catch (e: ChatException.Api) {
        if (e.status == 404) null else throw e
    }

    /** Pins, unpins, archives or restores one memory; cedar answers with the item. */
    suspend fun updateMemory(id: String, pinned: Boolean? = null, archived: Boolean? = null): MemoryItem =
        decode(
            request("api/memory/$id", "PATCH", buildJsonObject {
                pinned?.let { put("pinned", it) }
                archived?.let { put("archived", it) }
            }),
            MemoryItem.serializer(),
        )

    /** Writes the profile by hand (an empty text clears it); it then stays as written. */
    suspend fun setMemoryProfile(text: String): MemoryProfile? =
        decode(request("api/memory/profile", "PUT", buildJsonObject { put("text", text) }), MemoryProfileResponse.serializer()).profile

    /** Forgets one memory; it applies from the next message on, in every conversation. */
    suspend fun deleteMemory(id: String) {
        send(request("api/memory/$id", "DELETE"))
    }

    /** Forgets everything cedar remembers about the user. */
    suspend fun deleteAllMemory() {
        send(request("api/memory", "DELETE"))
    }

    /**
     * Everything cedar remembers, as a file encrypted to `passphrase` (age, armored): the only
     * form an export has. Deriving the key takes cedar about a second, on purpose.
     */
    suspend fun exportMemory(passphrase: String): ByteArray =
        send(request("api/memory/export", "POST", buildJsonObject { put("passphrase", passphrase) }), slowHttp)

    /** Brings an encrypted export back; a wrong passphrase is an API error with status 400. */
    suspend fun importMemory(encrypted: String, passphrase: String): MemoryImported =
        decode(
            request("api/memory/import", "POST", buildJsonObject {
                put("encrypted", encrypted)
                put("passphrase", passphrase)
            }),
            MemoryImported.serializer(),
            slowHttp,
        )

    // Credentials

    /** The credentials the person may use, without values. A server without the route reads as not supported. */
    suspend fun credentials(): CredentialsList = try {
        decode(request("api/credentials"), CredentialsList.serializer())
    } catch (e: ChatException.Api) {
        if (e.status == 404) CredentialsList(supported = false) else throw e
    }

    /**
     * Saves a new credential, or a change to one. On a phone that can seal, the secrets are sealed
     * to the server's key first; if that fails nothing is sent, rather than sent unsealed.
     */
    suspend fun saveCredential(draft: CredentialDraft) {
        val secrets = draft.secrets()
        val carried = withContext(Dispatchers.Default) {
            when {
                secrets.isEmpty() -> emptyMap()
                Sealing.available() -> {
                    val key = decode(request("api/credentials/sealing-key"), SealingKey.serializer())
                    val sealed = try {
                        Sealing.seal(key, JsonObject(mapOf("fields" to secrets)))
                    } catch (_: Exception) {
                        throw ChatException.NotSealed
                    }
                    mapOf("sealed" to sealed)
                }
                else -> mapOf("fields" to secrets)
            }
        }
        val body = JsonObject(draft.body() + carried)
        val current = draft.current
        if (current == null) send(request("api/credentials", "POST", body)) else send(request("api/credentials/${current.id}", "PATCH", body))
    }

    /** Deletes one: its values are gone, and Cedar can no longer use it. */
    suspend fun deleteCredential(id: String) {
        send(request("api/credentials/$id", "DELETE"))
    }

    /** Takes back every "always allow" given for one, so Cedar asks again. */
    suspend fun forgetCredentialGrants(id: String) {
        send(request("api/credentials/$id/grants", "DELETE"))
    }

    /** Reads one's values back, for what unlocks Cedar. Only while encryption at rest is on. */
    suspend fun revealCredential(id: String, proof: CredentialProof): RevealedCredential =
        decode(request("api/credentials/$id/reveal", "POST", proof.toJson()), RevealedCredential.serializer())

    /** What was saved, changed, used and refused, newest first; `server` for the server's own. */
    suspend fun credentialLog(server: Boolean = false, before: Long? = null): CredentialLog {
        val query = buildMap {
            put("scope", if (server) "server" else "mine")
            before?.let { put("before", it.toString()) }
        }
        return decode(request("api/credentials/log", query = query), CredentialLog.serializer())
    }

    // Records

    /** The sets cedar keeps for the user. A server without the route reads as not supported. */
    suspend fun records(): RecordsList = try {
        decode(request("api/records"), RecordsList.serializer())
    } catch (e: ChatException.Api) {
        if (e.status == 404) RecordsList(supported = false) else throw e
    }

    /** One set with all its rows. */
    suspend fun recordSet(name: String): RecordSetDetail = decode(request("api/records/$name"), RecordSetDetail.serializer())

    /** Deletes one set; it applies from the next message on, in every conversation. */
    suspend fun deleteRecordSet(name: String) {
        send(request("api/records/$name", "DELETE"))
    }

    /** Deletes every set cedar keeps for the user. */
    suspend fun deleteAllRecords() {
        send(request("api/records", "DELETE"))
    }

    // External requests

    /** What was sent to outside APIs for the user, newest first; `before` is the page before's `nextBefore`. */
    suspend fun egress(before: Long? = null, limit: Int = 50): EgressList {
        val query = buildMap {
            put("limit", limit.toString())
            if (before != null) put("before", before.toString())
        }
        return decode(request("api/egress", query = query), EgressList.serializer())
    }

    /** Forgets the list; tools that were switched off stay off. */
    suspend fun clearEgress() {
        send(request("api/egress", "DELETE"))
    }

    /** Switches a tool off, or back on, for the user's conversations and agents. */
    suspend fun setToolOff(name: String, off: Boolean) {
        send(request("api/tools/$name/off", "PUT", JsonObject(mapOf("off" to JsonPrimitive(off)))))
    }

    /** Checks that the server is up and takes the token (or needs none). */
    suspend fun verify() {
        val config = config()
        if (config.authRequired && accessToken.isEmpty()) throw ChatException.Unauthorized
        conversations()
    }

    // Conversations

    suspend fun conversations(): List<Conversation> =
        decode(request("api/conversations"), ConversationList.serializer()).conversations

    suspend fun conversation(id: String): ConversationDetail =
        decode(request("api/conversations/$id"), ConversationDetail.serializer())

    /**
     * `private` makes it a private chat: in no list, not remembered, and deleted when it is left.
     * The field is sent only then, so a server from before private chats refuses it rather than
     * keep the conversation.
     */
    suspend fun createConversation(title: String? = null, private: Boolean = false): Conversation {
        val body = buildJsonObject {
            if (title != null) put("title", title)
            if (private) put("private", true)
        }
        return decode(request("api/conversations", "POST", body), Conversation.serializer())
    }

    suspend fun rename(conversationId: String, title: String): Conversation =
        decode(request("api/conversations/$conversationId", "PATCH", buildJsonObject { put("title", title) }), Conversation.serializer())

    /** Deletes the conversation and its cedar runs. 409 while a response is running, except for a private chat, whose response is stopped. */
    suspend fun delete(conversationId: String) {
        send(request("api/conversations/$conversationId", "DELETE"))
    }

    /** The conversation has been looked at: its finished responses leave the inbox. */
    suspend fun markSeen(conversationId: String): Conversation =
        decode(request("api/conversations/$conversationId/seen", "POST", JsonObject(emptyMap())), Conversation.serializer())

    /** Starred conversations, most recently starred first: chats and agents' runs alike. */
    suspend fun starred(): List<Conversation> = decode(request("api/starred"), ConversationList.serializer()).conversations

    /**
     * The conversations with every word of `query` in their title or messages, most recently active
     * first: chats and scheduled runs alike, each with the passage that matched.
     */
    suspend fun search(query: String): List<Conversation> =
        decode(request("api/conversations/search", query = mapOf("q" to query)), ConversationList.serializer()).conversations

    /** Stars or unstars the conversation, for every device. Both are idempotent. */
    suspend fun setStarred(conversationId: String, starred: Boolean): Conversation =
        decode(request("api/conversations/$conversationId/star", if (starred) "PUT" else "DELETE"), Conversation.serializer())

    // Contributing a conversation

    /** The conversation as it would be contributed; `reasoning` and `fetched` include what is left out by default. */
    suspend fun contributionPreview(conversationId: String, reasoning: Boolean = false, fetched: Boolean = false): ContributionPreview {
        val query = buildMap<String, String> {
            if (reasoning) put("reasoning", "true")
            if (fetched) put("fetched", "true")
        }
        return decode(request("api/conversations/$conversationId/contribution", query = query), ContributionPreview.serializer())
    }

    /** Send the bundle as shown (`bundle`, outcome inside); answers the receipt. */
    suspend fun sendContribution(conversationId: String, bundle: JsonObject): Contribution {
        val body = buildJsonObject {
            put("bundle", bundle)
            bundle["outcome"]?.let { put("outcome", it) }
        }
        return decode(request("api/conversations/$conversationId/contribution", "POST", body), Contribution.serializer())
    }

    /** The person's thumb on a response: 1, -1 or null. */
    suspend fun rateTurn(turnId: String, rating: Int?): Turn =
        decode(request("api/turns/$turnId/rating", "PUT", buildJsonObject { put("rating", rating) }), Turn.serializer())

    suspend fun contributions(): List<Contribution> = decode(request("api/contributions"), ContributionList.serializer()).contributions

    /** Ask the corpus what became of each contribution; answers the list with statuses. */
    suspend fun refreshContributions(): List<Contribution> =
        decode(request("api/contributions/refresh", "POST"), ContributionList.serializer()).contributions

    suspend fun withdrawContribution(id: String): Contribution =
        decode(request("api/contributions/$id", "DELETE"), Contribution.serializer())

    suspend fun contributionSettings(): ContributionSettings =
        decode(request("api/settings/contributions"), ContributionSettings.serializer())

    /** Any of `license`, `pseudonym` ("new" makes one, "" drops it), `include_reasoning`, `include_fetched`, `enabled`. */
    suspend fun updateContributionSettings(patch: JsonObject): ContributionSettings =
        decode(request("api/settings/contributions", "PUT", patch), ContributionSettings.serializer())

    // Agents

    /** The agents, enabled first, and the limits the server sets for them. */
    suspend fun agents(): AgentList = decode(request("api/agents"), AgentList.serializer())

    /** One agent and its runs, newest first. */
    suspend fun agent(id: String): AgentDetail = decode(request("api/agents/$id"), AgentDetail.serializer())

    /** Makes an agent. A webhook agent's answer carries its secret, this once. 409 at the most agents the server keeps. */
    suspend fun createAgent(body: AgentBody): Agent = decode(request("api/agents", "POST", body.toJson()), Agent.serializer())

    /**
     * Changes what `body` names. A trigger replaces the whole trigger (what it had seen is
     * forgotten); `enabled` pauses or resumes, and resuming skips what was missed while paused.
     */
    suspend fun updateAgent(id: String, body: AgentBody): Agent =
        decode(request("api/agents/$id", "PATCH", body.toJson()), Agent.serializer())

    /** Deletes the agent and its runs. 409 while one of them is still going. */
    suspend fun deleteAgent(id: String) {
        send(request("api/agents/$id", "DELETE"))
    }

    /** Starts a run now, whatever the trigger says. 409 while the latest is going. */
    suspend fun runAgent(id: String): AgentRun =
        decode(request("api/agents/$id/run", "POST", JsonObject(emptyMap())), AgentRun.serializer())

    /**
     * Asks for a run because the user's device says so (something was shared, an automation ran),
     * with what it brings along. It works for any agent that is switched on (409 while paused);
     * the answer says whether a run started or why it is held. 413 for more than the server hands a run.
     */
    suspend fun triggerAgent(id: String, source: String? = null, text: String? = null, title: String? = null, url: String? = null): DeviceStart =
        decode(request("api/agents/$id/trigger", "POST", DeviceRequest(source, text, title, url).toJson()), DeviceStart.serializer())

    /** A new secret for a webhook agent, in the answer's `hook.secret` this once; the old one stops working. */
    suspend fun rotateHook(id: String): Agent =
        decode(request("api/agents/$id/hook/rotate", "POST", JsonObject(emptyMap())), Agent.serializer())

    /** Tries a watching trigger out (a condition, records, mail, the calendar, a folder): one check, with nothing kept. It can take a while. */
    suspend fun testTrigger(trigger: Trigger): TriggerTest =
        decode(request("api/agents/test", "POST", buildJsonObject { put("trigger", trigger.toJson()) }), TriggerTest.serializer(), slowHttp)

    /** The latest runs of every agent, newest first. `before` is the last page's `nextBefore`. */
    suspend fun activity(before: String? = null, limit: Int? = null): ActivityPage {
        val query = buildMap<String, String> {
            before?.let { put("before", it) }
            limit?.let { put("limit", it.toString()) }
        }
        return decode(request("api/agents/activity", query = query), ActivityPage.serializer())
    }

    /** Cedar's tools by group: which ones a condition can watch, and what an agent's runs may use. */
    suspend fun tools(): ToolCatalog = decode(request("api/tools"), ToolCatalog.serializer())

    /** The skills on the cedar server, for the message box's slash commands; none on a server from before skills. */
    suspend fun skills(): SkillCatalog = try {
        decode(request("api/skills"), SkillCatalog.serializer())
    } catch (e: ChatException.Api) {
        if (e.status == 404) SkillCatalog.EMPTY else throw e
    }

    /** The notification methods that are set up, and the default one. */
    suspend fun notifications(): NotificationStatus = decode(request("api/notifications"), NotificationStatus.serializer())

    /**
     * Has the model turn a finished conversation into one prompt, to make an agent of it. It takes
     * as long as a short reply. 404 while the conversation has no finished response.
     */
    suspend fun compact(conversationId: String): Compacted =
        decode(request("api/conversations/$conversationId/compact", "POST", JsonObject(emptyMap())), Compacted.serializer(), slowHttp)

    // Messages and turns

    @Serializable
    data class SendMessage(
        val content: String,
        val model: String? = null,
        val reasoning: String? = null,
        /** PDFs and Office documents for any model; images for one registered as accepting them. */
        val attachments: List<Upload>? = null,
        /** `off`, `on`, `auto` or `tool`; absent leaves it to the server's Settings. */
        val plan: String? = null,
        /**
         * `auto` or `always`: which plans wait for the go-ahead. Absent leaves it to the server's
         * Settings (and an older server refuses the field).
         */
        @SerialName("plan_confirm") val planConfirm: String? = null,
        /** The user's locale as a BCP 47 tag (`de-CH`), so the agent answers in it ([AppLocales.effective]). */
        val locale: String? = null,
        /** The device's time zone (`America/Los_Angeles`), so "today" and "tomorrow" are the user's. */
        val timezone: String? = null,
        /** Skills the message invokes with slash commands (`/csv-report`); absent keeps the conversation's. */
        val skills: List<String>? = null,
    ) {
        @Serializable
        data class Upload(
            val name: String,
            @SerialName("media_type") val mediaType: String,
            /** The file's bytes, base64. */
            val data: String,
        )
    }

    /** Starts a response. 409 if one is still running in the conversation. */
    suspend fun send(conversationId: String, message: SendMessage): Turn {
        val body = CedarJson.encodeToJsonElement(SendMessage.serializer(), message)
        return decode(request("api/conversations/$conversationId/messages", "POST", body), Turn.serializer())
    }

    suspend fun cancel(turnId: String) {
        send(request("api/turns/$turnId/cancel", "POST", JsonObject(emptyMap())))
    }

    /** Agrees to a run's plan, as proposed or edited. */
    suspend fun answerPlan(turnId: String, steps: List<PlanStep>) {
        val body = buildJsonObject {
            putJsonArray("steps") { steps.forEach { add(buildJsonObject { put("id", it.id); put("title", it.title) }) } }
        }
        send(request("api/turns/$turnId/plan", "POST", body))
    }

    /** `allow`, `allow_always` or `deny`. */
    suspend fun decideApproval(turnId: String, approvalId: String, decision: String) {
        send(request("api/turns/$turnId/approvals/$approvalId", "POST", buildJsonObject { put("decision", decision) }))
    }

    /**
     * Decides about a follow-up a turn suggested (`callId` is its `suggest_follow_up` tool call):
     * accepting makes a one-off agent, dismissing only records it. The first decision stands, so
     * the answer may be an earlier one. 400 when the time has passed, 409 at the most agents.
     */
    suspend fun decideFollowup(turnId: String, callId: String, choice: FollowupChoice): FollowupDecision =
        decode(request("api/turns/$turnId/followups/$callId", "PUT", choice.toJson()), FollowupDecision.serializer())

    /**
     * Decides about something a turn reported it could not do (`callId` is its `report_limitation`
     * tool call): sending keeps the report on the server as feedback, dismissing only records
     * that it was seen. The first decision stands, so the answer may be an earlier one.
     */
    suspend fun decideLimitation(turnId: String, callId: String, choice: FeedbackChoice): FeedbackDecision =
        decode(request("api/turns/$turnId/limitations/$callId", "PUT", choice.toJson()), FeedbackDecision.serializer())

    // The outbox

    /** What waits for the person's approval, newest first. */
    suspend fun outbox(): List<OutboxItem> = decode(request("api/outbox"), Outbox.serializer()).items

    /** One held call, whatever became of it. 404 once its run is deleted. */
    suspend fun outboxItem(id: String): OutboxItem = decode(request("api/outbox/$id"), OutboxItem.serializer())

    /**
     * Approves a held call, which makes it now, exactly as it was written and with no model
     * involved, or discards it. The answer is the call as it is afterwards: `sent`, `failed`
     * (the service refused; it can be approved again) or `discarded`. 409 once it was decided.
     * The server waits for the call itself, so this can take as long as a tool does.
     */
    suspend fun decideOutbox(id: String, approve: Boolean): OutboxItem =
        decode(request("api/outbox/$id", "POST", buildJsonObject { put("decision", if (approve) "approve" else "discard") }), OutboxItem.serializer())

    // Today

    /**
     * One day as a river (`GET /api/timeline`): what Cedar did, is doing or waits on the person
     * for, and will do. `day` is `YYYY-MM-DD` in `timezone` (the device's IANA zone); without it,
     * today. 404 on a server from before Today.
     */
    suspend fun timeline(day: String? = null, timezone: String? = null): Timeline {
        val query = buildMap<String, String> {
            day?.let { put("day", it) }
            timezone?.let { put("timezone", it) }
        }
        return decode(request("api/timeline", query = query), Timeline.serializer())
    }

    /** What one ask came to (`GET /api/turns/{id}/outcome`): the answer and what it left behind. */
    suspend fun outcome(turnId: String): Outcome = decode(request("api/turns/$turnId/outcome"), Outcome.serializer())

    /**
     * Asks with a When (`POST /api/asks`). Now starts a new conversation with the sentence as its
     * first message, and the answer has the conversation and the turn; any other When makes an
     * agent of it, and the answer has the agent. 400 when the trigger doesn't fit the When.
     */
    suspend fun ask(body: AskBody): AskResult = decode(request("api/asks", "POST", body.toJson()), AskResult.serializer())

    /**
     * Has the server read the When out of a sentence (`POST /api/asks/draft`): one model call that
     * makes nothing. A sentence it can't place comes back as now.
     */
    suspend fun readWhen(content: String, timezone: String? = null): AskReading {
        val body = buildJsonObject {
            put("content", content)
            timezone?.let { put("timezone", it) }
        }
        return decode(request("api/asks/draft", "POST", body), AskReading.serializer())
    }

    /** Everything that has every word of `query` (`GET /api/search`): conversations, agents, memories, record sets. */
    suspend fun searchEverything(query: String): Found = decode(request("api/search", query = mapOf("q" to query)), Found.serializer())

    /**
     * Streams a turn's events after `after`: a replay of the stored log, then live events. The flow
     * completes after the terminal event, or when the server closes the connection.
     */
    fun turnEvents(turnId: String, after: Int = 0): Flow<RunEvent> =
        stream(request("api/turns/$turnId/events", query = mapOf("after" to after.toString())), RunEvent.serializer()) { it.isTerminal }

    // Encryption at rest and the lock

    /** Whether the server is encrypted and locked, and whether this user may change it. */
    suspend fun vault(): VaultStatus = decode(request("api/vault"), VaultStatus.serializer())

    /**
     * Unlocks with the password. On a locked server it answers `202` and the servers start, which
     * takes a moment: wait for `config().locked` to be false. On an unlocked one it only checks it.
     */
    suspend fun unlock(password: String) {
        send(request("api/unlock", "POST", buildJsonObject { put("password", password) }))
    }

    /** Unlocks with an enrolled device's secret (see [enrollDevice]). */
    suspend fun unlock(deviceId: String, deviceSecret: String) {
        send(request("api/unlock", "POST", buildJsonObject {
            put("device_id", deviceId)
            put("device_secret", deviceSecret)
        }))
    }

    /** Enrolls this phone to unlock with a secret of its own, given the password. */
    suspend fun enrollDevice(name: String, password: String): DeviceEnrollment =
        decode(request("api/vault/devices", "POST", buildJsonObject {
            put("name", name)
            put("password", password)
        }), DeviceEnrollment.serializer())

    /** Removes this phone's enrollment, proven with its own secret. */
    suspend fun removeDevice(deviceId: String, deviceSecret: String) {
        send(request("api/vault/devices/$deviceId", "DELETE", buildJsonObject { put("device_secret", deviceSecret) }))
    }

    /** Locks the server now (the owner only). The servers restart locked. */
    suspend fun lock() {
        send(request("api/lock", "POST", buildJsonObject {}))
    }

    /** Turns encryption on with a password (the owner only). The servers restart locked. */
    suspend fun turnOnEncryption(password: String): EncryptionTurnedOn =
        decode(request("api/vault", "POST", buildJsonObject { put("password", password) }), EncryptionTurnedOn.serializer())

    // Settings

    /**
     * Sets the server's language (`PUT /api/settings/locale`), which agents' runs and notifications
     * follow; `null` clears it, for an app that follows the device.
     */
    suspend fun setLocale(locale: String?) {
        send(request("api/settings/locale", "PUT", buildJsonObject { put("locale", locale) }))
    }

    // Inbox and notices

    suspend fun inbox(): Inbox = decode(request("api/inbox"), Inbox.serializer())

    /**
     * The server's live notices: a `turn.finished` for every response that ends, with no replay. Read
     * the inbox when connecting. Stays open until cancelled or the connection drops.
     */
    fun notices(): Flow<Notice> = stream(request("api/events"), Notice.serializer()) { false }

    // Files

    suspend fun files(conversationId: String): WorkspaceFiles =
        decode(request("api/conversations/$conversationId/files"), WorkspaceFiles.serializer())

    /** An authorized request for a workspace file, for image loading and sharing. */
    fun fileRequest(conversationId: String, path: String): Request = request("api/conversations/$conversationId/files/$path")

    /** The bytes of a workspace file. */
    suspend fun file(conversationId: String, path: String): ByteArray = send(fileRequest(conversationId, path))

    // Push

    /**
     * Tells the server where to reach this phone: `fcm` with the FCM registration token, or
     * `unifiedpush` with the distributor's https endpoint.
     */
    suspend fun registerAndroidDevice(transport: String, token: String, name: String?): AndroidDevice? {
        val body = buildJsonObject {
            put("transport", transport)
            put("token", token)
            if (!name.isNullOrEmpty()) put("name", name)
        }
        return decode(request("api/notifications/android/devices", "POST", body), AndroidDeviceResponse.serializer()).device
    }

    suspend fun unregisterAndroidDevice(token: String) {
        send(request("api/notifications/android/devices", "DELETE", buildJsonObject { put("token", token) }))
    }

    /** Sends a test message through the notification method the server is set to (`POST /api/notifications/test`). */
    suspend fun testNotification(method: String) {
        send(request("api/notifications/test", "POST", buildJsonObject { put("method", method) }))
    }

    // Plumbing

    internal fun request(path: String, method: String = "GET", json: kotlinx.serialization.json.JsonElement? = null, query: Map<String, String> = emptyMap()): Request {
        val url = baseURL.newBuilder().apply {
            // Each segment is a path component, so it is percent-encoded.
            path.split("/").filter { it.isNotEmpty() }.forEach { addPathSegment(it) }
            query.forEach { (k, v) -> addQueryParameter(k, v) }
        }.build()
        val body = json?.toString()?.toRequestBody(JSON)
        return Request.Builder().url(url).apply {
            if (accessToken.isNotEmpty()) header("Authorization", "Bearer $accessToken")
            method(method, body ?: if (method == "GET") null else ByteArray(0).toRequestBody(null))
        }.build()
    }

    private suspend fun send(request: Request, http: OkHttpClient = this.http): ByteArray {
        val response = transport { http.newCall(request).await() }
        response.use {
            val body = it.body?.bytes() ?: ByteArray(0)
            if (!it.isSuccessful) throw failure(it.code, body)
            return body
        }
    }

    private suspend fun <T> decode(request: Request, serializer: KSerializer<T>, http: OkHttpClient = this.http): T {
        val data = send(request, http)
        return try {
            CedarJson.decodeFromString(serializer, data.toString(Charsets.UTF_8))
        } catch (e: Exception) {
            throw ChatException.BadResponse(e.message ?: e.toString())
        }
    }

    /**
     * A Server-Sent Events stream of JSON messages decoded with `serializer`, completing after a
     * message `isLast` says ends it, or when the connection closes.
     */
    private fun <T> stream(request: Request, serializer: KSerializer<T>, isLast: (T) -> Boolean): Flow<T> = flow {
        val call = streamHttp.newCall(request.newBuilder().header("Accept", "text/event-stream").build())
        currentCoroutineContext().job.invokeOnCompletion { call.cancel() }
        val response = transport { call.execute() }
        response.use {
            if (!it.isSuccessful) throw failure(it.code, it.body?.bytes() ?: ByteArray(0))
            val source = it.body?.source() ?: return@flow
            val splitter = SSELineSplitter()
            val parser = SSEParser()
            while (true) {
                val byte = try {
                    if (source.exhausted()) break
                    source.readByte()
                } catch (e: IOException) {
                    if (call.isCanceled()) break
                    throw unreachable(e, baseURL)
                }
                val line = splitter.feed(byte) ?: continue
                val message = parser.feed(line) ?: continue
                val item = try {
                    CedarJson.decodeFromString(serializer, message.data)
                } catch (_: Exception) {
                    continue
                }
                emit(item)
                if (isLast(item)) break
            }
        }
    }.flowOn(Dispatchers.IO)

    // The stream stays open for as long as the run goes; the server sends a keep-alive every 15 seconds.
    private val streamHttp: OkHttpClient by lazy { http.newBuilder().readTimeout(60, TimeUnit.SECONDS).callTimeout(0, TimeUnit.SECONDS).build() }

    // For the calls that wait on a model or a tool (compacting a conversation, trying a trigger out).
    private val slowHttp: OkHttpClient by lazy { http.newBuilder().readTimeout(SLOW_TIMEOUT_SECONDS, TimeUnit.SECONDS).build() }

    private inline fun <T> transport(body: () -> T): T = try {
        body()
    } catch (e: IOException) {
        throw unreachable(e, baseURL)
    }

    companion object {
        const val REQUEST_TIMEOUT_SECONDS = 30L
        const val SLOW_TIMEOUT_SECONDS = 180L
        private val JSON = "application/json".toMediaType()

        val defaultHttp: OkHttpClient by lazy {
            OkHttpClient.Builder()
                .connectTimeout(REQUEST_TIMEOUT_SECONDS, TimeUnit.SECONDS)
                .readTimeout(REQUEST_TIMEOUT_SECONDS, TimeUnit.SECONDS)
                .writeTimeout(120, TimeUnit.SECONDS)
                .build()
        }

        /** Builds a client from the user's settings. */
        fun from(settings: ServerSettings, http: OkHttpClient = defaultHttp): ChatClient {
            val text = settings.serverURL.trim()
            if (text.isEmpty()) throw ChatException.NotConfigured
            val url = text.toHttpUrlOrNull() ?: throw ChatException.InvalidURL
            return ChatClient(url, settings.accessToken.trim(), http)
        }

        /**
         * A TLS failure on an https URL with an explicit port usually means the port serves plain HTTP
         * (cedar-chat itself on :3000), not the `tailscale serve` address, so say so. Cleartext the
         * network security config refused means an `http://` address.
         */
        fun unreachable(error: IOException, baseURL: HttpUrl): ChatException {
            if (error is UnknownServiceException && error.message.orEmpty().contains("CLEARTEXT", ignoreCase = true)) {
                return ChatException.Unreachable(ServerSettings.HTTPS_ONLY, ChatException.Unreachable.Hint.HttpsOnly)
            }
            val detail = error.message ?: error.javaClass.simpleName
            val explicitPort = baseURL.port != HttpUrl.defaultPort(baseURL.scheme)
            if (error !is SSLException || !baseURL.isHttps || !explicitPort || baseURL.port == 443) {
                return ChatException.Unreachable(detail)
            }
            return ChatException.Unreachable(
                "$detail Port ${baseURL.port} may serve plain HTTP. Use the HTTPS address " +
                    "from tailscale serve, e.g. https://<machine>.<tailnet>.ts.net (no port).",
                ChatException.Unreachable.Hint.PlainHttpPort(baseURL.port, detail),
            )
        }

        /**
         * Told whenever a request finds the server locked, wherever it was made, so the app can
         * show its lock screen. Set once by the app.
         */
        @Volatile
        var onLocked: (() -> Unit)? = null

        /** [error], and [onLocked] when it is the lock. */
        internal fun failure(status: Int, body: ByteArray): ChatException =
            error(status, body).also { if (it.isLocked) onLocked?.invoke() }

        fun error(status: Int, body: ByteArray): ChatException {
            if (status == 401) return ChatException.Unauthorized
            val envelope = parseJson(body.toString(Charsets.UTF_8))
            val code = envelope["error"]["code"].str
            val message = envelope["error"]["message"].str
            if (code != null && message != null) return ChatException.Api(status, code, message)
            return ChatException.Api(status, "http_$status", "cedar-chat returned HTTP $status")
        }
    }
}

/** Runs the call on OkHttp's dispatcher, cancelling it with the coroutine. */
suspend fun Call.await(): Response = suspendCancellableCoroutine { cont ->
    cont.invokeOnCancellation { cancel() }
    enqueue(object : Callback {
        override fun onFailure(call: Call, e: IOException) {
            cont.resumeWithException(e)
        }

        override fun onResponse(call: Call, response: Response) {
            cont.resume(response)
        }
    })
}
