import SwiftUI

struct ConversationListView: View {
    @Environment(AppModel.self) private var app
    @State private var renaming: Conversation?
    @State private var newTitle = ""
    @State private var actionError: String?
    /// The agent whose detail is up, and the form for a new agent or one being changed.
    @State private var showingAgent: AgentSelection?
    @State private var agentForm: AgentFormContext?
    /// The agent the form just made: its detail opens once the form is gone.
    @State private var createdAgent: AgentSelection?
    @State private var deletingAgent: Agent?
    /// The ask whose outcome is up, and whether the sheet to ask with a When is.
    @State private var showingOutcome: OutcomeSelection?
    @State private var asking = false

    var body: some View {
        @Bindable var app = app
        List(selection: $app.selection) {
            if app.isSearching {
                searchRows
            } else {
                switch app.sidebarMode {
                case .today:
                    TodayRows(actionError: $actionError,
                              showOutcome: { showingOutcome = OutcomeSelection(id: $0) },
                              showAgent: { showingAgent = AgentSelection(id: $0.id, title: $0.title) },
                              ask: { asking = true })
                case .chats: chats
                case .starred: starredRows
                case .agents:
                    AgentRows(actionError: $actionError,
                              show: { showingAgent = AgentSelection(id: $0.id, title: $0.title) },
                              edit: { agentForm = AgentFormContext(agent: $0, limits: app.agentLimits) },
                              create: { agentForm = AgentFormContext(limits: app.agentLimits) },
                              delete: { deletingAgent = $0 })
                }
            }
        }
        .listStyle(.plain)
        .scrollContentBackground(.hidden)
        .background(Theme.canvas)
        .safeAreaInset(edge: .top, spacing: 0) {
            // A search looks through all three lists, so the switch steps aside for it.
            if !app.isSearching {
                VStack(spacing: 8) {
                    SidebarSwitch(mode: $app.sidebarMode, needsYou: app.timeline?.needsYou ?? 0, agentsUnread: app.agentsUnread)
                    if app.sidebarMode == .agents {
                        Picker("Show", selection: $app.agentsTab) {
                            Text("Agents").tag(AgentsTab.agents)
                            Text("Activity").tag(AgentsTab.activity)
                        }
                        .pickerStyle(.segmented)
                        .labelsHidden()
                    }
                }
                .padding(.horizontal)
                .padding(.top, 4)
                .padding(.bottom, 10)
                .background(Theme.canvas)
            }
        }
        .searchable(text: $app.searchText, placement: .navigationBarDrawer(displayMode: .always), prompt: Text("Search conversations"))
        .autocorrectionDisabled()
        .task(id: app.searchQuery) {
            // A moment after the last keystroke; an emptied field clears the results at once.
            if app.isSearching {
                try? await Task.sleep(for: .milliseconds(250))
                guard !Task.isCancelled else { return }
            }
            await app.search()
        }
        .onChange(of: app.sidebarMode) { _, mode in
            switch mode {
            // The periodic refresh reads the river (see `TodayPresentation`).
            case .today: break
            case .chats: break
            // Stars set on the web or the desktop app since the last refresh.
            case .starred: Task { await app.refresh() }
            case .agents: Task { await app.refreshAgentsList() }
            }
        }
        .onChange(of: app.agentsTab) { _, tab in
            if tab == .activity { Task { await app.refreshActivity() } }
        }
        .overlay {
            if app.isSearching {
                if app.searchResults?.isEmpty == true && app.searchExtras?.isEmpty != false && app.searchError == nil {
                    ContentUnavailableView {
                        Label("No Results", systemImage: "magnifyingglass")
                    } description: {
                        Text("Nothing found for “\(app.searchQuery)”. Titles and messages are searched.")
                    }
                } else if app.searchResults == nil && app.searchError == nil {
                    ProgressView()
                }
            } else {
                switch app.sidebarMode {
                case .today:
                    // The Today list says so itself, in a row, when it has nothing to show.
                    EmptyView()
                case .chats:
                    if app.conversations.isEmpty && !app.isRefreshing {
                        if let error = app.listError {
                            // Nothing to list and no server: say what went wrong and where to fix it.
                            ContentUnavailableView {
                                Label("Can't Reach Your Cedar", systemImage: "wifi.exclamationmark")
                            } description: {
                                Text(error)
                            } actions: {
                                Button {
                                    app.showingSettings = true
                                } label: {
                                    Label("Connection Settings", systemImage: "gearshape")
                                }
                                .primaryButton()
                                Button("Try Again") {
                                    Task { await app.refresh() }
                                }
                            }
                        } else {
                            ContentUnavailableView("No Conversations", systemImage: "bubble.left.and.bubble.right",
                                                   description: Text("Ask Cedar something to get started."))
                        }
                    }
                case .starred:
                    if app.starred.isEmpty && app.starredError == nil {
                        if app.starredLoaded {
                            ContentUnavailableView("No Starred Conversations", systemImage: "star",
                                                   description: Text("Star a chat or an agent's run, here or on the web, to keep it at hand on every device."))
                        } else {
                            ProgressView()
                        }
                    }
                case .agents:
                    // The Agents list says so itself, in a row, when it has nothing to show.
                    EmptyView()
                }
            }
        }
        .navigationTitle(Text(verbatim: "Cedar"))
        // The wordmark stands in for the title, so it shows whatever the list does under it.
        .navigationBarTitleDisplayMode(.inline)
        .toolbarBackground(Theme.canvas, for: .navigationBar)
        .refreshable { await app.refresh() }
        .toolbar {
            ToolbarItem(placement: .principal) {
                CedarWordmark()
            }
            ToolbarItem(placement: .topBarLeading) {
                Button {
                    app.showingSettings = true
                } label: {
                    Label("Settings", systemImage: "gearshape")
                }
            }
            ToolbarItem(placement: .topBarTrailing) {
                Button {
                    app.sidebarMode = .chats
                    app.newChat()
                } label: {
                    Label("New Chat", systemImage: "square.and.pencil")
                }
                .disabled(!app.settings.isConfigured)
            }
            if app.sidebarMode == .agents {
                ToolbarItem(placement: .topBarTrailing) {
                    Button {
                        agentForm = AgentFormContext(limits: app.agentLimits)
                    } label: {
                        Label("New Agent", systemImage: "plus")
                    }
                    .disabled(!app.settings.isConfigured)
                }
            }
        }
        .sheet(item: $showingAgent) { selection in
            AgentDetailView(agentId: selection.id, title: selection.title)
        }
        .modifier(TodayPresentation(outcome: $showingOutcome, asking: $asking))
        .sheet(item: $agentForm, onDismiss: {
            // A new agent's detail follows its form, as does one that just got a webhook: the
            // secret is shown only there.
            if let createdAgent {
                self.createdAgent = nil
                showingAgent = createdAgent
            }
        }) { context in
            AgentFormView(context: context) { agent in
                if context.agent == nil || agent.hook?.secret != nil {
                    createdAgent = AgentSelection(id: agent.id, title: agent.title)
                }
                Task { await app.refreshAgentsList() }
            }
        }
        .alert("Delete This Agent?", isPresented: Binding(
            get: { deletingAgent != nil },
            set: { if !$0 { deletingAgent = nil } }
        ), presenting: deletingAgent) { agent in
            Button("Delete", role: .destructive) { delete(agent) }
            Button("Cancel", role: .cancel) {}
        } message: { _ in
            Text("The agent and the conversations of all its runs will be deleted. This can't be undone.")
        }
        .alert("Rename Conversation", isPresented: Binding(
            get: { renaming != nil },
            set: { if !$0 { renaming = nil } }
        )) {
            TextField("Title", text: $newTitle)
            Button("Save") {
                if let renaming { rename(renaming, to: newTitle) }
                renaming = nil
            }
            Button("Cancel", role: .cancel) { renaming = nil }
        }
        .alert("Could Not Do That", isPresented: Binding(
            get: { actionError != nil },
            set: { if !$0 { actionError = nil } }
        )) {
            Button("OK", role: .cancel) {}
        } message: {
            Text(actionError ?? "")
        }
    }

