import Foundation

enum ChatError: LocalizedError, Equatable {
    case notConfigured
    case invalidURL
    case unreachable(String)
    case unauthorized
    case api(status: Int, code: String, message: String)
    case badResponse(String)
    /// A secret could not be sealed to the server's key, so it was not sent.
    case notSealed

    var errorDescription: String? {
        switch self {
        case .notConfigured: return L10n.string("Connect this app to your Cedar in Settings.")
        case .invalidURL: return L10n.string("That address doesn't look right.")
        case .unreachable(let detail): return L10n.format("Couldn't reach your Cedar: %@", detail)
        case .unauthorized: return L10n.string("Your Cedar needs its access token, or didn't accept this one. Scan the code again in Settings.")
        case .api(423, _, _): return L10n.string("Cedar is locked. Enter its password to open it.")
        // The server's own messages are for developers and stay in English.
        case .api(_, _, let message): return message
        case .notSealed: return L10n.string("This value couldn't be encrypted here, so it was not sent. Try again.")
        case .badResponse(let detail): return L10n.format("Your Cedar sent an answer the app didn't understand: %@", detail)
        }
    }

    var status: Int? {
        if case .api(let status, _, _) = self { return status }
        return nil
    }

    /// The server is locked (`423`): show the lock screen.
    var isLocked: Bool { status == 423 }

    /// The password, recovery key or device secret was wrong.
    var isWrongCredential: Bool {
        if case .api(_, "wrong_credential", _) = self { return true }
        return false
    }
}

extension Notification.Name {
    /// Posted whenever a request finds the server locked, wherever it was made, so the app can
    /// show its lock screen.
    static let cedarLocked = Notification.Name("dev.cedar.locked")
}

/// A client for cedar-chat's HTTP API (`/api`). The browser's page talks to the same routes;
/// the cedar key itself stays on the server.
struct ChatClient: Sendable {
    let baseURL: URL
    let accessToken: String
    let session: URLSession

    static let requestTimeout: TimeInterval = 30
    /// Encrypting or opening a memory export, and writing every row of an import.
    static let memoryFileTimeout: TimeInterval = 120
    /// For the requests the server answers only after a model or a tool has run.
    static let slowRequestTimeout: TimeInterval = 300

    init(baseURL: URL, accessToken: String, session: URLSession = .shared) {
        self.baseURL = baseURL
        self.accessToken = accessToken
        self.session = session
    }

    /// Builds a client from the user's settings.
    init(settings: ServerSettings, session: URLSession = .shared) throws {
        guard !settings.serverURL.trimmingCharacters(in: .whitespaces).isEmpty else { throw ChatError.notConfigured }
        guard let url = URL(string: settings.serverURL.trimmingCharacters(in: .whitespacesAndNewlines)),
              let scheme = url.scheme?.lowercased(), scheme == "http" || scheme == "https", url.host != nil
        else { throw ChatError.invalidURL }
        self.init(baseURL: url, accessToken: settings.accessToken.trimmingCharacters(in: .whitespacesAndNewlines), session: session)
    }

    /// Where the web UI shows a conversation, for the "open on the web" links.
    func webURL(conversationId: String) -> URL {
        var text = baseURL.absoluteString
        while text.hasSuffix("/") { text.removeLast() }
        return URL(string: "\(text)/#/c/\(conversationId)") ?? baseURL
    }

    // MARK: Server

    func config() async throws -> ServerConfig {
        try await decode(makeRequest("api/config"))
    }

    func models() async throws -> [ModelInfo] {
        try await modelList().models
    }

    /// The models, and whether people choose among them (see `ModelList`).
    func modelList() async throws -> ModelList {
        try await decode(makeRequest("api/models"))
    }

    // MARK: Encryption at rest and the lock

    /// Whether the server is encrypted and locked, and whether this user may change it.
    func vault() async throws -> VaultStatus {
        try await decode(makeRequest("api/vault"))
    }

    /// Unlocks with the password. On a locked server it answers `202` and the servers start,
    /// which takes a moment: wait for `config().locked` to be false. On an unlocked one it only
    /// checks the password.
    func unlock(password: String) async throws {
        _ = try await send(makeRequest("api/unlock", method: "POST", json: ["password": password]))
    }

    /// Unlocks with an enrolled device's secret (see `enrollDevice`).
    func unlock(deviceId: String, deviceSecret: String) async throws {
        _ = try await send(makeRequest("api/unlock", method: "POST", json: ["device_id": deviceId, "device_secret": deviceSecret]))
    }

