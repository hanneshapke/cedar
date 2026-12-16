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

/// Slash commands in the message box, as on the web: `/name` anywhere in a message invokes the
/// skill of that name. Those the draft starts with become tokens in the accent colour before the
/// text; one further on stays where it was typed and gets a token too (see `mentions`). The message
/// is sent with all of them as `skills`; the text goes to the model as typed, the tokens first.
enum SlashCommands {
    /// As many skills as cedar lets one run name.
    static let maxPerMessage = 5

    /// The part of a name being typed after a `/` that starts the draft's last word (at the start
    /// of the draft or after a space or line break), so the composer lists the skills it could be:
    /// `""` for `/`, `"cs"` for `/cs` or `profile it /cs`; `nil` when the draft ends otherwise.
    static func query(_ draft: String) -> String? {
        let name = draft.reversed().prefix(while: isNameCharacter)
        let beforeName = draft.dropLast(name.count)
        guard beforeName.last == "/" else { return nil }
        let beforeSlash = beforeName.dropLast()
        guard beforeSlash.last.map(\.isWhitespace) ?? true else { return nil }
        return String(name.reversed())
    }

    /// Replaces the `/name` being typed at the end of the draft (see `query`) with `/name `.
    static func complete(_ draft: String, with name: String) -> String {
        guard let query = query(draft) else { return draft }
        return String(draft.dropLast(query.count + 1)) + "/\(name) "
    }

    /// What may follow a command's name: the end of the text, whitespace, or one of these.
    private static let afterName: Set<Character> = [".", ",", ";", ":", "!", "?", ")"]

    /// The skills a draft names with `/name` words, wherever they are, in order and each once: a
    /// `/` at the start or after whitespace, and a name that ends the text or is followed by
    /// whitespace or `.,;:!?)`, so `a/b`, `/usr/bin` and `/csv-reports` are not commands. Only
    /// installed skills; the same rule as the web chat's.
    static func mentions(_ text: String, catalog: SkillCatalog) -> [String] {
        let chars = Array(text)
        var names: [String] = []
        var i = 0
        while i < chars.count {
            guard chars[i] == "/", i == 0 || chars[i - 1].isWhitespace else { i += 1; continue }
            var end = i + 1
            while end < chars.count && isNameCharacter(chars[end]) { end += 1 }
            let name = String(chars[(i + 1)..<end])
            let ended = end == chars.count || chars[end].isWhitespace || afterName.contains(chars[end])
            if !name.isEmpty, ended, catalog.has(name), !names.contains(name) { names.append(name) }
            i = max(end, i + 1)
        }
        return names
    }

    /// The draft without its `/name` words for `name` (see `mentions`), with the space each one
    /// leaves closed up.
    static func removing(_ name: String, from text: String) -> String {
        let chars = Array(text)
        let command = Array("/\(name)")
        var out: [Character] = []
        var i = 0
        while i < chars.count {
            let end = i + command.count
            if i == 0 || chars[i - 1].isWhitespace, end <= chars.count, Array(chars[i..<end]) == command,
               end == chars.count || chars[end].isWhitespace || afterName.contains(chars[end]) {
                // Drop one space next to it, so "use /a now" becomes "use now".
                if end < chars.count, chars[end] == " " {
                    i = end + 1
                } else {
                    if out.last == " " { out.removeLast() }
                    i = end
                }
                continue
            }
            out.append(chars[i])
            i += 1
        }
        return String(out)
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

    /// Whether `text`, without its `/name` commands for `names`, still asks for something: a
    /// letter or a digit is left. A message of skill commands alone isn't sent.
    static func asksSomething(_ text: String, besides names: [String]) -> Bool {
        let rest = names.reduce(text) { removing($1, from: $0) }
        return rest.contains { $0.isLetter || $0.isNumber }
    }

    /// What is sent: the commands, then the text, as the web sends what was typed.
    static func content(commands: [String], text: String) -> String {
        (commands.map { "/\($0)" } + (text.isEmpty ? [] : [text])).joined(separator: " ")
    }

    static func isNameCharacter(_ c: Character) -> Bool {
        c.isASCII && (c.isLowercase || c.isNumber || c == "-")
    }
}
