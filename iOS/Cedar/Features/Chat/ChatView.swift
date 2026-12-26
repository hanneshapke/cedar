import PhotosUI
import SwiftUI

struct ChatView: View {
    @Environment(AppModel.self) private var app
    @Bindable var chat: ChatModel
    @FocusState private var composerFocused: Bool
    @State private var starError: String?
    @State private var showingFiles = false
    @State private var showingContribute = false
    /// The detail of the agent whose run this is, and the form that makes an agent from this chat.
    @State private var showingAgent: AgentSelection?
    @State private var makingAgent: AgentFormContext?
    /// The agent the form just made: its detail opens once the form is gone.
    @State private var madeAgent: AgentSelection?
    /// The turn seen going on here, whose end is news.
    @State private var watchedTurn: String?

    private let bottomID = "bottom"

    var body: some View {
        ScrollViewReader { proxy in
            ScrollView {
                LazyVStack(alignment: .leading, spacing: 20) {
                    if chat.turns.isEmpty && chat.pendingPrompt == nil {
                        if chat.isLoading {
                            ProgressView().frame(maxWidth: .infinity).padding(.top, 40)
                        } else if chat.conversationId == nil {
                            Greeting()
                        }
                    }
                    ForEach(chat.turns) { turn in
                        TurnView(turn: turn, chat: chat, webURL: webURL, isLast: turn.id == chat.turns.last?.id,
                                 openAgent: { agentId, title in
                                     showingAgent = AgentSelection(id: agentId, title: title)
                                 })
                    }
                    if let questions = chat.openQuestions, chat.pendingPrompt == nil {
                        QuestionsView(questions: questions) { answers in
                            Task { await chat.answer(questions, with: answers) }
                        }
                        // Its own identity per turn (a fresh form for new questions), never the turn's
                        // id itself: the ForEach above already uses that, and a lazy stack draws only
                        // one of two views that share an id.
                        .id("questions-\(chat.turns.last?.id ?? "")")
                    }
                    if let pending = chat.pendingPrompt {
                        UserBubble(text: pending, attachments: chat.pendingAttachments)
                        ProgressView().padding(.leading, 4)
                    }
                    if let error = chat.errorMessage {
                        ErrorBanner(message: error) { chat.errorMessage = nil }
                    }
                    Color.clear.frame(height: 1).id(bottomID)
                }
                .padding(.horizontal)
                .padding(.top, 12)
                .frame(maxWidth: 820)
                .frame(maxWidth: .infinity)
            }
            .background(Theme.canvas)
            .scrollDismissesKeyboard(.interactively)
            .defaultScrollAnchor(.bottom)
            .onChange(of: scrollSignature) {
                withAnimation(Animation.easeOut(duration: 0.2).unlessReduced) { proxy.scrollTo(bottomID, anchor: .bottom) }
            }
        }
        .safeAreaInset(edge: .bottom) {
            Composer(chat: chat, focused: $composerFocused)
        }
        .task(id: chat.spokenState) { await speak(chat.spokenState) }
        .safeAreaInset(edge: .top, spacing: 0) {
            VStack(spacing: 0) {
                // A private chat says so for as long as it is open, and can be ended from here.
                if chat.isPrivate {
                    PrivateNote(started: chat.conversationId != nil) { app.endPrivateChat() }
                }
                // An agent's run says whose it is; the badge opens the agent.
                if let agent = runAgent {
                    AgentBadge(agent: agent) {
                        showingAgent = AgentSelection(id: agent.id, title: agent.title)
                    }
                }
            }
        }
        .navigationTitle(title)
        .navigationBarTitleDisplayMode(.inline)
        .toolbarBackground(Theme.canvas, for: .navigationBar)
        .toolbar {
            // Before the first message, on a server that has them: make this chat a private one.
            if chat.conversationId == nil, chat.pendingPrompt == nil, app.serverHasPrivateChats {
                ToolbarItem(placement: .topBarTrailing) {
                    Button {
                        chat.isPrivate.toggle()
                    } label: {
                        Label("Private Chat", systemImage: chat.isPrivate ? "eye.slash.fill" : "eye.slash")
                    }
                    .tint(chat.isPrivate ? Theme.accent : nil)
                    .accessibilityAddTraits(chat.isPrivate ? .isSelected : [])
                }
            }
            // A private chat can't be starred, contributed or made into an agent: it isn't kept.
            if let id = chat.conversationId, !chat.isPrivate {
                let starred = app.isStarred(conversationId: id)
                ToolbarItem(placement: .topBarTrailing) {
                    Button {
                        Task {
                            do {
                                try await app.setStarred(conversationId: id, !starred)
                            } catch {
                                starError = error.localizedDescription
                            }
                        }
                    } label: {
                        Label(starred ? "Unstar" : "Star", systemImage: starred ? "star.fill" : "star")
                    }
                    .tint(starred ? Theme.attentionFill : nil)
                }
            }
            if chat.conversationId != nil, app.serverHasContributions, !chat.isPrivate {
                ToolbarItem(placement: .topBarTrailing) {
                    Button {
                        showingContribute = true
                    } label: {
                        Label("Contribute", systemImage: "square.and.arrow.up")
                    }
                }
            }
            if canMakeAgent {
                ToolbarItem(placement: .topBarTrailing) {
                    Button {
                        makeAgent()
                    } label: {
                        Label("Make Agent", systemImage: "clock.arrow.circlepath")
                    }
                }
            }
            if chat.conversationId != nil, chat.client != nil {
                ToolbarItem(placement: .topBarTrailing) {
                    Button {
                        showingFiles = true
                    } label: {
                        Label("Files", systemImage: "folder")
                    }
                }
            }
            if let webURL {
                ToolbarItem(placement: .topBarTrailing) {
                    Link(destination: webURL) {
                        Label("Open on the web", systemImage: "safari")
                    }
                }
            }
        }
        .alert("Could Not Change the Star", isPresented: Binding(
            get: { starError != nil },
            set: { if !$0 { starError = nil } }
        )) {
            Button("OK", role: .cancel) {}
        } message: {
            Text(starError ?? "")
        }
        .sheet(isPresented: $showingContribute) {
            if let id = chat.conversationId {
                ContributeView(conversationId: id)
            }
        }
        .sheet(isPresented: $showingFiles) {
            if let id = chat.conversationId, let client = chat.client {
                WorkspaceFilesView(conversationId: id, client: client)
            }
        }
        .sheet(item: $showingAgent) { selection in
            AgentDetailView(agentId: selection.id, title: selection.title)
        }
        .sheet(item: $makingAgent, onDismiss: {
            // The new agent's detail follows its form: a webhook's secret is shown only there.
            if let madeAgent {
                self.madeAgent = nil
                showingAgent = madeAgent
            }
        }) { context in
            AgentFormView(context: context) { agent in
                madeAgent = AgentSelection(id: agent.id, title: agent.title)
            }
        }
        .task { await chat.start() }
        .onAppear {
            if chat.conversationId == nil { composerFocused = true }
        }
    }

