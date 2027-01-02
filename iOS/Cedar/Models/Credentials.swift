import Foundation

// The API keys, logins, cards and bank details the person keeps for Cedar to use
// (docs/credentials.md), as `/api/credentials` has them. Times are in milliseconds here.

/// Where and how a credential may be used.
struct CredentialPolicy: Decodable, Hashable, Sendable {
    var hosts: [String] = []
    /// `type`, `request`, `env`.
    var uses: [String] = []
    /// `always`, `first` or `never`.
    var approval = "first"
    /// `"basic"`, `{"header": {name, prefix}}` or `{"query": {name}}`.
    var inject: JSONValue?

    enum CodingKeys: String, CodingKey {
        case hosts, uses, approval, inject
    }

    init() {}

    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        hosts = try c.decodeIfPresent([String].self, forKey: .hosts) ?? []
        uses = try c.decodeIfPresent([String].self, forKey: .uses) ?? []
        approval = try c.decodeIfPresent(String.self, forKey: .approval) ?? "first"
        inject = try c.decodeIfPresent(JSONValue.self, forKey: .inject)
    }
}

/// A credential without its values: cedar lists only which fields hold one.
struct Credential: Decodable, Identifiable, Hashable, Sendable {
    let id: String
    /// `mine`, or `server` for one every user's runs may use.
    let scope: String
    let kind: String
    /// What Cedar calls it.
    let name: String
    let label: String
    let about: [String: JSONValue]
    let fields: [String]
    let policy: CredentialPolicy
    let lastUsedAt: Date?
    let expiresAt: Date?

    enum CodingKeys: String, CodingKey {
        case id, scope, kind, name, label, about, fields, policy
        case lastUsedAt = "last_used_at"
        case expiresAt = "expires_at"
    }

    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        id = try c.decode(String.self, forKey: .id)
        scope = try c.decodeIfPresent(String.self, forKey: .scope) ?? "mine"
        kind = try c.decode(String.self, forKey: .kind)
        name = try c.decode(String.self, forKey: .name)
        label = try c.decodeIfPresent(String.self, forKey: .label) ?? ""
        about = try c.decodeIfPresent([String: JSONValue].self, forKey: .about) ?? [:]
        fields = try c.decodeIfPresent([String].self, forKey: .fields) ?? []
        policy = try c.decodeIfPresent(CredentialPolicy.self, forKey: .policy) ?? CredentialPolicy()
        lastUsedAt = try c.decodeIfPresent(Double.self, forKey: .lastUsedAt).map { Date(timeIntervalSince1970: $0 / 1000) }
        expiresAt = try c.decodeIfPresent(Double.self, forKey: .expiresAt).map { Date(timeIntervalSince1970: $0 / 1000) }
    }

    var title: String { label.isEmpty ? name : label }
    var isServers: Bool { scope == "server" }
}

/// `GET /api/credentials`; `supported` is false on a cedar from before credentials.
struct CredentialsList: Decodable, Sendable {
    /// What a server says about one kind.
    struct Kind: Decodable, Sendable {
        let id: String
        /// Only kept while encryption at rest is on.
        let needsEncryption: Bool
        let uses: [String]
        let approval: String

        enum CodingKeys: String, CodingKey {
            case id, uses, approval
            case needsEncryption = "needs_encryption"
        }
    }

    let supported: Bool
    /// False while the server has no key to encrypt them with: nothing can be kept.
    let available: Bool
    /// Encryption at rest is on, so every kind is kept and values can be read back.
    let encrypted: Bool
    let kinds: [Kind]
    let canManageServer: Bool
    var credentials: [Credential]

    enum CodingKeys: String, CodingKey {
        case supported, available, encrypted, kinds, credentials
        case canManageServer = "can_manage_server"
    }

    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        supported = try c.decodeIfPresent(Bool.self, forKey: .supported) ?? false
        available = try c.decodeIfPresent(Bool.self, forKey: .available) ?? false
        encrypted = try c.decodeIfPresent(Bool.self, forKey: .encrypted) ?? false
        kinds = try c.decodeIfPresent([Kind].self, forKey: .kinds) ?? []
        canManageServer = try c.decodeIfPresent(Bool.self, forKey: .canManageServer) ?? false
        credentials = try c.decodeIfPresent([Credential].self, forKey: .credentials) ?? []
    }

    private init() {
        (supported, available, encrypted, canManageServer) = (false, false, false, false)
        (kinds, credentials) = ([], [])
    }

    static let unsupported = CredentialsList()

    func kind(_ id: String) -> Kind? { kinds.first { $0.id == id } }

    /// Whether `kind` is refused until encryption is turned on.
    func locks(_ kind: CredentialKind) -> Bool { !encrypted && self.kind(kind.rawValue)?.needsEncryption == true }

    func mayChange(_ credential: Credential) -> Bool { !credential.isServers || canManageServer }
}

