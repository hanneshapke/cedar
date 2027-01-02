import Foundation
import Observation
import SwiftUI

/// What the sidebar lists: today as a river (what Cedar did, is doing and will do), the
/// conversations, the starred ones (chats and agents' runs), or the agents and what they did.
enum SidebarMode: Hashable {
    case today, chats, starred, agents
}

/// What the sidebar's Agents list shows: the agents, or the latest runs of all of them.
enum AgentsTab: Hashable {
    case agents, activity
}

/// App-wide state: settings, the conversation list, the starred conversations, the agents, the
/// inbox count, and the open chats.
@MainActor
@Observable
final class AppModel {
    private(set) var settings: ServerSettings
    private(set) var conversations: [Conversation] = []
    private(set) var models: [ModelInfo] = []
    /// Whether people choose the model (see `ModelList`); off, the server does and the pickers are hidden.
    private(set) var modelSelection = true
    /// How many finished responses nobody has looked at (the bell in the web UI).
    private(set) var inboxUnread = 0
    private(set) var isRefreshing = false
    var listError: String?
    var sidebarMode: SidebarMode = .today
    var agentsTab: AgentsTab = .agents
    /// The agents, enabled first, as the server lists them.
    private(set) var agents: [Agent] = []
    /// The server's limits and the defaults an agent gets when it sets none.
    private(set) var agentLimits = AgentList.Limits()
    /// An agent's runs, newest first, once its detail loaded them.
    private(set) var agentRuns: [String: [AgentRun]] = [:]
    /// The outbox: what runs would have sent or changed in the person's accounts and held for
    /// them instead (`/api/outbox`), newest first. The Agents list shows it; nothing in it
    /// happens until they approve it.
    private(set) var outbox: [OutboxItem] = []
    /// Held calls by id, as last heard of: the list's, and those a conversation's cards asked about.
    private(set) var heldCalls: [String: OutboxItem] = [:]
    /// The ids of held calls the server no longer has (their run was deleted).
    private(set) var goneHeldCalls: Set<String> = []
    @ObservationIgnored private var loadingHeldCalls: Set<String> = []
    /// The agents with a finished run nobody has looked at, and how many runs that is.
    private(set) var unreadAgents: Set<String> = []
    private(set) var agentsUnread = 0
    private(set) var agentsLoaded = false
    var agentError: String?
    /// Today as a river (`/api/timeline`), once loaded: what Cedar did, what is going or waits
    /// on the person, and the agents due next.
    private(set) var timeline: Timeline?
    var todayError: String?
    /// The day the river shows (`YYYY-MM-DD`); `nil` is today.
    private(set) var todayDay: String?
    /// What else a search found beside conversations (agents, memories, record sets); `nil`
    /// while nothing is searched, or on a server from before `/api/search`.
    private(set) var searchExtras: SearchExtras?
    /// A webhook agent's secret, which the server tells once: when the agent is made or the
    /// secret replaced. Kept until the agent's detail has shown it.
    private(set) var agentSecrets: [String: String] = [:]
    /// The latest runs of every agent, newest first, as far as they are loaded; `activityNext`
    /// asks for the page after them.
    private(set) var activity: [ActivityItem] = []
    private(set) var activityNext: String?
    private(set) var activityLoaded = false
    private(set) var isLoadingActivity = false
    var activityError: String?
    /// The agent each conversation that is a run belongs to, as its chat loaded it.
    private(set) var conversationAgents: [String: AgentRef] = [:]
    /// Starred conversations, most recently starred first, chats and agents' runs alike. Stars
    /// are kept by the server, so they are the same on the web, the desktop app and here.
    private(set) var starred: [Conversation] = []
    private(set) var starredLoaded = false
    var starredError: String?
    /// What the list's search field holds. While it holds something, the list shows what the
    /// server found for it instead of Chats, Starred or Agents.
    var searchText = ""
    /// The conversations found for `searchQuery`, chats and agents' runs alike, most recently
    /// active first; `nil` until the first answer.
    private(set) var searchResults: [Conversation]?
    var searchError: String?
    /// What is searched for: `searchText` without the space around it.
    var searchQuery: String { searchText.trimmingCharacters(in: .whitespacesAndNewlines) }
    var isSearching: Bool { !searchQuery.isEmpty }
    /// The server has `/api/memory` (its `/api/config` says so); Settings shows Memory only then.
    private(set) var serverHasMemory = false
    /// What cedar remembers about the user, oldest first, once loaded (Settings → Memory), as
    /// `memoryFilter` says; and the profile it reads before every reply.
    private(set) var memoryItems: [MemoryItem] = []
    private(set) var memoryProfile: MemoryProfile?
    /// How many active memories there are of every kind, whatever `memoryFilter` shows: the
    /// count on the Settings row.
    private(set) var memoryTotal: Int?
    var memoryFilter: MemoryFilter = .about
    private(set) var memoryLoaded = false
    var memoryError: String?
    /// False when the chat server's cedar has no memory yet.
    private(set) var memorySupported = true
    private(set) var memoryLimits: MemoryList.Limits?
    /// The server has `/api/records` (its `/api/config` says so); Settings shows Records only then.
    private(set) var serverHasRecords = false
    /// The sets of records cedar keeps for the user, once loaded (Settings → Records).
    private(set) var recordSets: [RecordSet] = []
    private(set) var recordsLoaded = false
    var recordsError: String?
    /// False when the chat server's cedar has no records yet.
    private(set) var recordsSupported = true
    private(set) var recordsLimits: RecordsList.Limits?
    /// The server has `/api/credentials` (its `/api/config` says so); Settings shows Credentials only then.
    private(set) var serverHasCredentials = false
    /// The keys and logins Cedar may use, without their values, once loaded (Settings → Credentials).
    private(set) var credentials: CredentialsList?
    private(set) var credentialsError: String?
    /// The server has `/api/egress` (its `/api/config` says so); Settings shows External Requests only then.
    private(set) var serverHasEgress = false
    /// What was sent to outside APIs for the user, newest first, as far as it is loaded
    /// (Settings → External Requests).
    private(set) var egressCalls: [EgressCall] = []
    /// Where the next page starts; nil when everything is loaded.
    private(set) var egressNextBefore: Int64?
    private(set) var egressLoaded = false
    var egressError: String?
    /// False when the chat server's cedar doesn't list its own requests yet.
    private(set) var egressSupported = true
    /// False when the server keeps no list.
    private(set) var egressRecording = true
    /// How long the server keeps an entry.
    private(set) var egressKeepDays = 30
    /// The server can send conversations to a corpus (`/api/config` says so); Settings shows Contribute only then.
    private(set) var serverHasContributions = false
    /// The server has private chats (`/api/config` says so); a new chat offers one only then.
    private(set) var serverHasPrivateChats = false
    /// The server has encryption at rest and the lock (`/api/vault`); Settings offers it.
    private(set) var serverHasVault = false