    /// Enrolls this device to unlock with a secret of its own, given the password.
    func enrollDevice(name: String, password: String) async throws -> DeviceEnrollment {
        try await decode(makeRequest("api/vault/devices", method: "POST", json: ["name": name, "password": password]))
    }

    /// Removes this device's enrollment, proven with its own secret.
    func removeDevice(id: String, deviceSecret: String) async throws {
        _ = try await send(makeRequest("api/vault/devices/\(id)", method: "DELETE", json: ["device_secret": deviceSecret]))
    }

    /// Locks the server now (the owner only). The servers restart locked.
    func lock() async throws {
        _ = try await send(makeRequest("api/lock", method: "POST", json: [String: String]()))
    }

    /// Turns encryption on with a password (the owner only). The servers restart locked.
    func turnOnEncryption(password: String) async throws -> EncryptionTurnedOn {
        try await decode(makeRequest("api/vault", method: "POST", json: ["password": password]))
    }

    // MARK: Memory

    /// What cedar remembers about the user, as `filter` says. A server without the route reads
    /// as not supported.
    func memory(_ filter: MemoryFilter = .about) async throws -> MemoryList {
        var query: [URLQueryItem] = []
        if let kind = filter.kind {
            query.append(URLQueryItem(name: "kind", value: kind))
        }
        if filter.archived {
            query.append(URLQueryItem(name: "archived", value: "true"))
        }
        do {
            return try await decode(makeRequest("api/memory", query: query))
        } catch let error as ChatError where error.status == 404 {
            return .unsupported
        }
    }

    /// Memory as a network, with the archive when asked. A chat server without the route reads
    /// as not supported, as one whose cedar is from before the graph says itself.
    func memoryGraph(archived: Bool = false) async throws -> MemoryGraph {
        let query = archived ? [URLQueryItem(name: "archived", value: "true")] : []
        do {
            return try await decode(makeRequest("api/memory/graph", query: query))
        } catch let error as ChatError where error.status == 404 {
            return .unsupported
        }
    }

    /// How many active memories there are, of every kind; `nil` on a cedar from before memory.
    func memoryCount() async throws -> Int? {
        let query = [URLQueryItem(name: "kind", value: MemoryFilter.allKinds)]
        do {
            let list: MemoryList = try await decode(makeRequest("api/memory", query: query))
            return list.supported ? list.items.count : nil
        } catch let error as ChatError where error.status == 404 {
            return nil
        }
    }

    /// Pins, unpins, archives or restores one memory; cedar answers with the item.
    func updateMemory(id: String, _ change: MemoryChange) async throws -> MemoryItem {
        try await decode(makeRequest("api/memory/\(id)", method: "PATCH", json: change))
    }

    /// Writes the profile by hand (an empty text clears it); it then stays as written.
    func setMemoryProfile(_ text: String) async throws -> MemoryProfile? {
        let response: MemoryProfileResponse = try await decode(makeRequest("api/memory/profile", method: "PUT", json: ["text": text]))
        return response.profile
    }

    /// Forgets one memory; it applies from the next message on, in every conversation.
    func deleteMemory(id: String) async throws {
        _ = try await send(makeRequest("api/memory/\(id)", method: "DELETE"))
    }

    /// Forgets everything cedar remembers about the user.
    func deleteAllMemory() async throws {
        _ = try await send(makeRequest("api/memory", method: "DELETE"))
    }

    /// Everything cedar remembers, as a file encrypted to `passphrase` (age, armored): the only
    /// form an export has. Deriving the key takes cedar about a second, on purpose.
    func exportMemory(passphrase: String) async throws -> Data {
        var request = makeRequest("api/memory/export", method: "POST", json: ["passphrase": passphrase])
        request.timeoutInterval = Self.memoryFileTimeout
        return try await send(request)
    }

    /// Brings an encrypted export back; a wrong passphrase is an API error with status 400.
    func importMemory(encrypted: String, passphrase: String) async throws -> MemoryImported {
        var request = makeRequest("api/memory/import", method: "POST", json: ["encrypted": encrypted, "passphrase": passphrase])
        request.timeoutInterval = Self.memoryFileTimeout
        return try await decode(request)
    }

    // MARK: Credentials

    /// The credentials the person may use, without values. A server without the route reads as not supported.
    func credentials() async throws -> CredentialsList {
        do {
            return try await decode(makeRequest("api/credentials"))
        } catch let error as ChatError where error.status == 404 {
            return .unsupported
        }
    }

