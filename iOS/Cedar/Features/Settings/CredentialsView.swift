import SwiftUI
import UIKit
import UniformTypeIdentifiers

/// Settings → Credentials: the API keys, logins, cards and bank details the person keeps for
/// Cedar to use, as the web chat's page lists them. What is typed here is sealed to the server's
/// key before it leaves the device where iOS can (`Sealing`). A tap edits one; swipe or press and
/// hold for the rest. Changes apply at once. Importing from a password manager is in the browser.
struct CredentialsView: View {
    @Environment(AppModel.self) private var app
    @State private var form: OpenForm?
    @State private var revealing: Credential?
    @State private var deleting: Credential?
    @State private var notice: String?
    @State private var actionError: String?

    /// The form that is open, for a new credential or one of the list's.
    private struct OpenForm: Identifiable {
        let id = UUID()
        let draft: CredentialDraft
    }

    var body: some View {
        List {
            Group {
                if let error = app.credentialsError {
                    Section {
                        Label(error, systemImage: "exclamationmark.triangle")
                            .foregroundStyle(Theme.muted)
                            .font(.cedar(.footnote))
                    }
                }
                if let list = app.credentials {
                    content(list)
                } else if app.credentialsError == nil {
                    ProgressView().frame(maxWidth: .infinity)
                }
            }
            .listRowBackground(Theme.surface)
        }
        .scrollContentBackground(.hidden)
        .background(Theme.canvas)
        .navigationTitle("Credentials")
        .toolbar {
            if let list = app.credentials, list.available {
                ToolbarItem(placement: .primaryAction) {
                    Button {
                        open(CredentialDraft(.apiKey, in: list))
                    } label: {
                        Label("Add a credential", systemImage: "plus")
                    }
                }
            }
        }
        .task { await app.refreshCredentials() }
        .refreshable { await app.refreshCredentials() }
        .sheet(item: $form) { form in
            if let list = app.credentials {
                CredentialForm(list: list, draft: form.draft)
            }
        }
        .sheet(item: $revealing) { RevealCredentialView(credential: $0) }
        .alert(Text(verbatim: deleting.map { L10n.format("Delete “%@”? Its values are gone for good, and Cedar can no longer use it.", $0.title) } ?? ""),
               isPresented: Binding(get: { deleting != nil }, set: { if !$0 { deleting = nil } }),
               presenting: deleting) { credential in
            Button("Delete", role: .destructive) { act { try await app.deleteCredential(credential) } }
            Button("Cancel", role: .cancel) {}
        }
        .alert(Text(verbatim: notice ?? ""), isPresented: Binding(get: { notice != nil }, set: { if !$0 { notice = nil } })) {
            Button("OK", role: .cancel) {}
        }
        .alert("Could Not Do That", isPresented: Binding(get: { actionError != nil }, set: { if !$0 { actionError = nil } })) {
            Button("OK", role: .cancel) {}
        } message: {
            Text(actionError ?? "")
        }
    }

    private func open(_ draft: CredentialDraft) {
        form = OpenForm(draft: draft)
    }

    private func act(_ work: @escaping () async throws -> Void) {
        Task {
            do {
                try await work()
            } catch {
                actionError = error.localizedDescription
                await app.refreshCredentials()
            }
        }
    }

    // MARK: The list

