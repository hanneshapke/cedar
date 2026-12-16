import Foundation
import LocalAuthentication
import Security

/// This device's way to unlock a locked Cedar without its password: the server enrolled it as a
/// device (`POST /api/vault/devices`) and gave it a secret, which is kept in the Keychain behind
/// Face ID (or Touch ID): the item opens only after a biometric check, only on this device, and
/// only while a passcode is set. Adding a face or a finger ends it (`.biometryCurrentSet`), and
/// the password is needed once more. One enrollment, for the server it was made on.
enum DeviceUnlock {
    private static let service = "dev.cedar.ios.unlock"
    /// The server and device id, which are not secret: in UserDefaults, so they can be read
    /// without a prompt (to know whether to offer Face ID at all).
    private static let enrollmentKey = "deviceUnlock"

    struct Enrollment: Codable, Equatable {
        let server: String
        let deviceId: String
    }

    enum Failure: Error {
        /// The faces or fingers on this device changed, or the passcode was removed: the item
        /// is gone, and so is the enrollment.
        case changed
        /// The check failed for good (too many tries, locked out); the system's words.
        case failed(String)
    }

    /// Which biometry this device can unlock with, or `nil` when none is set up.
    static var biometry: LABiometryType? {
        let context = LAContext()
        var error: NSError?
        guard context.canEvaluatePolicy(.deviceOwnerAuthenticationWithBiometrics, error: &error) else { return nil }
        return context.biometryType == .none ? nil : context.biometryType
    }

    /// The enrollment for `server`, if this device has one.
    static func enrollment(server: String) -> Enrollment? {
        guard let data = UserDefaults.standard.data(forKey: enrollmentKey),
              let enrollment = try? JSONDecoder().decode(Enrollment.self, from: data),
              enrollment.server == server
        else { return nil }
        return enrollment
    }

    /// Asks for Face ID once, before enrolling: it also asks for permission to use it the first
    /// time. Throws `Failure.failed` when it fails for good; `false` when the person backed out.
    static func confirm(reason: String) async throws -> Bool {
        let context = LAContext()
        context.localizedFallbackTitle = ""
        do {
            return try await context.evaluatePolicy(.deviceOwnerAuthenticationWithBiometrics, localizedReason: reason)
        } catch let error as LAError where [.userCancel, .appCancel, .systemCancel, .userFallback].contains(error.code) {
            return false
        } catch {
            throw Failure.failed(error.localizedDescription)
        }
    }

    /// Keeps `secret` behind Face ID, for `server`, replacing any earlier enrollment.
    static func save(server: String, deviceId: String, secret: String) throws {
        forget()
        var error: Unmanaged<CFError>?
        guard let access = SecAccessControlCreateWithFlags(
            nil, kSecAttrAccessibleWhenPasscodeSetThisDeviceOnly, .biometryCurrentSet, &error
        ) else {
            throw Failure.failed(error?.takeRetainedValue().localizedDescription ?? "")
        }
        let query: [String: Any] = [
            kSecClass as String: kSecClassGenericPassword,
            kSecAttrService as String: service,
            kSecAttrAccount as String: deviceId,
            kSecAttrAccessControl as String: access,
            kSecValueData as String: Data(secret.utf8),
        ]
        let status = SecItemAdd(query as CFDictionary, nil)
        guard status == errSecSuccess else {
            throw Failure.failed(SecCopyErrorMessageString(status, nil) as String? ?? "\(status)")
        }
        let enrollment = Enrollment(server: server, deviceId: deviceId)
        UserDefaults.standard.set(try JSONEncoder().encode(enrollment), forKey: enrollmentKey)
    }

    /// The secret, after Face ID: `nil` when the person backed out (to type the password).
    /// Reading the Keychain item is what shows the prompt, so this runs off the main actor.
    static func secret(for enrollment: Enrollment, reason: String, fallback: String) async throws -> String? {
        let context = LAContext()
        context.localizedReason = reason
        context.localizedFallbackTitle = fallback
        let (status, data) = await Task.detached { () -> (OSStatus, Data?) in
            let query: [String: Any] = [
                kSecClass as String: kSecClassGenericPassword,
                kSecAttrService as String: DeviceUnlock.service,
                kSecAttrAccount as String: enrollment.deviceId,
                kSecReturnData as String: true,
                kSecMatchLimit as String: kSecMatchLimitOne,
                kSecUseAuthenticationContext as String: context,
            ]
            var result: AnyObject?
            let status = SecItemCopyMatching(query as CFDictionary, &result)
            return (status, result as? Data)
        }.value
        switch status {
        case errSecSuccess:
            guard let data, let secret = String(data: data, encoding: .utf8) else { throw Failure.changed }
            return secret
        case errSecUserCanceled:
            return nil
        case errSecItemNotFound:
            // A face or finger was added (or the passcode removed): the item went with it.
            forget()
            throw Failure.changed
        default:
            throw Failure.failed(SecCopyErrorMessageString(status, nil) as String? ?? "\(status)")
        }
    }

    /// Forgets the enrollment and its secret.
    static func forget() {
        let query: [String: Any] = [
            kSecClass as String: kSecClassGenericPassword,
            kSecAttrService as String: service,
        ]
        SecItemDelete(query as CFDictionary)
        UserDefaults.standard.removeObject(forKey: enrollmentKey)
    }
}

extension LABiometryType {
    /// "Face ID", "Touch ID" or "Optic ID": product names, the same in every language.
    var name: String {
        switch self {
        case .touchID: return "Touch ID"
        case .opticID: return "Optic ID"
        default: return "Face ID"
        }
    }
}