/// One line of the activity log: a credential saved, changed, used, refused…
struct CredentialEvent: Decodable, Identifiable, Sendable {
    let seq: Int64
    let at: Double
    let credential: String
    let event: String
    let detail: JSONValue?

    var id: Int64 { seq }
    var date: Date { Date(timeIntervalSince1970: at / 1000) }

    /// The tool and the site, or why it was refused.
    var summary: String {
        let whereTo = [detail?["tool"], detail?["host"]].compactMap { $0?.stringValue }.filter { !$0.isEmpty }.joined(separator: " → ")
        return event == "refused" ? detail?["why"]?.stringValue ?? whereTo : whereTo
    }
}

struct CredentialLog: Decodable, Sendable {
    let entries: [CredentialEvent]
    let nextBefore: Int64?

    enum CodingKeys: String, CodingKey {
        case entries
        case nextBefore = "next_before"
    }

    /// A page of the log, as the chat server asks cedar for it: a shorter one is the last.
    static let page = 50
}

/// `POST /api/credentials/{id}/reveal`: the values, read back once. Never written anywhere.
struct RevealedCredential: Decodable, Sendable {
    let fields: [String: String]
}

/// The kinds, in the order they are offered, and what each keeps.
enum CredentialKind: String, CaseIterable, Identifiable, Sendable {
    case apiKey = "api_key", login, card, bank, note

    struct Field: Sendable {
        let name: String
        var required = false
        var long = false
    }

    var id: String { rawValue }

    /// Shown, to the person and to Cedar.
    var about: [String] {
        switch self {
        case .login: return ["username"]
        case .card: return ["holder"]
        case .bank: return ["holder", "bank"]
        case .apiKey, .note: return []
        }
    }

    /// Secret.
    var fields: [Field] {
        switch self {
        case .apiKey: return [Field(name: "value", required: true)]
        case .login: return [Field(name: "password", required: true), Field(name: "totp")]
        case .card: return [Field(name: "number", required: true), Field(name: "expiry"), Field(name: "cvc")]
        case .bank: return [Field(name: "iban"), Field(name: "account"), Field(name: "pin")]
        case .note: return [Field(name: "value", required: true, long: true)]
        }
    }
}

/// What the form has typed in it: a new credential, or a change to `current`.
struct CredentialDraft: Equatable, Sendable {
    enum Problem: Equatable {
        case noLabel, missing(String), noValue, noHosts
    }

    /// The uses the form offers.
    static let formUses = ["type", "request"]

    var kind: CredentialKind
    var current: Credential?
    var label = ""
    var about: [String: String] = [:]
    /// The secrets typed. One left empty keeps what is saved.
    var values: [String: String] = [:]
    var hosts = ""
    var uses: Set<String> = []
    var approval = "first"
    var injectQuery = false
    var injectName = "Authorization"
    var injectPrefix = "Bearer "
    var forServer = false

    /// A new one of `kind`, used as the server says that kind is by default.
    init(_ kind: CredentialKind, in list: CredentialsList) {
        self.kind = kind
        let defaults = list.kind(kind.rawValue)
        uses = Set(defaults?.uses ?? []).intersection(Self.formUses)
        approval = defaults?.approval ?? "first"
    }

    /// The form for `credential`, or `nil` for a kind this app doesn't know.
    init?(editing credential: Credential) {
        guard let kind = CredentialKind(rawValue: credential.kind) else { return nil }
        self.kind = kind
        current = credential
        label = credential.label
        about = credential.about.compactMapValues(\.stringValue)
        hosts = credential.policy.hosts.joined(separator: ", ")
        uses = Set(credential.policy.uses).intersection(Self.formUses)
        approval = credential.policy.approval
        if let inject = credential.policy.inject {
            injectQuery = inject["query"] != nil
            injectName = inject["header"]?["name"]?.stringValue ?? inject["query"]?["name"]?.stringValue ?? "Authorization"
            injectPrefix = inject["header"]?["prefix"]?.stringValue ?? ""
        }
    }