    @ViewBuilder
    private func content(_ list: CredentialsList) -> some View {
        if !list.supported {
            ContentUnavailableView("Credentials", systemImage: "key",
                                   description: Text("This server doesn't keep credentials yet. Update it to use them."))
        } else if !list.available {
            needsEncryption("This server can't keep credentials yet",
                            "Nothing can be saved until there is a key to encrypt it with. Turn on encryption under Settings → Encryption (then everything is kept, and only opens after Cedar is unlocked with the password), or have whoever runs the server set CEDAR_SECRET_KEY (enough for API keys).")
        } else {
            Section {
                Text("Keep the API keys, logins, cards and bank details here that Cedar should be able to use for you. The AI model never sees a value: Cedar itself types it into a page of the site it belongs to, or adds it to a request to the host it belongs to, and notes each use. While encryption is on, you can read a value back with the password that unlocks Cedar.")
                    .font(.cedar(.footnote))
                    .foregroundStyle(Theme.muted)
            }
            if !list.encrypted {
                needsEncryption("Logins, cards and bank details need encryption",
                                "Logins, cards and bank details are only kept while encryption is turned on. Without it, the key that opens them sits on the server beside the database, so a copy of the disk or of a backup would give them away. With it, they open only after somebody has unlocked Cedar with the password. API keys can be saved either way.")
            }
            if list.credentials.isEmpty {
                Section { Text("Nothing saved yet. Add an API key so Cedar can call a service for you, or a login so it can sign in.") }
            }
            group("Yours", list.credentials.filter { !$0.isServers }, note: nil, list)
            group("This server's", list.credentials.filter(\.isServers),
                  note: list.canManageServer
                      ? "Every person's conversations on this server can use these."
                      : "Whoever runs this server saved these for everyone's conversations. You can't change them.",
                  list)
            Section {
                NavigationLink {
                    CredentialActivityView(canReadServers: list.canManageServer)
                } label: {
                    Label("Activity", systemImage: "list.bullet.rectangle")
                }
            } footer: {
                Text("To bring in logins from Bitwarden or 1Password, open Settings → Credentials in a browser.")
            }
        }
    }

    private func needsEncryption(_ title: LocalizedStringKey, _ text: LocalizedStringKey) -> some View {
        Section {
            VStack(alignment: .leading, spacing: 6) {
                Label(title, systemImage: "lock.trianglebadge.exclamationmark").font(.cedar(.subheadline, .semibold))
                Text(text).font(.cedar(.footnote)).foregroundStyle(Theme.muted)
            }
            if app.serverHasVault {
                NavigationLink("Open Encryption") { EncryptionSettingsView() }
            }
        }
    }

    @ViewBuilder
    private func group(_ title: LocalizedStringKey, _ credentials: [Credential], note: LocalizedStringKey?, _ list: CredentialsList) -> some View {
        if !credentials.isEmpty {
            Section {
                ForEach(credentials) { credential in row(credential, list) }
            } header: {
                Text(title)
            } footer: {
                if let note { Text(note) }
            }
        }
    }

    @ViewBuilder
    private func row(_ credential: Credential, _ list: CredentialsList) -> some View {
        if list.mayChange(credential) {
            // A kind this app doesn't know is listed, and can only be deleted.
            let draft = CredentialDraft(editing: credential)
            Button {
                if let draft { open(draft) }
            } label: {
                summary(credential)
            }
            .foregroundStyle(Theme.ink)
            .contextMenu { actions(credential, draft, list) }
            .swipeActions {
                Button(role: .destructive) {
                    deleting = credential
                } label: {
                    Label("Delete", systemImage: "trash")
                }
                if list.encrypted {
                    Button {
                        revealing = credential
                    } label: {
                        Label("Show values", systemImage: "eye")
                    }
                }
            }
        } else {
            summary(credential)
        }
    }

    @ViewBuilder
    private func actions(_ credential: Credential, _ draft: CredentialDraft?, _ list: CredentialsList) -> some View {
        if let draft {
            Button { open(draft) } label: { Label("Edit", systemImage: "pencil") }
        }
        if list.encrypted {
            Button { revealing = credential } label: { Label("Show values", systemImage: "eye") }
        }
        if credential.policy.approval == "first" {
            Button {
                act {
                    try await app.askAgain(for: credential)
                    notice = L10n.format("Cedar will ask before it uses “%@” again.", credential.title)
                }
            } label: {
                Label("Ask again", systemImage: "hand.raised")
            }
        }
        Button(role: .destructive) { deleting = credential } label: { Label("Delete", systemImage: "trash") }
    }

