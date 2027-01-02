import CryptoKit
import XCTest
@testable import Cedar

/// Credentials: what the server lists, what the form sends, and that secrets leave sealed.
final class CredentialsTests: XCTestCase {
    private static let info = "cedar-credentials:v1:seal"

    private func list(encrypted: Bool = false) throws -> CredentialsList {
        try JSONDecoder.cedar.decode(CredentialsList.self, from: Data("""
        {"supported":true,"available":true,"encrypted":\(encrypted),"encryption_required":"Turn it on.","can_manage_server":false,"sealing":"\(Sealing.alg)",
         "kinds":[{"id":"api_key","needs_encryption":false,"uses":["request"],"approval":"first"},
                  {"id":"login","needs_encryption":true,"uses":["type"],"approval":"always"}],
         "credentials":[
           {"id":"c1","scope":"mine","kind":"login","name":"portal","label":"Portal","about":{"username":"kim","url":"https://x.test","notes":"n"},
            "policy":{"hosts":["x.test"],"uses":["type","env"],"approval":"always"},"fields":["password"],"created_at":1,"updated_at":2,"last_used_at":null,"expires_at":null},
           {"id":"c2","scope":"server","kind":"api_key","name":"brave","label":"","policy":{"hosts":["api.test"],"uses":["request"],"approval":"first","inject":"basic"},
            "fields":["value"],"created_at":1,"updated_at":2,"last_used_at":1700000000000,"expires_at":5}]}
        """.utf8))
    }

    func testReadsTheListAndWhatItAllows() throws {
        let list = try list()
        XCTAssertEqual(list.credentials.map(\.title), ["Portal", "brave"])
        XCTAssertTrue(list.mayChange(list.credentials[0]))
        XCTAssertFalse(list.mayChange(list.credentials[1]))
        XCTAssertEqual(list.credentials[1].lastUsedAt, Date(timeIntervalSince1970: 1_700_000_000))
        XCTAssertTrue(list.locks(.login))
        XCTAssertFalse(list.locks(.apiKey))
        XCTAssertFalse(try self.list(encrypted: true).locks(.login))
    }

    func testANewOnesBodyHasNoSecret() throws {
        var draft = CredentialDraft(.apiKey, in: try list())
        draft.label = "Brave Süche!"
        draft.values = ["value": " s3cret "]
        draft.hosts = "api.brave.test, b.test"
        XCTAssertNil(draft.problem)
        XCTAssertEqual(draft.secrets, ["value": "s3cret"])
        XCTAssertEqual(JSONValue.object(draft.body), .object([
            "label": .string("Brave Süche!"),
            "kind": .string("api_key"),
            "name": .string("brave-su-che"),
            "about": .object([:]),
            "policy": .object([
                "hosts": .array([.string("api.brave.test"), .string("b.test")]),
                "uses": .array([.string("request")]),
                "approval": .string("first"),
                "inject": .object(["header": .object(["name": .string("Authorization"), "prefix": .string("Bearer ")])]),
            ]),
        ]))
    }

    func testAnEditKeepsWhatTheFormDoesNotShow() throws {
        let list = try list()
        var draft = try XCTUnwrap(CredentialDraft(editing: list.credentials[0]))
        draft.about["username"] = ""
        XCTAssertNil(draft.problem)
        XCTAssertEqual(draft.body["about"], .object(["url": .string("https://x.test"), "notes": .string("n")]))
        XCTAssertEqual(draft.body["policy"]?["uses"], .array([.string("type"), .string("env")]))
        XCTAssertNil(draft.body["name"])
        // Basic is not one of the form's two ways, so it is left alone.
        let basic = try XCTUnwrap(CredentialDraft(editing: list.credentials[1]))
        XCTAssertTrue(basic.keepsInject)
        XCTAssertNil(basic.body["policy"]?["inject"])
    }

    func testSaysWhatIsMissing() throws {
        let list = try list()
        var login = CredentialDraft(.login, in: list)
        XCTAssertEqual(login.problem, .noLabel)
        login.label = "P"
        XCTAssertEqual(login.problem, .missing("password"))
        login.values = ["password": "x"]
        XCTAssertEqual(login.problem, .noHosts)
        var bank = CredentialDraft(.bank, in: list)
        bank.label = "B"
        XCTAssertEqual(bank.problem, .noValue)
    }

    func testTellsARecoveryKeyFromAPassword() {
        XCTAssertTrue(CredentialProof.looksLikeRecoveryKey(Array(repeating: "AB2z", count: 13).joined(separator: "-")))
        XCTAssertFalse(CredentialProof.looksLikeRecoveryKey(Array(repeating: "AB1Z", count: 13).joined(separator: "-")))
        XCTAssertFalse(CredentialProof.looksLikeRecoveryKey("correct horse battery staple"))
    }

