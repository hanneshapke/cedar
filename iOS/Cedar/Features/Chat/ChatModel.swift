import Foundation
import Observation
import PhotosUI
import SwiftUI
import UniformTypeIdentifiers

/// One conversation's turns, kept up to date from the server's event streams.
@MainActor
@Observable
final class ChatModel {
    /// Stable identity, also used as the selection key while the chat is still a draft.
    let key = UUID().uuidString
    private(set) var conversationId: String?
    private(set) var turns: [TurnTranscript] = []
    /// The message being sent, shown until the server accepts it.
    private(set) var pendingPrompt: String?
    /// The files that went with it.
    private(set) var pendingAttachments: [AttachmentInfo] = []
    private(set) var isLoading = false
    var errorMessage: String?
    var draft = ""
    /// The skills the next message invokes, typed or picked as `/name` and shown as tokens in the
    /// message box (see `SlashCommands`).
    var skillCommands: [String] = []
    /// The server's skills, for the slash commands; loaded when the message box first shows.
    private(set) var skillCatalog = SkillCatalog.empty
    @ObservationIgnored private var skillsLoaded = false
    /// A private chat: in no list, not remembered, and deleted when it is left (see
    /// `AppModel.left`). Chosen before the first message; after that it is what the server says.
    var isPrivate = false
    /// Files picked to go with the next message.
    private(set) var attachments: [OutgoingAttachment] = []
    /// Picked files still being read.
    private(set) var isAddingAttachments = false
    /// What was decided about the follow-ups suggested here, by `FollowUpDecision.key`; a
    /// suggestion without one is still open.
    private(set) var followUpDecisions: [String: FollowUpDecision] = [:]
    /// What was decided about what the runs here reported they could not do, by
    /// `FeedbackDecision.key`; a report without one is still open.
    private(set) var feedbackDecisions: [String: FeedbackDecision] = [:]

    /// Its conversation was created by sending from here, not opened from a list.
    @ObservationIgnored private var startedHere = false

    @ObservationIgnored private weak var app: AppModel?
    @ObservationIgnored private var followers: [String: Task<Void, Never>] = [:]
    /// The first load, owned here rather than by the view: SwiftUI can rebuild a chat's view
    /// while it loads, and the rebuilt view joins this load instead of cancelling it.
    @ObservationIgnored private var loading: Task<Void, Never>?

    init(app: AppModel, conversationId: String? = nil) {
        self.app = app
        self.conversationId = conversationId
    }

    var client: ChatClient? { app?.client }
    var isActive: Bool { pendingPrompt != nil || turns.contains { $0.isActive } }
    /// The first message was refused. No list has the conversation, as it is still empty, but the
    /// text and files are back in the message box: `AppModel.newChat` leads back to them.
    var isUnsent: Bool {
        startedHere && !isPrivate && !isActive && turns.isEmpty && (!draft.isEmpty || !attachments.isEmpty)
    }
    /// The skills the draft names further on than its start (`/name` after other text), each once
    /// and not already a token, up to what one message may invoke: they stay in the text and are
    /// sent along, as on the web.
    var inlineSkills: [String] {
        guard !skillCatalog.skills.isEmpty else { return [] }
        let room = max(0, skillCatalog.maxPerMessage - skillCommands.count)
        return Array(SlashCommands.mentions(draft, catalog: skillCatalog).filter { !skillCommands.contains($0) }.prefix(room))
    }

    var canSend: Bool {
        guard !isActive, !isAddingAttachments else { return false }
        // Skill commands alone ask nothing: something to do has to go with them.
        if !skillCommands.isEmpty || !inlineSkills.isEmpty {
            return SlashCommands.asksSomething(draft, besides: inlineSkills)
        }
        return !draft.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
    }

    /// Under the message box while it holds skills and nothing asked yet: why Send waits.
    var skillTaskHint: String? {
        let names = skillCommands + inlineSkills
        guard !names.isEmpty, !SlashCommands.asksSomething(draft, besides: inlineSkills) else { return nil }
        return L10n.format("Add what you want done with %@.", names.map { "/\($0)" }.joined(separator: " "))
    }