    /// Saves a new credential, or a change to one. Where this device can seal, the secrets are
    /// sealed to the server's key first; if that fails nothing is sent, rather than sent unsealed.
    func saveCredential(_ draft: CredentialDraft) async throws {
        var body = draft.body
        let secrets = draft.secrets
        if !secrets.isEmpty {
            if Sealing.isAvailable {
                let key: SealingKey = try await decode(makeRequest("api/credentials/sealing-key"))
                guard let sealed = try? Sealing.seal(["fields": secrets], to: key) else { throw ChatError.notSealed }
                body["sealed"] = .object([
                    "key_id": .string(sealed.keyId), "enc": .string(sealed.enc), "ciphertext": .string(sealed.ciphertext),
                ])
            } else {
                body["fields"] = .object(secrets.mapValues(JSONValue.string))
            }
        }
        if let current = draft.current {
            _ = try await send(makeRequest("api/credentials/\(current.id)", method: "PATCH", json: body))
        } else {
            _ = try await send(makeRequest("api/credentials", method: "POST", json: body))
        }
    }

    /// Deletes one: its values are gone, and Cedar can no longer use it.
    func deleteCredential(id: String) async throws {
        _ = try await send(makeRequest("api/credentials/\(id)", method: "DELETE"))
    }

    /// Takes back every "always allow" given for one, so Cedar asks again.
    func forgetCredentialGrants(id: String) async throws {
        _ = try await send(makeRequest("api/credentials/\(id)/grants", method: "DELETE"))
    }

    /// Reads one's values back, for what unlocks Cedar. Only while encryption at rest is on.
    func revealCredential(id: String, proof: CredentialProof) async throws -> RevealedCredential {
        try await decode(makeRequest("api/credentials/\(id)/reveal", method: "POST", json: proof.json))
    }

    /// What was saved, changed, used and refused, newest first; `server` for the server's own.
    func credentialLog(server: Bool = false, before: Int64? = nil) async throws -> CredentialLog {
        var query = [URLQueryItem(name: "scope", value: server ? "server" : "mine")]
        if let before { query.append(URLQueryItem(name: "before", value: String(before))) }
        return try await decode(makeRequest("api/credentials/log", query: query))
    }

    // MARK: Records

    /// The sets cedar keeps for the user. A server without the route reads as not supported.
    func records() async throws -> RecordsList {
        do {
            return try await decode(makeRequest("api/records"))
        } catch let error as ChatError where error.status == 404 {
            return .unsupported
        }
    }

    /// One set with all its rows.
    func recordSet(name: String) async throws -> RecordSetDetail {
        try await decode(makeRequest("api/records/\(name)"))
    }

    /// Deletes one set; it applies from the next message on, in every conversation.
    func deleteRecordSet(name: String) async throws {
        _ = try await send(makeRequest("api/records/\(name)", method: "DELETE"))
    }

    /// Deletes every set cedar keeps for the user.
    func deleteAllRecords() async throws {
        _ = try await send(makeRequest("api/records", method: "DELETE"))
    }

    // MARK: External requests

    /// What was sent to outside APIs for the user, newest first; `before` is the page before's
    /// `nextBefore`.
    func egress(before: Int64? = nil, limit: Int = 50) async throws -> EgressList {
        var query = [URLQueryItem(name: "limit", value: String(limit))]
        if let before { query.append(URLQueryItem(name: "before", value: String(before))) }
        return try await decode(makeRequest("api/egress", query: query))
    }

    /// Forgets the list; tools that were switched off stay off.
    func clearEgress() async throws {
        _ = try await send(makeRequest("api/egress", method: "DELETE"))
    }

    /// Switches a tool off, or back on, for the user's conversations and agents.
    func setToolOff(name: String, off: Bool) async throws {
        _ = try await send(makeRequest("api/tools/\(name)/off", method: "PUT", json: ["off": off]))
    }

    /// Checks that the server is up and takes the token (or needs none).
    func verify() async throws {
        let config = try await self.config()
        if config.authRequired && accessToken.isEmpty { throw ChatError.unauthorized }
        _ = try await conversations()
    }

    // MARK: Conversations

    func conversations() async throws -> [Conversation] {
        let list: ConversationList = try await decode(makeRequest("api/conversations"))
        return list.conversations
    }

    func conversation(id: String) async throws -> ConversationDetail {
        try await decode(makeRequest("api/conversations/\(id)"))
    }

