package dev.cedar.cedar

import android.content.Context
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import dev.cedar.cedar.push.PushManager
import dev.cedar.cedar.push.Notifier
import dev.cedar.cedar.storage.BiometricResult
import dev.cedar.cedar.storage.DeviceUnlock
import dev.cedar.cedar.storage.SettingsStore
import dev.cedar.cedar.storage.biometricCheck
import androidx.fragment.app.FragmentActivity
import dev.cedar.core.VaultStatus
import dev.cedar.cedar.ui.describe
import dev.cedar.core.Agent
import dev.cedar.core.AgentBody
import dev.cedar.core.AgentLimits
import dev.cedar.core.AgentRun
import dev.cedar.core.AskDraft
import dev.cedar.core.AskResult
import dev.cedar.core.ChatClient
import dev.cedar.core.ChatException
import dev.cedar.core.Conversation
import dev.cedar.core.EgressCall
import dev.cedar.core.Inbox
import dev.cedar.core.Contribution
import dev.cedar.core.ContributionPreview
import dev.cedar.core.ContributionSettings
import dev.cedar.core.MemoryFilter
import dev.cedar.core.MemoryGraph
import dev.cedar.core.MemoryImported
import dev.cedar.core.MemoryItem
import dev.cedar.core.MemoryLimits
import dev.cedar.core.MemoryProfile
import dev.cedar.core.Credential
import dev.cedar.core.CredentialDraft
import dev.cedar.core.CredentialLog
import dev.cedar.core.CredentialProof
import dev.cedar.core.CredentialsList
import dev.cedar.core.RevealedCredential
import dev.cedar.core.RecordSet
import dev.cedar.core.RecordSetDetail
import dev.cedar.core.RecordsLimits
import kotlinx.serialization.json.JsonObject
import dev.cedar.core.ModelInfo
import dev.cedar.core.Notice
import dev.cedar.core.OutboxItem
import dev.cedar.core.ServerSettings
import dev.cedar.core.Timeline
import dev.cedar.core.AskReading
import dev.cedar.core.Found
import dev.cedar.core.PlanStep
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.async
import kotlinx.coroutines.delay
import kotlinx.coroutines.isActive
import kotlin.coroutines.coroutineContext
import kotlinx.coroutines.launch
import java.time.Instant
import java.util.TimeZone
import kotlin.math.min
import kotlin.math.pow

/** What the list shows: the conversations, the starred ones (chats and agents' runs), or the agents and what they did. */
enum class SidebarMode { TODAY, CHATS, STARRED, AGENTS }

/** Inside Agents: the agents themselves, or the latest runs of all of them. */
enum class AgentsTab { AGENTS, ACTIVITY }

/**
 * What the agent form opens with: an agent to edit, or a new one, which may come from a finished
 * conversation (`conversationId`, with the prompt the server made of it).
 */
data class AgentFormRequest(
    val agent: Agent? = null,
    val conversationId: String? = null,
    val title: String = "",
    val prompt: String = "",
)

/**
 * App-wide state, as iOS/Cedar/App/AppModel.swift has it: settings, the conversation list, the
 * starred conversations, the agents, the inbox count, and the open chats.
 */