    private func summary(_ credential: Credential) -> some View {
        VStack(alignment: .leading, spacing: 3) {
            HStack(spacing: 6) {
                Text(verbatim: credential.title).fontWeight(.semibold)
                badge(CredentialText.kind(credential.kind))
                if let expires = credential.expiresAt, expires < .now { badge(L10n.string("Expired")) }
            }
            ForEach(lines(credential), id: \.self) { line in
                Text(verbatim: line).font(.cedar(.footnote)).foregroundStyle(Theme.muted)
            }
        }
    }

    private func badge(_ text: String) -> some View {
        Text(verbatim: text)
            .font(.cedar(.caption2))
            .padding(.horizontal, 6)
            .padding(.vertical, 1)
            .background(Theme.raised, in: RoundedRectangle(cornerRadius: 3))
    }

    private func lines(_ credential: Credential) -> [String] {
        let about = credential.about.sorted { $0.key < $1.key }.compactMap { key, value in
            value.stringValue.map { L10n.labeled(CredentialText.about(key), $0) }
        }
        let fields = L10n.format("keeps %@", credential.fields.map(CredentialText.field).joined(separator: ", "))
        let policy = credential.policy
        let used: String
        if policy.uses.isEmpty {
            used = L10n.string("Kept, not used by Cedar")
        } else if policy.hosts.isEmpty {
            used = L10n.string("No site named yet, so it can't be used")
        } else {
            used = L10n.format("%@ on %@", policy.uses.map(CredentialText.use).joined(separator: ", "), policy.hosts.joined(separator: ", "))
        }
        let last = credential.lastUsedAt.map {
            L10n.format("last used %@", $0.formatted(.relative(presentation: .named).locale(L10n.locale)))
        } ?? L10n.string("not used yet")
        return [
            (about + [fields]).joined(separator: " · "),
            "\(used) · \(CredentialText.approval(policy.approval))",
            "\(L10n.format("Cedar calls it %@", credential.name)) · \(last)",
        ]
    }
}

// MARK: - Reading values back

/// The saved values, after the Face ID that unlocks Cedar on this device, or its password. They
/// are held by this view alone and go when it closes: after a minute, when the app goes to the
/// background, or when Cedar is locked.
private struct RevealCredentialView: View {
    @Environment(AppModel.self) private var app
    @Environment(\.dismiss) private var dismiss
    @Environment(\.scenePhase) private var scenePhase
    let credential: Credential

    private static let shownFor: TimeInterval = 60

    @State private var secret = ""
    @State private var values: [String: String]?
    @State private var busy = false
    @State private var error: String?