    /// `isPrivate` makes it a private chat: in no list, not remembered, and deleted when it is
    /// left. The field is sent only then, so a server from before private chats refuses it
    /// rather than keep the conversation.
    func createConversation(title: String? = nil, isPrivate: Bool = false) async throws -> Conversation {
        struct Body: Encodable {
            var title: String?
            var isPrivate: Bool?

            enum CodingKeys: String, CodingKey {
                case title
                case isPrivate = "private"
            }
        }
        let body = Body(title: title, isPrivate: isPrivate ? true : nil)
        return try await decode(makeRequest("api/conversations", method: "POST", json: body))
    }

    func rename(conversationId: String, title: String) async throws -> Conversation {
        try await decode(makeRequest("api/conversations/\(conversationId)", method: "PATCH", json: ["title": title]))
    }

    /// Deletes the conversation and its cedar runs. 409 while a response is running, except for
    /// a private chat, whose response is stopped.
    func delete(conversationId: String) async throws {
        _ = try await send(makeRequest("api/conversations/\(conversationId)", method: "DELETE"))
    }

    /// The conversation has been looked at: its finished responses leave the inbox.
    @discardableResult
    func markSeen(conversationId: String) async throws -> Conversation {
        try await decode(makeRequest("api/conversations/\(conversationId)/seen", method: "POST"))
    }

    /// Starred conversations, most recently starred first: chats and agents' runs alike.
    func starred() async throws -> [Conversation] {
        let list: ConversationList = try await decode(makeRequest("api/starred"))
        return list.conversations
    }

    /// The conversations with every word of `query` in their title or messages, most recently
    /// active first: chats and agents' runs alike, each with the passage that matched.
    func search(query: String) async throws -> [Conversation] {
        let list: ConversationList = try await decode(makeRequest("api/conversations/search", query: [URLQueryItem(name: "q", value: query)]))
        return list.conversations
    }

    /// Stars or unstars the conversation, for every device. Both are idempotent.
    func setStarred(conversationId: String, starred: Bool) async throws -> Conversation {
        try await decode(makeRequest("api/conversations/\(conversationId)/star", method: starred ? "PUT" : "DELETE"))
    }

    // MARK: Contributing a conversation

    /// The conversation as it would be contributed; `reasoning` and `fetched` include what is left out by default.
    func contributionPreview(conversationId: String, reasoning: Bool = false, fetched: Bool = false) async throws -> ContributionPreview {
        var query: [URLQueryItem] = []
        if reasoning { query.append(URLQueryItem(name: "reasoning", value: "true")) }
        if fetched { query.append(URLQueryItem(name: "fetched", value: "true")) }
        return try await decode(makeRequest("api/conversations/\(conversationId)/contribution", query: query))
    }

    /// Send the bundle as shown (the outcome inside it); answers the receipt.
    func sendContribution(conversationId: String, bundle: JSONValue) async throws -> Contribution {
        try await decode(makeRequest("api/conversations/\(conversationId)/contribution", method: "POST",
                                     json: SendContribution(bundle: bundle, outcome: bundle["outcome"])))
    }

    /// The person's thumb on a response: 1, -1 or none.
    func rateTurn(turnId: String, rating: Int?) async throws -> Turn {
        try await decode(makeRequest("api/turns/\(turnId)/rating", method: "PUT", json: Rating(rating: rating)))
    }

    func contributions() async throws -> [Contribution] {
        let list: ContributionList = try await decode(makeRequest("api/contributions"))
        return list.contributions
    }

    /// Ask the corpus what became of each contribution; answers the list with statuses.
    func refreshContributions() async throws -> [Contribution] {
        let list: ContributionList = try await decode(makeRequest("api/contributions/refresh", method: "POST"))
        return list.contributions
    }

    func withdrawContribution(id: String) async throws -> Contribution {
        try await decode(makeRequest("api/contributions/\(id)", method: "DELETE"))
    }

    func contributionSettings() async throws -> ContributionSettings {
        try await decode(makeRequest("api/settings/contributions"))
    }

    func updateContributionSettings(_ patch: ContributionSettingsPatch) async throws -> ContributionSettings {
        try await decode(makeRequest("api/settings/contributions", method: "PUT", json: patch))
    }

    private struct Rating: Encodable {
        /// Encoded as `null` when absent, which clears the rating.
        let rating: Int?

        func encode(to encoder: Encoder) throws {
            var c = encoder.container(keyedBy: CodingKeys.self)
            try c.encode(rating, forKey: .rating)
        }

        enum CodingKeys: String, CodingKey { case rating }
    }

    // MARK: Agents

    /// Every agent, enabled first, with the server's limits and defaults.
    func agents() async throws -> AgentList {
        try await decode(makeRequest("api/agents"))
    }