    // MARK: Slash commands

    /// Loads the server's skills once; without them a `/` is just text.
    func loadSkills() async {
        guard !skillsLoaded, let client else { return }
        skillsLoaded = true
        if let catalog = try? await client.skills() {
            skillCatalog = catalog
            absorbSlashCommands()
        }
    }

    /// The skills to list while a `/name` is being typed at the end of the draft; empty otherwise.
    var skillSuggestions: [SkillCatalog.Skill] {
        guard let query = SlashCommands.query(draft) else { return [] }
        return SlashCommands.suggestions(skillCatalog, query: query, excluding: skillCommands)
    }

    /// Turns the finished `/name` commands the draft starts with into tokens.
    func absorbSlashCommands() {
        guard !skillCatalog.skills.isEmpty else { return }
        let result = SlashCommands.absorb(draft, into: skillCommands, catalog: skillCatalog)
        if result.commands != skillCommands { skillCommands = result.commands }
        if result.draft != draft { draft = result.draft }
    }

    /// Picks a suggested skill. Typed as the whole draft, it becomes a token and the `/name` typed
    /// so far goes; after other text, the name is completed where it is.
    func pickSkill(_ skill: SkillCatalog.Skill) {
        if let query = SlashCommands.query(draft), query.count + 1 == draft.count {
            if !skillCommands.contains(skill.name), skillCommands.count < skillCatalog.maxPerMessage {
                skillCommands.append(skill.name)
            }
            draft = ""
        } else {
            draft = SlashCommands.complete(draft, with: skill.name)
        }
    }

    /// Takes a skill out of the message: its token, or its `/name` in the text.
    func removeSkillCommand(_ name: String) {
        skillCommands.removeAll { $0 == name }
        if SlashCommands.mentions(draft, catalog: skillCatalog).contains(name) {
            draft = SlashCommands.removing(name, from: draft)
        }
    }

    /// Whether the model new messages go to takes images: the one picked in Settings, or the
    /// server's default; while the server picks the model, whether any model does (an image then
    /// goes to one that takes it). PDFs and Office files go with any model.
    var acceptsImages: Bool { app?.acceptsImages ?? false }

    /// The questions the last turn asked, until a later turn answers them.
    var openQuestions: Questions? {
        guard let last = turns.last, !last.isActive, last.turn.needsAnswer else { return nil }
        return last.questions
    }

    /// What there is to say aloud about the last response: whether it goes on, and the words (a key
    /// of the String Catalog) once it waits for the person or is over.
    struct SpokenState: Hashable {
        let turnId: String
        let isActive: Bool
        let approvalId: String?
        let message: String?
    }

    var spokenState: SpokenState? {
        guard let last = turns.last else { return nil }
        let message: String?
        if last.isActive {
            message = last.pendingApproval != nil ? "Needs your OK" : last.awaitingPlan != nil ? "Waiting for the plan" : nil
        } else if last.turn.status == .failed {
            message = "Cedar couldn't finish this."
        } else if last.turn.status == .cancelled {
            message = "Stopped"
        } else {
            message = last.turn.needsAnswer ? "Needs your answer" : "Cedar has answered"
        }
        return SpokenState(turnId: last.id, isActive: last.isActive, approvalId: last.pendingApproval?.id, message: message)
    }

    // MARK: Loading

    /// Loads the conversation when first shown.
    func start() async {
        guard conversationId != nil, turns.isEmpty else { return }
        if loading == nil {
            isLoading = true
            loading = Task { [weak self] in
                guard let self else { return }
                await self.reload()
                self.isLoading = false
                self.loading = nil
            }
        }
        await loading?.value
    }