    @ViewBuilder
    private var chats: some View {
        // With nothing listed, the overlay shows the error instead.
        if let error = app.listError, !app.conversations.isEmpty {
            Section {
                Label(error, systemImage: "exclamationmark.triangle")
                    .foregroundStyle(Theme.muted)
                    .font(.cedar(.footnote))
                    .sidebarRow()
            }
        }
        ForEach(app.conversations) { conversation in
            let starred = app.isStarred(conversationId: conversation.id)
            ConversationRow(title: app.title(for: conversation), conversation: conversation,
                            isActive: app.isActive(conversationId: conversation.id), starred: starred)
                .tag(conversation.id)
                .sidebarRow(selected: app.selection == conversation.id)
                .swipeActions {
                    Button(role: .destructive) {
                        delete(conversation)
                    } label: {
                        Label("Delete", systemImage: "trash")
                    }
                    Button {
                        newTitle = app.title(for: conversation)
                        renaming = conversation
                    } label: {
                        Label("Rename", systemImage: "pencil")
                    }
                    .tint(Theme.accent)
                }
                .swipeActions(edge: .leading) {
                    StarButton(starred: starred) { setStarred(conversation, !starred) }
                }
                .contextMenu {
                    StarButton(starred: starred) { setStarred(conversation, !starred) }
                    Button {
                        newTitle = app.title(for: conversation)
                        renaming = conversation
                    } label: {
                        Label("Rename", systemImage: "pencil")
                    }
                    if let client = app.client {
                        Link(destination: client.webURL(conversationId: conversation.id)) {
                            Label("Open on the Web", systemImage: "safari")
                        }
                    }
                    Button(role: .destructive) {
                        delete(conversation)
                    } label: {
                        Label("Delete", systemImage: "trash")
                    }
                }
        }
    }

