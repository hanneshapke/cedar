import LocalAuthentication
import SwiftUI

/// Over everything while the server is locked: its data is encrypted at rest and nobody has
/// entered the password since it started. The password opens it, or Face ID once this device is
/// enrolled (asked for at once when the screen comes up).
struct LockView: View {
    @Environment(AppModel.self) private var app
    // Not kept anywhere but here: a password is not saved with the scene.
    @State private var password = ""
    @State private var asked = false
    @FocusState private var focused: Bool

    private var biometry: LABiometryType? {
        app.unlocksWithBiometrics ? (DeviceUnlock.biometry ?? .faceID) : nil
    }

    var body: some View {
        ScrollView {
            VStack(spacing: 16) {
                Image(systemName: "lock.fill")
                    .font(.system(size: 44, weight: .semibold))
                    .foregroundStyle(Theme.accent)
                    .padding(.bottom, 4)
                Text("Cedar is locked")
                    .font(.cedar(.title2, .semibold))
                    .foregroundStyle(Theme.ink)
                Text("Cedar keeps its data encrypted. Enter its password to open it.")
                    .font(.cedar(.subheadline))
                    .foregroundStyle(Theme.muted)
                    .multilineTextAlignment(.center)

                SecureField("Password", text: $password)
                    .textContentType(.password)
                    .submitLabel(.go)
                    .focused($focused)
                    .onSubmit(unlock)
                    .disabled(app.unlocking)
                    .padding(12)
                    .background(Theme.surface, in: RoundedRectangle(cornerRadius: 4))
                    .overlay(RoundedRectangle(cornerRadius: 4).stroke(Theme.line))

                if let error = app.unlockError {
                    Text(verbatim: error)
                        .font(.cedar(.footnote))
                        .foregroundStyle(Theme.error)
                        .multilineTextAlignment(.center)
                }

                Button(action: unlock) {
                    if app.unlocking {
                        HStack(spacing: 8) {
                            ProgressView()
                            Text("Unlocking…")
                        }
                    } else {
                        Text("Unlock")
                    }
                }
                .buttonStyle(ProminentButtonStyle())
                .disabled(password.isEmpty || app.unlocking)

                if let biometry {
                    Button {
                        Task { await app.unlockWithBiometrics() }
                    } label: {
                        Label(L10n.format("Unlock with %@", biometry.name), systemImage: biometry == .touchID ? "touchid" : "faceid")
                    }
                    .disabled(app.unlocking)
                }

                Text("The password is the one set when encryption was turned on. Cedar stays locked from when it starts until someone enters it, here or in a browser.")
                    .font(.cedar(.footnote))
                    .foregroundStyle(Theme.muted)
                    .multilineTextAlignment(.center)
                    .padding(.top, 8)

                Button("Server Settings") { app.showingSettings = true }
                    .font(.cedar(.footnote))
            }
            .padding(24)
            .frame(maxWidth: 420)
            .frame(maxWidth: .infinity)
        }
        .scrollBounceBehavior(.basedOnSize)
        .background(Theme.canvas)
        .task {
            // Face ID at once, the first time the screen comes up; the password otherwise.
            if biometry != nil && !asked {
                asked = true
                await app.unlockWithBiometrics()
            } else {
                focused = true
            }
        }
        .onChange(of: app.unlockError) { _, error in
            if error != nil { focused = true }
        }
        .sheet(isPresented: Binding(get: { app.showingSettings }, set: { app.showingSettings = $0 })) {
            SettingsView()
        }
    }

    private func unlock() {
        guard !password.isEmpty else { return }
        let typed = password
        Task { await app.unlock(password: typed) }
    }
}

/// After a password unlock, on a device that could: use Face ID from now on?
struct BiometricOfferModifier: ViewModifier {
    @Environment(AppModel.self) private var app

    func body(content: Content) -> some View {
        let name = DeviceUnlock.biometry?.name ?? "Face ID"
        content.alert(
            L10n.format("Use %@ to unlock?", name),
            // Answered only by its buttons, which clear it.
            isPresented: Binding(get: { app.biometricOffer != nil }, set: { _ in })
        ) {
            Button(L10n.string("Turn On")) { Task { await app.answerBiometricOffer(accept: true) } }
            Button(L10n.string("Not Now"), role: .cancel) { Task { await app.answerBiometricOffer(accept: false) } }
        } message: {
            Text(verbatim: L10n.format("Next time Cedar is locked, this device can open it with %@ instead of the password. You can turn this off in Settings.", name))
        }
    }
}
