import Foundation
import LocalAuthentication
import Security

/// The passphrase memory exports are encrypted with, kept in the Keychain so the person doesn't
/// type it each time: the item can only be read after Face ID, Touch ID or the device passcode
/// (`.userPresence`), which the Keychain itself enforces, and it never leaves this device (no
/// iCloud Keychain, no backup to another phone). A device without a passcode can't keep one;
/// the passphrase is then asked for every time.
enum BackupPassphrase {
    private static let service = "dev.cedar.ios.memory-export"
    private static let account = "passphrase"

    enum Failure: Error {
        /// The device has no passcode, or the Keychain refused the item.
        case unavailable
    }

    /// Whether one is kept, without asking the person anything.
    static var isSaved: Bool {
        let context = LAContext()
        context.interactionNotAllowed = true
        var query = baseQuery
        query[kSecUseAuthenticationContext as String] = context
        let status = SecItemCopyMatching(query as CFDictionary, nil)
        // Present but locked behind Face ID: the Keychain may not ask, and says so.
        return status == errSecSuccess || status == errSecInteractionNotAllowed
    }

    /// Whether this device can keep one at all: it has a passcode.
    static var canKeep: Bool {
        LAContext().canEvaluatePolicy(.deviceOwnerAuthentication, error: nil)
    }

    /// "Face ID", "Touch ID" or "Optic ID" on a device set up for one, else `nil` (the passcode unlocks).
    static var biometryName: String? {
        let context = LAContext()
        guard context.canEvaluatePolicy(.deviceOwnerAuthenticationWithBiometrics, error: nil) else { return nil }
        switch context.biometryType {
        case .faceID: return "Face ID"
        case .touchID: return "Touch ID"
        case .opticID: return "Optic ID"
        default: return nil
        }
    }

    /// Keeps `passphrase`, replacing the one kept before.
    static func save(_ passphrase: String) throws {
        var error: Unmanaged<CFError>?
        guard let access = SecAccessControlCreateWithFlags(nil, kSecAttrAccessibleWhenPasscodeSetThisDeviceOnly, .userPresence, &error) else {
            throw Failure.unavailable
        }
        SecItemDelete(baseQuery as CFDictionary)
        var query = baseQuery
        query[kSecValueData as String] = Data(passphrase.utf8)
        query[kSecAttrAccessControl as String] = access
        guard SecItemAdd(query as CFDictionary, nil) == errSecSuccess else { throw Failure.unavailable }
    }

    /// The kept passphrase, after the person unlocked it; `nil` when there is none or they
    /// cancelled. `reason` is what the Face ID sheet says the unlock is for.
    static func read(reason: String) async -> String? {
        // The Keychain call blocks while the system asks, so it stays off the main actor.
        await Task.detached(priority: .userInitiated) { () -> String? in
            let context = LAContext()
            context.localizedReason = reason
            var query = baseQuery
            query[kSecReturnData as String] = true
            query[kSecMatchLimit as String] = kSecMatchLimitOne
            query[kSecUseAuthenticationContext as String] = context
            var result: AnyObject?
            guard SecItemCopyMatching(query as CFDictionary, &result) == errSecSuccess, let data = result as? Data else { return nil }
            return String(data: data, encoding: .utf8)
        }.value
    }

    static func forget() {
        SecItemDelete(baseQuery as CFDictionary)
    }

    private static var baseQuery: [String: Any] {
        [
            kSecClass as String: kSecClassGenericPassword,
            kSecAttrService as String: service,
            kSecAttrAccount as String: account,
        ]
    }
}