    /// Chats and agents' runs together, most recently starred first.
    @ViewBuilder
    private var starredRows: some View {
        if let error = app.starredError {
            Section {
                Label(error, systemImage: "exclamationmark.triangle")
                    .foregroundStyle(Theme.muted)
                    .font(.cedar(.footnote))
                    .sidebarRow()
            }
        }
        ForEach(app.starred) { conversation in
            ConversationRow(title: app.title(for: conversation), conversation: conversation,
                            isActive: app.isActive(conversationId: conversation.id), starred: false)
                .tag(conversation.id)
                .sidebarRow(selected: app.selection == conversation.id)
                .swipeActions {
                    StarButton(starred: true) { setStarred(conversation, false) }
                }
                .contextMenu {
                    StarButton(starred: true) { setStarred(conversation, false) }
                    if let client = app.client {
                        Link(destination: client.webURL(conversationId: conversation.id)) {
                            Label("Open on the Web", systemImage: "safari")
                        }
                    }
                }
        }
    }

    /// What a search found in the titles and messages: chats and agents' runs together, most
    /// recently active first, each with the passage that matched.
    @ViewBuilder
    private var searchRows: some View {
        if let error = app.searchError {
            Section {
                Label(error, systemImage: "exclamationmark.triangle")
                    .foregroundStyle(Theme.muted)
                    .font(.cedar(.footnote))
                    .sidebarRow()
            }
        }
        ForEach(app.searchResults ?? []) { conversation in
            let starred = app.isStarred(conversationId: conversation.id)
            ConversationRow(title: app.title(for: conversation), conversation: conversation,
                            isActive: app.isActive(conversationId: conversation.id), starred: starred,
                            snippet: conversation.snippet, query: app.searchQuery)
                .tag(conversation.id)
                .sidebarRow(selected: app.selection == conversation.id)
                .swipeActions(edge: .leading) {
                    StarButton(starred: starred) { setStarred(conversation, !starred) }
                }
                .contextMenu {
                    StarButton(starred: starred) { setStarred(conversation, !starred) }
                    if let client = app.client {
                        Link(destination: client.webURL(conversationId: conversation.id)) {
                            Label("Open on the Web", systemImage: "safari")
                        }
                    }
                }
        }
        if let extras = app.searchExtras, !extras.isEmpty {
            SearchExtrasRows(extras: extras, showAgent: { showingAgent = AgentSelection(id: $0.id, title: $0.title) })
        }
    }

    private func setStarred(_ conversation: Conversation, _ on: Bool) {
        Task {
            do {
                try await app.setStarred(conversationId: conversation.id, on)
            } catch {
                actionError = error.localizedDescription
            }
        }
    }

    private func rename(_ conversation: Conversation, to title: String) {
        let title = title.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !title.isEmpty else { return }
        Task {
            do {
                try await app.rename(conversation, to: title)
            } catch {
                actionError = error.localizedDescription
            }
        }
    }

    /// Deletes an agent. The server refuses while one of its runs is still going, and says so.
    private func delete(_ agent: Agent) {
        Task {
            do {
                try await app.deleteAgent(agent)
            } catch {
                actionError = error.localizedDescription
                await app.refreshAgentsList()
            }
        }
    }