    // The lock: see "MARK: The lock".
    /// The server is locked (its data is encrypted at rest, and nobody has entered the password
    /// since it started): the lock screen covers the app until it is unlocked, here or elsewhere.
    private(set) var locked = false
    /// An unlock is on its way (the servers restart, which takes a few seconds).
    private(set) var unlocking = false
    var unlockError: String?
    /// Encryption as the server has it, for Settings; nil until read.
    private(set) var vault: VaultStatus?
    var vaultError: String?
    /// Just unlocked with the password, on a device that could use Face ID instead: the
    /// password, held until the offer to enroll is answered.
    private(set) var biometricOffer: String?
    /// Bumped when this device's enrollment changes, so views read `unlocksWithBiometrics` again.
    private(set) var enrollmentVersion = 0
    /// The recovery key is on screen after turning encryption on: the lock screen waits for it to
    /// be seen, since covering Settings would close it, and it is shown only once.
    var showingRecoveryKey = false
    @ObservationIgnored private var lockWatch: Task<Void, Never>?
    @ObservationIgnored private var lockObserver: NSObjectProtocol?
    private(set) var contributionSettings: ContributionSettings?
    private(set) var contributions: [Contribution] = []
    var contributionsError: String?
    /// Conversations the list leaves out (an agent's runs), as their chats loaded them.
    private var otherConversations: [String: Conversation] = [:]
    /// The selected conversation id, or a draft chat's key.
    var selection: String?
    /// Which column a compact (iPhone) split view shows.
    var compactColumn: NavigationSplitViewColumn = .sidebar
    var showingSettings = false
    /// Whether the feature tour was seen (or skipped); a new install shows it after the language.
    private(set) var tourSeen: Bool
    /// Whether the app is in front; a response that ends while it is not stays unread.
    var isActive = true

    /// Chats are kept while the app runs, so a response keeps streaming when you look elsewhere.
    /// Not observed: it is filled lazily while views are built.
    @ObservationIgnored private var chats: [String: ChatModel] = [:]
    @ObservationIgnored private var noticesTask: Task<Void, Never>?
    @ObservationIgnored private var modelsLoaded = false

    init() {
        settings = ServerSettings.load()
        tourSeen = UserDefaults.standard.bool(forKey: "tourSeen")
        showingSettings = !settings.isConfigured
        // Any request that finds the server locked brings up the lock screen.
        lockObserver = NotificationCenter.default.addObserver(forName: .cedarLocked, object: nil, queue: .main) { [weak self] _ in
            MainActor.assumeIsolated { self?.becameLocked() }
        }
    }

    /// The tour ended. On a new install, Settings opens next so the server can be entered.
    func finishTour() {
        tourSeen = true
        UserDefaults.standard.set(true, forKey: "tourSeen")
        if !ServerSettings.isSaved() { showingSettings = true }
    }

    var client: ChatClient? { try? ChatClient(settings: settings) }

    func updateSettings(_ new: ServerSettings) {
        let serverChanged = !new.sameServer(as: settings)
        let old = settings
        new.save()
        settings = new
        if serverChanged {
            chats.values.forEach { $0.stopStreaming() }
            chats = [:]
            conversations = []
            otherConversations = [:]
            searchText = ""
            searchResults = nil
            searchError = nil
            starred = []
            starredLoaded = false
            agents = []
            outbox = []
            heldCalls = [:]
            goneHeldCalls = []
            agentLimits = AgentList.Limits()
            agentRuns = [:]
            unreadAgents = []
            agentsUnread = 0
            agentsLoaded = false
            agentError = nil
            timeline = nil
            todayError = nil
            todayDay = nil
            searchExtras = nil
            agentSecrets = [:]
            agentsTab = .agents
            activity = []
            activityNext = nil
            activityLoaded = false
            activityError = nil
            conversationAgents = [:]
            models = []
            modelSelection = true
            modelsLoaded = false
            serverHasMemory = false
            serverHasContributions = false
            serverHasPrivateChats = false
            serverHasVault = false
            vault = nil
            locked = false
            lockWatch?.cancel()
            contributionSettings = nil
            contributions = []
            contributionsError = nil
            memoryItems = []
            memoryProfile = nil
            memoryTotal = nil
            memoryFilter = .about
            memoryLoaded = false
            memoryError = nil
            memorySupported = true
            memoryLimits = nil
            serverHasRecords = false
            recordSets = []
            recordsLoaded = false
            recordsError = nil
            recordsSupported = true
            recordsLimits = nil
            serverHasCredentials = false
            credentials = nil
            credentialsError = nil
            serverHasEgress = false
            egressCalls = []
            egressNextBefore = nil
            egressLoaded = false
            egressError = nil
            egressSupported = true
            egressRecording = true
            selection = nil
            inboxUnread = 0
            PushRegistrar.shared?.serverChanged(from: old, to: new)
            // A new server doesn't know the language yet.
            if LanguageStore.shared.hasChosen { localePending = true }
        }
        start()
    }

    /// Begins following the server: the list, the inbox, and the live notices.
    func start() {
        Task { await refresh() }
        startNotices()
        syncLocale()
    }

    // MARK: Language

    /// Picks the interface language (`nil` follows the device), on first launch or in Settings,
    /// and tells the server.
    func chooseLanguage(_ tag: String?) {
        let first = !LanguageStore.shared.hasChosen
        LanguageStore.shared.choose(tag)
        localePending = true
        syncLocale()
        // Asking for notifications waited for the language to be picked.
        if first, settings.isConfigured {
            Task { await PushRegistrar.shared?.requestAuthorization() }
        }
    }

    /// Whether the server has yet to hear the language picked, kept across launches.
    private var localePending: Bool {
        get { UserDefaults.standard.bool(forKey: "localePending") }
        set { UserDefaults.standard.set(newValue, forKey: "localePending") }
    }

    /// Sends the picked language to the server (`PUT /api/settings/locale`), for its agents' runs
    /// and notifications. Not fatal when it fails: it is sent again on the next launch or change of
    /// server, and messages carry the language anyway.
    private func syncLocale() {
        guard localePending, LanguageStore.shared.hasChosen, let client else { return }
        let tag = LanguageStore.shared.chosenTag
        Task {
            do {
                try await client.setLocale(tag)
                // A later pick sends its own.
                if LanguageStore.shared.chosenTag == tag { localePending = false }
            } catch {
                print("could not send the language: \(error.localizedDescription)")
            }
        }
    }

    // MARK: Memory

    func refreshMemory() async {
        guard let client else { return }
        do {
            let filter = memoryFilter
            async let total = try? client.memoryCount()
            let list = try await client.memory(filter)
            memoryTotal = await total ?? nil
            // The filter may have changed while the request was out; that refresh is on its way.
            guard filter == memoryFilter else { return }
            memorySupported = list.supported
            memoryItems = list.items
            memoryProfile = list.profile
            memoryLimits = list.limits
            memoryLoaded = true
            memoryError = nil
        } catch is CancellationError {
        } catch let error as URLError where error.code == .cancelled {
        } catch {
            memoryError = error.localizedDescription
        }
    }

