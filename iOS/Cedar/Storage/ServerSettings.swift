import Foundation

/// Where cedar-chat is and how to talk to it. The access token lives in the Keychain; the rest
/// in `UserDefaults`.
struct ServerSettings: Equatable, Sendable {
    /// cedar-chat's address, as the browser reaches it.
    var serverURL: String
    /// Its `CHAT_ACCESS_TOKEN`; empty when the server runs without one.
    var accessToken: String
    /// The registry id of the model to use for new messages, or empty for the server's default.
    var model: String
    /// The reasoning level to ask for, or empty for the model's default.
    var reasoning: String
    /// Whether messages' runs plan (one of `planModes`), or empty for the server's Settings.
    var plan: String = ""
    /// Which plans a message's run waits on for the go-ahead (one of `planConfirmModes`), or
    /// empty for the server's Settings.
    var planConfirm: String = ""

    static let defaultServerURL = "http://127.0.0.1:3000"

    /// The plan modes a message can ask for, with their labels: Cedar decides (`tool`, it proposes
    /// a plan with `propose_plan` when a request needs one), for longer requests, always, or never.
    /// The empty mode leaves it to the server's Settings.
    static let planModes: [PlanMode] = [
        PlanMode(id: "", label: "Cedar's setting"),
        PlanMode(id: "tool", label: "When Cedar thinks it helps"),
        PlanMode(id: "auto", label: "For longer requests"),
        PlanMode(id: "on", label: "Always"),
        PlanMode(id: "off", label: "Never"),
    ]

    /// Which plans Cedar waits on: those that leave something to decide (`auto`), or every one.
    /// The empty mode leaves it to the server's Settings.
    static let planConfirmModes: [PlanMode] = [
        PlanMode(id: "", label: "Cedar's setting"),
        PlanMode(id: "auto", label: "When there's something to decide"),
        PlanMode(id: "always", label: "For every plan"),
    ]

    struct PlanMode: Identifiable, Sendable {
        let id: String
        let label: String
    }

    var isConfigured: Bool {
        !serverURL.trimmingCharacters(in: .whitespaces).isEmpty
    }

    /// Whether the device reaches this server through Tailscale, so it should have the Tailscale app:
    /// no usable address yet (the usual setup is `tailscale serve`), a loopback address (the
    /// device's own, never the server's), or a tailnet one (`isTailnetHost`).
    var needsTailscale: Bool {
        guard let host = URLComponents(string: serverURL.trimmingCharacters(in: .whitespacesAndNewlines))?.host?
            .lowercased().trimmingCharacters(in: CharacterSet(charactersIn: ".[]")), !host.isEmpty else { return true }
        return host == "localhost" || host.hasPrefix("127.") || host == "::1" || Self.isTailnetHost(host)
    }

    /// Whether `host` is on a tailnet: a MagicDNS name (`<machine>.<tailnet>.ts.net`), a Tailscale
    /// IPv4 address (100.64.0.0/10) or a Tailscale IPv6 one (fd7a:115c:a1e0::/48).
    static func isTailnetHost(_ host: String) -> Bool {
        var h = host.lowercased()
        while h.hasSuffix(".") { h.removeLast() }
        if h.hasPrefix("["), h.hasSuffix("]") { h = String(h.dropFirst().dropLast()) }
        if h.hasSuffix(".ts.net") || h.hasPrefix("fd7a:115c:a1e0:") { return true }
        let parts = h.split(separator: ".", omittingEmptySubsequences: false)
        let octets = parts.compactMap { Int($0) }
        guard parts.count == 4, octets.count == 4, octets.allSatisfy({ (0...255).contains($0) }) else { return false }
        return octets[0] == 100 && (64...127).contains(octets[1])
    }

    /// Whether `other` points at another server, or at it with another token.
    func sameServer(as other: ServerSettings) -> Bool {
        serverURL.trimmingCharacters(in: .whitespacesAndNewlines) == other.serverURL.trimmingCharacters(in: .whitespacesAndNewlines)
            && accessToken.trimmingCharacters(in: .whitespacesAndNewlines) == other.accessToken.trimmingCharacters(in: .whitespacesAndNewlines)
    }

    private enum Key {
        static let serverURL = "chatServerURL"
        static let model = "model"
        static let reasoning = "reasoning"
        static let plan = "plan"
        static let planConfirm = "planConfirm"
        static let accessToken = "accessToken"
    }

    /// Whether settings were ever saved; before that, `load` gives the defaults.
    static func isSaved(defaults: UserDefaults = .standard) -> Bool {
        defaults.string(forKey: Key.serverURL) != nil
    }

    static func load(defaults: UserDefaults = .standard) -> ServerSettings {
        ServerSettings(
            serverURL: defaults.string(forKey: Key.serverURL) ?? defaultServerURL,
            accessToken: Keychain.read(Key.accessToken) ?? "",
            model: defaults.string(forKey: Key.model) ?? "",
            reasoning: defaults.string(forKey: Key.reasoning) ?? "",
            plan: defaults.string(forKey: Key.plan) ?? "",
            planConfirm: defaults.string(forKey: Key.planConfirm) ?? ""
        )
    }

    func save(defaults: UserDefaults = .standard) {
        defaults.set(serverURL.trimmingCharacters(in: .whitespacesAndNewlines), forKey: Key.serverURL)
        defaults.set(model.trimmingCharacters(in: .whitespacesAndNewlines), forKey: Key.model)
        defaults.set(reasoning.trimmingCharacters(in: .whitespacesAndNewlines), forKey: Key.reasoning)
        defaults.set(plan.trimmingCharacters(in: .whitespacesAndNewlines), forKey: Key.plan)
        defaults.set(planConfirm.trimmingCharacters(in: .whitespacesAndNewlines), forKey: Key.planConfirm)
        Keychain.write(accessToken.trimmingCharacters(in: .whitespacesAndNewlines), for: Key.accessToken)
    }
}