    var body: some View {
        NavigationStack {
            Form {
                Group {
                    if let values {
                        shown(values)
                    } else {
                        asking
                    }
                }
                .listRowBackground(Theme.surface)
            }
            .scrollContentBackground(.hidden)
            .background(Theme.canvas)
            .navigationTitle(Text(verbatim: L10n.format("Show “%@”", credential.title)))
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button(values == nil ? L10n.string("Cancel") : L10n.string("Hide")) { dismiss() }
                }
            }
        }
        .task {
            guard app.unlocksWithBiometrics else { return }
            await attempt { try await app.revealCredentialWithBiometrics(credential) }
        }
        .task(id: values != nil) {
            guard values != nil else { return }
            try? await Task.sleep(for: .seconds(Self.shownFor))
            if !Task.isCancelled { dismiss() }
        }
        .onChange(of: scenePhase) { _, phase in
            if phase == .background { dismiss() }
        }
        .onChange(of: app.locked) { _, locked in
            if locked { dismiss() }
        }
    }

    private var asking: some View {
        Section {
            SecureField("Password or recovery key", text: $secret)
                .textContentType(.password)
                .submitLabel(.go)
                .onSubmit(submit)
                .disabled(busy)
            Button {
                submit()
            } label: {
                if busy { ProgressView() } else { Text("Show") }
            }
            .disabled(busy || secret.isEmpty)
        } footer: {
            VStack(alignment: .leading, spacing: 6) {
                if let error { Text(verbatim: error).foregroundStyle(Theme.error) }
                Text("Enter the password that unlocks Cedar, or the recovery key. The activity log notes that the values were read.")
            }
        }
    }

    private func shown(_ values: [String: String]) -> some View {
        Section {
            ForEach(values.sorted { $0.key < $1.key }, id: \.key) { name, value in
                let label = CredentialText.field(name)
                HStack(alignment: .firstTextBaseline) {
                    VStack(alignment: .leading, spacing: 3) {
                        Text(verbatim: label).font(.cedar(.caption)).foregroundStyle(Theme.muted)
                        // Covered in the app switcher.
                        Text(verbatim: scenePhase == .active ? value : "••••••••")
                            .font(.body.monospaced())
                            .textSelection(.enabled)
                    }
                    Spacer()
                    Button {
                        copy(value)
                    } label: {
                        Image(systemName: "doc.on.doc")
                    }
                    .buttonStyle(.borderless)
                    .accessibilityLabel(Text(verbatim: L10n.labeled(L10n.string("Copy"), label)))
                }
            }
        } footer: {
            Text("Hidden again after a minute.")
        }
    }

    private func submit() {
        guard !busy, !secret.isEmpty else { return }
        let typed = secret
        Task { await attempt { try await app.revealCredential(credential, secret: typed) } }
    }

    private func attempt(_ read: () async throws -> RevealedCredential?) async {
        busy = true
        error = nil
        defer { busy = false }
        do {
            if let revealed = try await read() {
                values = revealed.fields
                secret = ""
            }
        } catch let failure as ChatError where failure.isWrongCredential {
            error = L10n.string("That's neither the password nor the recovery key.")
        } catch {
            self.error = error.localizedDescription
        }
    }

    /// Copies a secret for this device only, and for a minute.
    private func copy(_ value: String) {
        UIPasteboard.general.setItems(
            [[UTType.utf8PlainText.identifier: value]],
            options: [.localOnly: true, .expirationDate: Date.now.addingTimeInterval(Self.shownFor)]
        )
    }
}

// MARK: - The form

/// A new credential, or a change to one.
private struct CredentialForm: View {
    @Environment(AppModel.self) private var app
    @Environment(\.dismiss) private var dismiss
    let list: CredentialsList
    /// The form as it was opened, to tell whether something was typed.
    private let start: CredentialDraft
    @State private var draft: CredentialDraft
    @State private var saving = false
    @State private var error: String?
    @State private var discarding = false

    init(list: CredentialsList, draft: CredentialDraft) {
        self.list = list
        start = draft
        _draft = State(initialValue: draft)
    }

    private var hasChanges: Bool { draft != start }