    /// Forgets one memory at once (no Save): the next message, in any conversation, goes without it.
    func deleteMemory(_ item: MemoryItem) async throws {
        guard let client else { throw ChatError.notConfigured }
        do {
            try await client.deleteMemory(id: item.id)
        } catch let error as ChatError where error.status == 404 {
            // Already gone (another device).
        }
        memoryItems.removeAll { $0.id == item.id }
        await refreshMemoryTotal()
    }

    /// Recounts the memories of every kind after one was removed, archived or restored.
    private func refreshMemoryTotal() async {
        guard let client else { return }
        if let total = try? await client.memoryCount() { memoryTotal = total }
    }

    func deleteAllMemory() async throws {
        guard let client else { throw ChatError.notConfigured }
        try await client.deleteAllMemory()
        memoryItems = []
        memoryProfile = nil
        memoryTotal = 0
    }

    /// Pins, unpins, archives or restores one memory at once. A row that leaves the list being
    /// shown (archived from the active list, restored from the archive) is dropped from it.
    func updateMemory(_ item: MemoryItem, pinned: Bool? = nil, archived: Bool? = nil) async throws {
        guard let client else { throw ChatError.notConfigured }
        let updated = try await client.updateMemory(id: item.id, MemoryChange(pinned: pinned, archived: archived))
        if updated.isActive == memoryFilter.archived {
            memoryItems.removeAll { $0.id == item.id }
        } else if let i = memoryItems.firstIndex(where: { $0.id == item.id }) {
            memoryItems[i] = updated
        }
        if archived != nil { await refreshMemoryTotal() }
    }

    /// Writes the profile by hand; it then stays as written until changed or cleared here.
    func saveMemoryProfile(_ text: String) async throws {
        guard let client else { throw ChatError.notConfigured }
        memoryProfile = try await client.setMemoryProfile(text)
    }

    /// What Cedar remembers as a network, with the archive when asked (Settings → Memory → Graph).
    func memoryGraph(archived: Bool) async throws -> MemoryGraph {
        guard let client else { throw ChatError.notConfigured }
        return try await client.memoryGraph(archived: archived)
    }

    /// Everything Cedar remembers, encrypted to `passphrase`, as the bytes of the file to save.
    func exportMemory(passphrase: String) async throws -> Data {
        guard let client else { throw ChatError.notConfigured }
        return try await client.exportMemory(passphrase: passphrase)
    }

    /// Brings an export file back and shows the result.
    func importMemory(encrypted: String, passphrase: String) async throws -> MemoryImported {
        guard let client else { throw ChatError.notConfigured }
        let imported = try await client.importMemory(encrypted: encrypted, passphrase: passphrase)
        await refreshMemory()
        return imported
    }

    // MARK: Credentials

    func refreshCredentials() async {
        guard let client else { return }
        do {
            credentials = try await client.credentials()
            credentialsError = nil
        } catch is CancellationError {
        } catch let error as URLError where error.code == .cancelled {
        } catch {
            credentialsError = error.localizedDescription
        }
    }

    /// Saves the form, its secrets sealed where this device can.
    func saveCredential(_ draft: CredentialDraft) async throws {
        guard let client else { throw ChatError.notConfigured }
        try await client.saveCredential(draft)
        await refreshCredentials()
    }

    func deleteCredential(_ credential: Credential) async throws {
        guard let client else { throw ChatError.notConfigured }
        do {
            try await client.deleteCredential(id: credential.id)
        } catch let error as ChatError where error.status == 404 {
            // Already gone (another device).
        }
        credentials?.credentials.removeAll { $0.id == credential.id }
    }

    /// Takes back every "always allow" given for it.
    func askAgain(for credential: Credential) async throws {
        guard let client else { throw ChatError.notConfigured }
        try await client.forgetCredentialGrants(id: credential.id)
    }

    func loadCredentialLog(server: Bool, before: Int64? = nil) async throws -> CredentialLog {
        guard let client else { throw ChatError.notConfigured }
        return try await client.credentialLog(server: server, before: before)
    }

    /// Reads a credential's values back, for the password that unlocks Cedar or its recovery key:
    /// whichever `secret` is. The values go to the caller and nowhere else.
    func revealCredential(_ credential: Credential, secret: String) async throws -> RevealedCredential {
        guard let client else { throw ChatError.notConfigured }
        do {
            return try await client.revealCredential(id: credential.id, proof: .password(secret))
        } catch let error as ChatError where error.isWrongCredential && CredentialProof.looksLikeRecoveryKey(secret) {
            // Only what could be a recovery key is tried as one: each try counts as a guess.
            return try await client.revealCredential(id: credential.id, proof: .recoveryKey(secret))
        }
    }

    /// The same with Face ID, if this device is enrolled to unlock Cedar; `nil` when it can't be
    /// used or the person chose the password.
    func revealCredentialWithBiometrics(_ credential: Credential) async throws -> RevealedCredential? {
        guard let client, let enrollment = DeviceUnlock.enrollment(server: serverKey) else { return nil }
        let secret: String?
        do {
            secret = try await DeviceUnlock.secret(
                for: enrollment,
                reason: L10n.string("Shows the saved values on this device"),
                fallback: L10n.string("Use Password")
            )
        } catch {
            // The faces or fingers changed, or the check failed for good: the password it is.
            enrollmentVersion += 1
            return nil
        }
        guard let secret else { return nil }
        do {
            return try await client.revealCredential(id: credential.id, proof: .device(id: enrollment.deviceId, secret: secret))
        } catch let error as ChatError where error.isWrongCredential {
            // The server no longer knows this device (removed in the browser).
            DeviceUnlock.forget()
            enrollmentVersion += 1
            return nil
        }
    }

    // MARK: Records

    func refreshRecords() async {
        guard let client else { return }
        do {
            let list = try await client.records()
            recordsSupported = list.supported
            recordSets = list.sets
            recordsLimits = list.limits
            recordsLoaded = true
            recordsError = nil
        } catch is CancellationError {
        } catch let error as URLError where error.code == .cancelled {
        } catch {
            recordsError = error.localizedDescription
        }
    }

    /// One set's rows, for its screen.
    func loadRecordSet(_ name: String) async throws -> RecordSetDetail {
        guard let client else { throw ChatError.notConfigured }
        return try await client.recordSet(name: name)
    }

    /// Deletes one set at once (no Save): the next message, in any conversation, goes without it.
    func deleteRecordSet(_ set: RecordSet) async throws {
        guard let client else { throw ChatError.notConfigured }
        do {
            try await client.deleteRecordSet(name: set.name)
        } catch let error as ChatError where error.status == 404 {
            // Already gone (another device).
        }
        recordSets.removeAll { $0.id == set.id }
    }