    /// Reads the conversation from the server and follows any turn not seen yet.
    func reload() async {
        guard let conversationId, let client else { return }
        do {
            let detail = try await client.conversation(id: conversationId)
            isPrivate = detail.conversation.isPrivate
            app?.remember(detail.conversation, agent: detail.agent)
            // Decisions are never taken back, so the server's only add to the ones known here.
            for decision in detail.followups {
                followUpDecisions[decision.key] = decision
            }
            for decision in detail.limitations where decision.turnId != nil {
                feedbackDecisions[decision.key] = decision
            }
            sync(with: detail.turns)
            errorMessage = nil
        } catch let error as ChatError where error.status == 404 {
            errorMessage = L10n.string("This conversation no longer exists.")
        } catch is CancellationError {
        } catch let error as URLError where error.code == .cancelled {
            // URLSession's cancellation, not a failure: its description is just "cancelled".
        } catch {
            errorMessage = error.localizedDescription
        }
    }

    /// Adds turns this chat hasn't seen and replays their events; refreshes the state of the
    /// ones it has, in case a stream was missed.
    private func sync(with fresh: [Turn]) {
        for turn in fresh.sorted(by: { $0.seq < $1.seq }) {
            if let index = turns.firstIndex(where: { $0.id == turn.id }) {
                if turns[index].isActive && turn.status.isTerminal {
                    // It ended without the stream saying so: read what's left, then take the
                    // server's final state.
                    follow(turnId: turn.id)
                    turns[index].turn = turn
                }
            } else {
                turns.append(TurnTranscript(turn: turn))
                follow(turnId: turn.id)
            }
        }
    }

    /// A response ended somewhere: if here, make sure its stream was read to the end.
    func noticed(_ notice: Notice) {
        guard notice.conversationId == conversationId else { return }
        if let index = turns.firstIndex(where: { $0.id == notice.turnId }), turns[index].isActive, followers[notice.turnId] == nil {
            follow(turnId: notice.turnId)
        } else if !turns.contains(where: { $0.id == notice.turnId }) {
            // Sent from another device: pick it up.
            Task { await reload() }
        }
    }

    func stopStreaming() {
        followers.values.forEach { $0.cancel() }
        followers = [:]
    }

    /// Streams a turn's events into its transcript until the run ends, reconnecting after
    /// dropped connections (from the last event seen, so nothing is applied twice).
    private func follow(turnId: String) {
        guard followers[turnId] == nil else { return }
        followers[turnId] = Task { [weak self] in
            var failures = 0
            while !Task.isCancelled {
                guard let self, let client = self.client, let after = self.transcript(turnId)?.lastSeq else { return }
                do {
                    for try await event in client.turnEvents(turnId: turnId, after: after) {
                        self.update(turnId) { $0.apply(event) }
                        failures = 0
                    }
                    if self.transcript(turnId)?.isActive != true { break }
                    // The stream closed before the run ended: see where the turn is.
                    if let conversationId = self.conversationId {
                        let detail = try await client.conversation(id: conversationId)
                        if let turn = detail.turns.first(where: { $0.id == turnId }), turn.status.isTerminal {
                            let last = self.transcript(turnId)?.lastSeq ?? 0
                            for try await event in client.turnEvents(turnId: turnId, after: last) {
                                self.update(turnId) { $0.apply(event) }
                            }
                            self.update(turnId) { if $0.isActive { $0.turn = turn } }
                            break
                        }
                    }
                } catch is CancellationError {
                    return
                } catch let error as ChatError where error.status == 404 {
                    self.update(turnId) {
                        $0.turn.status = .failed
                        $0.turn.error = L10n.string("This response no longer exists.")
                    }
                    break
                } catch {
                    failures += 1
                    if failures >= 3 { self.errorMessage = error.localizedDescription }
                }
                let delay = min(30.0, pow(2.0, Double(min(failures, 5))))
                try? await Task.sleep(for: .seconds(delay))
            }
            guard let self else { return }
            self.followers[turnId] = nil
            if self.transcript(turnId)?.isActive == false, let conversationId = self.conversationId {
                self.errorMessage = nil
                self.app?.turnDidEnd(conversationId: conversationId)
            }
        }
    }