    private var title: String {
        // Not what was written in it: the title also shows in the app switcher.
        if chat.isPrivate { return L10n.string("Private Chat") }
        if let id = chat.conversationId, let conversation = app.conversation(id: id) {
            return app.title(for: conversation)
        }
        return chat.turns.first.map { firstLine($0.prompt) } ?? L10n.string("New Chat")
    }

    /// The agent whose run this conversation is, if it is one.
    private var runAgent: AgentRef? {
        chat.conversationId.flatMap { app.agent(ofConversation: $0) }
    }

    /// A chat with a finished response can become an agent; an agent's own run can't.
    private var canMakeAgent: Bool {
        chat.conversationId != nil && runAgent == nil && !chat.isActive && !chat.isPrivate
            && chat.turns.contains { $0.turn.status == .completed }
    }

    /// Opens the agent form for this conversation; the server writes the prompt from it.
    private func makeAgent() {
        guard let id = chat.conversationId else { return }
        let conversation = app.conversation(id: id)
        makingAgent = AgentFormContext(conversationId: id,
                                       title: conversation.map { app.title(for: $0) } ?? "",
                                       model: conversation?.model ?? "",
                                       reasoning: conversation?.reasoning ?? "",
                                       limits: app.agentLimits)
    }

    private var webURL: URL? {
        guard let id = chat.conversationId, let client = app.client else { return nil }
        return client.webURL(conversationId: id)
    }