    /// One agent and its runs, newest first.
    func agent(id: String) async throws -> AgentDetail {
        try await decode(makeRequest("api/agents/\(id)"))
    }

    /// 409 once there are as many agents as the server keeps. A webhook agent's answer carries
    /// its secret, this once.
    func createAgent(_ body: AgentBody) async throws -> Agent {
        try await decode(makeRequest("api/agents", method: "POST", json: body))
    }

    /// Changes what `body` sets. `enabled` pauses or resumes; resuming skips what was missed
    /// while paused.
    func updateAgent(id: String, _ body: AgentBody) async throws -> Agent {
        try await decode(makeRequest("api/agents/\(id)", method: "PATCH", json: body))
    }

    /// 409 while one of its runs is still going.
    func deleteAgent(id: String) async throws {
        _ = try await send(makeRequest("api/agents/\(id)", method: "DELETE"))
    }

    /// Starts a run now, without moving the next one. 409 while the latest is going.
    func runAgent(id: String) async throws -> AgentRun {
        try await decode(makeRequest("api/agents/\(id)/run", method: "POST"))
    }

    /// A new secret for a webhook agent; the old one stops working at once. The answer is the
    /// only time the new one is shown.
    func rotateHook(id: String) async throws -> Agent {
        try await decode(makeRequest("api/agents/\(id)/hook/rotate", method: "POST"))
    }

    /// One check of a watching trigger, with nothing kept. A check calls a tool or a web
    /// address, so it gets longer than other requests.
    func testTrigger(_ trigger: Trigger) async throws -> TriggerTest {
        var request = makeRequest("api/agents/test", method: "POST", json: TriggerTestBody(trigger: trigger))
        request.timeoutInterval = Self.slowRequestTimeout
        return try await decode(request)
    }

    /// This device asks an agent for a run, whatever its trigger: `source` says where the request
    /// comes from (`shortcut`, `share`, `automation`), and `text`, `title` and `url` are handed to
    /// the run as data. 409 while the agent is paused. A run that is held back isn't queued.
    func triggerAgent(id: String, source: String? = nil, text: String? = nil, title: String? = nil,
                      url: String? = nil) async throws -> AgentTriggerResult {
        let body = AgentTriggerBody(source: source, text: text, title: title, url: url)
        return try await decode(makeRequest("api/agents/\(id)/trigger", method: "POST", json: body))
    }

    /// Sets up or dismisses a follow-up the model suggested in a turn; `callId` is the id of the
    /// tool call that suggested it. Accepting makes a one-off agent (400 once its time has
    /// passed, 409 when there are as many agents as the server keeps). The first decision
    /// stands: deciding again answers the earlier one.
    func decideFollowup(turnId: String, callId: String, _ body: FollowUpBody) async throws -> FollowUpAnswer {
        try await decode(makeRequest("api/turns/\(turnId)/followups/\(callId)", method: "PUT", json: body))
    }

    /// Sends as feedback, or dismisses, something the model reported it could not do in a turn;
    /// `callId` is the id of the `report_limitation` call. Sent feedback stays on the server.
    /// The first decision stands: deciding again answers the earlier one.
    func decideLimitation(turnId: String, callId: String, _ body: FeedbackBody) async throws -> FeedbackAnswer {
        try await decode(makeRequest("api/turns/\(turnId)/limitations/\(callId)", method: "PUT", json: body))
    }

    /// What waits for the person's approval, newest first.
    func outbox() async throws -> [OutboxItem] {
        let outbox: Outbox = try await decode(makeRequest("api/outbox"))
        return outbox.items
    }

    /// One held call, whatever became of it. 404 once its run is deleted.
    func outboxItem(id: String) async throws -> OutboxItem {
        try await decode(makeRequest("api/outbox/\(id)"))
    }

    /// Approves a held call, which makes it now, exactly as it was written and with no model
    /// involved, or discards it. The answer is the call as it is afterwards: `sent`, `failed`
    /// (the service refused; it can be approved again) or `discarded`. 409 once it was decided.
    /// The server waits for the call itself, so this can take as long as a tool does.
    func decideOutbox(id: String, approve: Bool) async throws -> OutboxItem {
        try await decode(makeRequest("api/outbox/\(id)", method: "POST", json: approve ? OutboxDecisionBody.approve : OutboxDecisionBody.discard))
    }

