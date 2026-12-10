import Foundation

/// The skills on the cedar server (`GET /api/skills`): folders of instructions, scripts and files
/// that teach the agent a task. A message invokes one with a slash command, `/csv-report`.
struct SkillCatalog: Decodable, Sendable, Equatable {
    struct Skill: Decodable, Identifiable, Hashable, Sendable {
        let name: String
        let description: String
        /// Whether it is on for this user (Settings → Skills on the web): only skills that are on
        /// are suggested, but one that is off can still be invoked by typing its name.
        let enabled: Bool

        var id: String { name }

        enum CodingKeys: String, CodingKey {
            case name, description, enabled
        }

        init(name: String, description: String, enabled: Bool = true) {
            self.name = name
            self.description = description
            self.enabled = enabled
        }

        init(from decoder: Decoder) throws {
            let c = try decoder.container(keyedBy: CodingKeys.self)
            name = try c.decode(String.self, forKey: .name)
            description = try c.decodeIfPresent(String.self, forKey: .description) ?? ""
            enabled = try c.decodeIfPresent(Bool.self, forKey: .enabled) ?? true
        }
    }

    struct Limits: Decodable, Sendable, Equatable {
        let namedPerRun: Int?

        enum CodingKeys: String, CodingKey {
            case namedPerRun = "named_per_run"
        }
    }

    var skills: [Skill] = []
    var limits: Limits?

    /// How many skills one message may invoke.
    var maxPerMessage: Int { limits?.namedPerRun ?? SlashCommands.maxPerMessage }

    static let empty = SkillCatalog()

    func has(_ name: String) -> Bool { skills.contains { $0.name == name } }

    enum CodingKeys: String, CodingKey {
        case skills, limits
    }
}

/// Slash commands in the message box, as on the web: `/name` at the start of a message invokes the
/// skill of that name. The composer shows each one it recognises as a token in the accent colour
/// and sends the message with them as `skills`; the text goes to the model as typed, commands first.
enum SlashCommands {
    /// As many skills as cedar lets one run name.
    static let maxPerMessage = 5

    /// The part of a name being typed after a lone `/` at the start of the draft, so the composer
    /// lists the skills it could be: `""` for `/`, `"cs"` for `/cs`; `nil` when the draft is
    /// anything else.
    static func query(_ draft: String) -> String? {
        guard draft.first == "/" else { return nil }
        let rest = draft.dropFirst()
        guard rest.allSatisfy(isNameCharacter) else { return nil }
        return String(rest)
    }

    /// The skills that are on and whose names start with `query`, in the server's order.
    static func suggestions(_ catalog: SkillCatalog, query: String, excluding taken: [String] = []) -> [SkillCatalog.Skill] {
        catalog.skills.filter { $0.enabled && $0.name.hasPrefix(query) && !taken.contains($0.name) }
    }

    /// Moves the commands the draft starts with into `commands`: each `/name` of an installed skill
    /// that a space or line break follows (so a name is only taken once it is finished), up to the
    /// limit. Returns the commands and what is left of the draft.
    static func absorb(_ draft: String, into commands: [String], catalog: SkillCatalog) -> (commands: [String], draft: String) {
        var commands = commands
        var rest = Substring(draft)
        while true {
            let trimmed = rest.drop { $0 == " " }
            guard trimmed.first == "/" else { break }
            let name = trimmed.dropFirst().prefix(while: isNameCharacter)
            let after = trimmed.dropFirst(1 + name.count)
            guard !name.isEmpty, let next = after.first, next.isWhitespace, catalog.has(String(name)) else { break }
            let isNew = !commands.contains(String(name))
            if isNew && commands.count >= catalog.maxPerMessage { break }
            if isNew { commands.append(String(name)) }
            rest = after.dropFirst()
        }
        return (commands, String(rest))
    }

    /// What is sent: the commands, then the text, as the web sends what was typed.
    static func content(commands: [String], text: String) -> String {
        (commands.map { "/\($0)" } + (text.isEmpty ? [] : [text])).joined(separator: " ")
    }

    static func isNameCharacter(_ c: Character) -> Bool {
        c.isASCII && (c.isLowercase || c.isNumber || c == "-")
    }
}
