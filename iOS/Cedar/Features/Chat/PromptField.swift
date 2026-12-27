import SwiftUI
import UIKit

/// The box a prompt is written in. It shows code and quotes without the characters that make them
/// (`PromptFormat`), which SwiftUI's own field can't; the text itself stays as typed.
struct PromptField: View {
    let placeholder: Text
    @Binding var text: String
    /// As tall as the text, between these many lines; past them it scrolls.
    let lines: ClosedRange<Int>
    var focused: Binding<Bool>?

    init(_ placeholder: Text, text: Binding<String>, lines: ClosedRange<Int>, focused: Binding<Bool>? = nil) {
        self.placeholder = placeholder
        _text = text
        self.lines = lines
        self.focused = focused
    }

    var body: some View {
        PromptEditor(text: $text, lines: lines, focused: focused)
            .accessibilityLabel(placeholder)
            .overlay(alignment: .topLeading) {
                if text.isEmpty {
                    placeholder
                        .font(.cedar(.body))
                        .foregroundStyle(Theme.muted)
                        .allowsHitTesting(false)
                        .accessibilityHidden(true)
                }
            }
    }
}

private struct PromptEditor: UIViewRepresentable {
    @Binding var text: String
    let lines: ClosedRange<Int>
    let focused: Binding<Bool>?

    func makeUIView(context: Context) -> PromptTextView {
        let view = PromptTextView()
        view.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        return view
    }

    func updateUIView(_ view: PromptTextView, context: Context) {
        view.onChange = { if text != $0 { text = $0 } }
        view.onFocus = { if let focused, focused.wrappedValue != $0 { focused.wrappedValue = $0 } }
        view.show(text)
        if let focused { view.focus(focused.wrappedValue) }
    }

    func sizeThatFits(_ proposal: ProposedViewSize, uiView: PromptTextView, context: Context) -> CGSize? {
        guard let width = proposal.width, width.isFinite, width > 0 else { return nil }
        return CGSize(width: width, height: uiView.height(width: width, lines: lines))
    }
}

/// A text view that styles the prompt in it. The characters that make code and quotes stay in the
/// text and are laid out without any width; `PromptLayoutManager` draws what is behind the text.
final class PromptTextView: UITextView, UITextViewDelegate, NSLayoutManagerDelegate {
    var onChange: (String) -> Void = { _ in }
    var onFocus: (Bool) -> Void = { _ in }

    private let storage = NSTextStorage()
    private let prompt = PromptLayoutManager()
    private var hidden = IndexSet()
    private var caret = 0
    private var wantsFocus = false