    func deleteAllRecords() async throws {
        guard let client else { throw ChatError.notConfigured }
        try await client.deleteAllRecords()
        recordSets = []
    }

    // MARK: External requests

    /// Loads the newest page, or with `more` the one after what is loaded.
    func refreshEgress(more: Bool = false) async {
        guard let client else { return }
        if more && egressNextBefore == nil { return }
        do {
            let page = try await client.egress(before: more ? egressNextBefore : nil)
            egressCalls = more ? egressCalls + page.calls : page.calls
            egressNextBefore = page.nextBefore
            egressSupported = page.supported
            egressRecording = page.recording
            egressKeepDays = page.keepDays
            egressLoaded = true
            egressError = nil
        } catch is CancellationError {
        } catch let error as URLError where error.code == .cancelled {
        } catch {
            egressError = error.localizedDescription
        }
    }

    /// Switches a tool off, or back on, at once (no Save): from the next message on Cedar goes
    /// without it, in the user's conversations and agents.
    func setToolOff(_ tool: String, off: Bool) async throws {
        guard let client else { throw ChatError.notConfigured }
        try await client.setToolOff(name: tool, off: off)
        for index in egressCalls.indices where egressCalls[index].tool == tool {
            egressCalls[index].toolOff = off
        }
    }

    /// Forgets the list; tools that were switched off stay off.
    func clearEgress() async throws {
        guard let client else { throw ChatError.notConfigured }
        try await client.clearEgress()
        egressCalls = []
        egressNextBefore = nil
    }

    // MARK: Contributing a conversation

    func refreshContributions(askCorpus: Bool = false) async {
        guard let client else { return }
        do {
            contributionSettings = try await client.contributionSettings()
            contributions = try await (askCorpus ? client.refreshContributions() : client.contributions())
            contributionsError = nil
        } catch is CancellationError {
        } catch let error as URLError where error.code == .cancelled {
        } catch {
            contributionsError = error.localizedDescription
        }
    }

    func updateContributionSettings(_ patch: ContributionSettingsPatch) async throws {
        guard let client else { throw ChatError.notConfigured }
        contributionSettings = try await client.updateContributionSettings(patch)
    }

    func withdrawContribution(id: String) async throws {
        guard let client else { throw ChatError.notConfigured }
        let updated = try await client.withdrawContribution(id: id)
        contributions = contributions.map { $0.id == id ? updated : $0 }
    }

    func contributionPreview(conversationId: String, reasoning: Bool, fetched: Bool) async throws -> ContributionPreview {
        guard let client else { throw ChatError.notConfigured }
        return try await client.contributionPreview(conversationId: conversationId, reasoning: reasoning, fetched: fetched)
    }

    func sendContribution(conversationId: String, bundle: JSONValue) async throws -> Contribution {
        guard let client else { throw ChatError.notConfigured }
        let receipt = try await client.sendContribution(conversationId: conversationId, bundle: bundle)
        contributions.insert(receipt, at: 0)
        return receipt
    }

    func rateTurn(turnId: String, rating: Int?) async throws {
        guard let client else { throw ChatError.notConfigured }
        _ = try await client.rateTurn(turnId: turnId, rating: rating)
    }

    // MARK: Conversations

    func refresh() async {
        guard let client else {
            listError = ChatError.notConfigured.errorDescription
            return
        }
        isRefreshing = true
        defer { isRefreshing = false }
        do {
            async let list = client.conversations()
            async let inbox = client.inbox()
            async let stars = client.starred()
            conversations = try await list
            let box = try await inbox
            take(box)
            listError = nil
            do {
                starred = try await stars
                starredLoaded = true
                starredError = nil
            } catch is CancellationError {
            } catch let error as URLError where error.code == .cancelled {
            } catch {
                starredError = error.localizedDescription
            }
            if !modelsLoaded {
                modelsLoaded = true
                let list = try? await client.modelList()
                models = list?.models ?? []
                modelSelection = list?.selection ?? true
                let config = try? await client.config()
                serverHasMemory = config?.memory ?? false
                serverHasRecords = config?.records ?? false
                serverHasCredentials = config?.credentials ?? false
                serverHasEgress = config?.egress ?? false
                serverHasContributions = config?.contributions ?? false
                serverHasPrivateChats = config?.privateChats ?? false
                serverHasVault = config?.vault ?? false
            }
        } catch is CancellationError {
        } catch {
            listError = error.localizedDescription
        }
        if sidebarMode == .agents { await refreshAgentsList() }
        // Whatever the list shows: the switch counts what needs the person on Today.
        await refreshToday()
        if isSearching { await search() }
    }

    /// Asks the server for the conversations that match the search field: their titles and
    /// everything said in them are searched. An answer that comes after the field changed is dropped.
    func search() async {
        let query = searchQuery
        guard !query.isEmpty else {
            searchResults = nil
            searchExtras = nil
            searchError = nil
            return
        }
        guard let client else {
            searchError = ChatError.notConfigured.errorDescription
            return
        }
        do {
            let found = try await client.search(query: query)
            // What else has the words; a server from before it, or one that fails, has none.
            // Both are shown together, so "nothing found" isn't said before the rest is in.
            let extras = try? await client.searchExtras(query: query)
            guard query == searchQuery else { return }
            searchResults = found
            searchExtras = extras
            searchError = nil
        } catch is CancellationError {
        } catch let error as URLError where error.code == .cancelled {
        } catch {
            guard query == searchQuery else { return }
            searchError = error.localizedDescription
        }
    }

    private func take(_ inbox: Inbox) {
        inboxUnread = inbox.unread
        let runs = inbox.items.compactMap(\.scheduleId)
        agentsUnread = runs.count
        unreadAgents = Set(runs)
    }

    func conversation(id: String) -> Conversation? {
        conversations.first { $0.id == id } ?? otherConversations[id] ?? starred.first { $0.id == id }
            ?? searchResults?.first { $0.id == id }
    }

    /// A chat loaded its conversation. One the list leaves out is kept here, so its title shows
    /// and opening it marks it seen; `agent` is the agent whose run it is.
    func remember(_ conversation: Conversation, agent: AgentRef? = nil) {
        if let agent, conversationAgents[conversation.id] != agent {
            conversationAgents[conversation.id] = agent
        }
        guard !conversations.contains(where: { $0.id == conversation.id }) else { return }
        let isNew = otherConversations[conversation.id] == nil
        otherConversations[conversation.id] = conversation
        guard selection == conversation.id else { return }
        if isNew, conversation.scheduleId != nil, sidebarMode == .chats, !isSearching {
            // Opened from a push, say: show where it belongs. One opened from Starred or from a
            // search stays there.
            sidebarMode = .agents
            Task { await refreshAgentsList() }
        }
        if isActive { markSeen(conversationId: conversation.id) }
    }