    private func transcript(_ turnId: String) -> TurnTranscript? {
        turns.first { $0.id == turnId }
    }

    private func update(_ turnId: String, _ change: (inout TurnTranscript) -> Void) {
        guard let index = turns.firstIndex(where: { $0.id == turnId }) else { return }
        change(&turns[index])
    }

    // MARK: Attachments

    /// Adds photos picked from the library.
    func addPhotos(_ items: [PhotosPickerItem]) async {
        await addFiles(OutgoingAttachment.readers(photos: items))
    }

    /// Adds a photo just taken with the camera, as a JPEG.
    func addPhoto(_ image: UIImage) async {
        await addFiles([OutgoingAttachment.reader(camera: image, besides: attachments)])
    }

    /// Adds files picked in the Files app.
    func addFiles(at urls: [URL]) async {
        await addFiles(OutgoingAttachment.readers(files: urls))
    }

    /// Reads each file and adds the ones that fit, reporting the first that doesn't.
    private func addFiles(_ readers: [OutgoingAttachment.Reader]) async {
        isAddingAttachments = true
        defer { isAddingAttachments = false }
        let (files, problem) = await OutgoingAttachment.add(readers, to: attachments, imagesAllowed: acceptsImages)
        attachments = files
        if let problem { errorMessage = problem }
    }

    func removeAttachment(_ file: OutgoingAttachment) {
        attachments.removeAll { $0.id == file.id }
    }

    // MARK: Sending

    func send() async {
        let text = draft.trimmingCharacters(in: .whitespacesAndNewlines)
        guard canSend else { return }
        let files = attachments
        let commands = skillCommands
        let skills = commands + inlineSkills
        draft = ""
        attachments = []
        skillCommands = []
        if !(await send(text: SlashCommands.content(commands: commands, text: text), attachments: files, skills: skills)) {
            draft = MessageDraft.putBack(text, before: SlashCommands.content(commands: skillCommands, text: draft))
            attachments = files
            skillCommands = commands
        }
    }

    /// Sends `text`, with `attachments`, as the next message. Returns whether the server took it.
    @discardableResult
    func send(text: String, attachments: [OutgoingAttachment] = [], skills: [String] = []) async -> Bool {
        guard let app, !isActive else { return false }
        guard let client = app.client else {
            errorMessage = ChatError.notConfigured.errorDescription
            return false
        }
        pendingPrompt = text
        pendingAttachments = attachments.map(\.info)
        errorMessage = nil
        defer {
            pendingPrompt = nil
            pendingAttachments = []
        }
        let settings = app.settings
        do {
            let id: String
            if let conversationId {
                id = conversationId
            } else {
                let created = try await client.createConversation(isPrivate: isPrivate)
                id = created.id
                conversationId = id
                startedHere = true
                if created.isPrivate { app.remember(created) }
                app.chatDidStart(self, conversationId: id)
            }
            let turn = try await client.send(conversationId: id, .init(
                content: text,
                // While the server picks the model, a pick saved earlier is not sent.
                model: settings.model.isEmpty || !app.modelSelection ? nil : settings.model,
                reasoning: settings.reasoning.isEmpty || !app.modelSelection ? nil : settings.reasoning,
                attachments: attachments.isEmpty ? nil : attachments.map(\.upload),
                plan: settings.plan.isEmpty ? nil : settings.plan,
                // The reply comes in the interface language.
                locale: LanguageStore.shared.effectiveTag,
                // "Today" and "tomorrow" are the user's.
                timezone: TimeZone.current.identifier,
                skills: skills.isEmpty ? nil : skills,
                planConfirm: settings.planConfirm.isEmpty ? nil : settings.planConfirm
            ))
            turns.append(TurnTranscript(turn: turn))
            follow(turnId: turn.id)
            Task { await app.refresh() }
            return true
        } catch {
            errorMessage = error.localizedDescription
            if (error as? ChatError)?.status == 409 {
                // A response is running, most likely started from another device: show it.
                await reload()
            }
            return false
        }
    }

