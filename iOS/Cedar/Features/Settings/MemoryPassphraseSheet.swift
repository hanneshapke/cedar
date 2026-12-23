import SwiftUI
import UniformTypeIdentifiers

/// What the passphrase sheet is asking for.
enum MemoryPassphraseAsk: Identifiable {
    /// A new passphrase, typed twice, to encrypt an export with.
    case export
    /// The passphrase of the export file `name`, whose text is `file`.
    case importing(file: String, name: String)

    var id: String {
        switch self {
        case .export: return "export"
        case .importing(_, let name): return "import:\(name)"
        }
    }
}

/// An encrypted memory export as a document for the system's "save to Files" sheet.
struct MemoryExportDocument: FileDocument {
    /// `.age`, which has no type of its own on iOS.
    static let type = UTType(filenameExtension: "age") ?? .data
    static var readableContentTypes: [UTType] { [type, .data] }

    var data: Data

    init(data: Data) {
        self.data = data
    }

    init(configuration: ReadConfiguration) throws {
        data = configuration.file.regularFileContents ?? Data()
    }

    func fileWrapper(configuration: WriteConfiguration) throws -> FileWrapper {
        FileWrapper(regularFileWithContents: data)
    }
}

/// Settings → Memory → Export… and Import…: asks for the passphrase (twice for an export, so a
/// typo doesn't lock the file for good) and runs `work` with it, staying up with the error when
/// that fails, a wrong passphrase included. On a device with a passcode it offers to keep the
/// passphrase in the Keychain, behind Face ID, so the next export or import needs no typing.
struct MemoryPassphraseSheet: View {
    let ask: MemoryPassphraseAsk
    /// Does the export or import; `keep` is whether to save the passphrase afterwards.
    let work: (_ passphrase: String, _ keep: Bool) async throws -> Void

    @Environment(\.dismiss) private var dismiss
    @State private var passphrase = ""
    @State private var again = ""
    @State private var keep = true
    @State private var working = false
    @State private var problem: String?
    @FocusState private var focused: Bool

    private var isExport: Bool {
        if case .export = ask { return true }
        return false
    }

    var body: some View {
        NavigationStack {
            Form {
                Group {
                    Section {
                        SecureField("Passphrase", text: $passphrase)
                            .textContentType(isExport ? .newPassword : .password)
                            .focused($focused)
                        if isExport {
                            SecureField("Passphrase Again", text: $again)
                                .textContentType(.newPassword)
                        }
                    } footer: {
                        Text(intro)
                    }
                    if BackupPassphrase.canKeep {
                        Section {
                            Toggle(keepLabel, isOn: $keep)
                        }
                    }
                    if let problem {
                        Section {
                            Label(problem, systemImage: "exclamationmark.triangle")
                                .foregroundStyle(Theme.error)
                                .font(.cedar(.footnote))
                        }
                    }
                }
                .listRowBackground(Theme.surface)
            }
            .scrollContentBackground(.hidden)
            .background(Theme.canvas)
            .navigationTitle(isExport ? "Export Memory" : "Import Memory")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button("Cancel") { dismiss() }
                }
                ToolbarItem(placement: .confirmationAction) {
                    if working {
                        ProgressView()
                    } else {
                        Button(isExport ? "Export" : "Import") { submit() }
                            .disabled(passphrase.isEmpty)
                    }
                }
            }
            .interactiveDismissDisabled(working)
            .onAppear { focused = true }
        }
    }

    private var intro: String {
        switch ask {
        case .export:
            return L10n.string("Everything Cedar remembers about you, the archive included, is saved as one file encrypted with this passphrase. Without it nobody can open the file, you included.")
        case .importing(_, let name):
            return L10n.format("Enter the passphrase %@ was exported with. What it holds is added to what Cedar remembers now; nothing is replaced.", name)
        }
    }

    private var keepLabel: String {
        if let biometry = BackupPassphrase.biometryName {
            return L10n.format("Keep it in the Keychain and unlock with %@", biometry)
        }
        return L10n.string("Keep it in the Keychain and unlock with your passcode")
    }

    private func submit() {
        if isExport {
            guard passphrase.count >= MemoryExport.minPassphrase else {
                problem = L10n.format("Use at least %lld characters.", MemoryExport.minPassphrase)
                return
            }
            guard passphrase == again else {
                problem = L10n.string("The two passphrases differ.")
                return
            }
        }
        problem = nil
        working = true
        Task {
            defer { working = false }
            do {
                try await work(passphrase, keep && BackupPassphrase.canKeep)
                dismiss()
            } catch {
                problem = error.localizedDescription
            }
        }
    }
}
