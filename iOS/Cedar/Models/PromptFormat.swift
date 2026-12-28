import Foundation

/// Code and quotes in what a person writes: ``` code blocks, `inline code` and > quoted lines, by
/// the same rules as the web chat's prompt-format.js and the Android app's PromptFormat.kt. The
/// message boxes show them without the characters that make them, and the sent message sets them
/// as code and as a quote; the text itself stays as typed. Ranges are UTF-16, as `NSRange`'s are.
enum PromptFormat {
    enum Kind: Sendable { case text, code, quote }

    /// Whole lines. Of code, `content` is what is between the fences and `fence` where the closing
    /// one starts, if any.
    struct Block: Equatable {
        var kind: Kind
        var range: Range<Int>
        var language = 0..<0
        var content = 0..<0
        var fence: Int?
    }

    /// Inline code with its backticks, `ticks` on each side.
    struct Inline: Equatable {
        var range: Range<Int>
        var ticks: Int
    }

    /// What a message box shows differently.
    struct Marks: Equatable {
        var hidden: [Range<Int>] = []
        var inline: [Range<Int>] = []
        var languages: [Range<Int>] = []
        var blocks: [Block] = []
        var quotes: [Block] = []
    }

    /// A part of a sent message: text, the code of a block, or a quote without its `>`.
    struct Part: Equatable {
        var kind: Kind
        var text: String
        var language = ""
    }

    private static let tick = UInt16(96), newline = UInt16(10), space = UInt16(32), more = UInt16(62), equals = UInt16(61)
    private static let digits = UInt16(48)...UInt16(57)

    static func blocks(_ text: String) -> [Block] { blocks(Array(text.utf16)) }

    private static func blocks(_ text: [UInt16]) -> [Block] {
        var out: [Block] = []
        var ticks = 0
        var at = 0
        while at < text.count {
            let stop = lineEnd(text, at)
            let end = min(stop + 1, text.count)
            let (count, after) = fence(text, at, stop)
            if let last = out.last, last.kind == .code, last.fence == nil {
                var block = last
                block.range = last.range.lowerBound..<end
                if count >= ticks, isBlank(text[after..<stop]) {
                    block.content = last.content.lowerBound..<max(last.content.lowerBound, at - 1)
                    block.fence = at
                } else {
                    block.content = last.content.lowerBound..<stop
                }
                out[out.count - 1] = block
            } else if count > 0, !text[after..<stop].contains(tick) {
                ticks = count
                out.append(Block(kind: .code, range: at..<end, language: after..<stop, content: end..<end))
            } else {
                let kind: Kind = marker(text, at, stop) > at ? .quote : .text
                if let last = out.last, last.kind == kind {
                    out[out.count - 1].range = last.range.lowerBound..<end
                } else {
                    out.append(Block(kind: kind, range: at..<end))
                }
            }
            at = end
        }
        return out
    }

    /// The inline code in a text: as many backticks close it as opened it, on the same line.
    static func inlineCode(_ text: String) -> [Inline] {
        let units = Array(text.utf16)
        return inlineCode(units, 0..<units.count)
    }

    private static func inlineCode(_ text: [UInt16], _ range: Range<Int>) -> [Inline] {
        var out: [Inline] = []
        var runs: [Range<Int>] = []   // the runs of backticks on this line
        func line() {
            var used = 0
            while used < runs.count {
                let open = runs[used]
                guard let close = runs.indices.first(where: { $0 > used && runs[$0].count == open.count }) else {
                    used += 1
                    continue
                }
                out.append(Inline(range: open.lowerBound..<runs[close].upperBound, ticks: open.count))
                used = close + 1
            }
            runs = []
        }
        var i = range.lowerBound
        while i < range.upperBound {
            let from = i
            while i < range.upperBound, text[i] == tick { i += 1 }
            if i > from {
                runs.append(from..<i)
                continue
            }
            if text[i] == newline { line() }
            i += 1
        }
        line()
        return out
    }

    static func marks(_ source: String) -> Marks {
        let text = Array(source.utf16)
        var marks = Marks()
        guard text.contains(where: { $0 == tick || $0 == more }) else { return marks }
        func code(_ range: Range<Int>) {
            for span in inlineCode(text, range) {
                let inner = (span.range.lowerBound + span.ticks)..<(span.range.upperBound - span.ticks)
                marks.hidden.append(span.range.lowerBound..<inner.lowerBound)
                marks.inline.append(inner)
                marks.hidden.append(inner.upperBound..<span.range.upperBound)
            }
        }
        for block in blocks(text) {
            switch block.kind {
            case .text:
                code(block.range)
            case .quote:
                marks.quotes.append(block)
                var at = block.range.lowerBound
                while at < block.range.upperBound {
                    let stop = lineEnd(text, at)
                    let from = marker(text, at, stop)
                    marks.hidden.append(at..<from)
                    code(from..<stop)
                    at = stop + 1
                }
            case .code:
                marks.blocks.append(block)
                // While the opening line is being typed its backticks show: the language may follow.
                if block.language.upperBound < block.range.upperBound {
                    marks.hidden.append(block.range.lowerBound..<block.language.lowerBound)
                    if !block.language.isEmpty { marks.languages.append(block.language) }
                }
                if let fence = block.fence { marks.hidden.append(fence..<lineEnd(text, fence)) }
            }
        }
        return marks
    }