    /// The agent whose run a conversation is, for the badge in its chat: as the server named
    /// it, or from what the lists know on a server that doesn't.
    func agent(ofConversation id: String) -> AgentRef? {
        if let known = conversationAgents[id] { return known }
        guard let conversation = conversation(id: id), let agentId = conversation.scheduleId else { return nil }
        let title = agents.first { $0.id == agentId }?.title ?? conversation.scheduleTitle ?? L10n.string("Agent")
        return AgentRef(id: agentId, title: title)
    }

    func title(for conversation: Conversation) -> String {
        conversation.displayTitle
    }

    /// Whether a response is running in the conversation, as far as an open chat knows.
    func isActive(conversationId: String) -> Bool {
        chats[conversationId]?.isActive ?? false
    }

    func rename(_ conversation: Conversation, to title: String) async throws {
        guard let client else { throw ChatError.notConfigured }
        let updated = try await client.rename(conversationId: conversation.id, title: title)
        replace(updated)
    }

    func isStarred(conversationId: String) -> Bool {
        if starredLoaded { return starred.contains { $0.id == conversationId } }
        return conversation(id: conversationId)?.isStarred ?? false
    }

    /// Stars or unstars a conversation (a chat or an agent's run) for every device. The lists
    /// change at once and go back if the server refuses.
    func setStarred(conversationId: String, _ on: Bool) async throws {
        guard let client else { throw ChatError.notConfigured }
        let before = starred
        if on, !starred.contains(where: { $0.id == conversationId }), var known = conversation(id: conversationId) {
            known.starredAt = .now
            starred.insert(known, at: 0)
        } else if !on {
            starred.removeAll { $0.id == conversationId }
        }
        do {
            let updated = try await client.setStarred(conversationId: conversationId, starred: on)
            replace(updated)
            // For the agent's title, and anything starred elsewhere in the meantime.
            if let fresh = try? await client.starred() { starred = fresh }
        } catch {
            starred = before
            throw error
        }
    }

    /// Deletes the conversation and its runs on cedar. The server refuses while a response is
    /// running.
    func delete(_ conversation: Conversation) async throws {
        guard let client else { throw ChatError.notConfigured }
        try await client.delete(conversationId: conversation.id)
        chats.removeValue(forKey: conversation.id)?.stopStreaming()
        conversations.removeAll { $0.id == conversation.id }
        starred.removeAll { $0.id == conversation.id }
        searchResults?.removeAll { $0.id == conversation.id }
        if selection == conversation.id {
            selection = nil
            compactColumn = .sidebar
        }
        await refresh()
    }

    /// The conversation has been looked at: its responses leave the inbox.
    func markSeen(conversationId: String) {
        guard let client, let current = conversation(id: conversationId), current.unread || current.needsAnswer else { return }
        Task {
            if let updated = try? await client.markSeen(conversationId: conversationId) {
                replace(updated)
                if let inbox = try? await client.inbox() { take(inbox) }
                if let agentId = updated.scheduleId {
                    if agentRuns[agentId] != nil { await loadAgent(id: agentId) }
                    if sidebarMode == .agents { await refreshAgentsList() }
                }
            }
        }
    }

    private func replace(_ conversation: Conversation) {
        if let index = conversations.firstIndex(where: { $0.id == conversation.id }) {
            conversations[index] = conversation
        } else if otherConversations[conversation.id] != nil {
            otherConversations[conversation.id] = conversation
        }
        if let index = starred.firstIndex(where: { $0.id == conversation.id }) {
            // The list's copy carries the agent's title, which other responses don't.
            var updated = conversation
            updated.scheduleTitle = updated.scheduleTitle ?? starred[index].scheduleTitle
            starred[index] = updated
        }
        if let index = searchResults?.firstIndex(where: { $0.id == conversation.id }), let found = searchResults?[index] {
            // The result's copy carries the passage that matched and the schedule's title.
            var updated = conversation
            updated.scheduleTitle = updated.scheduleTitle ?? found.scheduleTitle
            updated.snippet = found.snippet
            searchResults?[index] = updated
        }
    }

    // MARK: Today

    /// Reads today's river. What it lists as held for approval is kept for the cards to show.
    func refreshToday() async {
        guard let client else {
            todayError = ChatError.notConfigured.errorDescription
            return
        }
        do {
            let day = todayDay
            let fresh = try await client.timeline(day: day)
            // Another day was picked while this one was read.
            guard day == todayDay else { return }
            timeline = fresh
            todayError = nil
            // A day that turned out to be today is today: it then follows the date.
            if fresh.today { todayDay = nil }
            for held in fresh.outbox { heldCalls[held.item.id] = held.item }
        } catch is CancellationError {
        } catch let error as URLError where error.code == .cancelled {
        } catch let error as ChatError where error.status == 404 {
            todayError = L10n.string("This Cedar is from before Today. Update Cedar on your computer to use it.")
        } catch {
            todayError = error.localizedDescription
        }
    }

    /// Moves the river `offset` days from the day it shows, and reads that day.
    func moveToday(by offset: Int) async {
        guard let shown = timeline?.day, let day = Timeline.day(shown, offsetBy: offset) else { return }
        todayDay = day
        await refreshToday()
    }

    /// Back to today's river.
    func backToToday() async {
        todayDay = nil
        await refreshToday()
    }

    /// Agrees to a plan a response waits on, as cedar proposed it, then reads the river again.
    func agreePlan(turnId: String, steps: [PlanStep]) async throws {
        guard let client else { throw ChatError.notConfigured }
        try await client.answerPlan(turnId: turnId, steps: steps)
        await refreshToday()
    }

    /// Whether the model new messages go to takes images: the one picked in Settings, or the
    /// server's default; while the server picks the model, whether any model does (an image then
    /// goes to one that takes it). PDFs and Office files go with any model.
    var acceptsImages: Bool {
        guard modelSelection else { return models.contains(where: \.multimodal) }
        let model = settings.model.isEmpty
            ? models.first(where: \.isDefault)
            : models.first(where: { $0.id == settings.model })
        return model?.multimodal ?? false
    }

    /// What When a sentence asks for, read by Cedar, for the ask's sheet to fill in.
    func readAsk(_ text: String) async throws -> AskReading {
        guard let client else { throw ChatError.notConfigured }
        return try await client.readAsk(content: text)
    }

    /// Sends `text` as the conversation's next message and opens the conversation, where the
    /// reply streams. Throws what the chat says when the server didn't take it.
    func keepGoing(conversationId: String, text: String) async throws {
        let model = chat(for: conversationId)
        guard await model.send(text: text) else {
            throw TodayError(message: model.errorMessage ?? L10n.string("Cedar is still answering in this conversation."))
        }
        open(conversationId: conversationId)
    }

    /// Allows or denies a risky call a response waits on, then reads the river again.
    func decideApproval(turnId: String, approvalId: String, allow: Bool) async throws {
        guard let client else { throw ChatError.notConfigured }
        try await client.decideApproval(turnId: turnId, approvalId: approvalId, decision: allow ? "allow" : "deny")
        await refreshToday()
    }