    private func delete(_ conversation: Conversation) {
        Task {
            do {
                try await app.delete(conversation)
            } catch {
                actionError = error.localizedDescription
                await app.refresh()
            }
        }
    }
}

private struct ConversationRow: View {
    let title: String
    let conversation: Conversation
    let isActive: Bool
    /// Marks the row with a star (the Chats list; the Starred list needs none).
    let starred: Bool
    /// The passage a search matched, shown under the row with the words of `query` marked.
    var snippet: String?
    var query = ""

    var body: some View {
        HStack(alignment: .center, spacing: 12) {
            RowIcon(systemImage: conversation.scheduleId != nil ? "clock.arrow.circlepath" : "bubble.left.and.text.bubble.right",
                    tint: conversation.needsAnswer ? Theme.attention : Theme.accent, isActive: isActive)
            VStack(alignment: .leading, spacing: 4) {
                HStack(alignment: .firstTextBaseline, spacing: 6) {
                    Text(title)
                        .lineLimit(1)
                        .font(.cedar(.body, conversation.unread ? .semibold : .regular))
                    if starred { StarMark() }
                    Spacer(minLength: 4)
                    Text(conversation.updatedAt, format: .relative(presentation: .named, unitsStyle: .abbreviated).locale(L10n.locale))
                        .font(.cedar(.caption, conversation.unread ? .semibold : .regular))
                        .foregroundStyle(conversation.unread ? Theme.accent : Theme.muted)
                        .lineLimit(1)
                        .layoutPriority(1)
                }
                HStack(spacing: 6) {
                    if conversation.scheduleId != nil {
                        Label(conversation.scheduleTitle ?? L10n.string("Agent"), systemImage: "clock")
                            .labelStyle(.titleAndIcon)
                            .lineLimit(1)
                    }
                    if let model = conversation.model, !model.isEmpty {
                        if conversation.scheduleId != nil { Text(verbatim: "·") }
                        Text(verbatim: model)
                            .lineLimit(1)
                    }
                    Spacer(minLength: 4)
                    if conversation.needsAnswer {
                        Text("Needs answer")
                            .font(.cedar(.caption2, .semibold))
                            .padding(.horizontal, 8)
                            .padding(.vertical, 3)
                            .background(Theme.attentionWash, in: RoundedRectangle(cornerRadius: 3))
                            .foregroundStyle(Theme.attention)
                    } else if conversation.unread {
                        UnreadDot()
                    }
                }
                .font(.cedar(.caption))
                .foregroundStyle(Theme.muted)
                if let snippet, !snippet.isEmpty {
                    Text(SearchPassage.marked(snippet, query: query))
                        .font(.cedar(.caption))
                        .foregroundStyle(Theme.muted)
                        .lineLimit(2)
                }
            }
        }
        .padding(.vertical, 6)
        .accessibilityElement(children: .combine)
        .accessibilityLabel([title, starred ? L10n.string("starred") : nil, conversation.unread ? L10n.string("unread") : nil]
            .compactMap { $0 }.joined(separator: ", "))
    }
}

/// The passage a search matched, as its row shows it.
enum SearchPassage {
    /// Where the words of `query` are in `text`, whatever their case, in the order they come.
    static func ranges(in text: String, query: String) -> [Range<String.Index>] {
        var ranges: [Range<String.Index>] = []
        for word in query.split(whereSeparator: \.isWhitespace) {
            var from = text.startIndex
            while from < text.endIndex, let found = text.range(of: word, options: .caseInsensitive, range: from..<text.endIndex) {
                ranges.append(found)
                from = found.upperBound
            }
        }
        return ranges.sorted { $0.lowerBound < $1.lowerBound }
    }

    /// `text` with every word of `query` in the primary color and a heavier weight.
    static func marked(_ text: String, query: String) -> AttributedString {
        var marked = AttributedString(text)
        for found in ranges(in: text, query: query) {
            guard let range = Range(found, in: marked) else { continue }
            marked[range].swiftUI.foregroundColor = Theme.ink
            marked[range].swiftUI.font = .caption.weight(.semibold)
        }
        return marked
    }
}

/// A row's leading tile: what the row is, or a spinner while its agent runs.
struct RowIcon: View {
    let systemImage: String
    var tint: Color = Theme.accent
    var isActive = false