    init() {
        let container = NSTextContainer(size: CGSize(width: 0, height: CGFloat.greatestFiniteMagnitude))
        container.widthTracksTextView = true
        container.lineFragmentPadding = 0
        storage.addLayoutManager(prompt)
        prompt.addTextContainer(container)
        super.init(frame: .zero, textContainer: container)
        prompt.delegate = self
        delegate = self
        backgroundColor = .clear
        textContainerInset = .zero
        isScrollEnabled = false
        restyle()
        registerForTraitChanges([UITraitPreferredContentSizeCategory.self]) { (view: PromptTextView, _: UITraitCollection) in
            view.restyle()
            view.invalidateIntrinsicContentSize()
        }
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { fatalError("init(coder:) is not used") }

    /// Shows a text set from elsewhere (sent, a picked skill). What follows the caret still does.
    func show(_ new: String) {
        guard new != text else { return }
        let after = storage.length - selectedRange.location
        text = new
        restyle()
        selectedRange = NSRange(location: max(0, storage.length - after), length: 0)
    }

    func focus(_ wanted: Bool) {
        wantsFocus = wanted
        guard wanted != isFirstResponder, window != nil else { return }
        // Not during SwiftUI's update, which this is called from: the delegate changes its state.
        DispatchQueue.main.async { [weak self] in
            guard let self, self.wantsFocus == wanted, wanted != self.isFirstResponder else { return }
            _ = wanted ? self.becomeFirstResponder() : self.resignFirstResponder()
        }
    }

    override func didMoveToWindow() {
        super.didMoveToWindow()
        if wantsFocus { focus(true) }
    }

    func height(width: CGFloat, lines: ClosedRange<Int>) -> CGFloat {
        let line = Self.font.lineHeight
        let content = sizeThatFits(CGSize(width: width, height: .greatestFiniteMagnitude)).height
        let most = line * CGFloat(lines.upperBound)
        let scrolls = content > most + 1
        if isScrollEnabled != scrolls { isScrollEnabled = scrolls }
        return min(max(content, line * CGFloat(lines.lowerBound)), most).rounded(.up)
    }

    // MARK: Styling

    private static var font: UIFont {
        let face = UIFont(name: CedarFace.name(.regular), size: 17) ?? .systemFont(ofSize: 17)
        return UIFontMetrics(forTextStyle: .body).scaledFont(for: face)
    }

    private static var codeFont: UIFont {
        UIFontMetrics(forTextStyle: .body).scaledFont(for: .monospacedSystemFont(ofSize: 15, weight: .regular))
    }

    private func restyle() {
        let marks = PromptFormat.marks(storage.string)
        let all = NSRange(location: 0, length: storage.length)
        let base: [NSAttributedString.Key: Any] = [.font: Self.font, .foregroundColor: UIColor(Theme.ink)]
        // Room on the left for a quote's bar, and for the code in its tint.
        let inset = NSMutableParagraphStyle()
        inset.firstLineHeadIndent = 12
        inset.headIndent = 12
        inset.tailIndent = -8

        hidden = IndexSet()
        for range in marks.hidden { hidden.insert(integersIn: range) }
        prompt.marks = marks
        storage.beginEditing()
        storage.setAttributes(base, range: all)
        for block in marks.blocks {
            storage.addAttributes([.font: Self.codeFont, .paragraphStyle: inset], range: NSRange(block.range))
        }
        for quote in marks.quotes {
            storage.addAttributes([.foregroundColor: UIColor(Theme.ink2), .paragraphStyle: inset], range: NSRange(quote.range))
        }
        for range in marks.languages {
            storage.addAttribute(.foregroundColor, value: UIColor(Theme.muted), range: NSRange(range))
        }
        for range in marks.inline {
            storage.addAttributes([.font: Self.codeFont, .backgroundColor: PromptLayoutManager.tint], range: NSRange(range))
        }
        storage.endEditing()
        // The glyphs again too: which characters have none has changed.
        prompt.invalidateGlyphs(forCharacterRange: all, changeInLength: 0, actualCharacterRange: nil)
        prompt.invalidateLayout(forCharacterRange: all, actualCharacterRange: nil)
        prompt.invalidateDisplay(forCharacterRange: all)
        typingAttributes = base
    }

    func layoutManager(_ layoutManager: NSLayoutManager, shouldGenerateGlyphs glyphs: UnsafePointer<CGGlyph>,
                       properties: UnsafePointer<NSLayoutManager.GlyphProperty>, characterIndexes: UnsafePointer<Int>,
                       font: UIFont, forGlyphRange glyphRange: NSRange) -> Int {
        let indexes = UnsafeBufferPointer(start: characterIndexes, count: glyphRange.length)
        guard indexes.contains(where: { hidden.contains($0) }) else { return 0 }
        // Control characters without a width, and not `.null`: a line of hidden characters alone
        // (a closing fence) is still a line, with a place for the caret.
        let changed: [NSLayoutManager.GlyphProperty] = indexes.enumerated().map { place, character in
            hidden.contains(character) ? .controlCharacter : properties[place]
        }
        layoutManager.setGlyphs(glyphs, properties: changed, characterIndexes: characterIndexes, font: font, forGlyphRange: glyphRange)
        return glyphRange.length
    }

    func layoutManager(_ layoutManager: NSLayoutManager, shouldUse action: NSLayoutManager.ControlCharacterAction,
                       forControlCharacterAt charIndex: Int) -> NSLayoutManager.ControlCharacterAction {
        hidden.contains(charIndex) ? .zeroAdvancement : action
    }

    // MARK: Editing

    func textView(_ textView: UITextView, shouldChangeTextIn range: NSRange, replacementText replacement: String) -> Bool {
        guard markedTextRange == nil, let asked = Range(range),
              let edit = PromptFormat.edit(storage.string, replacing: asked, with: replacement),
              let start = position(from: beginningOfDocument, offset: edit.range.lowerBound),
              let end = position(from: start, offset: edit.range.count),
              let place = textRange(from: start, to: end)
        else { return true }
        replace(place, withText: edit.text)
        selectedRange = NSRange(location: edit.range.lowerBound + edit.text.utf16.count, length: 0)
        textViewDidChange(self)
        return false
    }

    func textViewDidChange(_ textView: UITextView) {
        // Not while an input method is composing: its marked text has a style of its own.
        if markedTextRange == nil { restyle() }
        onChange(text)
    }

    /// Keeps the caret out of a quote's `>`, which isn't seen: moving left from the start of the
    /// quoted text goes to the end of the line before.
    func textViewDidChangeSelection(_ textView: UITextView) {
        let previous = caret
        caret = selectedRange.location
        guard selectedRange.length == 0, markedTextRange == nil, caret <= storage.length,
              let line = PromptFormat.quotedLine(storage.string, at: caret), caret < line.text else { return }
        let to = previous == line.text && line.start > 0 ? line.start - 1 : line.text
        selectedRange = NSRange(location: to, length: 0)
    }

    func textViewDidBeginEditing(_ textView: UITextView) {
        wantsFocus = true
        onFocus(true)
    }

    func textViewDidEndEditing(_ textView: UITextView) {
        wantsFocus = false
        onFocus(false)
    }
}

/// Draws the tint of each code block and the bar of each quote behind the text.
final class PromptLayoutManager: NSLayoutManager {
    static let tint = UIColor(Theme.ink).withAlphaComponent(0.09)
    var marks = PromptFormat.Marks()