    private func firstLine(_ text: String) -> String {
        let line = text.split(whereSeparator: \.isNewline).first.map { $0.trimmingCharacters(in: .whitespaces) } ?? L10n.string("New Chat")
        return line.count > 80 ? String(line.prefix(80)) + "…" : line
    }

    /// Changes whenever new content arrives, to keep the newest content in view.
    /// Tells VoiceOver, wherever it is, when the response being watched needs the person or is over.
    /// The steps on the way go unspoken, and so does a response that was over when it was opened.
    private func speak(_ state: ChatModel.SpokenState?) async {
        guard let state else { return }
        if state.isActive { watchedTurn = state.turnId }
        guard let message = state.message, watchedTurn == state.turnId else { return }
        // An event replayed on opening is followed by the one that settles it, which cancels this.
        do { try await Task.sleep(for: .milliseconds(400)) } catch { return }
        AccessibilityNotification.Announcement(L10n.string(message)).post()
    }

    private var scrollSignature: [Int] {
        [chat.turns.count, chat.turns.last?.lastSeq ?? 0, chat.pendingPrompt == nil ? 0 : 1, chat.openQuestions == nil ? 0 : 1]
    }
}

/// What a private chat is, above the conversation, with the way out of it once it has started.
private struct PrivateNote: View {
    let started: Bool
    let end: () -> Void

    var body: some View {
        HStack(alignment: .top, spacing: 10) {
            Image(systemName: "eye.slash")
                .foregroundStyle(Theme.accent)
                .accessibilityHidden(true)
            Group {
                if started {
                    Text("Private chat: nothing of it is kept or remembered, and it is deleted when you leave it.")
                } else {
                    Text("Private chat. It stays out of your conversations and search, nothing from it is remembered, no records or trace of it are kept, and no notifications are sent. It is deleted when you leave it.")
                }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            if started {
                Button("End Chat", action: end)
                    .buttonStyle(.bordered)
                    .controlSize(.small)
            }
        }
        .font(.cedar(.footnote))
        .foregroundStyle(Theme.muted)
        .padding(.horizontal, 14)
        .padding(.vertical, 10)
        .frame(maxWidth: .infinity)
        .background(Theme.raised)
    }
}

private struct Greeting: View {
    var body: some View {
        VStack(spacing: 16) {
            CedarBadge()
                .padding(.bottom, 4)
            Text("What should Cedar take on?")
                .font(.cedar(.title2, .semibold))
                .multilineTextAlignment(.center)
            Text("It can search the web, work with your files and run the numbers, in a sealed space of its own. Follow-ups pick up where it left off.")
                .font(.cedar(.subheadline))
                .foregroundStyle(Theme.muted)
                .multilineTextAlignment(.center)
                .frame(maxWidth: 340)
        }
        .frame(maxWidth: .infinity)
        .padding(.top, 72)
        .padding(.horizontal)
    }
}

struct UserBubble: View {
    let text: String
    var attachments: [AttachmentInfo] = []

