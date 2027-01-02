import CryptoKit
import Foundation

/// `GET /api/credentials/sealing-key`: the key a value is sealed to before it is sent.
struct SealingKey: Decodable, Sendable {
    let alg: String
    let keyId: String
    /// ML-KEM-768's public key and X25519's, one after the other, in base64.
    let publicKey: String
    /// HPKE's `info`.
    let info: String

    enum CodingKeys: String, CodingKey {
        case alg, info
        case keyId = "key_id"
        case publicKey = "public_key"
    }
}

/// A sealed value, as a request carries it in `sealed`.
struct SealedValue: Encodable, Sendable {
    let keyId: String
    let enc: String
    let ciphertext: String

    enum CodingKeys: String, CodingKey {
        case enc, ciphertext
        case keyId = "key_id"
    }
}

/// Sealing a secret to the server's key before it leaves the device, so that nothing on the way
/// can read it even where TLS ends before Cedar (a proxy, a tunnel): HPKE (RFC 9180, base mode)
/// with the X-Wing KEM (ML-KEM-768 and X25519 together, so it holds against a quantum computer as
/// long as either does), HKDF-SHA256 and AES-256-GCM. The same scheme as cedar-vault's `pq::seal`
/// and the web page's `seal.js`; cedar-vault's `tests/interop.rs` opens what CryptoKit's API seals.
///
/// CryptoKit has ML-KEM from iOS 26 on. Before that a value goes as the connection carries it,
/// and the page says so.
enum Sealing {
    /// The scheme, as the server names it. Another one is for a newer app.
    static let alg = "hpke-xwing-hkdfsha256-aes256gcm"

    enum Failure: Error {
        case unavailable, unknownScheme, badKey
    }

    static var isAvailable: Bool {
        if #available(iOS 26.0, *) { return true }
        return false
    }

    /// `value` as JSON, sealed to `key`.
    static func seal<Value: Encodable>(_ value: Value, to key: SealingKey) throws -> SealedValue {
        guard #available(iOS 26.0, *) else { throw Failure.unavailable }
        guard key.alg == alg else { throw Failure.unknownScheme }
        guard let raw = Data(base64Encoded: key.publicKey) else { throw Failure.badKey }
        let recipient = try XWingMLKEM768X25519.PublicKey(rawRepresentation: raw)
        var sender = try HPKE.Sender(
            recipientKey: recipient,
            ciphersuite: .XWingMLKEM768X25519_SHA256_AES_GCM_256,
            info: Data(key.info.utf8)
        )
        let ciphertext = try sender.seal(JSONEncoder().encode(value), authenticating: Data(key.keyId.utf8))
        return SealedValue(
            keyId: key.keyId,
            enc: sender.encapsulatedKey.base64EncodedString(),
            ciphertext: ciphertext.base64EncodedString()
        )
    }
}
