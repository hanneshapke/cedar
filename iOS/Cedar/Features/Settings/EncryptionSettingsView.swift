import SwiftUI

/// Settings → Encryption: whether the server keeps its data encrypted and starts locked,
/// unlocking with Face ID on this device, locking now, and turning it on (the owner only; turning
/// it off and changing the password are in the browser). Its choices apply at once, not on Save.
struct EncryptionSettingsView: View {
    @Environment(AppModel.self) private var app
    /// As the server asks (chat/README.md, "Lock and encryption").
    private static let minPassword = 8

    @State private var askingPassword = false
    @State private var enrollPassword = ""
    @State private var newPassword = ""
    @State private var again = ""
    @State private var turningOn = false
    @State private var recoveryKey: String?
    @State private var copied = false

    private var biometryName: String { DeviceUnlock.biometry?.name ?? "Face ID" }

    var body: some View {
        Form {
            Group {
                if let key = recoveryKey {
                    recovery(key)
                } else if let vault = app.vault {
                    if !vault.available {
                        Section {
                            Text("This Cedar keeps its data in memory only, so there is nothing to encrypt.")
                        }
                    } else if vault.enabled {
                        on(vault)
                    } else {
                        off(vault)
                    }
                } else if app.vaultError == nil {
                    Section { ProgressView() }
                }
                if let error = app.vaultError {
                    Section {
                        Text(verbatim: error).foregroundStyle(Theme.error)
                    }
                }
            }
            .listRowBackground(Theme.surface)
        }
        .scrollContentBackground(.hidden)
        .background(Theme.canvas)
        .navigationTitle("Encryption")
        .navigationBarTitleDisplayMode(.inline)
        .navigationBarBackButtonHidden(recoveryKey != nil)
        .task { await app.refreshVault() }
        .alert(L10n.format("Unlock with %@", biometryName), isPresented: $askingPassword) {
            SecureField("Password", text: $enrollPassword)
            Button(L10n.string("Continue")) {
                let password = enrollPassword
                enrollPassword = ""
                Task { _ = await app.enrollThisDevice(password: password) }
            }
            Button(L10n.string("Cancel"), role: .cancel) { enrollPassword = "" }
        } message: {
            Text(verbatim: L10n.format("Enter Cedar's password once; from then on %@ opens it on this device.", biometryName))
        }
    }

    // MARK: On

    @ViewBuilder
    private func on(_ vault: VaultStatus) -> some View {
        Section {
            SettingsRow("Stored encrypted", systemImage: "lock.fill", tint: Theme.ok)
        } footer: {
            Text("Conversations, agents and the files the agent works on are encrypted where Cedar runs, and it starts locked until someone enters the password.")
        }
        if DeviceUnlock.biometry != nil || app.unlocksWithBiometrics {
            Section {
                Toggle(isOn: Binding(
                    get: { app.unlocksWithBiometrics },
                    set: { on in
                        if on {
                            askingPassword = true
                        } else {
                            Task { await app.forgetThisDevice() }
                        }
                    }
                )) {
                    Label {
                        Text(verbatim: L10n.format("Unlock with %@", biometryName))
                    } icon: {
                        SettingsIcon(systemImage: DeviceUnlock.biometry == .touchID ? "touchid" : "faceid", tint: Theme.accent)
                    }
                }
            } footer: {
                Text(verbatim: L10n.format("This device keeps a key of its own in the Keychain, which only %@ opens. Adding a face or a fingerprint asks for the password again.", biometryName))
            }
        }
        if vault.manage {
            Section {
                Button("Lock Now") { Task { await app.lockNow() } }
            } footer: {
                Text("Cedar restarts locked, on every device, until someone enters the password.")
            }
        }
    }

    // MARK: Off

    @ViewBuilder
    private func off(_ vault: VaultStatus) -> some View {
        Section {
            SettingsRow("Not encrypted", systemImage: "lock.open", tint: Theme.muted)
        } footer: {
            Text("With a password, Cedar encrypts what it keeps and starts locked until someone enters it.")
        }
        if vault.manage {
            Section {
                SecureField("New password", text: $newPassword)
                    .textContentType(.newPassword)
                SecureField("Password again", text: $again)
                    .textContentType(.newPassword)
                Button {
                    turnOn()
                } label: {
                    if turningOn { ProgressView() } else { Text("Turn On Encryption") }
                }
                .disabled(turningOn || newPassword.count < Self.minPassword || newPassword != again)
            } footer: {
                VStack(alignment: .leading, spacing: 6) {
                    if !newPassword.isEmpty && newPassword.count < Self.minPassword {
                        Text(verbatim: L10n.format("At least %lld characters", Self.minPassword)).foregroundStyle(Theme.error)
                    } else if !again.isEmpty && again != newPassword {
                        Text("The passwords don't match.").foregroundStyle(Theme.error)
                    }
                    Text("Cedar will restart locked and ask for this password every time it starts. Without the password or the recovery key, nobody can get the data back.")
                }
            }
        } else {
            Section {
                Text("Only the person who runs this Cedar can turn it on.")
                    .foregroundStyle(Theme.muted)
            }
        }
    }

    private func turnOn() {
        let password = newPassword
        turningOn = true
        Task {
            // Shown before the server restarts locked; the lock screen waits for it.
            app.showingRecoveryKey = true
            if let key = await app.turnOnEncryption(password: password) {
                newPassword = ""
                again = ""
                recoveryKey = key
            } else {
                app.showingRecoveryKey = false
            }
            turningOn = false
        }
    }

    // MARK: The recovery key

    private func recovery(_ key: String) -> some View {
        Section {
            Text(verbatim: key)
                .font(.system(.title3, design: .monospaced))
                .textSelection(.enabled)
                .padding(.vertical, 4)
            Button(copied ? L10n.string("Copied") : L10n.string("Copy")) {
                UIPasteboard.general.string = key
                copied = true
            }
            Button("I've Saved It") {
                recoveryKey = nil
                app.encryptionShown()
            }
            .bold()
        } header: {
            Text("Your recovery key")
        } footer: {
            Text("Keep it somewhere safe, away from Cedar. It opens Cedar if the password is forgotten, and it's shown only this once.")
        }
    }
}