    var body: some View {
        HStack {
            Spacer(minLength: 48)
            VStack(alignment: .trailing, spacing: 6) {
                Text(text)
                    .textSelection(.enabled)
                if !attachments.isEmpty {
                    HStack(spacing: 6) {
                        ForEach(attachments, id: \.self) { file in
                            HStack(spacing: 4) {
                                Label(file.name, systemImage: file.kind.symbol)
                                    .lineLimit(1)
                                // A document says what it is (DOCX, XLSX, PDF…); a photo shows itself.
                                if let format = file.kind.formatName {
                                    Text(verbatim: format)
                                        .foregroundStyle(Theme.ink2)
                                }
                            }
                            .font(.cedar(.caption))
                            .padding(.horizontal, 8)
                            .padding(.vertical, 4)
                            .background(Theme.raised, in: RoundedRectangle(cornerRadius: 3))
                            .accessibilityElement(children: .combine)
                        }
                    }
                }
            }
            .foregroundStyle(Theme.ink)
            .padding(.horizontal, 15)
            .padding(.vertical, 10)
            .background(Theme.surface, in: RoundedRectangle(cornerRadius: Theme.cardRadius))
        }
    }
}

private struct ErrorBanner: View {
    let message: String
    let dismiss: () -> Void

    var body: some View {
        HStack(alignment: .top) {
            Image(systemName: "exclamationmark.triangle.fill")
            Text(message).frame(maxWidth: .infinity, alignment: .leading)
            Button(action: dismiss) {
                Image(systemName: "xmark")
            }
            .buttonStyle(.plain)
            .accessibilityLabel("Dismiss")
        }
        .font(.cedar(.footnote))
        .foregroundStyle(Theme.error)
        .padding(12)
        .background(Theme.error.opacity(0.1), in: RoundedRectangle(cornerRadius: 4, style: .continuous))
        .overlay(RoundedRectangle(cornerRadius: 4, style: .continuous).strokeBorder(Theme.error.opacity(0.25)))
    }
}

private struct Composer: View {
    @Bindable var chat: ChatModel
    var focused: FocusState<Bool>.Binding
    @Environment(\.verticalSizeClass) private var verticalSizeClass
    @State private var showingPhotos = false
    @State private var showingFiles = false
    @State private var showingCamera = false
    @State private var photos: [PhotosPickerItem] = []

    var body: some View {
        VStack(spacing: 8) {
            if !chat.attachments.isEmpty {
                ScrollView(.horizontal, showsIndicators: false) {
                    HStack(spacing: 8) {
                        ForEach(chat.attachments) { file in
                            AttachmentChip(file: file) { chat.removeAttachment(file) }
                        }
                    }
                }
            }
            if !chat.skillSuggestions.isEmpty {
                SkillSuggestions(skills: chat.skillSuggestions) { chat.pickSkill($0) }
            }
            row
            if let hint = chat.skillTaskHint {
                Text(hint)
                    .font(.cedar(.footnote))
                    .foregroundStyle(Theme.muted)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .padding(.horizontal, 14)
            }
        }
        .task { await chat.loadSkills() }
        // `/csv-report ` typed in full becomes a token, as a picked one does.
        .onChange(of: chat.draft) { chat.absorbSlashCommands() }
        .padding(.horizontal, 12)
        .padding(.top, 4)
        .padding(.bottom, 8)
        .frame(maxWidth: 820)
        .frame(maxWidth: .infinity)
        // The conversation fades out under the composer rather than stopping at a bar.
        .background {
            LinearGradient(colors: [Theme.canvas.opacity(0), Theme.canvas, Theme.canvas],
                           startPoint: .top, endPoint: .bottom)
                .padding(.top, -16)
                .ignoresSafeArea(edges: .bottom)
        }
        .photosPicker(isPresented: $showingPhotos, selection: $photos,
                      maxSelectionCount: OutgoingAttachment.maxFiles, matching: .images)
        .onChange(of: photos) {
            guard !photos.isEmpty else { return }
            let picked = photos
            photos = []
            Task { await chat.addPhotos(picked) }
        }
        .fullScreenCover(isPresented: $showingCamera) {
            CameraPicker { image in
                Task { await chat.addPhoto(image) }
            }
            .ignoresSafeArea()
        }
        .fileImporter(isPresented: $showingFiles,
                      allowedContentTypes: OutgoingAttachment.pickerTypes(imagesAllowed: chat.acceptsImages),
                      allowsMultipleSelection: true) { result in
            switch result {
            case .success(let urls):
                Task { await chat.addFiles(at: urls) }
            case .failure(let error):
                chat.errorMessage = error.localizedDescription
            }
        }
    }