    /// The latest runs of every agent, newest first. `before` is the last page's `nextBefore`.
    func activity(before: String? = nil, limit: Int? = nil) async throws -> ActivityPage {
        var query: [URLQueryItem] = []
        if let before { query.append(URLQueryItem(name: "before", value: before)) }
        if let limit { query.append(URLQueryItem(name: "limit", value: String(limit))) }
        return try await decode(makeRequest("api/agents/activity", query: query))
    }

    /// cedar's tools by group, for an agent's tools and a condition's tool source.
    func tools() async throws -> ToolCatalog {
        try await decode(makeRequest("api/tools"))
    }

    /// The skills on the cedar server, for the message box's slash commands. A server from before
    /// skills has none.
    func skills() async throws -> SkillCatalog {
        do {
            return try await decode(makeRequest("api/skills"))
        } catch let error as ChatError where error.status == 404 {
            return .empty
        }
    }

    /// The default notification method and the ones that are set up.
    func notificationStatus() async throws -> NotificationStatus {
        try await decode(makeRequest("api/notifications"))
    }

    /// Has the model turn a finished conversation into one prompt, for making an agent from
    /// it. 404 when it has no finished response yet. The model writes it, so it takes a while.
    func compact(conversationId: String) async throws -> Compacted {
        var request = makeRequest("api/conversations/\(conversationId)/compact", method: "POST")
        request.timeoutInterval = Self.slowRequestTimeout
        return try await decode(request)
    }

    // MARK: Messages and turns

    struct SendMessage: Encodable {
        var content: String
        var model: String?
        var reasoning: String?
        /// PDFs and Word, Excel and PowerPoint files for any model; images for one registered as
        /// accepting them.
        var attachments: [Upload]?
        /// `off`, `on`, `auto` or `tool`; absent leaves it to the server's Settings.
        var plan: String?
        /// The interface language (`de-CH`), which the reply is written in.
        var locale: String?
        /// The device's time zone (`America/Los_Angeles`), so "today" and "tomorrow" are the
        /// user's, not the server's.
        var timezone: String? = nil
        /// Skills the message invokes with slash commands (`/csv-report`): the run has their
        /// instructions from the start. Absent: the conversation's so far.
        var skills: [String]? = nil
        /// `auto` or `always`: which plans wait for the go-ahead. Absent leaves it to the
        /// server's Settings (and an older server refuses the field).
        var planConfirm: String? = nil

        enum CodingKeys: String, CodingKey {
            case content, model, reasoning, attachments, plan, locale, timezone, skills
            case planConfirm = "plan_confirm"
        }

        struct Upload: Encodable, Hashable, Sendable {
            var name: String
            var mediaType: String
            /// The file's bytes, base64.
            var data: String

            enum CodingKeys: String, CodingKey {
                case name, data
                case mediaType = "media_type"
            }
        }
    }

    /// Starts a response. 409 if one is still running in the conversation.
    func send(conversationId: String, _ message: SendMessage) async throws -> Turn {
        try await decode(makeRequest("api/conversations/\(conversationId)/messages", method: "POST", json: message))
    }

    func cancel(turnId: String) async throws {
        _ = try await send(makeRequest("api/turns/\(turnId)/cancel", method: "POST"))
    }

    /// Agrees to a run's plan, as proposed or edited.
    func answerPlan(turnId: String, steps: [PlanStep]) async throws {
        let body: [String: [[String: String]]] = ["steps": steps.map { ["id": $0.id, "title": $0.title] }]
        _ = try await send(makeRequest("api/turns/\(turnId)/plan", method: "POST", json: body))
    }

    /// `allow`, `allow_always` or `deny`.
    func decideApproval(turnId: String, approvalId: String, decision: String) async throws {
        _ = try await send(makeRequest("api/turns/\(turnId)/approvals/\(approvalId)", method: "POST", json: ["decision": decision]))
    }

    /// Streams a turn's events after `after`: a replay of the stored log, then live events. The
    /// stream finishes after the terminal event, or when the server closes the connection.
    func turnEvents(turnId: String, after: Int = 0) -> AsyncThrowingStream<RunEvent, Error> {
        let request = makeRequest("api/turns/\(turnId)/events", query: [URLQueryItem(name: "after", value: String(after))])
        return stream(request) { $0.isTerminal }
    }

    // MARK: Today

    /// One day as a river: what Cedar did, is doing and will do, and what needs the person.
    /// `day` is `YYYY-MM-DD` in `timezone`; without one, today. 404 on a server from before it.
    func timeline(day: String? = nil, timezone: String = TimeZone.current.identifier) async throws -> Timeline {
        var query = [URLQueryItem(name: "timezone", value: timezone)]
        if let day { query.append(URLQueryItem(name: "day", value: day)) }
        return try await decode(makeRequest("api/timeline", query: query))
    }