    /// Sends an ask. One that runs now opens as its conversation; one that became an agent joins
    /// the agents and shows under Ahead.
    @discardableResult
    func ask(_ draft: AskDraft) async throws -> AskAnswer {
        guard let client else { throw ChatError.notConfigured }
        let body = draft.body(
            locale: LanguageStore.shared.effectiveTag,
            // While the server picks the model, a pick saved earlier is not sent.
            model: settings.model.isEmpty || !modelSelection ? nil : settings.model,
            reasoning: settings.reasoning.isEmpty || !modelSelection ? nil : settings.reasoning,
            plan: settings.plan.isEmpty ? nil : settings.plan,
            planConfirm: settings.planConfirm.isEmpty ? nil : settings.planConfirm,
            checkMinutes: agentLimits.checkMinutes)
        let answer = try await client.ask(body)
        if let agent = answer.agent { take(agent) }
        if let conversation = answer.conversation {
            // A private chat is in no list: its chat needs to know it before it loads.
            if conversation.isPrivate { remember(conversation) }
            open(conversationId: conversation.id)
        } else {
            await refreshToday()
        }
        return answer
    }

    /// What one ask came to, for its page.
    func outcome(turnId: String) async throws -> AskOutcome {
        guard let client else { throw ChatError.notConfigured }
        return try await client.outcome(turnId: turnId)
    }

    /// Forgets one memory an outcome lists; it applies from the next message on.
    func forgetMemory(id: String) async throws {
        guard let client else { throw ChatError.notConfigured }
        do {
            try await client.deleteMemory(id: id)
        } catch let error as ChatError where error.status == 404 {
            // Already gone (another device).
        }
        memoryItems.removeAll { $0.id == id }
    }

    /// Sets up or dismisses a follow-up an outcome shows; answers the decision that stands.
    func decideFollowUp(turnId: String, callId: String, _ followUp: FollowUp, accept: Bool) async throws -> FollowUpDecision {
        guard let client else { throw ChatError.notConfigured }
        let body = accept ? FollowUpBody.accept(followUp) : FollowUpBody.dismiss
        let answer = try await client.decideFollowup(turnId: turnId, callId: callId, body)
        if let agent = answer.agent { take(agent) }
        return answer.followup
    }

    /// Stops a response that is still going.
    func stop(turnId: String) async throws {
        guard let client else { throw ChatError.notConfigured }
        try await client.cancel(turnId: turnId)
        await refreshToday()
    }

    // MARK: Agents

    /// Reads what the sidebar's Agents list shows: the agents, and the activity when that is up.
    func refreshAgentsList() async {
        await refreshAgents()
        if agentsTab == .activity { await refreshActivity() }
    }

    func refreshAgents() async {
        guard let client else { return }
        do {
            let list = try await client.agents()
            agents = list.agents
            agentLimits = list.limits
            agentsLoaded = true
            agentError = nil
        } catch is CancellationError {
            return
        } catch let error as URLError where error.code == .cancelled {
            return
        } catch let error as ChatError where error.status == 404 {
            agentError = L10n.string("This Cedar is from before agents. Update Cedar on your computer to use them.")
            return
        } catch {
            agentError = error.localizedDescription
            return
        }
        let ids = Set(agents.map(\.id))
        agentRuns = agentRuns.filter { ids.contains($0.key) }
        agentSecrets = agentSecrets.filter { ids.contains($0.key) }
        await refreshOutbox()
    }

    // MARK: The outbox

    /// Reads what waits for approval. A server from before the outbox has none to show.
    func refreshOutbox() async {
        guard let client else { return }
        guard let items = try? await client.outbox() else { return }
        outbox = items
        for item in items { heldCalls[item.id] = item }
    }

    /// Asks the server what became of a held call a conversation shows, once.
    func loadHeldCall(id: String) async {
        guard let client, heldCalls[id] == nil, !goneHeldCalls.contains(id), !loadingHeldCalls.contains(id) else { return }
        loadingHeldCalls.insert(id)
        defer { loadingHeldCalls.remove(id) }
        do {
            heldCalls[id] = try await client.outboxItem(id: id)
        } catch let error as ChatError where error.status == 404 {
            goneHeldCalls.insert(id)
        } catch {
            // Asked again the next time the card appears.
        }
    }

    /// Approves a held call, which makes it now exactly as it was written, or discards it.
    /// Throws the server's reason when it refuses, for the card to show; a call that was decided
    /// elsewhere in the meantime is then shown as it is now.
    func decideHeldCall(id: String, approve: Bool) async throws {
        guard let client else { throw ChatError.notConfigured }
        do {
            let item = try await client.decideOutbox(id: id, approve: approve)
            settle(item)
        } catch let error as ChatError where error.status == 409 {
            if let now = try? await client.outboxItem(id: id) { settle(now) }
            throw error
        }
    }

    /// The server's latest word on a held call; one that is settled leaves the outbox.
    private func settle(_ item: OutboxItem) {
        heldCalls[item.id] = item
        if item.isOpen {
            if let index = outbox.firstIndex(where: { $0.id == item.id }) { outbox[index] = item }
        } else {
            outbox.removeAll { $0.id == item.id }
        }
    }

    /// Reads one agent and its runs, for its detail.
    func loadAgent(id: String) async {
        guard let client else { return }
        do {
            let detail = try await client.agent(id: id)
            agentRuns[id] = detail.runs
            take(detail.agent)
        } catch let error as ChatError where error.status == 404 {
            agents.removeAll { $0.id == id }
            agentRuns.removeValue(forKey: id)
            agentSecrets.removeValue(forKey: id)
        } catch is CancellationError {
        } catch let error as URLError where error.code == .cancelled {
        } catch {
            agentError = error.localizedDescription
        }
    }

    /// An agent as the server just answered it: it replaces the list's copy (or joins the
    /// list), and a secret that came with it is kept for its detail to show.
    private func take(_ agent: Agent) {
        if let secret = agent.hook?.secret, !secret.isEmpty {
            agentSecrets[agent.id] = secret
        }
        if let index = agents.firstIndex(where: { $0.id == agent.id }) {
            agents[index] = agent
        } else {
            agents.append(agent)
        }
    }

    /// An agent made outside the form (a follow-up that was set up in a chat) joins the list.
    func agentWasMade(_ agent: Agent) {
        take(agent)
    }

    /// The agent's detail has shown the secret; it isn't kept any longer.
    func forgetSecret(agentId: String) {
        agentSecrets.removeValue(forKey: agentId)
    }

    /// Starts a run now and opens it, so it streams in.
    func runNow(_ agent: Agent) async throws {
        guard let client else { throw ChatError.notConfigured }
        let run = try await client.runAgent(id: agent.id)
        await loadAgent(id: agent.id)
        if agentsTab == .activity { await refreshActivity() }
        if let conversationId = run.conversationId {
            selection = conversationId
            compactColumn = .detail
        }
    }