    var body: some View {
        NavigationStack {
            Form {
                Group {
                    if let error {
                        Section { Text(verbatim: error).foregroundStyle(Theme.error) }
                    }
                    if draft.current == nil { kindSection }
                    whatSection
                    useSection
                    if draft.kind == .apiKey && !draft.keepsInject && draft.uses.contains("request") { injectSection }
                    if draft.current == nil && list.canManageServer {
                        Section {
                            Toggle("For everyone on this server", isOn: $draft.forServer)
                        } footer: {
                            Text("Every person's conversations can use it. Only you can change it.")
                        }
                    }
                }
                .listRowBackground(Theme.surface)
            }
            .scrollContentBackground(.hidden)
            .background(Theme.canvas)
            .navigationTitle(Text(verbatim: draft.current.map { L10n.format("Edit “%@”", $0.title) } ?? L10n.string("New credential")))
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button("Cancel") {
                        if hasChanges { discarding = true } else { dismiss() }
                    }
                    .disabled(saving)
                }
                ToolbarItem(placement: .confirmationAction) {
                    if saving { ProgressView() } else { Button("Save") { save() } }
                }
            }
            .confirmationDialog("Discard Changes?", isPresented: $discarding, titleVisibility: .visible) {
                Button("Discard Changes", role: .destructive) { dismiss() }
                Button("Keep Editing", role: .cancel) {}
            } message: {
                Text("What you typed is not saved yet.")
            }
        }
        .interactiveDismissDisabled(hasChanges || saving)
        .onChange(of: app.locked) { _, locked in
            if locked { dismiss() }
        }
    }

    private var kindSection: some View {
        Section {
            Picker("What is it?", selection: Binding(get: { draft.kind }, set: choose)) {
                ForEach(CredentialKind.allCases.filter { list.kinds.isEmpty || list.kind($0.rawValue) != nil }) { kind in
                    let label = CredentialText.kind(kind.rawValue)
                    Text(verbatim: list.locks(kind) ? L10n.format("%@ (needs encryption)", label) : label).tag(kind)
                }
            }
        } footer: {
            Text(verbatim: CredentialText.help(draft.kind))
        }
    }

    private func choose(_ kind: CredentialKind) {
        // Refused until encryption is on: the reason, rather than a form that can't be saved.
        if list.locks(kind) {
            error = L10n.string("Logins, cards and bank details are only kept while encryption is turned on. Without it, the key that opens them sits on the server beside the database, so a copy of the disk or of a backup would give them away. With it, they open only after somebody has unlocked Cedar with the password. API keys can be saved either way.")
            return
        }
        error = nil
        var next = CredentialDraft(kind, in: list)
        next.label = draft.label
        next.hosts = draft.hosts
        next.forServer = draft.forServer
        draft = next
    }

    private func text(_ path: WritableKeyPath<CredentialDraft, [String: String]>, _ key: String) -> Binding<String> {
        Binding(get: { draft[keyPath: path][key] ?? "" }, set: { draft[keyPath: path][key] = $0 })
    }

    private var whatSection: some View {
        Section {
            labeled(L10n.string("Name")) { TextField("", text: $draft.label) }
            ForEach(draft.kind.about, id: \.self) { key in
                labeled(CredentialText.about(key), help: L10n.string("Not secret: Cedar can read this, to know which account it is.")) {
                    TextField("", text: text(\.about, key))
                        .textInputAutocapitalization(.never)
                        .autocorrectionDisabled()
                }
            }
            ForEach(draft.kind.fields, id: \.name) { field in
                labeled(CredentialText.field(field.name), help: help(field)) {
                    if field.long {
                        TextField("", text: text(\.values, field.name), axis: .vertical)
                            .lineLimit(3...8)
                            .font(.body.monospaced())
                            .textInputAutocapitalization(.never)
                            .autocorrectionDisabled()
                    } else {
                        SecureField("", text: text(\.values, field.name))
                            // So that iOS doesn't offer to save it as this app's own password.
                            .textContentType(.oneTimeCode)
                    }
                }
            }
        } footer: {
            Text(Sealing.isAvailable
                 ? "Values are encrypted on this device to this server's key before they are sent (ML-KEM-768 with X25519), so nothing on the way can read them."
                 : "Encrypting values on this device before they are sent needs iOS 26. Until then they travel as your connection to Cedar carries them.")
        }
    }

    private func help(_ field: CredentialKind.Field) -> String? {
        if draft.current?.fields.contains(field.name) == true { return L10n.string("Saved. Leave empty to keep it.") }
        if field.name == "totp" {
            return L10n.string("The setup key the site shows beside its QR code (or the otpauth:// link). Cedar works out the six digits when it signs in; the key itself is never typed anywhere.")
        }
        return field.required ? nil : L10n.string("Optional")
    }

    private func labeled<Content: View>(_ label: String, help: String? = nil, @ViewBuilder content: () -> Content) -> some View {
        VStack(alignment: .leading, spacing: 4) {
            Text(verbatim: label).font(.cedar(.caption)).foregroundStyle(Theme.muted)
            content().accessibilityLabel(Text(verbatim: label))
            if let help { Text(verbatim: help).font(.cedar(.caption)).foregroundStyle(Theme.muted) }
        }
    }

    private func use(_ name: String) -> Binding<Bool> {
        Binding(get: { draft.uses.contains(name) }, set: { on in
            if on { _ = draft.uses.insert(name) } else { _ = draft.uses.remove(name) }
        })
    }

    private var useSection: some View {
        Section {
            Toggle(isOn: use("type")) {
                Text("Type it into pages")
                Text("The browser types it into a field on the sites below.")
            }
            Toggle(isOn: use("request")) {
                Text("Send it with requests")
                Text("Cedar adds it to API requests to the hosts below.")
            }
            labeled(L10n.string("Where it belongs"),
                    help: L10n.string("The site or API host, such as example.com. Cedar only types or sends it there (and on its subdomains), over https, whatever a page or a message says.")) {
                TextField("", text: $draft.hosts, prompt: Text(verbatim: draft.kind == .apiKey ? "api.example.com" : "example.com"))
                    .keyboardType(.URL)
                    .textInputAutocapitalization(.never)
                    .autocorrectionDisabled()
            }
            Picker("Before each use", selection: $draft.approval) {
                Text("Ask me every time").tag("always")
                Text("Ask me until I say “always”").tag("first")
                Text("Use it without asking").tag("never")
            }
        } header: {
            Text("How Cedar may use it")
        } footer: {
            Text("A scheduled run that nobody is watching can only use a credential that is used without asking.")
        }
    }

    private var injectSection: some View {
        Section {
            Picker("Sent as", selection: $draft.injectQuery) {
                Text("A header").tag(false)
                Text("A URL parameter").tag(true)
            }
            labeled(L10n.string("Header or parameter name")) {
                TextField("", text: $draft.injectName)
                    .textInputAutocapitalization(.never)
                    .autocorrectionDisabled()
            }
            if !draft.injectQuery {
                labeled(L10n.string("Before the key"),
                        help: L10n.string("For a header: what goes before the key, such as “Bearer ” (with the space). Leave empty for none.")) {
                    TextField("", text: $draft.injectPrefix)
                        .textInputAutocapitalization(.never)
                        .autocorrectionDisabled()
                }
            }
        } header: {
            Text("How the key is sent")
        }
    }

    private func save() {
        if let problem = draft.problem {
            switch problem {
            case .noLabel: error = L10n.string("Give it a name.")
            case .noValue: error = L10n.string("Enter at least one value to keep.")
            case .noHosts: error = L10n.string("Say where it belongs, or Cedar can't use it.")
            case .missing(let field): error = L10n.format("Enter the %@.", CredentialText.field(field))
            }
            return
        }
        saving = true
        error = nil
        Task {
            defer { saving = false }
            do {
                try await app.saveCredential(draft)
                dismiss()
            } catch {
                self.error = error.localizedDescription
            }
        }
    }
}