    override func drawBackground(forGlyphRange glyphsToShow: NSRange, at origin: CGPoint) {
        if let container = textContainers.first {
            for block in marks.blocks where block.range.upperBound <= textStorage?.length ?? 0 {
                let first = line(block.range.lowerBound)
                let last = line(block.fence ?? block.range.upperBound)
                // The empty lines left by the fences are half as high, as room above and below the code.
                let named = !block.language.isEmpty || block.language.upperBound == block.range.upperBound
                let top = first.minY + (named ? 0 : first.height / 2)
                let bottom = last.maxY - (block.fence == nil ? 0 : last.height / 2)
                Self.tint.setFill()
                UIBezierPath(roundedRect: CGRect(x: origin.x, y: origin.y + top, width: container.size.width, height: bottom - top), cornerRadius: Theme.chipRadius).fill()
            }
            for quote in marks.quotes where quote.range.upperBound <= textStorage?.length ?? 0 {
                // Its last line, and not the empty one after its last line break.
                let last = line(quote.range.upperBound - 1)
                let first = line(quote.range.lowerBound)
                UIColor(Theme.ink).withAlphaComponent(0.4).setFill()
                UIRectFill(CGRect(x: origin.x, y: origin.y + first.minY, width: 3, height: last.maxY - first.minY))
            }
        }
        super.drawBackground(forGlyphRange: glyphsToShow, at: origin)
    }

    /// Where the line with this character is; at the end of the text, the last line.
    func line(_ character: Int) -> CGRect {
        let length = textStorage?.length ?? 0
        if character >= length, extraLineFragmentTextContainer != nil { return extraLineFragmentRect }
        guard length > 0 else { return .zero }
        return lineFragmentRect(forGlyphAt: glyphIndexForCharacter(at: min(character, length - 1)), effectiveRange: nil)
    }
}

/// A sent message's text, its code and quotes set as such; the rest of Markdown stays as typed.
struct PromptText: View {
    let text: String

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            ForEach(Array(PromptFormat.parts(text).enumerated()), id: \.offset) { _, part in
                switch part.kind {
                case .text:
                    Text(Self.withCode(part.text))
                case .code:
                    CodeBox(label: part.language.isEmpty ? nil : part.language, text: part.text)
                case .quote:
                    HStack(spacing: 12) {
                        RoundedRectangle(cornerRadius: 1.5)
                            .fill(Theme.accentLine)
                            .frame(width: 3)
                        Text(Self.withCode(part.text))
                            .foregroundStyle(Theme.ink2)
                    }
                    .fixedSize(horizontal: false, vertical: true)
                }
            }
        }
        .textSelection(.enabled)
    }

    private static func withCode(_ text: String) -> AttributedString {
        let units = Array(text.utf16)
        func string(_ range: Range<Int>) -> String { String(decoding: units[range], as: UTF16.self) }
        var out = AttributedString()
        var at = 0
        for span in PromptFormat.inlineCode(text) {
            out += AttributedString(string(at..<span.range.lowerBound))
            var code = AttributedString(string((span.range.lowerBound + span.ticks)..<(span.range.upperBound - span.ticks)))
            code.font = .system(.subheadline, design: .monospaced)
            code.backgroundColor = Theme.raised
            out += code
            at = span.range.upperBound
        }
        return out + AttributedString(string(at..<units.count))
    }
}
