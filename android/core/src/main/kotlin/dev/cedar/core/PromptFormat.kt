package dev.cedar.core

/**
 * Code and quotes in what a person writes: ``` code blocks, `inline code` and > quoted lines, by
 * the same rules as the web chat's prompt-format.js and iOS/Cedar/Models/PromptFormat.swift. The
 * message boxes show them without the characters that make them, and the sent message sets them as
 * code and as a quote; the text itself stays as typed. Offsets are UTF-16, `end` is exclusive.
 */
object PromptFormat {
    enum class Kind { TEXT, CODE, QUOTE }

    data class Span(val start: Int, val end: Int)

    /** Whole lines. Of code, `from` to `to` is what is between the fences and `fence` where the closing one starts, if any. */
    data class Block(
        val kind: Kind,
        val start: Int,
        val end: Int,
        val language: Span = Span(end, end),
        val from: Int = end,
        val to: Int = end,
        val fence: Int? = null,
    )

    /** Inline code with its backticks, `ticks` on each side. */
    data class Inline(val start: Int, val end: Int, val ticks: Int)

    /** What a message box shows differently. `hidden` is in order. */
    data class Marks(val hidden: List<Span>, val inline: List<Span>, val languages: List<Span>, val blocks: List<Block>, val quotes: List<Block>) {
        val isEmpty: Boolean get() = inline.isEmpty() && blocks.isEmpty() && quotes.isEmpty()
    }

    /** A part of a sent message: text, the code of a block, or a quote without its `>`. */
    data class Part(val kind: Kind, val text: String, val language: String = "")

    fun blocks(text: String): List<Block> {
        val out = mutableListOf<Block>()
        var ticks = 0
        var at = 0
        while (at < text.length) {
            val stop = lineEnd(text, at)
            val end = minOf(stop + 1, text.length)
            val last = out.lastOrNull()
            if (last?.kind == Kind.CODE && last.fence == null) {
                val (count, after) = fence(text, at, stop)
                out[out.lastIndex] = if (count >= ticks && text.substring(after, stop).isBlank()) {
                    last.copy(end = end, to = maxOf(last.from, at - 1), fence = at)
                } else {
                    last.copy(end = end, to = stop)
                }
            } else {
                val (count, after) = fence(text, at, stop)
                if (count > 0 && text.indexOf('`', after).let { it < 0 || it >= stop }) {
                    ticks = count
                    out += Block(Kind.CODE, at, end, Span(after, stop), from = end, to = end)
                } else {
                    val kind = if (marker(text, at, stop) > at) Kind.QUOTE else Kind.TEXT
                    if (last?.kind == kind) out[out.lastIndex] = Block(kind, last.start, end) else out += Block(kind, at, end)
                }
            }
            at = end
        }
        return out
    }

    /** The inline code between `start` and `end`: as many backticks close it as opened it, on the same line. */
    fun inlineCode(text: String, start: Int = 0, end: Int = text.length): List<Inline> {
        val out = mutableListOf<Inline>()
        val runs = mutableListOf<Span>()   // the runs of backticks on this line
        var used = 0
        fun line() {
            while (used < runs.size) {
                val open = runs[used]
                val size = open.end - open.start
                val close = (used + 1 until runs.size).firstOrNull { runs[it].end - runs[it].start == size }
                if (close == null) { used += 1; continue }
                out += Inline(open.start, runs[close].end, size)
                used = close + 1
            }
            runs.clear()
            used = 0
        }
        var i = start
        while (i < end) {
            val from = i
            while (i < end && text[i] == '`') i++
            if (i > from) { runs += Span(from, i); continue }
            if (text[i] == '\n') line()
            i++
        }
        line()
        return out
    }