    private var row: some View {
        HStack(alignment: .bottom, spacing: 0) {
            attachMenu
            // The tokens, then a token for each skill named further on in the text.
            ForEach(chat.skillCommands + chat.inlineSkills, id: \.self) { name in
                SkillToken(name: name) { chat.removeSkillCommand(name) }
                    .frame(minHeight: 44)
                    .padding(.trailing, 4)
            }
            TextField(chat.openQuestions == nil ? "Message Cedar" : "Or answer in your own words", text: $chat.draft, axis: .vertical)
                .lineLimit(FoldLayout.composerLineLimit(verticalSizeClass: verticalSizeClass))
                .focused(focused)
                .foregroundStyle(Theme.ink)
                // A single line is exactly as tall as the buttons' 44pt, so they sit centred on it;
                // as the draft grows they stay pinned to the last line.
                .padding(.vertical, 11)
                .frame(minHeight: 44)
                .padding(.horizontal, 2)
            if chat.isActive {
                Button {
                    Task { await chat.stop() }
                } label: {
                    Image(systemName: "stop.fill")
                        .font(.system(size: 13, weight: .bold))
                        .foregroundStyle(Theme.canvas)
                        .frame(width: 36, height: 36)
                        .background(Theme.ink, in: RoundedRectangle(cornerRadius: Theme.chipRadius))
                        .tapTarget()
                }
                .buttonStyle(.plain)
                .accessibilityLabel("Stop")
                .disabled(chat.pendingPrompt != nil)
            } else {
                Button {
                    Task { await chat.send() }
                } label: {
                    Image(systemName: "arrow.up")
                        .font(.system(size: 16, weight: .bold))
                        .foregroundStyle(chat.canSend ? Theme.onAttention : Theme.muted)
                        .frame(width: 36, height: 36)
                        .background(chat.canSend ? Theme.attentionFill : Theme.raised, in: RoundedRectangle(cornerRadius: Theme.chipRadius))
                        .animation(.snappy(duration: 0.15), value: chat.canSend)
                        .tapTarget()
                }
                .buttonStyle(.plain)
                .accessibilityLabel("Send")
                .disabled(!chat.canSend)
            }
        }
        .padding(1) // and 4 more around each button's square, inside its 44pt
        .background(Theme.surface, in: RoundedRectangle(cornerRadius: 4, style: .continuous))
    }

    /// The camera and the photo library (when the model takes images) and documents (PDFs, Word,
    /// Excel and PowerPoint files) or images from Files.
    private var attachMenu: some View {
        Menu {
            if chat.acceptsImages {
                if CameraPicker.isAvailable {
                    Button {
                        showingCamera = true
                    } label: {
                        Label("Take Photo", systemImage: "camera")
                    }
                }
                Button {
                    showingPhotos = true
                } label: {
                    Label("Photo Library", systemImage: "photo.on.rectangle")
                }
            }
            Button {
                showingFiles = true
            } label: {
                Label(chat.acceptsImages ? "Choose Files" : "Choose Documents", systemImage: "folder")
            }
        } label: {
            Group {
                if chat.isAddingAttachments {
                    ProgressView()
                } else {
                    Image(systemName: "plus")
                        .font(.system(size: 17, weight: .semibold))
                        .foregroundStyle(Theme.muted)
                }
            }
            .frame(width: 36, height: 36)
            .background(Theme.raised, in: RoundedRectangle(cornerRadius: Theme.chipRadius))
            .tapTarget()
        }
        .accessibilityLabel(chat.acceptsImages ? "Attach images or documents" : "Attach documents")
        .disabled(chat.isActive || chat.isAddingAttachments || chat.attachments.count >= OutgoingAttachment.maxFiles)
    }
}

/// A skill the next message invokes, in the message box: `/name` in the accent colour, which
/// removes it when tapped.
private struct SkillToken: View {
    let name: String
    let remove: () -> Void

