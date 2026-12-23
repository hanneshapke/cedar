import SwiftUI

/// Settings → Memory: what Cedar remembers about the user across conversations, as the web UI's
/// Settings → Memory shows it. At the top, the profile Cedar reads before every reply (written by
/// Cedar, or by the user: edit it and it stays as written). Below, a picker for the memories
/// about the user, past conversations, ways of working, or the archive, newest first, each with
/// the words it was taken from and the conversation it came from. Swipe a row to pin, archive,
/// restore or delete it; Delete All forgets everything after asking. Changes apply at once, like
/// the language, not on Save: the next message, in any conversation, sees them. The menu also
/// exports everything as one file encrypted with a passphrase, and imports such a file; the
/// passphrase can stay in the Keychain, behind Face ID (see `BackupPassphrase`). Graph opens the
/// same memories as a network (`MemoryGraphView`).
struct MemoryView: View {
    @Environment(AppModel.self) private var app
    @State private var confirmingDeleteAll = false
    @State private var actionError: String?
    @State private var profileDraft = ""
    @State private var savingProfile = false
    /// The passphrase sheet, while an export or import waits for one.
    @State private var passphraseAsk: MemoryPassphraseAsk?
    /// An encrypted export waiting to be saved to Files.
    @State private var exportDocument: MemoryExportDocument?
    @State private var showingExporter = false
    @State private var showingImporter = false
    /// What the last import brought back.
    @State private var imported: MemoryImported?
    /// Whether a passphrase is kept in the Keychain, for the menu's "Forget Saved Passphrase".
    @State private var passphraseKept = BackupPassphrase.isSaved