    /// Answers the open clarifying questions.
    func answer(_ questions: Questions, with answers: [ClarifyAnswer.Answer]) async {
        await send(text: ClarifyAnswer.text(for: questions, answers: answers))
    }

    func stop() async {
        guard let active = turns.last(where: { $0.isActive }), let client else { return }
        do {
            try await client.cancel(turnId: active.id)
        } catch ChatError.api(409, _, _) {
            // Already finished; the stream will deliver the terminal event.
        } catch {
            errorMessage = error.localizedDescription
        }
    }

    // MARK: Plans and approvals

    func decide(_ approval: Approval, in turn: TurnTranscript, decision: String) async {
        guard let client else { return }
        do {
            try await client.decideApproval(turnId: turn.id, approvalId: approval.id, decision: decision)
            // The stream brings `approval.resolved`; until then, show the choice.
            update(turn.id) { transcript in
                if let index = transcript.items.firstIndex(where: { $0.id == "approval-\(approval.id)" }),
                   case .approval(var a) = transcript.items[index], a.isPending {
                    a.decision = decision
                    a.by = "user"
                    transcript.items[index] = .approval(a)
                }
            }
        } catch ChatError.api(409, _, _) {
            // No longer waiting: the stream has, or will have, the outcome.
        } catch {
            errorMessage = error.localizedDescription
        }
    }

    // MARK: What Cedar could not do, and what waits for approval

    /// What was decided about the report `call` made in `turn`; `nil` while it is open.
    func feedbackDecision(for call: ToolCall, in turn: TurnTranscript) -> FeedbackDecision? {
        feedbackDecisions[FeedbackDecision.key(turnId: turn.id, callId: call.id)]
    }

    /// Sends the report `call` made as feedback, which keeps it on the person's server, or
    /// dismisses it. Throws the server's reason when it refuses, for the card to show. The
    /// answer is the decision that stands, which is an earlier one when another device was first.
    func decideLimitation(_ call: ToolCall, in turn: TurnTranscript, send: Bool, comment: String) async throws {
        guard let report = call.limitation else { return }
        guard let client else { throw ChatError.notConfigured }
        let body = send ? FeedbackBody.send(report, comment: comment) : FeedbackBody.dismiss
        let answer = try await client.decideLimitation(turnId: turn.id, callId: call.id, body)
        feedbackDecisions[FeedbackDecision.key(turnId: turn.id, callId: call.id)] = answer.feedback
    }

    // MARK: Follow-ups

    /// What was decided about the follow-up `call` suggested in `turn`; `nil` while it is open.
    func followUpDecision(for call: ToolCall, in turn: TurnTranscript) -> FollowUpDecision? {
        followUpDecisions[FollowUpDecision.key(turnId: turn.id, callId: call.id)]
    }

    /// Sets up the follow-up `call` suggested (a one-off agent) or dismisses it. Throws the
    /// server's reason when it refuses, for the card to show. The answer is the decision that
    /// stands, which is an earlier one when another device was first.
    func decideFollowUp(_ call: ToolCall, in turn: TurnTranscript, accept: Bool) async throws {
        guard let followUp = call.followUp else { return }
        guard let client else { throw ChatError.notConfigured }
        let body = accept ? FollowUpBody.accept(followUp) : FollowUpBody.dismiss
        let answer = try await client.decideFollowup(turnId: turn.id, callId: call.id, body)
        followUpDecisions[answer.followup.key] = answer.followup
        if let agent = answer.agent { app?.agentWasMade(agent) }
    }

    func agree(to plan: Plan, in turn: TurnTranscript) async {
        guard let client else { return }
        do {
            try await client.answerPlan(turnId: turn.id, steps: plan.steps)
        } catch ChatError.api(409, _, _) {
        } catch {
            errorMessage = error.localizedDescription
        }
    }
}