    var body: some View {
        Button(action: remove) {
            Text(verbatim: "/\(name)")
                .font(.cedar(.body, .medium))
                .foregroundStyle(Theme.accent)
                .lineLimit(1)
                .padding(.horizontal, 7)
                .padding(.vertical, 3)
                .background(Theme.accentWash, in: RoundedRectangle(cornerRadius: 4, style: .continuous))
                .overlay(RoundedRectangle(cornerRadius: 4, style: .continuous).strokeBorder(Theme.accentLine))
        }
        .buttonStyle(.plain)
        .accessibilityLabel(L10n.format("Remove %@", "/\(name)"))
        .accessibilityHint("Skill")
    }
}

/// The skills a `/` in the message box could be, above it: tap one to invoke it.
private struct SkillSuggestions: View {
    let skills: [SkillCatalog.Skill]
    let pick: (SkillCatalog.Skill) -> Void

    var body: some View {
        ScrollView {
            VStack(spacing: 0) {
                ForEach(skills) { skill in
                    Button {
                        pick(skill)
                    } label: {
                        VStack(alignment: .leading, spacing: 2) {
                            Text(verbatim: "/\(skill.name)")
                                .font(.cedar(.callout, .medium))
                                .foregroundStyle(Theme.accent)
                            if !skill.description.isEmpty {
                                Text(skill.description)
                                    .font(.cedar(.caption))
                                    .foregroundStyle(Theme.muted)
                                    .lineLimit(2)
                                    .multilineTextAlignment(.leading)
                            }
                        }
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .padding(.horizontal, 12)
                        .padding(.vertical, 8)
                        .contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                    if skill.id != skills.last?.id { Divider().padding(.leading, 12) }
                }
            }
        }
        .scrollBounceBehavior(.basedOnSize)
        .frame(maxHeight: 220)
        .fixedSize(horizontal: false, vertical: true)
        .background(Theme.surface, in: RoundedRectangle(cornerRadius: 4, style: .continuous))
        .accessibilityElement(children: .contain)
        .accessibilityLabel("Skills")
    }
}

/// A file picked for the next message, with a thumbnail for images and a remove button.
struct AttachmentChip: View {
    let file: OutgoingAttachment
    let remove: () -> Void
    @State private var thumbnail: UIImage?

    var body: some View {
        HStack(spacing: 6) {
            Group {
                if let thumbnail {
                    Image(uiImage: thumbnail)
                        .resizable()
                        .scaledToFill()
                } else {
                    Image(systemName: file.kind.symbol)
                        .foregroundStyle(Theme.muted)
                }
            }
            .frame(width: 28, height: 28)
            .clipShape(RoundedRectangle(cornerRadius: 4))
            VStack(alignment: .leading, spacing: 0) {
                Text(file.name)
                    .font(.cedar(.caption))
                    .lineLimit(1)
                Text(file.detail)
                    .font(.cedar(.caption2))
                    .foregroundStyle(Theme.muted)
            }
            .frame(maxWidth: 140, alignment: .leading)
            Button(action: remove) {
                Image(systemName: "xmark.circle.fill")
                    .foregroundStyle(Theme.muted)
            }
            .buttonStyle(.plain)
            .accessibilityLabel("Remove \(file.name)")
        }
        .padding(.leading, 4)
        .padding(.trailing, 8)
        .padding(.vertical, 4)
        .background(Theme.surface, in: RoundedRectangle(cornerRadius: 3))
        .task(id: file.id) {
            guard file.isImage else { return }
            let data = file.data
            thumbnail = await Task.detached {
                UIImage(data: data)?.preparingThumbnail(of: CGSize(width: 84, height: 84))
            }.value
        }
    }
}