    var body: some View {
        @Bindable var app = app
        List {
            Group {
                if let error = app.memoryError {
                    Section {
                        Label(error, systemImage: "exclamationmark.triangle")
                            .foregroundStyle(Theme.muted)
                            .font(.cedar(.footnote))
                    }
                }
                if !app.memoryLoaded {
                    if app.memoryError == nil {
                        ProgressView().frame(maxWidth: .infinity)
                    }
                } else if !app.memorySupported {
                    ContentUnavailableView("Memory", systemImage: "lightbulb",
                                           description: Text("This Cedar doesn't remember anything between conversations yet. Update Cedar on your computer to use memory."))
                } else {
                    profileSection
                    Section {
                        // The same memories as a network, on a screen of its own.
                        NavigationLink {
                            MemoryGraphView()
                        } label: {
                            Label("Graph", systemImage: "point.3.connected.trianglepath.dotted")
                        }
                    }
                    Section {
                        Picker("Show", selection: $app.memoryFilter) {
                            Text("About You").tag(MemoryFilter.about)
                            Text("Conversations").tag(MemoryFilter.conversations)
                            Text("Ways of Working").tag(MemoryFilter.procedures)
                            Text("Archive").tag(MemoryFilter.archive)
                        }
                        .pickerStyle(.menu)
                    }
                    if app.memoryItems.isEmpty {
                        Section {
                            Text(emptyText)
                                .font(.cedar(.footnote))
                                .foregroundStyle(Theme.muted)
                        }
                    } else {
                        Section {
                            // Newest first here; the agent reads them oldest first.
                            ForEach(app.memoryItems.reversed()) { item in
                                row(item)
                                    .swipeActions(edge: .leading) {
                                        if item.isActive && item.isAboutUser {
                                            Button {
                                                change(item, pinned: !item.pinned)
                                            } label: {
                                                Label(item.pinned ? "Unpin" : "Pin", systemImage: item.pinned ? "pin.slash" : "pin")
                                            }
                                            .tint(Theme.accent)
                                        }
                                    }
                                    .swipeActions(edge: .trailing) {
                                        Button(role: .destructive) {
                                            delete(item)
                                        } label: {
                                            Label("Delete", systemImage: "trash")
                                        }
                                        if item.isActive {
                                            Button {
                                                change(item, archived: true)
                                            } label: {
                                                Label("Archive", systemImage: "archivebox")
                                            }
                                        } else if item.supersededBy == nil {
                                            Button {
                                                change(item, archived: false)
                                            } label: {
                                                Label("Restore", systemImage: "arrow.uturn.backward")
                                            }
                                            .tint(Theme.muted)
                                        }
                                    }
                            }
                        } header: {
                            Text(countText)
                        } footer: {
                            Text("Pinned memories are in every reply; archived ones leave Cedar's prompt and stay here until deleted. Memory stays on your own server and is never shared with a third party. Settings → Tools in the web UI turns it off.")
                        }
                    }
                }
            }
            .listRowBackground(Theme.surface)
        }
        .scrollContentBackground(.hidden)
        .background(Theme.canvas)
        .navigationTitle("Memory")
        .toolbar {
            if app.memoryLoaded && app.memorySupported {
                ToolbarItem(placement: .primaryAction) {
                    Menu {
                        Button {
                            startExport()
                        } label: {
                            Label("Export…", systemImage: "square.and.arrow.up")
                        }
                        .disabled(isEmpty)
                        Button {
                            showingImporter = true
                        } label: {
                            Label("Import…", systemImage: "square.and.arrow.down")
                        }
                        if passphraseKept {
                            Button {
                                BackupPassphrase.forget()
                                passphraseKept = false
                            } label: {
                                Label("Forget Saved Passphrase", systemImage: "key.slash")
                            }
                        }
                        Divider()
                        Button(role: .destructive) {
                            confirmingDeleteAll = true
                        } label: {
                            Label("Delete All", systemImage: "trash")
                        }
                        .disabled(isEmpty)
                    } label: {
                        Label("More", systemImage: "ellipsis.circle")
                    }
                }
            }
        }
        .sheet(item: $passphraseAsk, onDismiss: {
            // The Files sheet can't go up while the passphrase sheet is still going down.
            if exportDocument != nil { showingExporter = true }
        }) { ask in
            MemoryPassphraseSheet(ask: ask) { passphrase, keep in
                switch ask {
                case .export:
                    exportDocument = MemoryExportDocument(data: try await app.exportMemory(passphrase: passphrase))
                case .importing(let file, _):
                    imported = try await app.importMemory(encrypted: file, passphrase: passphrase)
                }
                if keep {
                    try? BackupPassphrase.save(passphrase)
                    passphraseKept = BackupPassphrase.isSaved
                }
            }
        }
        .fileExporter(isPresented: $showingExporter, document: exportDocument,
                      contentType: MemoryExportDocument.type, defaultFilename: MemoryExport.filename()) { result in
            exportDocument = nil
            if case .failure(let error) = result { actionError = error.localizedDescription }
        }
        .fileImporter(isPresented: $showingImporter, allowedContentTypes: [.data]) { result in
            switch result {
            case .success(let url): startImport(url)
            case .failure(let error): actionError = error.localizedDescription
            }
        }
        .alert("Memory Imported", isPresented: Binding(
            get: { imported != nil },
            set: { if !$0 { imported = nil } }
        )) {
            Button("OK", role: .cancel) {}
        } message: {
            Text(L10n.format("%lld added, %lld put in the archive.", imported?.added ?? 0, imported?.archived ?? 0))
        }
        .task { await app.refreshMemory() }
        .refreshable { await app.refreshMemory() }
        .onChange(of: app.memoryFilter) {
            Task { await app.refreshMemory() }
        }
        .onChange(of: app.memoryProfile?.text, initial: true) {
            profileDraft = app.memoryProfile?.text ?? ""
        }
        .alert("Forget Everything?", isPresented: $confirmingDeleteAll) {
            Button("Delete All", role: .destructive) { deleteAll() }
            Button("Cancel", role: .cancel) {}
        } message: {
            Text(deleteAllMessage)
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

    /// The profile: a text field with Save, and who wrote the current one when.
    private var profileSection: some View {
        Section {
            TextField("Who you are and how you like things done, in a few sentences.", text: $profileDraft, axis: .vertical)
                .lineLimit(3...8)
            if profileDraft != (app.memoryProfile?.text ?? "") {
                Button(savingProfile ? "Saving…" : "Save Profile") { saveProfile() }
                    .disabled(savingProfile)
            }
        } header: {
            Text("Profile")
        } footer: {
            Text(profileFooter)
        }
    }

    private var profileFooter: String {
        guard let profile = app.memoryProfile else {
            return L10n.string("No profile yet. Cedar writes one after a few conversations, or you can write it now.")
        }
        let when = profile.updatedAt.formatted(.relative(presentation: .named).locale(L10n.locale))
        return profile.userEdited
            ? L10n.format("Written by you %@. Cedar won't change it; clear it to let Cedar write it again.", when)
            : L10n.format("Written by Cedar %@. Edit it and it stays as you wrote it.", when)
    }

    /// One memory: its kind and text, the words it was taken from, when it was saved and the
    /// conversation it came from (a tap opens it).
    @ViewBuilder
    private func row(_ item: MemoryItem) -> some View {
        let content = VStack(alignment: .leading, spacing: 3) {
            HStack(spacing: 6) {
                Text(verbatim: item.kindLabel)
                    .font(.cedar(.caption2))
                    .padding(.horizontal, 6)
                    .padding(.vertical, 2)
                    .background(Theme.muted.opacity(0.15), in: RoundedRectangle(cornerRadius: 3))
                if item.pinned {
                    Image(systemName: "pin.fill").font(.cedar(.caption2)).foregroundStyle(Theme.muted)
                }
            }
            Text(item.text)
            if let support = item.support, support != item.text {
                Text(L10n.format("You said: “%@”", support))
                    .font(.cedar(.footnote))
                    .foregroundStyle(Theme.muted)
                    .lineLimit(2)
            }
            Text(verbatim: item.detailLine)
                .font(.cedar(.footnote))
                .foregroundStyle(Theme.muted)
                .lineLimit(1)
        }
        if let conversationId = item.conversationId {
            Button {
                app.showingSettings = false
                app.selection = conversationId
                app.compactColumn = .detail
            } label: {
                content
            }
            .foregroundStyle(Theme.ink)
        } else {
            content
        }
    }

    private var emptyText: String {
        switch app.memoryFilter {
        case .about:
            return L10n.string("When you tell Cedar something lasting, like your name, a preference or a project, or ask it to remember something, it appears here.")
        case .conversations:
            return L10n.string("No conversations noted yet. Once a conversation ends, what it was about is kept here, so Cedar can pick it up when you refer to it.")
        case .procedures:
            return L10n.string("Nothing learned yet. When a task with tools goes well, Cedar notes how it did it, in general terms, for the next time you ask.")
        case .archive:
            return L10n.string("The archive is empty. Facts that changed, temporary ones past their date, and what you or Cedar forgot stay here until you remove them.")
        }
    }

    private var countText: String {
        let count = app.memoryItems.count
        return L10n.format(count == 1 ? "%lld memory" : "%lld memories", count)
    }

    private var deleteAllMessage: String {
        L10n.string("Cedar will forget everything it remembers about you, the profile and the archive included. This can't be undone.")
    }

    /// Nothing to export or delete. The archive counts: the list shown may be another one.
    private var isEmpty: Bool {
        app.memoryItems.isEmpty && app.memoryProfile == nil && (app.memoryTotal ?? 0) == 0 && app.memoryFilter != .archive
    }

    /// Export with the passphrase from the Keychain, after Face ID, or ask for one.
    private func startExport() {
        Task {
            if BackupPassphrase.isSaved,
               let kept = await BackupPassphrase.read(reason: L10n.string("Encrypt the export of Cedar's memory")) {
                do {
                    exportDocument = MemoryExportDocument(data: try await app.exportMemory(passphrase: kept))
                    showingExporter = true
                } catch {
                    actionError = error.localizedDescription
                }
            } else {
                passphraseAsk = .export
            }
        }
    }

    /// Read the picked file and import it: with the passphrase from the Keychain when that opens
    /// it, else with the one the sheet asks for.
    private func startImport(_ url: URL) {
        Task {
            let scoped = url.startAccessingSecurityScopedResource()
            defer { if scoped { url.stopAccessingSecurityScopedResource() } }
            guard let data = try? Data(contentsOf: url), let file = String(data: data, encoding: .utf8),
                  MemoryExport.looksLikeOne(file) else {
                actionError = L10n.string("That file is not an encrypted Cedar memory export.")
                return
            }
            if BackupPassphrase.isSaved,
               let kept = await BackupPassphrase.read(reason: L10n.string("Open the export of Cedar's memory")) {
                do {
                    imported = try await app.importMemory(encrypted: file, passphrase: kept)
                    return
                } catch let error as ChatError where error.status == 400 {
                    // Exported with another passphrase: ask for that one.
                } catch {
                    actionError = error.localizedDescription
                    return
                }
            }
            passphraseAsk = .importing(file: file, name: url.lastPathComponent)
        }
    }

    private func change(_ item: MemoryItem, pinned: Bool? = nil, archived: Bool? = nil) {
        Task {
            do {
                try await app.updateMemory(item, pinned: pinned, archived: archived)
            } catch {
                actionError = error.localizedDescription
                await app.refreshMemory()
            }
        }
    }

    private func saveProfile() {
        savingProfile = true
        Task {
            defer { savingProfile = false }
            do {
                try await app.saveMemoryProfile(profileDraft)
            } catch {
                actionError = error.localizedDescription
            }
        }
    }

    private func delete(_ item: MemoryItem) {
        Task {
            do {
                try await app.deleteMemory(item)
            } catch {
                actionError = error.localizedDescription
                await app.refreshMemory()
            }
        }
    }

    private func deleteAll() {
        Task {
            do {
                try await app.deleteAllMemory()
            } catch {
                actionError = error.localizedDescription
                await app.refreshMemory()
            }
        }
    }
}

extension MemoryItem {
    /// Its kind, in words.
    var kindLabel: String {
        switch kind {
        case "preference": return L10n.string("preference")
        case "instruction": return L10n.string("instruction")
        case "temporary": return L10n.string("until a date")
        case "episode": return L10n.string("conversation")
        case "procedure": return L10n.string("way of working")
        default: return L10n.string("fact")
        }
    }

    /// When it was saved, until when it holds, how often it was used and where it came from, in a line.
    var detailLine: String {
        var bits = [(validFrom ?? createdAt).formatted(.relative(presentation: .named).locale(L10n.locale))]
        if let until = validUntil {
            bits.append(L10n.format("until %@", until.formatted(date: .abbreviated, time: .omitted)))
        }
        if supersededBy != nil {
            bits.append(L10n.string("replaced by a newer memory"))
        } else if archivedAt != nil {
            bits.append(L10n.string("archived"))
        }
        if recallCount > 0 {
            bits.append(L10n.format(recallCount == 1 ? "used %lld time" : "used %lld times", recallCount))
        }
        bits.append(sourceLine)
        return bits.joined(separator: " · ")
    }

    private var sourceLine: String {
        guard conversationId != nil else {
            return L10n.string(source == "consolidation" ? "Written by Cedar from earlier memories" : "Not linked to a conversation")
        }
        let named = title?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        return named.isEmpty ? L10n.string("New chat") : named
    }
}