    func testReadsTheLog() throws {
        let log = try JSONDecoder.cedar.decode(CredentialLog.self, from: Data("""
        {"entries":[
          {"seq":2,"at":20,"credential_id":"c1","credential":"portal","event":"refused","run_id":null,"detail":{"tool":"browser","why":"not its site"},"hash":"aa"},
          {"seq":1,"at":10,"credential_id":"c1","credential":"portal","event":"used","run_id":"r","detail":{"tool":"browser","host":"x.test"},"hash":"bb"}],"next_before":1}
        """.utf8))
        XCTAssertEqual(log.entries.map(\.summary), ["not its site", "browser → x.test"])
        XCTAssertEqual(log.nextBefore, 1)
    }

    // MARK: Sealing

    func testSealsToTheServersKey() throws {
        guard #available(iOS 26.0, *) else { throw XCTSkip("CryptoKit has ML-KEM from iOS 26 on") }
        XCTAssertTrue(Sealing.isAvailable)
        let (key, secretKey) = try sealingKey()
        let sealed = try Sealing.seal(["fields": ["value": "geheim-é"]], to: key)
        XCTAssertEqual(sealed.keyId, "k1")
        XCTAssertEqual(try XCTUnwrap(Data(base64Encoded: sealed.enc)).count, 1120)
        XCTAssertEqual(try open(sealed.enc, sealed.ciphertext, secretKey), ["fields": ["value": "geheim-é"]])
        // Bound to the key's id.
        XCTAssertThrowsError(try open(sealed.enc, sealed.ciphertext, secretKey, aad: "k2"))

        let other = SealingKey(alg: "something-newer", keyId: "k1", publicKey: key.publicKey, info: Self.info)
        XCTAssertThrowsError(try Sealing.seal(["fields": ["value": "x"]], to: other))
        let short = SealingKey(alg: Sealing.alg, keyId: "k1", publicKey: "AAAA", info: Self.info)
        XCTAssertThrowsError(try Sealing.seal(["fields": ["value": "x"]], to: short))
    }

    func testASecretIsSentSealedOrNotAtAll() async throws {
        guard #available(iOS 26.0, *) else { throw XCTSkip("CryptoKit has ML-KEM from iOS 26 on") }
        let (key, secretKey) = try sealingKey()
        let client = ChatClient(baseURL: URL(string: "http://cedar.test")!, accessToken: "tok")
        var draft = CredentialDraft(.apiKey, in: try list())
        draft.label = "Brave"
        draft.values = ["value": "s3cret"]
        draft.hosts = "b.test"

        try await StubServer.begin { request in
            request.path.hasSuffix("/sealing-key")
                ? (200, #"{"alg":"\#(key.alg)","key_id":"k1","public_key":"\#(key.publicKey)","info":"\#(Self.info)"}"#)
                : StubServer.created(#"{"id":"c3"}"#)
        }
        try await client.saveCredential(draft)
        let sent = try XCTUnwrap(StubServer.requests.last { $0.path == "/api/credentials" && $0.method == "POST" })
        XCTAssertFalse(String(decoding: sent.body, as: UTF8.self).contains("s3cret"))
        let body = try JSONDecoder().decode(JSONValue.self, from: sent.body)
        XCTAssertNil(body["fields"])
        let enc = try XCTUnwrap(body["sealed"]?["enc"]?.stringValue)
        let ciphertext = try XCTUnwrap(body["sealed"]?["ciphertext"]?.stringValue)
        XCTAssertEqual(try open(enc, ciphertext, secretKey), ["fields": ["value": "s3cret"]])

        // A key this app can't seal to: nothing is sent.
        try await StubServer.begin { _ in (200, #"{"alg":"something-newer","key_id":"k9","public_key":"AAAA","info":"x"}"#) }
        do {
            try await client.saveCredential(draft)
            XCTFail("saved unsealed")
        } catch {
            XCTAssertEqual(error as? ChatError, .notSealed)
        }
        XCTAssertFalse(StubServer.requests.contains { $0.method == "POST" && $0.path == "/api/credentials" })
    }

    @available(iOS 26.0, *)
    private func sealingKey() throws -> (SealingKey, XWingMLKEM768X25519.PrivateKey) {
        let secretKey = try XWingMLKEM768X25519.PrivateKey.generate()
        let publicKey = secretKey.publicKey.rawRepresentation.base64EncodedString()
        return (SealingKey(alg: Sealing.alg, keyId: "k1", publicKey: publicKey, info: Self.info), secretKey)
    }

    @available(iOS 26.0, *)
    private func open(_ enc: String, _ ciphertext: String, _ key: XWingMLKEM768X25519.PrivateKey, aad: String = "k1") throws -> [String: [String: String]] {
        var recipient = try HPKE.Recipient(
            privateKey: key, ciphersuite: .XWingMLKEM768X25519_SHA256_AES_GCM_256, info: Data(Self.info.utf8),
            encapsulatedKey: XCTUnwrap(Data(base64Encoded: enc))
        )
        let plain = try recipient.open(XCTUnwrap(Data(base64Encoded: ciphertext)), authenticating: Data(aad.utf8))
        return try JSONDecoder().decode([String: [String: String]].self, from: plain)
    }
}