    /// What one ask came to: the answer and what the turn left behind.
    func outcome(turnId: String) async throws -> AskOutcome {
        try await decode(makeRequest("api/turns/\(turnId)/outcome"))
    }

    /// One sentence and a When. Now starts a conversation with it as the first message; later,
    /// every and watch make an agent of it (409 once there are as many as the server keeps).
    func ask(_ body: AskBody) async throws -> AskAnswer {
        try await decode(makeRequest("api/asks", method: "POST", json: body))
    }

    /// What When a sentence asks for, read by the model. Nothing is made of it: the answer
    /// fills the ask's sheet, and the person sends it or changes it. It can take a while.
    func readAsk(content: String, timezone: String = TimeZone.current.identifier) async throws -> AskReading {
        try await decode(makeRequest("api/asks/draft", method: "POST", json: AskReadingBody(content: content, timezone: timezone)))
    }

    /// What else has every word of `query`, beside the conversations `search(query:)` finds:
    /// agents, memories and record sets. 404 on a server from before it.
    func searchExtras(query: String) async throws -> SearchExtras {
        try await decode(makeRequest("api/search", query: [URLQueryItem(name: "q", value: query)]))
    }

    // MARK: Inbox and notices

    func inbox() async throws -> Inbox {
        try await decode(makeRequest("api/inbox"))
    }

    /// The server's live notices: a `turn.finished` for every response that ends, with no replay.
    /// Read the inbox when connecting. Stays open until cancelled or the connection drops.
    func notices() -> AsyncThrowingStream<Notice, Error> {
        stream(makeRequest("api/events")) { _ in false }
    }

    // MARK: Files

    func files(conversationId: String) async throws -> WorkspaceFiles {
        try await decode(makeRequest("api/conversations/\(conversationId)/files"))
    }

    /// An authorized request for a workspace file, for image loading and sharing.
    func fileRequest(conversationId: String, path: String) -> URLRequest {
        // `makeRequest` appends each segment as a path component, which percent-encodes it.
        makeRequest("api/conversations/\(conversationId)/files/\(path)")
    }

    // MARK: Settings

    /// `PUT /api/settings/locale`: a tag, or `null` to follow the server's default.
    struct LocaleSetting: Encodable {
        var locale: String?

        enum CodingKeys: String, CodingKey {
            case locale
        }

        func encode(to encoder: Encoder) throws {
            var container = encoder.container(keyedBy: CodingKeys.self)
            // `null` is sent rather than left out: it clears the setting.
            if let locale {
                try container.encode(locale, forKey: .locale)
            } else {
                try container.encodeNil(forKey: .locale)
            }
        }
    }

    /// Tells the server the interface language, for what it writes on its own: agents' runs and
    /// notifications.
    func setLocale(_ tag: String?) async throws {
        _ = try await send(makeRequest("api/settings/locale", method: "PUT", json: LocaleSetting(locale: tag)))
    }

    // MARK: Push

    /// Tells the server this phone's APNs device token, so it can send iPhone pushes here.
    func registerDevice(token: String, name: String?) async throws {
        var body: [String: String] = ["token": token]
        if let name, !name.isEmpty { body["name"] = name }
        _ = try await send(makeRequest("api/notifications/apns/devices", method: "POST", json: body))
    }

    func unregisterDevice(token: String) async throws {
        _ = try await send(makeRequest("api/notifications/apns/devices", method: "DELETE", json: ["token": token]))
    }

    // MARK: Plumbing

    private func makeRequest(_ path: String, method: String = "GET", query: [URLQueryItem] = []) -> URLRequest {
        var url = baseURL
        for part in path.split(separator: "/") {
            url.appendPathComponent(String(part))
        }
        if !query.isEmpty, var components = URLComponents(url: url, resolvingAgainstBaseURL: false) {
            components.queryItems = query
            // `URLComponents` leaves "+" as it is, and the server reads one as a space.
            components.percentEncodedQuery = components.percentEncodedQuery?.replacingOccurrences(of: "+", with: "%2B")
            url = components.url ?? url
        }
        var request = URLRequest(url: url, timeoutInterval: Self.requestTimeout)
        request.httpMethod = method
        if !accessToken.isEmpty {
            request.setValue("Bearer \(accessToken)", forHTTPHeaderField: "Authorization")
        }
        return request
    }

