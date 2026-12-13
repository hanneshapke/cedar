import SwiftUI

/// Renders the agent's Markdown: blocks from `MarkdownBlock`, inline styling from `Text`.
struct MarkdownView: View {
    let text: String
    /// The run's numbered sources: `[n]` in the text links to the one it names.
    var sources: [Int: URL] = [:]

    var body: some View {
        let blocks = MarkdownBlock.parse(text)
        VStack(alignment: .leading, spacing: 0) {
            ForEach(Array(blocks.enumerated()), id: \.offset) { index, block in
                BlockView(block: block)
                    .padding(.top, Self.gap(above: block, after: index > 0 ? blocks[index - 1] : nil))
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        // The agent's prose in ink; a quote sets its own, and links keep the tint.
        .foregroundStyle(Theme.ink)
        // Body text at a line height of about 1.5.
        .lineSpacing(4)
        .textSelection(.enabled)
        .environment(\.citationSources, sources)
    }

    /// The space above a block. A heading belongs to the text under it: more room above it than below.
    private static func gap(above block: MarkdownBlock, after previous: MarkdownBlock?) -> CGFloat {
        guard let previous else { return 0 }
        if case .heading = block { return 22 }
        if case .heading = previous { return 6 }
        return 12
    }
}

private struct CitationSourcesKey: EnvironmentKey {
    static let defaultValue: [Int: URL] = [:]
}

private extension EnvironmentValues {
    var citationSources: [Int: URL] {
        get { self[CitationSourcesKey.self] }
        set { self[CitationSourcesKey.self] = newValue }
    }
}

private struct BlockView: View {
    let block: MarkdownBlock

    var body: some View {
        switch block {
        case .heading(let level, let text):
            InlineText(text)
                .font(Self.headingFont(level))
                .lineSpacing(1)
                .accessibilityAddTraits(.isHeader)
        case .paragraph(let text):
            InlineText(text)
        case .code(let language, let code):
            CodeBox(label: language.isEmpty ? nil : language, text: code)
        case .list(let ordered, let start, let items):
            VStack(alignment: .leading, spacing: 8) {
                ForEach(Array(items.enumerated()), id: \.offset) { offset, item in
                    HStack(alignment: .firstTextBaseline, spacing: 8) {
                        // The markers sit right-aligned in a gutter as wide as the widest, so every
                        // item's text starts on one edge, past "9." too.
                        Text(verbatim: ordered ? "\(start + items.count - 1)." : "•")
                            .monospacedDigit()
                            .hidden()
                            .overlay(alignment: .trailing) {
                                Text(verbatim: ordered ? "\(start + offset)." : "•")
                                    .monospacedDigit()
                                    .foregroundStyle(Theme.muted)
                                    .fixedSize()
                            }
                        InlineText(item)
                    }
                }
            }
        case .quote(let text):
            HStack(spacing: 12) {
                RoundedRectangle(cornerRadius: 1.5)
                    .fill(Theme.accentLine)
                    .frame(width: 3)
                InlineText(text)
                    .foregroundStyle(Theme.ink2)
            }
            .fixedSize(horizontal: false, vertical: true)
        case .table(let header, let rows):
            // A step smaller than the text, a rule under the header and a hairline between rows.
            // A long cell wraps at 240pt; a table wider than the screen scrolls sideways.
            ScrollView(.horizontal) {
                Grid(alignment: .topLeading, horizontalSpacing: 18, verticalSpacing: 7) {
                    GridRow {
                        ForEach(Array(header.enumerated()), id: \.offset) { _, cell in
                            TableCell(cell).fontWeight(.semibold).foregroundStyle(Theme.muted)
                        }
                    }
                    Divider().overlay(Theme.line)
                    ForEach(Array(rows.enumerated()), id: \.offset) { index, row in
                        if index > 0 {
                            Divider().overlay(Theme.lineSoft)
                        }
                        GridRow {
                            ForEach(Array(row.enumerated()), id: \.offset) { _, cell in
                                TableCell(cell)
                            }
                        }
                    }
                }
                .font(.subheadline)
                .monospacedDigit()
                .lineSpacing(2)
                .padding(.vertical, 4)
            }
        case .rule:
            Divider()
        }
    }

    /// An answer's headings, in the display face the web uses (Bricolage Grotesque, bundled; see
    /// Fonts/). Three sizes, each larger than the text under it, scaling with the text size setting.
    private static func headingFont(_ level: Int) -> Font {
        switch level {
        case 1: return .custom("BricolageGrotesque-Bold", size: 22, relativeTo: .title2)
        case 2: return .custom("BricolageGrotesque-SemiBold", size: 19, relativeTo: .title3)
        default: return .custom("BricolageGrotesque-SemiBold", size: 17, relativeTo: .headline)
        }
    }
}

/// One cell of a table: as wide as its text, up to 240pt, where it wraps and grows taller.
private struct TableCell: View {
    let source: String

    init(_ source: String) {
        self.source = source
    }

    var body: some View {
        CappedWidth(240) {
            InlineText(source)
        }
    }
}

/// Sizes its one subview at its single-line width, capped at `max`, and as tall as the text is when
/// wrapped at that width, whatever width it is offered. Inside the table's horizontal `ScrollView`
/// the offer is unspecified, and `.frame(maxWidth:)` with `.fixedSize` then measured a long cell as
/// one line (its height) but drew it wrapped, so its lines spilled over the rows below it.
private struct CappedWidth: Layout {
    let max: CGFloat

    init(_ max: CGFloat) {
        self.max = max
    }

    func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
        guard let cell = subviews.first else { return .zero }
        let width = min(cell.sizeThatFits(.unspecified).width, max)
        let height = cell.sizeThatFits(ProposedViewSize(width: width, height: nil)).height
        return CGSize(width: width, height: height)
    }

    func placeSubviews(in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) {
        guard let cell = subviews.first else { return }
        let width = min(cell.sizeThatFits(.unspecified).width, max)
        cell.place(at: bounds.origin, anchor: .topLeading, proposal: ProposedViewSize(width: width, height: nil))
    }
}

/// A run of inline Markdown (emphasis, code spans, links, `[n]` citations), keeping line breaks.
private struct InlineText: View {
    let source: String
    @Environment(\.citationSources) private var sources

    init(_ source: String) {
        self.source = source
    }

    var body: some View {
        Text(attributed)
    }

    private var attributed: AttributedString {
        let options = AttributedString.MarkdownParsingOptions(interpretedSyntax: .inlineOnlyPreservingWhitespace)
        let text = (try? AttributedString(markdown: source, options: options)) ?? AttributedString(source)
        return Citations.link(text, sources: sources)
    }
}