// MARK: - Activity

/// What was saved, changed, used and refused, newest first.
private struct CredentialActivityView: View {
    @Environment(AppModel.self) private var app
    let canReadServers: Bool
    @State private var server = false
    @State private var entries: [CredentialEvent] = []
    @State private var nextBefore: Int64?
    @State private var loaded = false
    @State private var error: String?

    var body: some View {
        List {
            Group {
                if canReadServers {
                    Picker("Activity", selection: $server) {
                        Text("Yours").tag(false)
                        Text("The server's").tag(true)
                    }
                    .pickerStyle(.segmented)
                }
                Section {
                    if let error { Text(verbatim: error).foregroundStyle(Theme.error) }
                    if !loaded && error == nil { ProgressView().frame(maxWidth: .infinity) }
                    if loaded && entries.isEmpty { Text("Nothing yet.").foregroundStyle(Theme.muted) }
                    ForEach(entries) { entry in row(entry) }
                    if nextBefore != nil {
                        Button("Show more") { Task { await load(more: true) } }
                    }
                } footer: {
                    Text("Every time a credential was saved, changed, used or refused, with the tool and the site. The log is chained and signed by this server, so a change made behind its back shows.")
                }
            }
            .listRowBackground(Theme.surface)
        }
        .scrollContentBackground(.hidden)
        .background(Theme.canvas)
        .navigationTitle("Activity")
        .task(id: server) { await load(more: false) }
        .refreshable { await load(more: false) }
    }