    var body: some View {
        ZStack {
            RoundedRectangle(cornerRadius: 4, style: .continuous)
                .fill(tint.opacity(0.13))
            if isActive {
                ProgressView()
                    .controlSize(.small)
                    .tint(tint)
            } else {
                Image(systemName: systemImage)
                    .font(.system(size: 16, weight: .medium))
                    .foregroundStyle(tint)
            }
        }
        .frame(width: 42, height: 42)
        .accessibilityHidden(true)
    }
}

/// The bar an unread row carries.
struct UnreadDot: View {
    var body: some View {
        RoundedRectangle(cornerRadius: 2)
            .fill(Theme.attentionFill)
            .frame(width: 14, height: 8)
            .accessibilityHidden(true)
    }
}

/// The sidebar's Today | Chats | Starred | Agents switch.
private struct SidebarSwitch: View {
    @Binding var mode: SidebarMode
    /// How many things on Today need the person, once its river was read.
    let needsYou: Int
    let agentsUnread: Int
    @Namespace private var selection

    var body: some View {
        HStack(spacing: 2) {
            segment(.today) {
                HStack(spacing: 5) {
                    Text("Today")
                    if needsYou > 0 {
                        // The signal orange: it is what needs the person.
                        Text(verbatim: "\(needsYou)")
                            .font(.cedar(.caption2, .bold))
                            .monospacedDigit()
                            .foregroundStyle(Theme.onAttention)
                            .padding(.horizontal, 5)
                            .frame(minWidth: 17, minHeight: 17)
                            .background(Theme.attentionFill, in: RoundedRectangle(cornerRadius: 3))
                    }
                }
            }
            segment(.chats) { Text("Chats") }
            segment(.starred) { Text("Starred") }
            segment(.agents) {
                HStack(spacing: 5) {
                    Text("Agents")
                    if agentsUnread > 0 {
                        Text(verbatim: "\(agentsUnread)")
                            .font(.cedar(.caption2, .bold))
                            .monospacedDigit()
                            .foregroundStyle(Theme.onAttention)
                            .padding(.horizontal, 5)
                            .frame(minWidth: 17, minHeight: 17)
                            .background(Theme.attentionFill, in: RoundedRectangle(cornerRadius: 3))
                    }
                }
            }
        }
        .padding(3)
        .background(Theme.surface, in: RoundedRectangle(cornerRadius: Theme.cardRadius))
        .accessibilityElement(children: .contain)
    }

    private func segment<Content: View>(_ value: SidebarMode, @ViewBuilder label: () -> Content) -> some View {
        let selected = mode == value
        return Button {
            withAnimation(Animation.snappy(duration: 0.25).unlessReduced) { mode = value }
        } label: {
            label()
                .font(.cedar(.subheadline, selected ? .semibold : .medium))
                .foregroundStyle(selected ? Theme.onAccent : Theme.muted)
                .lineLimit(1)
                .minimumScaleFactor(0.8)
                .frame(maxWidth: .infinity)
                .padding(.vertical, 8)
                .background {
                    if selected {
                        RoundedRectangle(cornerRadius: 3)
                            .fill(Theme.accent)
                            .matchedGeometryEffect(id: "selection", in: selection)
                    }
                }
                .contentShape(RoundedRectangle(cornerRadius: 3))
        }
        .buttonStyle(.plain)
        .accessibilityAddTraits(selected ? [.isSelected] : [])
    }
}

extension View {
    /// A sidebar row on the canvas, with a soft tile behind the open one.
    func sidebarRow(selected: Bool = false) -> some View {
        listRowBackground(
            RoundedRectangle(cornerRadius: 4, style: .continuous)
                .fill(selected ? Theme.surface : Color.clear)
                .padding(.horizontal, 8)
                .background(Theme.canvas)
        )
        .listRowSeparatorTint(Theme.line)
    }
}

/// Stars or unstars a conversation, in a swipe action or a context menu.
struct StarButton: View {
    let starred: Bool
    let action: () -> Void

    var body: some View {
        Button(action: action) {
            starred
                ? Label("Unstar", systemImage: "star.slash")
                : Label("Star", systemImage: "star")
        }
        .tint(Theme.accent)
    }
}

/// The small star a starred conversation's row carries.
struct StarMark: View {
    var body: some View {
        Image(systemName: "star.fill")
            .font(.cedar(.caption2))
            .foregroundStyle(Theme.attentionFill)
            .accessibilityLabel("Starred")
    }
}
