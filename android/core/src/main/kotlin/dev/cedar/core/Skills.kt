package dev.cedar.core

import kotlinx.serialization.SerialName
import kotlinx.serialization.Serializable

/**
 * The skills on the cedar server (`GET /api/skills`): folders of instructions, scripts and files
 * that teach the agent a task. A message invokes one with a slash command, `/csv-report`.
 */
@Serializable
data class SkillCatalog(
    val skills: List<Skill> = emptyList(),
    val limits: Limits? = null,
) {
    @Serializable
    data class Skill(
        val name: String,
        val description: String = "",
        /**
         * Whether it is on for this user (Settings → Skills on the web): only skills that are on are
         * suggested, but one that is off can still be invoked by typing its name.
         */
        val enabled: Boolean = true,
    )

    @Serializable
    data class Limits(@SerialName("named_per_run") val namedPerRun: Int? = null)

    /** How many skills one message may invoke. */
    val maxPerMessage: Int get() = limits?.namedPerRun ?: SlashCommands.MAX_PER_MESSAGE

    fun has(name: String): Boolean = skills.any { it.name == name }

    companion object {
        val EMPTY = SkillCatalog()
    }
}

/**
 * Slash commands in the message box, as on the web: `/name` words at the start of a message invoke
 * the skills of those names. The composer colours each one it recognises and sends the message with
 * them as `skills`; the text goes to the model as typed.
 */
object SlashCommands {
    /** As many skills as cedar lets one run name. */
    const val MAX_PER_MESSAGE = 5

    /** A recognised command: `text.substring(start, end)` is `/name`. */
    data class Command(val start: Int, val end: Int, val name: String)

    /** The `/name` being typed before the caret, `text.substring(start, end)`, with `prefix` its name so far. */
    data class Query(val start: Int, val end: Int, val prefix: String)

    fun isNameChar(c: Char): Boolean = c in 'a'..'z' || c in '0'..'9' || c == '-'

    /**
     * The `/name` words the text starts with that name installed skills, in order: what the
     * message invokes and the composer colours. At most [SkillCatalog.maxPerMessage] different skills.
     */
    fun commands(text: String, catalog: SkillCatalog): List<Command> {
        val out = mutableListOf<Command>()
        val names = mutableSetOf<String>()
        var i = 0
        while (true) {
            while (i < text.length && text[i].isWhitespace()) i++
            if (i >= text.length || text[i] != '/') break
            var end = i + 1
            while (end < text.length && isNameChar(text[end])) end++
            val name = text.substring(i + 1, end)
            val ended = end == text.length || text[end].isWhitespace()
            if (name.isEmpty() || !ended || !catalog.has(name)) break
            if (name !in names && names.size >= catalog.maxPerMessage) break
            names += name
            out += Command(i, end, name)
            i = end
        }
        return out
    }

    /** The skills a message invokes, each once. */
    fun invoked(text: String, catalog: SkillCatalog): List<String> = commands(text, catalog).map { it.name }.distinct()

    /**
     * The `/name` being typed at `caret`, when it is where a command can be (nothing but commands
     * before it), so the composer lists the skills it could be; `null` otherwise.
     */
    fun query(text: String, caret: Int = text.length): Query? {
        if (caret < 1 || caret > text.length) return null
        var start = caret
        while (start > 0 && isNameChar(text[start - 1])) start--
        if (start == 0 || text[start - 1] != '/') return null
        val slash = start - 1
        if (slash > 0 && !text[slash - 1].isWhitespace()) return null
        // Only commands before it.
        val before = text.substring(0, slash)
        if (!Regex("""^\s*(/[a-z0-9-]+\s+)*$""").matches(before)) return null
        var end = caret
        while (end < text.length && isNameChar(text[end])) end++
        return Query(slash, end, text.substring(start, caret))
    }

    /** The skills that are on and whose names start with `prefix`, in the server's order. */
    fun suggestions(catalog: SkillCatalog, prefix: String): List<SkillCatalog.Skill> =
        catalog.skills.filter { it.enabled && it.name.startsWith(prefix) }

    /** Puts `/name ` in place of the query; returns the new text and where the caret goes. */
    fun complete(text: String, query: Query, name: String): Pair<String, Int> {
        val rest = text.substring(query.end).trimStart(' ')
        val head = text.substring(0, query.start) + "/$name "
        return (head + rest) to head.length
    }
}