    /// Where the quoted line around `caret` starts and where its text does; nil outside a quote.
    static func quotedLine(_ source: String, at caret: Int) -> (start: Int, text: Int, end: Int)? {
        let text = Array(source.utf16)
        guard caret <= text.count, text.contains(more) else { return nil }
        var start = caret
        while start > 0, text[start - 1] != newline { start -= 1 }
        guard blocks(text).contains(where: { $0.kind == .quote && $0.range.contains(start) }) else { return nil }
        let end = lineEnd(text, start)
        return (start, marker(text, start, end), end)
    }

    /// The keys that would meet a quote's `>`, which isn't seen: a new line goes on with the quote,
    /// or ends it when its line is empty, and Backspace at the start of a line takes it out of the
    /// quote. What to replace instead of the edit asked for, or nil when that is any other.
    static func edit(_ source: String, replacing range: Range<Int>, with replacement: String) -> (range: Range<Int>, text: String)? {
        if replacement == "\n", range.isEmpty, let line = quotedLine(source, at: range.lowerBound), range.lowerBound >= line.text {
            if isBlank(Array(source.utf16)[line.text..<line.end]) { return (line.start..<line.end, "") }
            return (range, "\n> ")
        }
        if replacement.isEmpty, range.count == 1, let line = quotedLine(source, at: range.upperBound), range.upperBound == line.text {
            return (line.start..<line.text, "")
        }
        return nil
    }

    /// A sent message cut into its parts, without the empty lines around its code and quotes.
    static func parts(_ source: String) -> [Part] {
        let text = Array(source.replacingOccurrences(of: "\r\n", with: "\n").utf16)
        func string(_ range: Range<Int>) -> String { String(decoding: text[range], as: UTF16.self) }
        return blocks(text).compactMap { block in
            switch block.kind {
            case .code:
                let language = string(block.language).split(separator: " ").first.map(String.init) ?? ""
                return Part(kind: .code, text: string(block.content), language: language)
            case .quote:
                var lines: [String] = []
                var at = block.range.lowerBound
                while at < block.range.upperBound {
                    let stop = lineEnd(text, at)
                    lines.append(string(marker(text, at, stop)..<stop))
                    at = stop + 1
                }
                return Part(kind: .quote, text: lines.joined(separator: "\n"))
            case .text:
                var lines = string(block.range).components(separatedBy: "\n")[...]
                let blank = { (line: String) in line.allSatisfy(\.isWhitespace) }
                while let first = lines.first, blank(first) { lines.removeFirst() }
                while let last = lines.last, blank(last) { lines.removeLast() }
                return lines.isEmpty ? nil : Part(kind: .text, text: lines.joined(separator: "\n"))
            }
        }
    }

    private static func lineEnd(_ text: [UInt16], _ at: Int) -> Int {
        text[at...].firstIndex(of: newline) ?? text.count
    }

    private static func isBlank(_ text: ArraySlice<UInt16>) -> Bool {
        text.allSatisfy { $0 == space || $0 == 9 }
    }

    private static func indent(_ text: [UInt16], _ at: Int, _ stop: Int) -> Int {
        var i = at
        while i < stop, i < at + 3, text[i] == space { i += 1 }
        return i
    }

    /// How many backticks, three at least, the line starts with (0 if none), and where they end.
    private static func fence(_ text: [UInt16], _ at: Int, _ stop: Int) -> (count: Int, end: Int) {
        let from = indent(text, at, stop)
        var i = from
        while i < stop, text[i] == tick { i += 1 }
        return i - from >= 3 ? (i - from, i) : (0, at)
    }

    /// Where a quoted line's text starts, after its `>` (or `>>`, a quote in a quote); `at` when it
    /// is no quote. `>50%` and `>= 3` are none: a comparison would lose its sign.
    private static func marker(_ text: [UInt16], _ at: Int, _ stop: Int) -> Int {
        var i = indent(text, at, stop)
        var end = at
        while i < stop, text[i] == more, !(i + 1 < stop && (digits.contains(text[i + 1]) || text[i + 1] == equals)) {
            i += 1
            if i < stop, text[i] == space { i += 1 }
            end = i
        }
        return end
    }
}
