import SwiftUI

/// Renders the agent's Markdown: blocks from `MarkdownBlock`, inline styling from `Text`.
struct MarkdownView: View {
    let text: String
    /// The run's numbered sources: `[n]` in the text links to the one it names.
    var sources: [Int: URL] = [:]

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            ForEach(Array(MarkdownBlock.parse(text).enumerated()), id: \.offset) { _, block in
                BlockView(block: block)
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        // The agent's prose in ink; a quote sets its own, and links keep the tint.
        .foregroundStyle(Theme.ink)
        .textSelection(.enabled)
        .environment(\.citationSources, sources)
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
                .font(level == 1 ? .title2.bold() : level == 2 ? .title3.bold() : .headline)
                .padding(.top, 4)
        case .paragraph(let text):
            InlineText(text)
        case .code(let language, let code):
            CodeBox(label: language.isEmpty ? nil : language, text: code)
        case .list(let ordered, let start, let items):
            VStack(alignment: .leading, spacing: 4) {
                ForEach(Array(items.enumerated()), id: \.offset) { offset, item in
                    HStack(alignment: .firstTextBaseline, spacing: 6) {
                        Text(verbatim: ordered ? "\(start + offset)." : "•")
                            .monospacedDigit()
                            .foregroundStyle(Theme.muted)
                        InlineText(item)
                    }
                }
            }
        case .quote(let text):
            HStack(spacing: 10) {
                RoundedRectangle(cornerRadius: 1.5)
                    .fill(.quaternary)
                    .frame(width: 3)
                InlineText(text)
                    .foregroundStyle(Theme.muted)
            }
            .fixedSize(horizontal: false, vertical: true)
        case .table(let header, let rows):
            ScrollView(.horizontal) {
                Grid(alignment: .leading, horizontalSpacing: 16, verticalSpacing: 6) {
                    GridRow {
                        ForEach(Array(header.enumerated()), id: \.offset) { _, cell in
                            InlineText(cell).fontWeight(.semibold)
                        }
                    }
                    Divider()
                    ForEach(Array(rows.enumerated()), id: \.offset) { _, row in
                        GridRow {
                            ForEach(Array(row.enumerated()), id: \.offset) { _, cell in
                                InlineText(cell)
                            }
                        }
                    }
                }
                .padding(.vertical, 4)
            }
        case .rule:
            Divider()
        }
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