    /// HTTP Basic is set elsewhere (the API); the form leaves it as it is.
    var keepsInject: Bool { current?.policy.inject?.stringValue == "basic" }

    /// The secrets, as they are sealed (or sent): empty when none was typed.
    var secrets: [String: String] {
        var typed: [String: String] = [:]
        for field in kind.fields {
            let text = values[field.name] ?? ""
            let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
            if !trimmed.isEmpty { typed[field.name] = field.long ? text : trimmed }
        }
        return typed
    }

    private var hostList: [String] {
        hosts.components(separatedBy: CharacterSet.whitespacesAndNewlines.union(CharacterSet(charactersIn: ","))).filter { !$0.isEmpty }
    }

    /// What is wrong with it, or `nil` when it can be sent.
    var problem: Problem? {
        if current == nil {
            if Self.name(from: label).isEmpty { return .noLabel }
            let typed = secrets
            if let missing = kind.fields.first(where: { $0.required && typed[$0.name] == nil }) { return .missing(missing.name) }
            if typed.isEmpty { return .noValue }
        }
        if !uses.isEmpty && hostList.isEmpty { return .noHosts }
        return nil
    }

    /// The request's body without the secrets.
    var body: [String: JSONValue] {
        // What the form doesn't show (an import's address and notes, a use set elsewhere) stays.
        var noted = (current?.about ?? [:]).filter { !kind.about.contains($0.key) }
        for key in kind.about {
            let text = (about[key] ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
            if !text.isEmpty { noted[key] = .string(text) }
        }
        let others = (current?.policy.uses ?? []).filter { !Self.formUses.contains($0) }
        var policy: [String: JSONValue] = [
            "hosts": .array(hostList.map(JSONValue.string)),
            "uses": .array((Self.formUses.filter(uses.contains) + others).map(JSONValue.string)),
            "approval": .string(approval),
        ]
        let header = injectName.trimmingCharacters(in: .whitespacesAndNewlines)
        if kind == .apiKey && !keepsInject && !header.isEmpty {
            policy["inject"] = injectQuery
                ? .object(["query": .object(["name": .string(header)])])
                : .object(["header": .object(["name": .string(header), "prefix": .string(injectPrefix)])])
        }
        var body: [String: JSONValue] = [
            "label": .string(label.trimmingCharacters(in: .whitespacesAndNewlines)),
            "about": .object(noted),
            "policy": .object(policy),
        ]
        if current == nil {
            body["kind"] = .string(kind.rawValue)
            body["name"] = .string(Self.name(from: label))
            if forServer { body["scope"] = .string("server") }
        }
        return body
    }

    /// The name Cedar calls a credential by, from what the person called it.
    static func name(from label: String) -> String {
        var name = ""
        for scalar in label.lowercased().decomposedStringWithCompatibilityMapping.unicodeScalars {
            switch scalar {
            case "a"..."z", "0"..."9": name.unicodeScalars.append(scalar)
            default: if !name.isEmpty && !name.hasSuffix("-") { name += "-" }
            }
        }
        while name.hasSuffix("-") { name.removeLast() }
        return String(name.prefix(48))
    }
}

/// What proves that the person may read a value back: as for unlocking Cedar.
enum CredentialProof: Sendable {
    case password(String)
    case recoveryKey(String)
    case device(id: String, secret: String)

    var json: [String: String] {
        switch self {
        case .password(let text): return ["password": text]
        case .recoveryKey(let text): return ["recovery_key": text]
        case .device(let id, let secret): return ["device_id": id, "device_secret": secret]
        }
    }

    /// Whether `text` has a recovery key's shape: 52 letters and digits of base32, however grouped.
    static func looksLikeRecoveryKey(_ text: String) -> Bool {
        let compact = text.filter { $0.isASCII && ($0.isLetter || $0.isNumber) }
        return compact.count == 52 && !compact.contains { "0189".contains($0) }
    }
}
