import SwiftUI

/// Settings → External Requests: what was sent to outside APIs for the user, newest first, as
/// the web UI's table lists it: the tool that sent it (if one did), the API, the request, the
/// response and when. A tap opens the request and the response as far as they were kept; a
/// swipe, or the button on that screen, switches the tool off for the user's conversations and
/// agents, or back on. Clear forgets the list. A switch applies at once, like the language, not
/// on Save: from the next message on.
struct ExternalRequestsView: View {
    @Environment(AppModel.self) private var app
    @State private var confirmingClear = false
    @State private var loadingMore = false
    @State private var actionError: String?

    var body: some View {
        List {
            Group {
                if let error = app.egressError {
                    Section { note(error) }
                }
                if app.egressLoaded && !app.egressRecording {
                    Section { note(L10n.string("Recording is turned off on this server, so nothing new is listed.")) }
                } else if app.egressLoaded && !app.egressSupported {
                    Section { note(L10n.string("This Cedar is too old to list what its tools send. Only what the chat server itself sent is shown.")) }
                }
                if !app.egressLoaded {
                    if app.egressError == nil {
                        ProgressView().frame(maxWidth: .infinity)
                    }
                } else if app.egressCalls.isEmpty {
                    ContentUnavailableView("Nothing Sent Yet", systemImage: "arrow.up.forward.circle",
                                           description: Text("When Cedar sends something to an outside service, like a web search, it is listed here with what was sent and what came back."))
                } else {
                    Section {
                        ForEach(app.egressCalls) { call in
                            NavigationLink {
                                ExternalRequestView(id: call.id)
                            } label: {
                                row(call)
                            }
                            .swipeActions {
                                if let tool = call.tool {
                                    if call.toolOff {
                                        Button("Turn Back On") { setOff(tool, false) }.tint(Theme.accent)
                                    } else {
                                        Button("Turn Off", role: .destructive) { setOff(tool, true) }
                                    }
                                }
                            }
                        }
                        if app.egressNextBefore != nil {
                            Button("Load More") { loadMore() }
                                .disabled(loadingMore)
                                .frame(maxWidth: .infinity)
                        }
                    } footer: {
                        Text(verbatim: footnote)
                    }
                }
            }
            .listRowBackground(Theme.surface)
        }
        .scrollContentBackground(.hidden)
        .background(Theme.canvas)
        .navigationTitle("External Requests")
        .toolbar {
            if !app.egressCalls.isEmpty {
                ToolbarItem(placement: .primaryAction) {
                    Button("Clear", role: .destructive) { confirmingClear = true }
                }
            }
        }
        .task { await app.refreshEgress() }
        .refreshable { await app.refreshEgress() }
        .alert("Clear the List?", isPresented: $confirmingClear) {
            Button("Clear", role: .destructive) { clear() }
            Button("Cancel", role: .cancel) {}
        } message: {
            Text("Cedar will delete the list of external requests. Tools you turned off stay off.")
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

    private func note(_ text: String) -> some View {
        Label(text, systemImage: "exclamationmark.triangle")
            .foregroundStyle(Theme.muted)
            .font(.cedar(.footnote))
    }

    /// One request: the tool (or that none sent it) and how it ended, the API and its host, the
    /// request's first line, and when.
    private func row(_ call: EgressCall) -> some View {
        VStack(alignment: .leading, spacing: 3) {
            HStack(spacing: 6) {
                if let tool = call.tool {
                    Text(tool).font(.body.monospaced()).fontWeight(.semibold).lineLimit(1)
                    if call.toolOff {
                        Text("Off")
                            .font(.cedar(.caption2))
                            .padding(.horizontal, 6)
                            .padding(.vertical, 1)
                            .background(Theme.raised, in: RoundedRectangle(cornerRadius: 3))
                    }
                } else {
                    Text("Not sent by a tool").foregroundStyle(Theme.muted)
                }
                Spacer(minLength: 4)
                Text(verbatim: call.outcome)
                    .font(.cedar(.footnote).monospacedDigit())
                    .foregroundStyle(call.failed ? Theme.error : Theme.muted)
            }
            Text(verbatim: "\(call.api) · \(call.host)").font(.cedar(.subheadline)).lineLimit(1)
            Text(verbatim: "\(call.method) \(call.url)")
                .font(.footnote.monospaced())
                .foregroundStyle(Theme.muted)
                .lineLimit(2)
            Text(verbatim: call.startedAt.formatted(Date.FormatStyle(date: .abbreviated, time: .standard).locale(L10n.locale)))
                .font(.cedar(.footnote))
                .foregroundStyle(Theme.muted)
        }
    }

    private var footnote: String {
        let days = app.egressKeepDays
        return L10n.format(days == 1
                           ? "Keys and passwords are left out and long content is cut. Requests to the computer Cedar runs on, and what code in the sandbox or pages in the browser tool load on their own, are not listed. Entries are deleted after %lld day. Turning a tool off applies from your next message."
                           : "Keys and passwords are left out and long content is cut. Requests to the computer Cedar runs on, and what code in the sandbox or pages in the browser tool load on their own, are not listed. Entries are deleted after %lld days. Turning a tool off applies from your next message.", days)
    }

    private func setOff(_ tool: String, _ off: Bool) {
        Task {
            do {
                try await app.setToolOff(tool, off: off)
            } catch {
                actionError = error.localizedDescription
            }
        }
    }

    private func loadMore() {
        loadingMore = true
        Task {
            await app.refreshEgress(more: true)
            loadingMore = false
        }
    }

    private func clear() {
        Task {
            do {
                try await app.clearEgress()
            } catch {
                actionError = error.localizedDescription
                await app.refreshEgress()
            }
        }
    }
}

/// Everything about one request: every column of the web UI's table, with the request and the
/// response as far as they were kept, and the tool's switch. Looked up by id each time it is
/// drawn, so the switch shows what the tool is now.
struct ExternalRequestView: View {
    @Environment(AppModel.self) private var app
    @Environment(\.dismiss) private var dismiss
    let id: String
    @State private var actionError: String?

    var body: some View {
        List {
            Group {
                if let call = app.egressCalls.first(where: { $0.id == id }) {
                    Section {
                        if let tool = call.tool {
                            LabeledContent("Tool") { Text(tool).font(.body.monospaced()) }
                        } else {
                            LabeledContent("Tool") { Text("Not sent by a tool") }
                        }
                        LabeledContent("API") {
                            VStack(alignment: .trailing) {
                                Text(verbatim: call.api)
                                Text(verbatim: call.host).font(.footnote.monospaced())
                            }
                        }
                        LabeledContent("Date/time") {
                            Text(verbatim: call.startedAt.formatted(Date.FormatStyle(date: .abbreviated, time: .standard).locale(L10n.locale)))
                        }
                    }
                    Section("Request") {
                        block("\(call.method) \(call.url)")
                        if let request = call.request, !request.isEmpty { block(request) }
                    }
                    Section("Response") {
                        Text(verbatim: call.outcome).foregroundStyle(call.failed ? Theme.error : Theme.ink)
                        if let error = call.error, !error.isEmpty { block(error) }
                        if let response = call.response, !response.isEmpty { block(response) }
                    }
                    if let tool = call.tool {
                        Section {
                            if call.toolOff {
                                Button("Turn Back On") { setOff(tool, false) }
                            } else {
                                Button("Turn Off", role: .destructive) { setOff(tool, true) }
                            }
                        } footer: {
                            Text(call.toolOff
                                 ? LocalizedStringKey("This tool is off. Cedar doesn't use it in your conversations or agents.")
                                 : LocalizedStringKey("Turning the tool off stops Cedar from using it in your conversations and agents, from your next message."))
                        }
                    }
                }
            }
            .listRowBackground(Theme.surface)
        }
        .scrollContentBackground(.hidden)
        .background(Theme.canvas)
        .navigationTitle(Text(verbatim: app.egressCalls.first(where: { $0.id == id })?.api ?? ""))
        .navigationBarTitleDisplayMode(.inline)
        // The list was cleared or reloaded without it.
        .onChange(of: app.egressCalls.contains(where: { $0.id == id })) { _, present in
            if !present { dismiss() }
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

    private func block(_ text: String) -> some View {
        Text(verbatim: text)
            .font(.footnote.monospaced())
            .textSelection(.enabled)
    }

    private func setOff(_ tool: String, _ off: Bool) {
        Task {
            do {
                try await app.setToolOff(tool, off: off)
            } catch {
                actionError = error.localizedDescription
            }
        }
    }
}

extension EgressCall {
    /// Nothing came back, or the API refused.
    var failed: Bool { error != nil || (status ?? 200) >= 400 }

    /// What came back, in a word: the status code, "Failed" when nothing did, or "Sent" when
    /// Cedar doesn't see the answer.
    var outcome: String {
        if error != nil { return L10n.string("Failed") }
        if let status { return String(status) }
        return L10n.string("Sent")
    }
}