    func setEnabled(_ agent: Agent, _ enabled: Bool) async throws {
        guard let client else { throw ChatError.notConfigured }
        take(try await client.updateAgent(id: agent.id, AgentBody(enabled: enabled)))
    }

    @discardableResult
    func createAgent(_ body: AgentBody) async throws -> Agent {
        guard let client else { throw ChatError.notConfigured }
        let agent = try await client.createAgent(body)
        take(agent)
        agentsLoaded = true
        return agent
    }

    @discardableResult
    func updateAgent(id: String, _ body: AgentBody) async throws -> Agent {
        guard let client else { throw ChatError.notConfigured }
        let agent = try await client.updateAgent(id: id, body)
        take(agent)
        return agent
    }

    /// Deletes the agent. The server refuses while one of its runs is still going.
    func deleteAgent(_ agent: Agent) async throws {
        guard let client else { throw ChatError.notConfigured }
        do {
            try await client.deleteAgent(id: agent.id)
        } catch let error as ChatError where error.status == 404 {
            // Already gone (another device).
        }
        agents.removeAll { $0.id == agent.id }
        agentRuns.removeValue(forKey: agent.id)
        agentSecrets.removeValue(forKey: agent.id)
        activity.removeAll { $0.run.scheduleId == agent.id }
    }

    /// Replaces a webhook agent's secret; the old one stops working at once.
    func rotateHook(_ agent: Agent) async throws {
        guard let client else { throw ChatError.notConfigured }
        take(try await client.rotateHook(id: agent.id))
    }

    /// Tries a watching trigger out once, with nothing kept.
    func testTrigger(_ trigger: Trigger) async throws -> TriggerTest {
        guard let client else { throw ChatError.notConfigured }
        return try await client.testTrigger(trigger)
    }

    /// Reads the newest page of the activity feed.
    func refreshActivity() async {
        guard let client else { return }
        do {
            let page = try await client.activity()
            activity = page.items
            activityNext = page.nextBefore
            activityLoaded = true
            activityError = nil
        } catch is CancellationError {
        } catch let error as URLError where error.code == .cancelled {
        } catch let error as ChatError where error.status == 404 {
            activityError = L10n.string("This Cedar is from before agents. Update Cedar on your computer to use them.")
        } catch {
            activityError = error.localizedDescription
        }
    }

    /// Reads the page after the runs already loaded.
    func loadMoreActivity() async {
        guard let client, let before = activityNext, !isLoadingActivity else { return }
        isLoadingActivity = true
        defer { isLoadingActivity = false }
        do {
            let page = try await client.activity(before: before)
            let known = Set(activity.map(\.id))
            activity.append(contentsOf: page.items.filter { !known.contains($0.id) })
            activityNext = page.nextBefore
            activityError = nil
        } catch is CancellationError {
        } catch let error as URLError where error.code == .cancelled {
        } catch {
            activityError = error.localizedDescription
        }
    }

    // MARK: The lock

    /// Whether this device unlocks this server with Face ID.
    var unlocksWithBiometrics: Bool {
        _ = enrollmentVersion
        return DeviceUnlock.enrollment(server: serverKey) != nil
    }

    /// The server an enrollment belongs to.
    private var serverKey: String { settings.serverURL.trimmingCharacters(in: .whitespacesAndNewlines) }

    private func becameLocked() {
        guard !locked else { return }
        locked = true
        unlockError = nil
        noticesTask?.cancel()
        noticesTask = nil
        chats.values.forEach { $0.stopStreaming() }
        // Copies of workspace files opened on this device go with the lock.
        try? FileManager.default.removeItem(at: FileManager.default.temporaryDirectory.appendingPathComponent("workspace-files"))
        watchLock()
    }

    /// While locked, follow the server: unlocked elsewhere (a browser, another device) opens here too.
    private func watchLock() {
        lockWatch?.cancel()
        lockWatch = Task { [weak self] in
            while !Task.isCancelled {
                try? await Task.sleep(for: .seconds(3))
                guard let self, self.locked else { return }
                if self.unlocking { continue }
                if let config = try? await self.client?.config(), !config.locked {
                    self.opened()
                }
            }
        }
    }

    /// The server answers again: back to what the app was showing.
    private func opened() {
        locked = false
        unlocking = false
        unlockError = nil
        lockWatch?.cancel()
        lockWatch = nil
        modelsLoaded = false
        start()
    }

    /// Unlocks with the password; on a device that could, then offers Face ID.
    func unlock(password: String) async {
        guard let client, !unlocking else { return }
        unlocking = true
        unlockError = nil
        defer { unlocking = false }
        do {
            try await client.unlock(password: password)
            if await waitUntilOpen(client) {
                if DeviceUnlock.biometry != nil && !unlocksWithBiometrics { biometricOffer = password }
                opened()
            }
        } catch {
            unlockError = describeUnlock(error)
        }
    }

    /// Unlocks with Face ID, if this device is enrolled.
    func unlockWithBiometrics() async {
        guard let client, !unlocking, let enrollment = DeviceUnlock.enrollment(server: serverKey) else { return }
        unlocking = true
        unlockError = nil
        defer { unlocking = false }
        do {
            guard let secret = try await DeviceUnlock.secret(
                for: enrollment,
                reason: L10n.string("Unlock your Cedar's encrypted data"),
                fallback: L10n.string("Use Password")
            ) else { return }
            try await client.unlock(deviceId: enrollment.deviceId, deviceSecret: secret)
            if await waitUntilOpen(client) { opened() }
        } catch DeviceUnlock.Failure.changed {
            enrollmentVersion += 1
            unlockError = L10n.string("The faces or fingerprints on this device changed, so it needs the password once more.")
        } catch DeviceUnlock.Failure.failed(let message) {
            unlockError = message
        } catch let error as ChatError where error.isWrongCredential {
            // The server no longer knows this device (removed in the browser): the password it is.
            DeviceUnlock.forget()
            enrollmentVersion += 1
            unlockError = L10n.string("Cedar no longer knows this device. Enter the password.")
        } catch {
            unlockError = describeUnlock(error)
        }
    }

    /// The servers restart after an unlock, so they are away for a moment: waits for the config
    /// to say it is open (up to two minutes), and says so if it never does.
    private func waitUntilOpen(_ client: ChatClient) async -> Bool {
        for _ in 0..<120 {
            if let config = try? await client.config(), !config.locked { return true }
            try? await Task.sleep(for: .seconds(1))
        }
        unlockError = L10n.string("Cedar took the password but hasn't started yet. Try again in a moment.")
        return false
    }

    private func describeUnlock(_ error: Error) -> String {
        if let error = error as? ChatError, error.isWrongCredential {
            return L10n.string("That's not the password.")
        }
        return error.localizedDescription
    }