class AppModel(private val context: Context, private val store: SettingsStore, val push: PushManager) {
    val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)

    /**
     * The language picked: a tag from `AppLocales.OPTIONS`, "" for Automatic, or null until the user
     * has chosen one (the first step of onboarding).
     */
    var language by mutableStateOf(store.language)
        private set

    /** The locale each message carries and the server is told: the choice, or the device's for Automatic. */
    val locale: String get() = Language.effective(language)

    /** The app's resources in its language, for text made outside an activity. */
    fun text(): Context = Language.localized(context, language)

    /** What went wrong, in the user's language. */
    fun describe(error: Throwable): String = text().describe(error)

    var settings by mutableStateOf(store.load())
        private set
    var conversations by mutableStateOf<List<Conversation>>(emptyList())
        private set
    var models by mutableStateOf<List<ModelInfo>>(emptyList())

    /** Whether people choose the model (see [dev.cedar.core.ModelList]); off, the server does and the pickers are hidden. */
    var modelSelection by mutableStateOf(true)
        private set

    /** How many finished responses nobody has looked at (the bell in the web UI). */
    var inboxUnread by mutableStateOf(0)
        private set
    var isRefreshing by mutableStateOf(false)
        private set
    var listError by mutableStateOf<String?>(null)
    var sidebarMode by mutableStateOf(SidebarMode.TODAY)

    var agentsTab by mutableStateOf(AgentsTab.AGENTS)

    /** The agents, enabled first, and what the server allows and assumes for them. */
    var agents by mutableStateOf<List<Agent>>(emptyList())
        private set
    var agentLimits by mutableStateOf(AgentLimits())
        private set

    /** The runs of each agent whose page was opened, newest first, once loaded. */
    val agentRuns = mutableStateMapOf<String, List<AgentRun>>()

    /**
     * The outbox: what runs would have sent or changed in the person's accounts and held for
     * them instead (`/api/outbox`), newest first. The Agents list shows it; nothing in it happens
     * until they approve it.
     */
    var outbox by mutableStateOf<List<OutboxItem>>(emptyList())
        private set

    /** Held calls by id, as last heard of: the list's, and those a conversation's cards asked about. */
    private val heldCalls = mutableStateMapOf<String, OutboxItem>()

    /** The ids of held calls the server no longer has (their run was deleted). */
    private var goneHeldCalls by mutableStateOf<Set<String>>(emptySet())

    /** The held calls a decision is on its way for, and why the last one for each failed. */
    private var decidingHeldCalls by mutableStateOf<Set<String>>(emptySet())
    private var heldCallErrors by mutableStateOf<Map<String, String>>(emptyMap())
    private val loadingHeldCalls = mutableSetOf<String>()

    /** The agents with a finished run nobody has looked at, and how many runs that is. */
    var unreadAgents by mutableStateOf<Set<String>>(emptySet())
        private set
    var agentsUnread by mutableStateOf(0)
        private set
    var agentsLoaded by mutableStateOf(false)
        private set
    var agentError by mutableStateOf<String?>(null)

    /** The latest runs of every agent, newest first, as far as they were paged in; `activityNext` asks for more. */
    var activity by mutableStateOf<List<AgentRun>>(emptyList())
        private set
    var activityNext by mutableStateOf<String?>(null)
        private set
    var activityLoaded by mutableStateOf(false)
        private set
    var activityLoadingMore by mutableStateOf(false)
        private set
    var activityError by mutableStateOf<String?>(null)

    /** The agent whose page is open (its id), under the conversation that may be open over it. */
    var showingAgent by mutableStateOf<String?>(null)
        private set

    /**
     * Whether other apps on this phone may start agents with the `RUN_AGENT` intent
     * ([AgentIntentReceiver]). Off until the user turns it on, in Settings or on a device agent's page.
     */
    var allowAutomation by mutableStateOf(store.allowAutomation)
        private set

    fun chooseAllowAutomation(allow: Boolean) {
        store.allowAutomation = allow
        allowAutomation = allow
    }

    /** The agent form, over everything else, while an agent is being made or edited. */
    var agentForm by mutableStateOf<AgentFormRequest?>(null)

    /**
     * Webhook secrets the server just handed out (on creating the agent, or for a new secret), by
     * agent: shown on the agent's page until it is closed, and kept nowhere.
     */
    val hookSecrets = mutableStateMapOf<String, String>()

    /**
     * Starred conversations, most recently starred first, chats and agents' runs alike. Stars are
     * kept by the server, so they are the same on the web, the desktop app, the iOS app and here.
     */
    var starred by mutableStateOf<List<Conversation>>(emptyList())
        private set
    var starredLoaded by mutableStateOf(false)
        private set
    var starredError by mutableStateOf<String?>(null)

    /**
     * What the list's search field holds. While it holds something, the list shows what the server
     * found for it instead of Chats, Starred or Scheduled.
     */
    var searchText by mutableStateOf("")

    /**
     * The conversations found for `searchQuery`, chats and scheduled runs alike, most recently active
     * first; null until the first answer.
     */
    var searchResults by mutableStateOf<List<Conversation>?>(null)
        private set

    /**
     * What else has the words, where the server searches everything (`/api/search`): agents, what
     * Cedar remembers and record sets. `null` on a server from before that, and until the first answer.
     */
    var searchFound by mutableStateOf<Found?>(null)
        private set
    var searchError by mutableStateOf<String?>(null)

    /** What is searched for: `searchText` without the space around it. */
    val searchQuery: String get() = searchText.trim()
    val isSearching: Boolean get() = searchQuery.isNotEmpty()

    /** The server has `/api/memory` (its `/api/config` says so); Settings shows Memory only then. */
    var serverHasMemory by mutableStateOf(false)
        private set

    /**
     * What cedar remembers about the user, oldest first, once loaded (Settings → Memory), as
     * `memoryFilter` says; and the profile it reads before every reply.
     */
    var memoryItems by mutableStateOf<List<MemoryItem>>(emptyList())
        private set
    var memoryProfile by mutableStateOf<MemoryProfile?>(null)
        private set
    /** How many active memories there are of every kind, whatever `memoryFilter` shows: the count on the Settings row. */
    var memoryTotal by mutableStateOf<Int?>(null)
        private set
    var memoryFilter by mutableStateOf(MemoryFilter.ABOUT)
    var memoryLoaded by mutableStateOf(false)
        private set
    var memoryError by mutableStateOf<String?>(null)

    /** False when the chat server's cedar has no memory yet. */
    var memorySupported by mutableStateOf(true)
        private set
    var memoryLimits by mutableStateOf<MemoryLimits?>(null)
        private set
    var showingMemory by mutableStateOf(false)

    /** Settings → Memory → Graph is open, over the Memory screen. */
    var showingMemoryGraph by mutableStateOf(false)

    /** The server has `/api/records` (its `/api/config` says so); Settings shows Records only then. */
    var serverHasRecords by mutableStateOf(false)
        private set

    /** The sets of records cedar keeps for the user, once loaded (Settings → Records). */
    var recordSets by mutableStateOf<List<RecordSet>>(emptyList())
        private set
    var recordsLoaded by mutableStateOf(false)
        private set
    var recordsError by mutableStateOf<String?>(null)

    /** False when the chat server's cedar has no records yet. */
    var recordsSupported by mutableStateOf(true)
        private set
    var recordsLimits by mutableStateOf<RecordsLimits?>(null)
        private set
    var showingRecords by mutableStateOf(false)

    /** The server has `/api/credentials` (its `/api/config` says so); Settings shows Credentials only then. */
    var serverHasCredentials by mutableStateOf(false)
        private set

    /** The keys and logins Cedar may use, without their values, once loaded (Settings → Credentials). */
    var credentials by mutableStateOf<CredentialsList?>(null)
        private set
    var credentialsError by mutableStateOf<String?>(null)
        private set
    var showingCredentials by mutableStateOf(false)

    /** The form open over Credentials, with what is typed in it: kept in memory only, never saved. */
    var credentialForm by mutableStateOf<CredentialDraft?>(null)

    /** The server has `/api/egress` (its `/api/config` says so); Settings shows External Requests only then. */
    var serverHasEgress by mutableStateOf(false)
        private set

    /** What was sent to outside APIs for the user, newest first, as far as loaded (Settings → External Requests). */
    var egressCalls by mutableStateOf<List<EgressCall>>(emptyList())
        private set
    /** Where the next page starts; null when everything is loaded. */
    var egressNextBefore by mutableStateOf<Long?>(null)
        private set
    var egressLoaded by mutableStateOf(false)
        private set
    var egressError by mutableStateOf<String?>(null)
    /** False when the chat server's cedar is from before the records: only the chat server's own are listed. */
    var egressSupported by mutableStateOf(true)
        private set
    /** False when the server keeps no records. */
    var egressRecording by mutableStateOf(true)
        private set
    var egressKeepDays by mutableStateOf(30)
        private set
    var showingEgress by mutableStateOf(false)
    /** The set whose rows are open, over the Records screen. */
    var showingRecordSet by mutableStateOf<RecordSet?>(null)

    /** The server can send conversations to a corpus (`/api/config` says so); Settings shows Contribute only then. */
    var serverHasContributions by mutableStateOf(false)
        private set
    /** The server has private chats (`/api/config` says so); a new chat offers one only then. */
    var serverHasPrivateChats by mutableStateOf(false)
        private set

    /** The server has encryption at rest and the lock (`/api/vault`); Settings offers it. */
    var serverHasVault by mutableStateOf(false)
        private set
    var showingContribute by mutableStateOf(false)
    var contributionSettings by mutableStateOf<ContributionSettings?>(null)
        private set
    var contributions by mutableStateOf<List<Contribution>>(emptyList())
        private set
    var contributionsError by mutableStateOf<String?>(null)

    // Today: the day as a river (the web's /today/ page).

    /** The day's river as last read; `null` until the Today tab was opened. */
    var timeline by mutableStateOf<Timeline?>(null)

    /** Why the river could not be read. */
    var timelineError by mutableStateOf<String?>(null)

    /** The server is from before Today (it has no `/api/timeline`). */
    var timelineUnsupported by mutableStateOf(false)

    /** The day the Today tab shows, `YYYY-MM-DD` on this device's calendar; `null` is today. */
    var timelineDay by mutableStateOf<String?>(null)
        private set

    /** The turn whose outcome is open over the list and the chat. */
    var showingOutcome by mutableStateOf<String?>(null)

    /** Conversations the list leaves out (an agent's runs), as their chats loaded them. */
    private val otherConversations = mutableStateMapOf<String, Conversation>()

    private var selected by mutableStateOf<String?>(null)

    /**
     * The selected conversation id, or a draft chat's key. Moving it away from a private chat
     * ends that chat (see [left]), wherever the move comes from: Back, the list, a notification.
     */
    var selection: String?
        get() = selected
        set(value) {
            val old = selected
            selected = value
            if (old != null && old != value) left(old)
        }
    var showingSettings by mutableStateOf(!settings.isConfigured)

    /** Whether the feature tour was seen (or skipped); a new install shows it after the language. */
    var tourSeen by mutableStateOf(store.tourSeen)
        private set

    /** The tour, shown again from Settings → About. */
    var showingTour by mutableStateOf(false)

    /** The tour ended. On a new install, Settings opens next so the server can be entered. */
    fun finishTour() {
        store.tourSeen = true
        tourSeen = true
        showingTour = false
        if (!store.isSaved) showingSettings = true
    }

    /**
     * The settings being edited while Settings is open, so that a change of language, which recreates
     * the screen, keeps what was typed. Kept in memory only (it may hold a new access token).
     */
    var settingsDraft: ServerSettings? = null

    /** A `cedar://connect` link opened from outside, for Settings to fill in and test. */
    var pendingConnection by mutableStateOf<dev.cedar.core.ConnectionCode?>(null)

    /** Whether the app is in front; a response that ends while it is not stays unread. */
    var inForeground = true

    /** Chats are kept while the app runs, so a response keeps streaming when you look elsewhere. */
    private val chats = mutableMapOf<String, ChatModel>()
    private var noticesJob: Job? = null
    private var modelsLoaded = false

    val client: ChatClient?
        get() = try {
            ChatClient.from(settings)
        } catch (_: ChatException) {
            null
        }

    // Language

    /**
     * The user picked a language ("" for Automatic), in onboarding or Settings: the app switches to it
     * at once (activities are recreated in it), and the server is told so that agents' runs and
     * notifications follow it, now or once a server is connected.
     */
    fun chooseLanguage(choice: String) {
        adoptLanguage(choice)
        Language.apply(choice)
        Notifier.createChannel(text())
    }

    /** Takes `choice` as the language without applying it (the system already has, on Android 13+). */
    fun adoptLanguage(choice: String) {
        store.language = choice
        language = choice
        store.localePending = true
        syncLocale()
    }

    /** Tells the server the language if it hasn't been told yet. Failures are kept for the next start. */
    private fun syncLocale() {
        val choice = language ?: return
        if (!store.localePending) return
        val client = client ?: return
        scope.launch {
            try {
                client.setLocale(choice.ifEmpty { null })
                if (language == choice) store.localePending = false
            } catch (e: CancellationException) {
                throw e
            } catch (_: Exception) {
                // Not fatal: messages carry the locale anyway, and the next start tries again.
            }
        }
    }

    fun updateSettings(new: ServerSettings) {
        val serverChanged = !new.sameServer(settings)
        val old = settings
        store.save(new)
        settings = new
        if (serverChanged) {
            chats.values.forEach { it.stopStreaming() }
            chats.clear()
            conversations = emptyList()
            otherConversations.clear()
            searchText = ""
            searchResults = null
            searchError = null
            starred = emptyList()
            starredLoaded = false
            agents = emptyList()
            agentLimits = AgentLimits()
            agentRuns.clear()
            unreadAgents = emptySet()
            agentsUnread = 0
            agentsLoaded = false
            agentError = null
            activity = emptyList()
            activityNext = null
            activityLoaded = false
            activityError = null
            showingAgent = null
            agentForm = null
            hookSecrets.clear()
            models = emptyList()
            modelSelection = true
            modelsLoaded = false
            serverHasMemory = false
            serverHasContributions = false
            serverHasPrivateChats = false
            serverHasVault = false
            vault = null
            locked = false
            lockWatch?.cancel()
            contributionSettings = null
            contributions = emptyList()
            contributionsError = null
            showingContribute = false
            memoryItems = emptyList()
            memoryProfile = null
            memoryTotal = null
            memoryFilter = MemoryFilter.ABOUT
            memoryLoaded = false
            memoryError = null
            memorySupported = true
            memoryLimits = null
            showingMemory = false
            showingMemoryGraph = false
            serverHasRecords = false
            recordSets = emptyList()
            recordsLoaded = false
            recordsError = null
            recordsSupported = true
            recordsLimits = null
            showingRecords = false
            showingRecordSet = null
            serverHasCredentials = false
            credentials = null
            credentialsError = null
            showingCredentials = false
            credentialForm = null
            serverHasEgress = false
            egressCalls = emptyList()
            egressNextBefore = null
            egressLoaded = false
            egressError = null
            egressSupported = true
            egressRecording = true
            showingEgress = false
            selection = null
            inboxUnread = 0
            push.serverChanged(old, new)
            // A newly connected server learns the language too.
            if (language != null && new.isConfigured) store.localePending = true
        }
        start()
    }

    // The lock

    /** This phone's enrollment to unlock with a fingerprint or a face (see [DeviceUnlock]). */
    val deviceUnlock = DeviceUnlock(context)

    /**
     * The server is locked (its data is encrypted at rest, and nobody has entered the password since
     * it started): the lock screen covers the app until it is unlocked, here or anywhere else.
     */
    var locked by mutableStateOf(false)
        private set

    /** An unlock is on its way (the servers restart, which takes a few seconds). */
    var unlocking by mutableStateOf(false)
        private set
    var unlockError by mutableStateOf<String?>(null)

    /** Encryption as the server has it, for Settings; null until read. */
    var vault by mutableStateOf<VaultStatus?>(null)
        private set
    var vaultError by mutableStateOf<String?>(null)

    /**
     * Just unlocked with the password, on a phone that could use its fingerprint or face instead:
     * the password, held until the offer to enroll is answered.
     */
    var biometricOffer by mutableStateOf<String?>(null)
        private set

    private var lockWatch: Job? = null

    /** Whether this phone unlocks this server with a fingerprint or a face. */
    val unlocksWithBiometrics: Boolean get() = deviceUnlock.enrollment(settings.serverURL.trim()) != null

    init {
        // Any request that finds the server locked brings up the lock screen.
        ChatClient.onLocked = { scope.launch { becameLocked() } }
    }

    private fun becameLocked() {
        if (locked) return
        locked = true
        unlockError = null
        noticesJob?.cancel()
        noticesJob = null
        chats.values.forEach { it.stopStreaming() }
        credentialForm = null
        // Copies of workspace files opened on this phone go with the lock.
        java.io.File(context.cacheDir, "shared/viewer").deleteRecursively()
        watchLock()
    }

    /** While locked, follow the server: unlocked elsewhere (a browser, another phone) opens here too. */
    private fun watchLock() {
        lockWatch?.cancel()
        lockWatch = scope.launch {
            while (isActive && locked) {
                delay(3_000)
                if (unlocking) continue
                val config = runCatching { client?.config() }.getOrNull() ?: continue
                if (!config.locked) opened()
            }
        }
    }

    /** The server answers again: back to what the app was showing. */
    private fun opened() {
        locked = false
        unlocking = false
        unlockError = null
        lockWatch?.cancel()
        lockWatch = null
        modelsLoaded = false
        start()
    }

    /** Unlocks with the password; on a phone that could, then offers the fingerprint or face. */
    fun unlock(password: String) {
        val client = client ?: return
        if (unlocking) return
        unlocking = true
        unlockError = null
        scope.launch {
            try {
                client.unlock(password)
                if (waitUntilOpen(client)) {
                    if (deviceUnlock.available() && !unlocksWithBiometrics) biometricOffer = password
                    opened()
                }
            } catch (e: CancellationException) {
                throw e
            } catch (e: Exception) {
                unlockError = describeUnlock(e)
            } finally {
                unlocking = false
            }
        }
    }

    /** Unlocks with this phone's fingerprint or face, if it is enrolled. */
    fun unlockWithBiometrics(activity: FragmentActivity) {
        val client = client ?: return
        val enrollment = deviceUnlock.enrollment(settings.serverURL.trim()) ?: return
        if (unlocking) return
        val cipher = deviceUnlock.openingCipher(enrollment) ?: run {
            unlockError = text().getString(R.string.lock_biometrics_changed)
            return
        }
        unlocking = true
        unlockError = null
        scope.launch {
            try {
                val words = text()
                val check = activity.biometricCheck(
                    words.getString(R.string.lock_biometric_title),
                    words.getString(R.string.lock_biometric_subtitle),
                    words.getString(R.string.lock_use_password),
                    cipher,
                )
                if (check !is BiometricResult.Passed) {
                    if (check is BiometricResult.Failed && check.message.isNotEmpty()) unlockError = check.message
                    return@launch
                }
                client.unlock(enrollment.deviceId, deviceUnlock.open(enrollment, check.cipher))
                if (waitUntilOpen(client)) opened()
            } catch (e: CancellationException) {
                throw e
            } catch (e: Exception) {
                // The server no longer knows this phone (removed in the browser): the password it is.
                if (e is ChatException && e.isWrongCredential) {
                    deviceUnlock.forget()
                    unlockError = text().getString(R.string.lock_device_removed)
                } else {
                    unlockError = describeUnlock(e)
                }
            } finally {
                unlocking = false
            }
        }
    }

    /**
     * The servers restart after an unlock, so they are away for a moment: waits for the config to
     * say it is open (up to two minutes), and says so if it never does.
     */
    private suspend fun waitUntilOpen(client: ChatClient): Boolean {
        repeat(120) {
            val config = runCatching { client.config() }.getOrNull()
            if (config != null && !config.locked) return true
            delay(1_000)
        }
        unlockError = text().getString(R.string.lock_slow_start)
        return false
    }

    private fun describeUnlock(e: Exception): String =
        if (e is ChatException && e.isWrongCredential) text().getString(R.string.lock_wrong_password) else describe(e)

    /** The offer after a password unlock was answered: enroll this phone, or not. */
    fun answerBiometricOffer(activity: FragmentActivity?, accept: Boolean) {
        val password = biometricOffer ?: return
        biometricOffer = null
        if (accept && activity != null) enrollThisPhone(activity, password)
    }

    /**
     * Enrolls this phone to unlock with its fingerprint or face: the server gives it a secret (for
     * the password), which is sealed behind the biometric check. `done` is told whether it worked.
     */
    fun enrollThisPhone(activity: FragmentActivity, password: String, done: (Boolean) -> Unit = {}) {
        val client = client ?: return done(false)
        val server = settings.serverURL.trim()
        scope.launch {
            vaultError = null
            val ok = try {
                val words = text()
                val cipher = deviceUnlock.sealingCipher()
                val check = activity.biometricCheck(
                    words.getString(R.string.lock_enroll_title),
                    words.getString(R.string.lock_enroll_subtitle),
                    words.getString(R.string.cancel),
                    cipher,
                )
                if (check is BiometricResult.Passed) {
                    val device = client.enrollDevice(android.os.Build.MODEL.ifBlank { "Android" }, password)
                    deviceUnlock.save(server, device.deviceId, device.deviceSecret, check.cipher)
                    true
                } else {
                    if (check is BiometricResult.Failed && check.message.isNotEmpty()) vaultError = check.message
                    false
                }
            } catch (e: CancellationException) {
                throw e
            } catch (e: Exception) {
                vaultError = describeUnlock(e)
                false
            }
            if (ok) refreshVault()
            done(ok)
        }
    }

    /**
     * Stops unlocking with the fingerprint or face: the server forgets this phone (it proves it with
     * its own secret, after a check), and so does the phone. Forgotten here even when the server
     * can't be told; it can be removed in the browser then.
     */
    fun forgetThisPhone(activity: FragmentActivity) {
        val client = client
        val enrollment = deviceUnlock.enrollment(settings.serverURL.trim()) ?: return
        scope.launch {
            vaultError = null
            val cipher = deviceUnlock.openingCipher(enrollment)
            if (cipher != null && client != null) {
                val words = text()
                val check = activity.biometricCheck(
                    words.getString(R.string.lock_forget_title),
                    words.getString(R.string.lock_forget_subtitle),
                    words.getString(R.string.cancel),
                    cipher,
                )
                // Backed out: nothing changes (the switch reads the enrollment again).
                if (check is BiometricResult.Cancelled) {
                    refreshVault()
                    return@launch
                }
                if (check is BiometricResult.Passed) {
                    runCatching { client.removeDevice(enrollment.deviceId, deviceUnlock.open(enrollment, check.cipher)) }
                        .onFailure { vaultError = text().getString(R.string.lock_forget_server_failed) }
                }
            }
            deviceUnlock.forget()
            refreshVault()
        }
    }

    /** Reads encryption as the server has it, for Settings. */
    suspend fun refreshVault() {
        val client = client ?: return
        try {
            vault = client.vault()
            vaultError = null
        } catch (e: CancellationException) {
            throw e
        } catch (e: Exception) {
            vaultError = describe(e)
        }
    }

    /** Locks the server now (the owner only): it restarts locked, and the lock screen comes up. */
    fun lockNow() {
        val client = client ?: return
        scope.launch {
            try {
                client.lock()
                showingSettings = false
                becameLocked()
            } catch (e: CancellationException) {
                throw e
            } catch (e: Exception) {
                vaultError = describe(e)
            }
        }
    }

    /**
     * Turns encryption on with `password` (the owner only). Answers the recovery key, shown this
     * once; the server restarts locked once it has been shown (see [encryptionShown]).
     */
    suspend fun turnOnEncryption(password: String): String? {
        val client = client ?: return null
        return try {
            vaultError = null
            client.turnOnEncryption(password).recoveryKey
        } catch (e: CancellationException) {
            throw e
        } catch (e: Exception) {
            vaultError = describe(e)
            null
        }
    }

    /** The recovery key was seen: the server is locked by now, so show the lock screen. */
    fun encryptionShown() {
        showingSettings = false
        becameLocked()
    }

    /** Begins following the server: the list, the inbox, and the live notices. */
    fun start() {
        scope.launch { refresh() }
        startNotices()
        syncLocale()
    }

    // Memory

    suspend fun refreshMemory() {
        val client = client ?: return
        try {
            val filter = memoryFilter
            val list = client.memory(filter)
            refreshMemoryTotal()
            // The filter may have changed while the request was out; that refresh is on its way.
            if (filter != memoryFilter) return
            memorySupported = list.supported
            memoryItems = list.items
            memoryProfile = list.profile
            memoryLimits = list.limits
            memoryLoaded = true
            memoryError = null
        } catch (e: CancellationException) {
            throw e
        } catch (e: Exception) {
            memoryError = describe(e)
        }
    }

    /** Forgets one memory at once (no Save): the next message, in any conversation, goes without it. */
    suspend fun deleteMemory(item: MemoryItem) {
        val client = client ?: throw ChatException.NotConfigured
        try {
            client.deleteMemory(item.id)
        } catch (e: ChatException.Api) {
            // Already gone (another device): the list catches up below.
            if (e.status != 404) throw e
        }
        memoryItems = memoryItems.filter { it.id != item.id }
        refreshMemoryTotal()
    }

    /** Recounts the memories of every kind; a failure keeps the last count. */
    private suspend fun refreshMemoryTotal() {
        val client = client ?: return
        try {
            memoryTotal = client.memoryCount()
        } catch (e: CancellationException) {
            throw e
        } catch (e: Exception) {
            // The Settings row falls back to the list being shown.
        }
    }

    suspend fun deleteAllMemory() {
        val client = client ?: throw ChatException.NotConfigured
        client.deleteAllMemory()
        memoryItems = emptyList()
        memoryProfile = null
        memoryTotal = 0
    }

    /**
     * Pins, unpins, archives or restores one memory at once. A row that leaves the list being
     * shown (archived from the active list, restored from the archive) is dropped from it.
     */
    suspend fun updateMemory(item: MemoryItem, pinned: Boolean? = null, archived: Boolean? = null) {
        val client = client ?: throw ChatException.NotConfigured
        val updated = client.updateMemory(item.id, pinned = pinned, archived = archived)
        memoryItems = if (updated.isActive == memoryFilter.archived) {
            memoryItems.filter { it.id != item.id }
        } else {
            memoryItems.map { if (it.id == item.id) updated else it }
        }
        if (archived != null) refreshMemoryTotal()
    }

    /** What Cedar remembers as a network, with the archive when asked (Settings → Memory → Graph). */
    suspend fun memoryGraph(archived: Boolean): MemoryGraph {
        val client = client ?: throw ChatException.NotConfigured
        return client.memoryGraph(archived)
    }

    /** Everything Cedar remembers, encrypted to `passphrase`, as the bytes of the file to save. */
    suspend fun exportMemory(passphrase: String): ByteArray {
        val client = client ?: throw ChatException.NotConfigured
        return client.exportMemory(passphrase)
    }

    /** Brings an export file back and shows the result. */
    suspend fun importMemory(encrypted: String, passphrase: String): MemoryImported {
        val client = client ?: throw ChatException.NotConfigured
        val imported = client.importMemory(encrypted, passphrase)
        refreshMemory()
        return imported
    }

    /** Writes the profile by hand; it then stays as written until changed or cleared here. */
    suspend fun saveMemoryProfile(text: String) {
        val client = client ?: throw ChatException.NotConfigured
        memoryProfile = client.setMemoryProfile(text)
    }

    // External requests

    /** Loads the newest page, or with `more` the one after what is shown. */
    suspend fun refreshEgress(more: Boolean = false) {
        val client = client ?: return
        try {
            val page = client.egress(before = if (more) egressNextBefore else null)
            egressCalls = if (more) egressCalls + page.calls else page.calls
            egressNextBefore = page.nextBefore
            egressSupported = page.supported
            egressRecording = page.recording
            egressKeepDays = page.keepDays
            egressLoaded = true
            egressError = null
        } catch (e: CancellationException) {
            throw e
        } catch (e: Exception) {
            egressError = describe(e)
        }
    }

    /** Switches a tool off or back on at once (no Save): it applies from the next message on. */
    suspend fun setToolOff(tool: String, off: Boolean) {
        val client = client ?: throw ChatException.NotConfigured
        client.setToolOff(tool, off)
        egressCalls = egressCalls.map { if (it.tool == tool) it.copy(toolOff = off) else it }
    }

    suspend fun clearEgress() {
        val client = client ?: throw ChatException.NotConfigured
        client.clearEgress()
        egressCalls = emptyList()
        egressNextBefore = null
    }

    // Credentials

    suspend fun refreshCredentials() {
        val client = client ?: return
        try {
            credentials = client.credentials()
            credentialsError = null
        } catch (e: CancellationException) {
            throw e
        } catch (e: Exception) {
            credentialsError = describe(e)
        }
    }

    /** Saves the form, its secrets sealed where this phone can. Throws what went wrong. */
    suspend fun saveCredential(draft: CredentialDraft) {
        val client = client ?: throw ChatException.NotConfigured
        client.saveCredential(draft)
        refreshCredentials()
    }

    suspend fun deleteCredential(credential: Credential) {
        val client = client ?: throw ChatException.NotConfigured
        try {
            client.deleteCredential(credential.id)
        } catch (e: ChatException.Api) {
            // Already gone (another device).
            if (e.status != 404) throw e
        }
        credentials = credentials?.let { list -> list.copy(credentials = list.credentials.filter { it.id != credential.id }) }
    }

    /** Takes back every "always allow" given for it. */
    suspend fun askAgainForCredential(credential: Credential) {
        val client = client ?: throw ChatException.NotConfigured
        client.forgetCredentialGrants(credential.id)
    }

    suspend fun loadCredentialLog(server: Boolean, before: Long? = null): CredentialLog {
        val client = client ?: throw ChatException.NotConfigured
        return client.credentialLog(server, before)
    }

    /**
     * Reads a credential's values back, for the password that unlocks Cedar or its recovery key:
     * whichever `secret` is. The values go to the caller and nowhere else.
     */
    suspend fun revealCredential(credential: Credential, secret: String): RevealedCredential {
        val client = client ?: throw ChatException.NotConfigured
        return try {
            client.revealCredential(credential.id, CredentialProof.Password(secret))
        } catch (e: ChatException) {
            // Only what could be a recovery key is tried as one: each try counts as a guess.
            if (!e.isWrongCredential || !CredentialProof.looksLikeRecoveryKey(secret)) throw e
            client.revealCredential(credential.id, CredentialProof.RecoveryKey(secret))
        }
    }

    /**
     * The same with this phone's fingerprint or face, if it is enrolled to unlock Cedar; `null`
     * when it can't be used or the person chose the password.
     */
    suspend fun revealCredential(credential: Credential, activity: FragmentActivity): RevealedCredential? {
        val client = client ?: throw ChatException.NotConfigured
        val enrollment = deviceUnlock.enrollment(settings.serverURL.trim()) ?: return null
        val cipher = deviceUnlock.openingCipher(enrollment) ?: return null
        val words = text()
        val check = activity.biometricCheck(
            words.getString(R.string.cred_reveal_title, credential.title),
            words.getString(R.string.cred_biometric_subtitle),
            words.getString(R.string.lock_use_password),
            cipher,
        )
        if (check !is BiometricResult.Passed) return null
        return try {
            client.revealCredential(credential.id, CredentialProof.Device(enrollment.deviceId, deviceUnlock.open(enrollment, check.cipher)))
        } catch (e: ChatException) {
            if (!e.isWrongCredential) throw e
            // The server no longer knows this phone (removed in the browser).
            deviceUnlock.forget()
            null
        }
    }

    // Records

    suspend fun refreshRecords() {
        val client = client ?: return
        try {
            val list = client.records()
            recordsSupported = list.supported
            recordSets = list.sets
            recordsLimits = list.limits
            recordsLoaded = true
            recordsError = null
        } catch (e: CancellationException) {
            throw e
        } catch (e: Exception) {
            recordsError = describe(e)
        }
    }

    /** One set's rows, for its screen. */
    suspend fun loadRecordSet(name: String): RecordSetDetail {
        val client = client ?: throw ChatException.NotConfigured
        return client.recordSet(name)
    }

    /** Deletes one set at once (no Save): the next message, in any conversation, goes without it. */
    suspend fun deleteRecordSet(set: RecordSet) {
        val client = client ?: throw ChatException.NotConfigured
        try {
            client.deleteRecordSet(set.name)
        } catch (e: ChatException.Api) {
            // Already gone (another device): the list catches up below.
            if (e.status != 404) throw e
        }
        recordSets = recordSets.filter { it.id != set.id }
    }

    suspend fun deleteAllRecords() {
        val client = client ?: throw ChatException.NotConfigured
        client.deleteAllRecords()
        recordSets = emptyList()
    }

    // Contributing a conversation

    suspend fun refreshContributions(askCorpus: Boolean = false) {
        val client = client ?: return
        try {
            contributionSettings = client.contributionSettings()
            contributions = if (askCorpus) client.refreshContributions() else client.contributions()
            contributionsError = null
        } catch (e: CancellationException) {
            throw e
        } catch (e: Exception) {
            contributionsError = describe(e)
        }
    }

    suspend fun updateContributionSettings(patch: JsonObject) {
        val client = client ?: throw ChatException.NotConfigured
        contributionSettings = client.updateContributionSettings(patch)
    }

    suspend fun withdrawContribution(id: String) {
        val client = client ?: throw ChatException.NotConfigured
        val updated = client.withdrawContribution(id)
        contributions = contributions.map { if (it.id == id) updated else it }
    }

    suspend fun contributionPreview(conversationId: String, reasoning: Boolean, fetched: Boolean): ContributionPreview {
        val client = client ?: throw ChatException.NotConfigured
        return client.contributionPreview(conversationId, reasoning, fetched)
    }

    suspend fun sendContribution(conversationId: String, bundle: JsonObject): Contribution {
        val client = client ?: throw ChatException.NotConfigured
        val receipt = client.sendContribution(conversationId, bundle)
        contributions = listOf(receipt) + contributions
        return receipt
    }

    suspend fun rateTurn(turnId: String, rating: Int?) {
        val client = client ?: throw ChatException.NotConfigured
        client.rateTurn(turnId, rating)
    }

    // Conversations

    suspend fun refresh() {
        val client = client ?: run {
            listError = describe(ChatException.NotConfigured)
            return
        }
        isRefreshing = true
        try {
            val list = scope.async { client.conversations() }
            val inbox = scope.async { client.inbox() }
            val stars = scope.async { client.starred() }
            conversations = list.await()
            take(inbox.await())
            listError = null
            try {
                starred = stars.await()
                starredLoaded = true
                starredError = null
            } catch (e: CancellationException) {
                throw e
            } catch (e: Exception) {
                starredError = describe(e)
            }
            if (!modelsLoaded) {
                modelsLoaded = true
                val list = runCatching { client.modelList() }.getOrNull()
                models = list?.models.orEmpty()
                modelSelection = list?.selection ?: true
                val config = runCatching { client.config() }.getOrNull()
                serverHasMemory = config?.memory ?: false
                serverHasRecords = config?.records ?: false
                serverHasCredentials = config?.credentials ?: false
                serverHasEgress = config?.egress ?: false
                serverHasContributions = config?.contributions ?: false
                serverHasPrivateChats = config?.privateChats ?: false
                serverHasVault = config?.vault ?: false
            }
        } catch (e: CancellationException) {
            throw e
        } catch (e: Exception) {
            listError = describe(e)
        } finally {
            isRefreshing = false
        }
        if (sidebarMode == SidebarMode.AGENTS || showingAgent != null) refreshAgents()
        if (sidebarMode == SidebarMode.TODAY) refreshTimeline()
        if (isSearching) search()
    }

    // Today

    /** Reads today's river. A server from before Today is remembered as such, and says so once. */
    suspend fun refreshTimeline() {
        val client = client ?: return
        try {
            val wanted = timelineDay
            val day = client.timeline(day = wanted, timezone = TimeZone.getDefault().id)
            // The day was changed while this one was read: its answer is the one that counts.
            if (wanted != timelineDay) return
            timeline = day
            // The held calls are the outbox's: a decision made on one settles it everywhere.
            day.outbox.forEach { heldCalls[it.id] = it }
            timelineError = null
            timelineUnsupported = false
        } catch (e: CancellationException) {
            throw e
        } catch (e: ChatException.Api) {
            if (e.status == 404) timelineUnsupported = true else timelineError = describe(e)
        } catch (e: Exception) {
            timelineError = describe(e)
        }
    }

    /** Moves the Today tab to another day (`null`, or today's date, is today) and reads its river. */
    suspend fun showDay(day: String?) {
        val today = java.time.LocalDate.now().toString()
        timelineDay = day?.takeIf { it != today }
        refreshTimeline()
    }

    /** The day before (`-1`) or after (`1`) the one the Today tab shows. */
    suspend fun shiftDay(days: Long) {
        val shown = timelineDay?.let { runCatching { java.time.LocalDate.parse(it) }.getOrNull() } ?: java.time.LocalDate.now()
        showDay(shown.plusDays(days).toString())
    }

    /** Agrees to a plan a response waits on, as it was proposed, then reads the river again. */
    suspend fun agreePlan(turnId: String, steps: List<PlanStep>) {
        val client = client ?: throw ChatException.NotConfigured
        client.answerPlan(turnId, steps)
        refreshTimeline()
    }

    /** Stops a response that is still going, then reads the river again. */
    suspend fun stopTurn(turnId: String) {
        val client = client ?: throw ChatException.NotConfigured
        client.cancel(turnId)
        refreshTimeline()
    }

    /**
     * Sends the next message of a conversation from its outcome and opens the chat, where the
     * response streams. The chat is read first, so the message lands after what was already said.
     * Says whether the server took it; when not, the chat's own error says why.
     */
    suspend fun keepGoing(conversationId: String, text: String): Boolean {
        val chat = chat(conversationId)
        chat.reload()
        val sent = chat.send(text)
        if (sent) open(conversationId)
        return sent
    }

    /** Has the server read the When out of a sentence; nothing is made of it yet. */
    suspend fun readWhen(content: String): AskReading {
        val client = client ?: throw ChatException.NotConfigured
        return client.readWhen(content.trim(), TimeZone.getDefault().id)
    }

    /** Allows or denies a risky call a response waits on, then reads the river again. */
    suspend fun decideApproval(turnId: String, approvalId: String, allow: Boolean) {
        val client = client ?: throw ChatException.NotConfigured
        client.decideApproval(turnId, approvalId, if (allow) "allow" else "deny")
        refreshTimeline()
    }

    /**
     * Whether the model new messages go to takes images: the one picked in Settings, or the server's default; while the
     * server picks the model, whether any model does (an image then goes to one that takes it). Documents (PDF, Word,
     * Excel, PowerPoint) go with any model.
     */
    val acceptsImages: Boolean
        get() {
            if (!modelSelection) return models.any { it.multimodal }
            val model = if (settings.model.isEmpty()) models.firstOrNull { it.isDefault } else models.firstOrNull { it.id == settings.model }
            return model?.multimodal ?: false
        }

    /**
     * Asks with a When. Now opens the new conversation, where the response streams; any other
     * When made an agent, which the lists take in.
     */
    suspend fun ask(content: String, draft: AskDraft): AskResult {
        val client = client ?: throw ChatException.NotConfigured
        val result = client.ask(draft.body(content, TimeZone.getDefault().id, locale))
        result.agent?.let { put(it) }
        val conversation = result.conversation
        if (conversation != null) {
            // A private one is in no list: its chat is how the app knows it.
            if (conversation.isPrivate) remember(conversation)
            open(conversation.id)
        } else {
            refreshTimeline()
        }
        return result
    }

    /**
     * Asks the server for the conversations that match the search field: their titles and everything
     * said in them are searched. An answer that comes after the field changed is dropped.
     */
    suspend fun search() {
        val query = searchQuery
        if (query.isEmpty()) {
            searchResults = null
            searchFound = null
            searchError = null
            return
        }
        val client = client ?: run {
            searchError = describe(ChatException.NotConfigured)
            return
        }
        try {
            // Everything, where the server searches it; conversations only on one from before that.
            val everything = try {
                client.searchEverything(query)
            } catch (e: ChatException.Api) {
                if (e.status != 404) throw e
                null
            }
            val found = everything?.conversations ?: client.search(query)
            if (query != searchQuery) return
            searchResults = found
            searchFound = everything
            searchError = null
        } catch (e: CancellationException) {
            throw e
        } catch (e: Exception) {
            if (query == searchQuery) searchError = describe(e)
        }
    }

    private fun take(inbox: Inbox) {
        inboxUnread = inbox.unread
        val ofAgents = inbox.items.mapNotNull { it.scheduleId }
        agentsUnread = ofAgents.size
        unreadAgents = ofAgents.toSet()
    }

    fun conversation(id: String): Conversation? =
        conversations.firstOrNull { it.id == id } ?: otherConversations[id] ?: starred.firstOrNull { it.id == id }
            ?: searchResults?.firstOrNull { it.id == id }

    /** A chat loaded its conversation. One the list leaves out is kept here, so its title shows and opening it marks it seen. */
    fun remember(conversation: Conversation) {
        if (conversations.any { it.id == conversation.id }) return
        val isNew = otherConversations[conversation.id] == null
        otherConversations[conversation.id] = conversation
        if (selection != conversation.id) return
        if (isNew && conversation.scheduleId != null && sidebarMode == SidebarMode.CHATS && !isSearching) {
            // Opened from a push, say: show where it belongs. One opened from Starred or from a search stays there.
            sidebarMode = SidebarMode.AGENTS
            scope.launch { refreshAgents() }
        }
        if (inForeground) markSeen(conversation.id)
    }

    /** Whether a response is running in the conversation, as far as an open chat knows. */
    fun isRunning(conversationId: String): Boolean = chats[conversationId]?.isActive ?: false

    suspend fun rename(conversation: Conversation, title: String) {
        val client = client ?: throw ChatException.NotConfigured
        replace(client.rename(conversation.id, title))
    }

    fun isStarred(conversationId: String): Boolean =
        if (starredLoaded) starred.any { it.id == conversationId } else conversation(conversationId)?.isStarred ?: false

    /**
     * Stars or unstars a conversation (a chat or an agent's run) for every device. The lists change at
     * once and go back if the server refuses.
     */
    suspend fun setStarred(conversationId: String, on: Boolean) {
        val client = client ?: throw ChatException.NotConfigured
        val before = starred
        val known = conversation(conversationId)
        if (on && starred.none { it.id == conversationId } && known != null) {
            starred = listOf(known.copy(starredAt = Instant.now())) + starred
        } else if (!on) {
            starred = starred.filter { it.id != conversationId }
        }
        try {
            replace(client.setStarred(conversationId, on))
            // For the agent's title, and anything starred elsewhere in the meantime.
            runCatching { client.starred() }.getOrNull()?.let { starred = it }
        } catch (e: Exception) {
            starred = before
            throw e
        }
    }

    /** Deletes the conversation and its runs on cedar. The server refuses while a response is running. */
    suspend fun delete(conversation: Conversation) {
        val client = client ?: throw ChatException.NotConfigured
        client.delete(conversation.id)
        chats.remove(conversation.id)?.stopStreaming()
        conversations = conversations.filter { it.id != conversation.id }
        starred = starred.filter { it.id != conversation.id }
        searchResults = searchResults?.filter { it.id != conversation.id }
        if (selection == conversation.id) selection = null
        refresh()
    }

    /** The conversation has been looked at: its responses leave the inbox. */
    fun markSeen(conversationId: String) {
        val client = client ?: return
        val current = conversation(conversationId) ?: return
        if (!current.unread && !current.needsAnswer) return
        scope.launch {
            val updated = runCatching { client.markSeen(conversationId) }.getOrNull() ?: return@launch
            replace(updated)
            runCatching { client.inbox() }.getOrNull()?.let(::take)
            val agentId = updated.scheduleId ?: return@launch
            if (agentRuns.containsKey(agentId)) loadAgent(agentId)
            if (activityLoaded) activity = activity.map { run -> if (run.conversationId == conversationId) run.copy(turn = run.turn?.copy(seen = true)) else run }
        }
    }

    private fun replace(conversation: Conversation) {
        if (conversations.any { it.id == conversation.id }) {
            conversations = conversations.map { if (it.id == conversation.id) conversation else it }
        } else if (otherConversations.containsKey(conversation.id)) {
            otherConversations[conversation.id] = conversation
        }
        // The list's copy carries the agent's title, which other responses don't.
        starred = starred.map { if (it.id == conversation.id) conversation.copy(scheduleTitle = conversation.scheduleTitle ?: it.scheduleTitle) else it }
        // The result's copy carries the passage that matched, too.
        searchResults = searchResults?.map {
            if (it.id == conversation.id) conversation.copy(scheduleTitle = conversation.scheduleTitle ?: it.scheduleTitle, snippet = it.snippet) else it
        }
    }

    // Agents

    /** Reads the agents, and with them whatever else of theirs is on screen: the open agent's runs, the activity. */
    suspend fun refreshAgents() {
        val client = client ?: return
        try {
            val list = client.agents()
            agents = list.agents
            agentLimits = list.limits
            agentsLoaded = true
            agentError = null
        } catch (e: CancellationException) {
            throw e
        } catch (e: Exception) {
            agentError = describe(e)
            return
        }
        refreshOutbox()
        val ids = agents.map { it.id }.toSet()
        agentRuns.keys.filter { it !in ids }.forEach { agentRuns.remove(it) }
        showingAgent?.let { id -> if (id in ids) loadAgent(id) else closeAgent() }
        if (sidebarMode == SidebarMode.AGENTS && agentsTab == AgentsTab.ACTIVITY) refreshActivity()
    }

    fun agent(id: String): Agent? = agents.firstOrNull { it.id == id }

    // The outbox

    /** Reads what waits for approval. A server from before the outbox has none to show. */
    suspend fun refreshOutbox() {
        val client = client ?: return
        try {
            val items = client.outbox()
            outbox = items
            items.forEach { heldCalls[it.id] = it }
        } catch (e: CancellationException) {
            throw e
        } catch (_: Exception) {
            // Nothing to show; the agents list says what is wrong when the server can't be reached.
        }
    }

    /** A held call as last heard of; `null` until [loadHeldCall] has an answer. */
    fun heldCall(id: String): OutboxItem? = heldCalls[id]

    /** The server no longer has it: its run was deleted. */
    fun isHeldCallGone(id: String): Boolean = id in goneHeldCalls

    fun isDecidingHeldCall(id: String): Boolean = id in decidingHeldCalls

    /** Why the last decision about it didn't go through, in the server's words. */
    fun heldCallError(id: String): String? = heldCallErrors[id]

    /** Asks the server what became of a held call a conversation shows, once. */
    fun loadHeldCall(id: String) {
        val client = client ?: return
        if (id in heldCalls || id in goneHeldCalls || !loadingHeldCalls.add(id)) return
        scope.launch {
            try {
                heldCalls[id] = client.outboxItem(id)
            } catch (e: CancellationException) {
                throw e
            } catch (e: ChatException.Api) {
                if (e.status == 404) goneHeldCalls = goneHeldCalls + id
            } catch (_: Exception) {
                // Asked again the next time the card is drawn.
            } finally {
                loadingHeldCalls.remove(id)
            }
        }
    }

    /**
     * Approves a held call, which makes it now exactly as it was written, or discards it. The
     * server waits for the call itself, so this can take a while. A call decided elsewhere in
     * the meantime is shown as it is now.
     */
    fun decideHeldCall(id: String, approve: Boolean) {
        val client = client ?: return
        if (id in decidingHeldCalls) return
        decidingHeldCalls = decidingHeldCalls + id
        heldCallErrors = heldCallErrors - id
        scope.launch {
            try {
                settle(client.decideOutbox(id, approve))
            } catch (e: CancellationException) {
                throw e
            } catch (e: Exception) {
                heldCallErrors = heldCallErrors + (id to describe(e))
                if (e is ChatException.Api && e.status == 409) {
                    try {
                        settle(client.outboxItem(id))
                    } catch (cancelled: CancellationException) {
                        throw cancelled
                    } catch (_: Exception) {
                        // The error above says what happened.
                    }
                }
            } finally {
                decidingHeldCalls = decidingHeldCalls - id
            }
        }
    }

    /** Takes the server's latest word on a held call; one that is settled leaves the outbox. */
    private fun settle(item: OutboxItem) {
        heldCalls[item.id] = item
        outbox = if (item.isOpen) outbox.map { if (it.id == item.id) item else it } else outbox.filter { it.id != item.id }
    }

    /** Reads one agent and its runs, for its page. */
    suspend fun loadAgent(id: String) {
        val client = client ?: return
        try {
            val detail = client.agent(id)
            agentRuns[id] = detail.runs
            put(detail.agent)
        } catch (e: CancellationException) {
            throw e
        } catch (e: ChatException.Api) {
            if (e.status == 404) {
                // Deleted elsewhere.
                agents = agents.filter { it.id != id }
                agentRuns.remove(id)
                if (showingAgent == id) closeAgent()
            } else {
                agentError = describe(e)
            }
        } catch (e: Exception) {
            agentError = describe(e)
        }
    }

    /** Takes the server's latest word on an agent: replaces it in the list, or adds it. */
    fun put(agent: Agent) {
        // An answer without the last run (a new agent's has none to give) keeps the one the list had.
        val known = agents.firstOrNull { it.id == agent.id }
        val fresh = if (agent.lastRun == null && known?.lastRun != null) agent.copy(lastRun = known.lastRun) else agent
        agents = if (known != null) agents.map { if (it.id == agent.id) fresh else it } else listOf(fresh) + agents
        // A secret comes once; the agent's page shows it until it is closed.
        agent.hook?.secret?.let { hookSecrets[agent.id] = it }
    }

    /** Opens an agent's page: what starts it, its prompt and its runs. */
    fun openAgent(id: String) {
        sidebarMode = SidebarMode.AGENTS
        showingAgent = id
        selection = null
        showingSettings = false
        showingOutcome = null
        scope.launch {
            if (agent(id) == null) refreshAgents() else loadAgent(id)
        }
    }

    fun closeAgent() {
        showingAgent?.let { hookSecrets.remove(it) }
        showingAgent = null
    }

    /** The first page of every agent's latest runs. */
    suspend fun refreshActivity() {
        val client = client ?: return
        try {
            val page = client.activity()
            val fresh = page.items.map { it.id }.toSet()
            val last = page.items.lastOrNull()?.time
            // Pages read further down stay: only the top is new.
            val older = if (page.nextBefore != null && last != null) activity.filter { it.id !in fresh && (it.time ?: Instant.MAX) <= last } else emptyList()
            activity = page.items + older
            if (older.isEmpty()) activityNext = page.nextBefore
            activityLoaded = true
            activityError = null
        } catch (e: CancellationException) {
            throw e
        } catch (e: Exception) {
            activityError = describe(e)
        }
    }

    /** The page after the ones shown, when there is one. */
    suspend fun loadMoreActivity() {
        val client = client ?: return
        val before = activityNext ?: return
        if (activityLoadingMore) return
        activityLoadingMore = true
        try {
            val page = client.activity(before = before)
            val known = activity.map { it.id }.toSet()
            activity = activity + page.items.filter { it.id !in known }
            activityNext = page.nextBefore
            activityError = null
        } catch (e: CancellationException) {
            throw e
        } catch (e: Exception) {
            activityError = describe(e)
        } finally {
            activityLoadingMore = false
        }
    }

    /** Starts a run now and opens it, so it streams in. */
    suspend fun runNow(agent: Agent) {
        val client = client ?: throw ChatException.NotConfigured
        val run = client.runAgent(agent.id)
        loadAgent(agent.id)
        run.conversationId?.let { selection = it }
    }

    /** Pauses or resumes. Resuming skips what was missed while paused. */
    suspend fun setEnabled(agent: Agent, enabled: Boolean) {
        val client = client ?: throw ChatException.NotConfigured
        put(client.updateAgent(agent.id, AgentBody(enabled = enabled)))
    }

    /** Makes the agent, or changes the one with `id`, and reads the list again (it is ordered by the server). */
    suspend fun saveAgent(id: String?, body: AgentBody): Agent {
        val client = client ?: throw ChatException.NotConfigured
        val saved = if (id == null) client.createAgent(body) else client.updateAgent(id, body)
        put(saved)
        refreshAgents()
        return saved
    }

    /** Deletes the agent and its runs. The server refuses while one of them is still going. */
    suspend fun deleteAgent(agent: Agent) {
        val client = client ?: throw ChatException.NotConfigured
        try {
            client.deleteAgent(agent.id)
        } catch (e: ChatException.Api) {
            // Already gone (another device): the list catches up below.
            if (e.status != 404) throw e
        }
        if (showingAgent == agent.id) closeAgent()
        agents = agents.filter { it.id != agent.id }
        val runs = agentRuns.remove(agent.id).orEmpty().mapNotNull { it.conversationId }.toSet()
        if (selection in runs) selection = null
        activity = activity.filter { it.agentId != agent.id }
        refresh()
    }

    /** A new secret for a webhook agent; the old one stops working at once. */
    suspend fun rotateHook(agent: Agent) {
        val client = client ?: throw ChatException.NotConfigured
        put(client.rotateHook(agent.id))
    }

    /**
     * Has the server turn a finished conversation into one prompt, and opens the form for a new
     * agent with it.
     */
    suspend fun makeAgent(conversationId: String) {
        val client = client ?: throw ChatException.NotConfigured
        val compacted = client.compact(conversationId)
        agentForm = AgentFormRequest(
            conversationId = conversationId,
            title = conversation(conversationId)?.title?.trim().orEmpty(),
            prompt = compacted.prompt,
        )
    }

    // Notices

    /** Follows `GET /api/events` while the app is in front, reconnecting with a growing wait. */
    private fun startNotices() {
        noticesJob?.cancel()
        if (client == null || locked) return
        noticesJob = scope.launch {
            var failures = 0
            while (coroutineContext.isActive) {
                val client = client ?: return@launch
                try {
                    client.notices().collect { notice ->
                        failures = 0
                        handle(notice)
                    }
                } catch (e: CancellationException) {
                    throw e
                } catch (_: Exception) {
                    failures += 1
                }
                // Locked: the lock screen follows the server until it opens, and starts this again.
                if (locked) return@launch
                delay((min(60.0, 2.0.pow(min(failures, 6))) * 1000).toLong())
                // Whatever was missed while disconnected is in the list and the inbox.
                refresh()
            }
        }
    }

    private fun handle(notice: Notice) {
        scope.launch { refresh() }
        chats[notice.conversationId]?.noticed(notice)
        if (inForeground && selection == notice.conversationId) {
            // Watched to the end: the web UI marks that seen too.
            scope.launch {
                delay(300)
                markSeen(notice.conversationId)
            }
        }
    }

    /** The app came to the front: whatever happened meanwhile. */
    fun becameActive() {
        inForeground = true
        start()
        selection?.let { id -> if (conversation(id) != null) markSeen(id) }
    }

    /** The app went to the background: Android cuts connections there anyway, so the notices stop until it's back. */
    fun becameInactive() {
        inForeground = false
        noticesJob?.cancel()
        noticesJob = null
    }

    // Chats

    /** A new chat, or the one whose first message couldn't be sent: no list has that one. From that chat itself, a new one. */
    fun newChat() {
        showingAgent?.let { closeAgent() }
        chats.entries.firstOrNull { it.key != selection && it.value.isUnsent }?.let {
            selection = it.key
            return
        }
        val chat = ChatModel(this)
        chats[chat.key] = chat
        selection = chat.key
    }

    fun chat(id: String): ChatModel = chats.getOrPut(id) { ChatModel(this, conversationId = id) }

    /** Opens a conversation (from a push, say), whether or not the list has it yet. */
    fun open(conversationId: String) {
        selection = conversationId
        showingSettings = false
        showingOutcome = null
        scope.launch { refresh() }
    }

    /**
     * The selection moved away from `id` (a conversation's, or a draft's key). A private chat ends
     * there: it is deleted on the server, a response still being written included, since no list
     * leads back to it. One that was never sent is only dropped. A draft that just became a
     * conversation is no longer under its key (see [chatDidStart]), so it is left alone.
     */
    private fun left(id: String) {
        val chat = chats[id]?.takeIf { it.isPrivate } ?: return
        chats.remove(id)
        chat.stopStreaming()
        otherConversations.remove(id)
        val conversationId = chat.conversationId ?: return
        val client = client ?: return
        scope.launch {
            // If this fails (no connection), the server deletes the chat itself once it has been idle.
            try {
                client.delete(conversationId)
            } catch (e: CancellationException) {
                throw e
            } catch (_: Exception) {
            }
        }
    }

    /** Called when a draft chat's conversation is created: from now on it has an id. */
    fun chatDidStart(chat: ChatModel, conversationId: String) {
        chats.remove(chat.key)
        chats[conversationId] = chat
        if (selection == chat.key) selection = conversationId
        scope.launch { refresh() }
    }

    /** A chat's turn ended while it was open and the app in front. */
    fun turnDidEnd(conversationId: String) {
        scope.launch { refresh() }
        if (inForeground && selection == conversationId) markSeen(conversationId)
    }

    /** Whether a notification for `conversationId` would tell the user what is already in front of them. */
    fun isShowing(conversationId: String): Boolean = inForeground && selection == conversationId
}