    fun marks(text: String): Marks {
        val hidden = mutableListOf<Span>()
        val inline = mutableListOf<Span>()
        val languages = mutableListOf<Span>()
        val all = if (text.any { it == '`' || it == '>' }) blocks(text) else emptyList()
        fun code(start: Int, end: Int) = inlineCode(text, start, end).forEach {
            hidden += Span(it.start, it.start + it.ticks)
            inline += Span(it.start + it.ticks, it.end - it.ticks)
            hidden += Span(it.end - it.ticks, it.end)
        }
        for (block in all) {
            when (block.kind) {
                Kind.TEXT -> code(block.start, block.end)
                Kind.QUOTE -> {
                    var at = block.start
                    while (at < block.end) {
                        val stop = lineEnd(text, at)
                        val from = marker(text, at, stop)
                        hidden += Span(at, from)
                        code(from, stop)
                        at = stop + 1
                    }
                }
                Kind.CODE -> {
                    // While the opening line is being typed its backticks show: the language may follow.
                    if (block.language.end < block.end) {
                        hidden += Span(block.start, block.language.start)
                        if (block.language.end > block.language.start) languages += block.language
                    }
                    block.fence?.let { hidden += Span(it, lineEnd(text, it)) }
                }
            }
        }
        return Marks(hidden, inline, languages, all.filter { it.kind == Kind.CODE }, all.filter { it.kind == Kind.QUOTE })
    }

    /**
     * The keys that would meet a quote's `>`, which isn't seen: a new line goes on with the quote,
     * or ends it when its line is empty, and Backspace at the start of a line takes it out of the
     * quote. The text and caret to have instead of `new`, or null when the edit is any other.
     */
    fun edited(old: String, oldCaret: Int, new: String, newCaret: Int): Pair<String, Int>? {
        val newline = new.length == old.length + 1 && newCaret == oldCaret + 1 && new[oldCaret] == '\n'
        val backspace = new.length == old.length - 1 && newCaret == oldCaret - 1
        if (!newline && !backspace) return null
        if (newline && !(new.startsWith(old.substring(0, oldCaret)) && new.endsWith(old.substring(oldCaret)))) return null
        val start = if (oldCaret == 0) 0 else old.lastIndexOf('\n', oldCaret - 1) + 1
        if (blocks(old).none { it.kind == Kind.QUOTE && start >= it.start && start < it.end }) return null
        val stop = lineEnd(old, start)
        val from = marker(old, start, stop)
        return when {
            backspace -> if (oldCaret == from) old.removeRange(start, from) to start else null
            oldCaret < from -> null
            old.substring(from, stop).isBlank() -> old.removeRange(start, stop) to start
            else -> new.substring(0, newCaret) + "> " + new.substring(newCaret) to newCaret + 2
        }
    }

    /** A sent message cut into its parts, without the empty lines around its code and quotes. */
    fun parts(source: String): List<Part> {
        val text = source.replace("\r\n", "\n")
        return blocks(text).mapNotNull { block ->
            when (block.kind) {
                Kind.CODE -> Part(Kind.CODE, text.substring(minOf(block.from, block.to), block.to), text.substring(block.language.start, block.language.end).trim().substringBefore(' '))
                Kind.QUOTE -> Part(Kind.QUOTE, text.substring(block.start, block.end).trimEnd('\n').lines().joinToString("\n") { it.substring(marker(it, 0, it.length)) })
                Kind.TEXT -> text.substring(block.start, block.end).lines().dropWhile { it.isBlank() }.dropLastWhile { it.isBlank() }
                    .takeIf { it.isNotEmpty() }?.let { Part(Kind.TEXT, it.joinToString("\n")) }
            }
        }
    }

    private fun lineEnd(text: String, at: Int): Int = text.indexOf('\n', at).let { if (it < 0) text.length else it }

    private fun indent(text: String, at: Int, stop: Int): Int {
        var i = at
        while (i < stop && i < at + 3 && text[i] == ' ') i++
        return i
    }

    /** How many backticks, three at least, the line starts with (0 if none), and where they end. */
    private fun fence(text: String, at: Int, stop: Int): Pair<Int, Int> {
        val from = indent(text, at, stop)
        var i = from
        while (i < stop && text[i] == '`') i++
        return if (i - from >= 3) (i - from) to i else 0 to at
    }

    /**
     * Where a quoted line's text starts, after its `>` (or `>>`, a quote in a quote); `at` when it
     * is no quote. `>50%` and `>= 3` are none: a comparison would lose its sign.
     */
    private fun marker(text: String, at: Int, stop: Int): Int {
        var i = indent(text, at, stop)
        var end = at
        while (i < stop && text[i] == '>' && !(i + 1 < stop && (text[i + 1] in '0'..'9' || text[i + 1] == '='))) {
            i++
            if (i < stop && text[i] == ' ') i++
            end = i
        }
        return end
    }
}