    private func row(_ entry: CredentialEvent) -> some View {
        VStack(alignment: .leading, spacing: 3) {
            Text(verbatim: "\(CredentialText.event(entry.event)) · \(entry.credential)")
                .foregroundStyle(entry.event == "refused" ? Theme.error : Theme.ink)
            Text(verbatim: [entry.date.formatted(Date.FormatStyle(date: .abbreviated, time: .shortened).locale(L10n.locale)), entry.summary]
                .filter { !$0.isEmpty }.joined(separator: " · "))
                .font(.cedar(.footnote))
                .foregroundStyle(Theme.muted)
        }
    }

    private func load(more: Bool) async {
        do {
            let log = try await app.loadCredentialLog(server: server, before: more ? nextBefore : nil)
            entries = more ? entries + log.entries : log.entries
            nextBefore = log.entries.count >= CredentialLog.page ? log.nextBefore : nil
            loaded = true
            error = nil
        } catch is CancellationError {
        } catch let error as URLError where error.code == .cancelled {
        } catch {
            self.error = error.localizedDescription
        }
    }
}

// MARK: - The server's words in the person's language

/// Each falls back to the server's own word for what this app doesn't know.
private enum CredentialText {
    static func kind(_ id: String) -> String {
        switch id {
        case "api_key": return L10n.string("API key")
        case "login": return L10n.string("Login")
        case "card": return L10n.string("Payment card")
        case "bank": return L10n.string("Bank details")
        case "note": return L10n.string("Other secret")
        default: return id
        }
    }

    static func help(_ kind: CredentialKind) -> String {
        switch kind {
        case .apiKey: return L10n.string("A key or token of a service's API. Cedar adds it to requests to that service.")
        case .login: return L10n.string("A user name and password, and the one-time code secret if the site asks for a code. Cedar types them on the site's sign-in page.")
        case .card: return L10n.string("A card's number, expiry and security code. Cedar types them on the sites you name, and asks you each time.")
        case .bank: return L10n.string("Account details and a PIN. Cedar types them on the bank's site, and asks you each time.")
        case .note: return L10n.string("Anything else Cedar should be able to type without seeing it.")
        }
    }

    static func about(_ key: String) -> String {
        switch key {
        case "username": return L10n.string("User name")
        case "holder": return L10n.string("Name on it")
        case "bank": return L10n.string("Bank")
        case "url": return L10n.string("Address")
        case "notes": return L10n.string("Notes")
        default: return key
        }
    }

    static func field(_ name: String) -> String {
        switch name {
        case "value": return L10n.string("Secret value")
        case "password": return L10n.string("Password")
        case "totp": return L10n.string("One-time code secret")
        case "number": return L10n.string("Card number")
        case "expiry": return L10n.string("Expiry")
        case "cvc": return L10n.string("Security code")
        case "iban": return "IBAN"
        case "account": return L10n.string("Account number")
        case "pin": return L10n.string("PIN")
        default: return name
        }
    }

    static func use(_ name: String) -> String {
        switch name {
        case "type": return L10n.string("typed")
        case "request": return L10n.string("sent with requests")
        case "env": return L10n.string("handed to tools")
        default: return name
        }
    }

    static func approval(_ id: String) -> String {
        switch id {
        case "always": return L10n.string("asks every time")
        case "first": return L10n.string("asks until you say “always”")
        case "never": return L10n.string("used without asking")
        default: return id
        }
    }

    static func event(_ id: String) -> String {
        switch id {
        case "created": return L10n.string("Saved")
        case "updated": return L10n.string("Changed")
        case "deleted": return L10n.string("Deleted")
        case "revealed": return L10n.string("Read back")
        case "used": return L10n.string("Used")
        case "refused": return L10n.string("Refused")
        case "imported": return L10n.string("Imported")
        case "revoked": return L10n.string("Set to ask again")
        default: return id
        }
    }
}