    /// The offer after a password unlock was answered: enroll this device, or not.
    func answerBiometricOffer(accept: Bool) async {
        guard let password = biometricOffer else { return }
        biometricOffer = nil
        if accept { _ = await enrollThisDevice(password: password) }
    }

    /// Enrolls this device to unlock with Face ID: a check first, then the server gives it a
    /// secret (for the password), which goes into the Keychain behind Face ID.
    func enrollThisDevice(password: String) async -> Bool {
        guard let client else { return false }
        vaultError = nil
        do {
            let name = DeviceUnlock.biometry?.name ?? "Face ID"
            guard try await DeviceUnlock.confirm(reason: L10n.format("Use %@ to unlock Cedar on this device", name)) else { return false }
            let device = try await client.enrollDevice(name: UIDevice.current.name, password: password)
            try DeviceUnlock.save(server: serverKey, deviceId: device.deviceId, secret: device.deviceSecret)
            enrollmentVersion += 1
            await refreshVault()
            return true
        } catch DeviceUnlock.Failure.failed(let message) {
            vaultError = message
        } catch {
            vaultError = describeUnlock(error)
        }
        return false
    }

    /// Stops unlocking with Face ID: the server forgets this device (it proves it with its own
    /// secret, after Face ID), and so does the device. Forgotten here even when the server can't
    /// be told; it can be removed in the browser then.
    func forgetThisDevice() async {
        guard let enrollment = DeviceUnlock.enrollment(server: serverKey) else { return }
        vaultError = nil
        do {
            // Backed out of Face ID: nothing changes.
            guard let secret = try await DeviceUnlock.secret(
                for: enrollment,
                reason: L10n.string("Cedar forgets this device"),
                fallback: ""
            ) else {
                enrollmentVersion += 1
                return
            }
            try await client?.removeDevice(id: enrollment.deviceId, deviceSecret: secret)
        } catch DeviceUnlock.Failure.changed {
            // Nothing left to prove it with; the browser can remove it.
        } catch {
            vaultError = L10n.string("This device stopped, but Cedar couldn't be told. Remove it in Settings → Encryption in a browser.")
        }
        DeviceUnlock.forget()
        enrollmentVersion += 1
        await refreshVault()
    }

    /// Reads encryption as the server has it, for Settings.
    func refreshVault() async {
        guard let client else { return }
        do {
            vault = try await client.vault()
            vaultError = nil
        } catch is CancellationError {
        } catch {
            vaultError = error.localizedDescription
        }
    }

    /// Locks the server now (the owner only): it restarts locked, and the lock screen comes up.
    func lockNow() async {
        guard let client else { return }
        do {
            try await client.lock()
            showingSettings = false
            becameLocked()
        } catch {
            vaultError = error.localizedDescription
        }
    }

    /// Turns encryption on with `password` (the owner only). Answers the recovery key, shown this
    /// once; the server restarts locked meanwhile (see `encryptionShown`).
    func turnOnEncryption(password: String) async -> String? {
        guard let client else { return nil }
        vaultError = nil
        do {
            return try await client.turnOnEncryption(password: password).recoveryKey
        } catch {
            vaultError = error.localizedDescription
            return nil
        }
    }

    /// The recovery key was seen: the server is locked by now, so show the lock screen.
    func encryptionShown() {
        showingRecoveryKey = false
        showingSettings = false
        becameLocked()
    }

    // MARK: Notices

    /// Follows `GET /api/events` for as long as the app runs, reconnecting with a growing wait.
    private func startNotices() {
        noticesTask?.cancel()
        guard client != nil, !locked else { return }
        noticesTask = Task { [weak self] in
            var failures = 0
            while !Task.isCancelled {
                guard let self, let client = self.client else { return }
                do {
                    for try await notice in client.notices() {
                        failures = 0
                        self.handle(notice)
                    }
                } catch is CancellationError {
                    return
                } catch {
                    failures += 1
                }
                // Locked: the lock screen follows the server until it opens, and starts this again.
                if self.locked { return }
                let delay = min(60.0, pow(2.0, Double(min(failures, 6))))
                try? await Task.sleep(for: .seconds(delay))
                // Whatever was missed while disconnected is in the list and the inbox.
                await self.refresh()
            }
        }
    }

    private func handle(_ notice: Notice) {
        Task { await refresh() }
        chats[notice.conversationId]?.noticed(notice)
        if isActive && selection == notice.conversationId {
            // Watched to the end: the web UI marks that seen too.
            Task {
                try? await Task.sleep(for: .milliseconds(300))
                self.markSeen(conversationId: notice.conversationId)
            }
        }
    }

    /// The app came to the front: whatever happened meanwhile.
    func becameActive() {
        isActive = true
        Task { await refresh() }
        if let selection, conversation(id: selection) != nil {
            markSeen(conversationId: selection)
        }
    }

    // MARK: Chats

    /// A new chat, or the one whose first message couldn't be sent: no list has that one. From
    /// that chat itself, a new one.
    func newChat() {
        if let id = chats.first(where: { $0.key != selection && $0.value.isUnsent })?.key {
            selection = id
            compactColumn = .detail
            return
        }
        let chat = ChatModel(app: self)
        chats[chat.key] = chat
        selection = chat.key
        compactColumn = .detail
    }

    func chat(for id: String) -> ChatModel {
        if let chat = chats[id] { return chat }
        let chat = ChatModel(app: self, conversationId: id)
        chats[id] = chat
        return chat
    }

    /// Opens a conversation (from a push, say), whether or not the list has it yet.
    func open(conversationId: String) {
        selection = conversationId
        compactColumn = .detail
        showingSettings = false
        Task { await refresh() }
    }

    /// The selection moved away from `id` (a conversation's, or a draft's key). A private chat
    /// ends there: it is deleted on the server, a response still being written included, since
    /// no list leads back to it. One that was never sent is only dropped.
    func left(_ id: String) {
        guard let chat = chats[id], chat.isPrivate else { return }
        chats.removeValue(forKey: id)?.stopStreaming()
        otherConversations[id] = nil
        guard let conversationId = chat.conversationId, let client else { return }
        // If this fails (no connection), the server deletes the chat itself once it has been idle.
        Task { try? await client.delete(conversationId: conversationId) }
    }

    /// Ends the private chat on screen (see `left`).
    func endPrivateChat() {
        selection = nil
        compactColumn = .sidebar
    }

    /// Called when a draft chat's conversation is created: from now on it has an id.
    func chatDidStart(_ chat: ChatModel, conversationId: String) {
        chats.removeValue(forKey: chat.key)
        chats[conversationId] = chat
        if selection == chat.key { selection = conversationId }
        Task { await refresh() }
    }

    /// A chat's turn ended while it was open and the app in front.
    func turnDidEnd(conversationId: String) {
        Task { await refresh() }
        if isActive && selection == conversationId {
            markSeen(conversationId: conversationId)
        }
    }
}
