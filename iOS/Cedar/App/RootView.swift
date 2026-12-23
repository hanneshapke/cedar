import SwiftUI

struct RootView: View {
    @Environment(AppModel.self) private var app
    @Environment(\.scenePhase) private var scenePhase
    private let language = LanguageStore.shared

    var body: some View {
        Group {
            if !language.hasChosen {
                // Before anything else, the server's settings included.
                LanguageOnboardingView { tag in app.chooseLanguage(tag) }
            } else if !app.tourSeen {
                // Once, in the language just picked; Settings follows on a new install.
                OnboardingTourView { app.finishTour() }
            } else if app.locked && !app.showingRecoveryKey {
                // The server's data is encrypted and locked: nothing else answers until it opens.
                LockView()
            } else {
                main
            }
        }
        .modifier(BiometricOfferModifier())
        .cedarStyle()
        // Text looks itself up, and formats, in the picked language; a change shows at once.
        .environment(\.locale, language.locale)
    }

    private var main: some View {
        // The canvas, not the screen: on a foldable or in a window the two differ, and the canvas
        // can change size while the app runs. A nearly square regular canvas is an unfolded
        // book-style device, and the divider goes on its fold (see FoldLayout).
        return GeometryReader { geo in
            split(sidebarWidth: FoldLayout.sidebarWidth(for: geo.size))
        }
    }

    private func split(sidebarWidth: CGFloat?) -> some View {
        @Bindable var app = app
        return NavigationSplitView(preferredCompactColumn: $app.compactColumn) {
            ConversationListView()
                .splitColumnWidth(sidebarWidth)
        } detail: {
            if let selection = app.selection {
                let chat = app.chat(for: selection)
                // Keyed by the chat, not the selection: a draft keeps its view when it becomes a
                // conversation.
                ChatView(chat: chat)
                    .id(chat.key)
            } else {
                VStack(spacing: 18) {
                    CedarBadge(size: 88)
                    CedarWordmark(size: 28)
                    Text("Ask Cedar to look something up, work through your files, or write something for you.")
                        .font(.cedar(.subheadline))
                        .foregroundStyle(Theme.muted)
                        .multilineTextAlignment(.center)
                        .frame(maxWidth: 360)
                    Button {
                        app.newChat()
                    } label: {
                        Label("New Chat", systemImage: "square.and.pencil")
                    }
                    .buttonStyle(ProminentButtonStyle())
                    .frame(maxWidth: 240)
                    .padding(.top, 6)
                }
                .padding()
                .frame(maxWidth: .infinity, maxHeight: .infinity)
                .background(Theme.canvas)
            }
        }
        // The list and the conversation side by side whenever there is room, the same on an iPad,
        // an unfolded device and a wide window, rather than a list that slides over the conversation.
        .navigationSplitViewStyle(.balanced)
        .sheet(isPresented: $app.showingSettings) {
            SettingsView()
        }
        .onChange(of: app.selection) { old, id in
            // A private chat is deleted when it is left.
            if let old, old != id { app.left(old) }
            // Which column a compact canvas shows follows the selection, so a conversation opened
            // on the wide inner display is what the folded outer display shows, and clearing the
            // selection goes back to the list. In compact width the split view sets this itself.
            app.compactColumn = id == nil ? .sidebar : .detail
            if let id, app.conversation(id: id) != nil { app.markSeen(conversationId: id) }
        }
        .onChange(of: scenePhase) { _, phase in
            switch phase {
            case .active: app.becameActive()
            case .background, .inactive: app.isActive = false
            @unknown default: break
            }
        }
    }
}