    private func makeRequest<T: Encodable>(_ path: String, method: String, json body: T) -> URLRequest {
        var request = makeRequest(path, method: method)
        request.setValue("application/json", forHTTPHeaderField: "Content-Type")
        request.httpBody = try? JSONEncoder().encode(body)
        return request
    }

    private func send(_ request: URLRequest) async throws -> Data {
        let (data, response) = try await Self.transport(baseURL) { try await session.data(for: request) }
        guard let http = response as? HTTPURLResponse else { throw ChatError.badResponse("not HTTP") }
        guard (200..<300).contains(http.statusCode) else { throw Self.failure(status: http.statusCode, body: data) }
        return data
    }

    private func decode<T: Decodable>(_ request: URLRequest) async throws -> T {
        let data = try await send(request)
        do {
            return try JSONDecoder.cedar.decode(T.self, from: data)
        } catch {
            throw ChatError.badResponse(String(describing: error))
        }
    }

    /// A Server-Sent Events stream of JSON messages decoded as `T`, finishing after a message
    /// `isLast` says ends it, or when the connection closes.
    private func stream<T: Decodable & Sendable>(_ request: URLRequest, isLast: @escaping @Sendable (T) -> Bool) -> AsyncThrowingStream<T, Error> {
        var streamRequest = request
        streamRequest.setValue("text/event-stream", forHTTPHeaderField: "Accept")
        // The stream stays open for as long as the run goes; the server sends a keep-alive every
        // 15 seconds.
        streamRequest.timeoutInterval = 60
        let finalRequest = streamRequest
        let session = session
        return AsyncThrowingStream { continuation in
            let task = Task {
                do {
                    let (bytes, response) = try await Self.transport(baseURL) { try await session.bytes(for: finalRequest) }
                    if let http = response as? HTTPURLResponse, !(200..<300).contains(http.statusCode) {
                        var body = Data()
                        for try await byte in bytes { body.append(byte) }
                        throw Self.failure(status: http.statusCode, body: body)
                    }
                    var splitter = SSELineSplitter()
                    var parser = SSEParser()
                    for try await byte in bytes {
                        guard let line = splitter.feed(byte), let message = parser.feed(line: line) else { continue }
                        guard let item = try? JSONDecoder.cedar.decode(T.self, from: Data(message.data.utf8)) else {
                            continue
                        }
                        continuation.yield(item)
                        if isLast(item) { break }
                    }
                    continuation.finish()
                } catch {
                    continuation.finish(throwing: error)
                }
            }
            continuation.onTermination = { _ in task.cancel() }
        }
    }

    /// Maps transport failures (but not cancellation) to `ChatError.unreachable`.
    private static func transport<T>(_ baseURL: URL, _ body: () async throws -> T) async throws -> T {
        do {
            return try await body()
        } catch let error as URLError where error.code != .cancelled {
            throw unreachable(error, baseURL: baseURL)
        }
    }

    /// A TLS failure on an https URL with an explicit port usually means the port serves plain
    /// HTTP (cedar-chat itself on :3000), not the `tailscale serve` address, so say so.
    static func unreachable(_ error: URLError, baseURL: URL) -> ChatError {
        let tlsCodes: Set<URLError.Code> = [
            .secureConnectionFailed, .serverCertificateUntrusted, .serverCertificateHasBadDate,
            .serverCertificateNotYetValid, .serverCertificateHasUnknownRoot,
        ]
        guard tlsCodes.contains(error.code), baseURL.scheme == "https",
              let port = baseURL.port, port != 443 else {
            return .unreachable(error.localizedDescription)
        }
        // The port goes in as text: a number would get the locale's grouping ("3,000").
        return .unreachable(L10n.format(
            "%@ Leave off the :%@ at the end and use the https:// address shown with the QR code.",
            error.localizedDescription, String(port)))
    }

    /// `error(status:body:)`, posting `.cedarLocked` when it is the lock.
    static func failure(status: Int, body: Data) -> ChatError {
        let error = error(status: status, body: body)
        if error.isLocked {
            NotificationCenter.default.post(name: .cedarLocked, object: nil)
        }
        return error
    }

    static func error(status: Int, body: Data) -> ChatError {
        if status == 401 { return .unauthorized }
        struct Envelope: Decodable {
            struct Inner: Decodable {
                let code: String
                let message: String
            }
            let error: Inner
        }
        if let envelope = try? JSONDecoder().decode(Envelope.self, from: body) {
            return .api(status: status, code: envelope.error.code, message: envelope.error.message)
        }
        return .api(status: status, code: "http_\(status)", message: L10n.format("Your Cedar isn't answering properly (error %lld). Check that it is running.", status))
    }
}
