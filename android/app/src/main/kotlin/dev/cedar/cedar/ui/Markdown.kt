package dev.cedar.cedar.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.IntrinsicSize
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.ReadOnlyComposable
import androidx.compose.runtime.compositionLocalOf
import androidx.compose.runtime.remember
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.LinkAnnotation
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.TextLinkStyles
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.Font
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.rememberTextMeasurer
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextDecoration
import androidx.compose.ui.text.withLink
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import dev.cedar.cedar.R
import dev.cedar.core.MarkdownBlock

/** The run's numbered sources, by number, for the `[n]` in the text being drawn. */
private val LocalCitations = compositionLocalOf<Map<Int, String>> { emptyMap() }

/** The face of an answer's headings, as on the web: Bricolage Grotesque (SIL OFL 1.1, see NOTICE). */
private val Display = FontFamily(
    Font(R.font.bricolage_grotesque_semibold, FontWeight.SemiBold),
    Font(R.font.bricolage_grotesque_bold, FontWeight.Bold),
)

/** An answer's running text: the body size at a line height of 1.5, without Material's tracking. */
@Composable
@ReadOnlyComposable
private fun bodyStyle(): TextStyle = MaterialTheme.typography.bodyLarge.copy(letterSpacing = 0.sp)

/** Three sizes, each larger than the text under it. */
private fun headingStyle(level: Int): TextStyle {
    val size = when (level) {
        1 -> 22.sp
        2 -> 19.sp
        else -> 17.sp
    }
    return TextStyle(
        fontFamily = Display,
        fontWeight = if (level == 1) FontWeight.Bold else FontWeight.SemiBold,
        fontSize = size,
        lineHeight = size * 1.25f,
        letterSpacing = (-0.2).sp,
    )
}

/**
 * Renders the agent's Markdown: blocks from `MarkdownBlock` (in :core), inline styling here. `[n]`
 * in the text links to the one of `sources` (the run's numbered sources) it names.
 */
@Composable
fun MarkdownView(text: String, sources: Map<Int, String> = emptyMap()) {
    val blocks = remember(text) { MarkdownBlock.parse(text) }
    CompositionLocalProvider(LocalCitations provides sources) {
        SelectionContainer {
            Column(Modifier.fillMaxWidth()) {
                blocks.forEachIndexed { index, block ->
                    // A heading belongs to the text under it: more room above it than below.
                    val previous = blocks.getOrNull(index - 1)
                    val gap = when {
                        previous == null -> 0.dp
                        block is MarkdownBlock.Heading -> 22.dp
                        previous is MarkdownBlock.Heading -> 6.dp
                        else -> 12.dp
                    }
                    Box(Modifier.padding(top = gap)) { Block(block) }
                }
            }
        }
    }
}

@Composable
private fun Block(block: MarkdownBlock) {
    when (block) {
        is MarkdownBlock.Heading -> InlineText(block.text, Modifier.semantics { heading() }, style = headingStyle(block.level))
        is MarkdownBlock.Paragraph -> InlineText(block.text)
        is MarkdownBlock.Code -> CodeBox(block.language.ifEmpty { null }, block.code)
        is MarkdownBlock.ListBlock -> {
            // The markers sit right-aligned in a gutter as wide as the widest, so every item's
            // text starts on one edge, past "9." too.
            val marker = bodyStyle().copy(color = CedarColors.secondaryText, fontFeatureSettings = "tnum", textAlign = TextAlign.End)
            val widest = if (block.ordered) "${block.start + block.items.size - 1}." else "•"
            val measured = rememberTextMeasurer().measure(widest, marker).size.width
            val gutter = with(LocalDensity.current) { measured.toDp() } + 1.dp
            Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                block.items.forEachIndexed { offset, item ->
                    Row {
                        Text(if (block.ordered) "${block.start + offset}." else "•", Modifier.width(gutter), style = marker)
                        Spacer(Modifier.width(8.dp))
                        InlineText(item)
                    }
                }
            }
        }
        is MarkdownBlock.Quote -> Row(Modifier.height(IntrinsicSize.Min)) {
            Spacer(Modifier.width(3.dp).fillMaxHeight().background(MaterialTheme.colorScheme.primary.copy(alpha = 0.3f)))
            Spacer(Modifier.width(12.dp))
            InlineText(block.text, style = bodyStyle().copy(color = MaterialTheme.colorScheme.onSurface.copy(alpha = 0.8f)))
        }
        is MarkdownBlock.Table -> TableBlock(block)
        MarkdownBlock.Rule -> HorizontalDivider()
    }
}

/**
 * A table, a step smaller than the text: each column as wide as its widest cell, up to 240dp (a
 * longer cell wraps), a rule under the header and a hairline between rows. Wider than the screen,
 * it scrolls sideways.
 */
@Composable
private fun TableBlock(table: MarkdownBlock.Table) {
    val cell = MaterialTheme.typography.bodyMedium.copy(letterSpacing = 0.sp, fontFeatureSettings = "tnum")
    val head = cell.copy(fontWeight = FontWeight.SemiBold, color = CedarColors.secondaryText)
    val link = MaterialTheme.colorScheme.primary
    val code = MaterialTheme.colorScheme.surfaceContainerHighest
    val sources = LocalCitations.current
    val measurer = rememberTextMeasurer()
    val density = LocalDensity.current
    val widths = remember(table, cell, head, link, code, sources, density) {
        val cap = with(density) { 240.dp.roundToPx() }
        table.header.indices.map { column ->
            val cells = listOf(table.header[column] to head) + table.rows.map { it.getOrElse(column) { "" } to cell }
            val widest = cells.maxOf { (text, style) -> measurer.measure(inline(text, link, code, sources), style).size.width }
            with(density) { minOf(widest, cap).toDp() } + 1.dp
        }
    }
    val line = MaterialTheme.colorScheme.outline
    Column(Modifier.horizontalScroll(rememberScrollState()).width(IntrinsicSize.Max)) {
        TableRow(table.header, widths, head)
        HorizontalDivider(color = line)
        table.rows.forEachIndexed { index, row ->
            if (index > 0) HorizontalDivider(color = line.copy(alpha = 0.5f))
            TableRow(table.header.indices.map { row.getOrElse(it) { "" } }, widths, cell)
        }
    }
}

@Composable
private fun TableRow(cells: List<String>, widths: List<Dp>, style: TextStyle) {
    Row(Modifier.padding(vertical = 7.dp), horizontalArrangement = Arrangement.spacedBy(18.dp)) {
        cells.forEachIndexed { column, text -> InlineText(text, Modifier.width(widths[column]), style = style) }
    }
}

/** A run of inline Markdown (emphasis, code spans, links, `[n]` citations), keeping line breaks. */
@Composable
private fun InlineText(source: String, modifier: Modifier = Modifier, style: TextStyle = bodyStyle()) {
    val link = MaterialTheme.colorScheme.primary
    val code = MaterialTheme.colorScheme.surfaceContainerHighest
    val sources = LocalCitations.current
    val text = remember(source, link, code, sources) { inline(source, link, code, sources) }
    Text(text, modifier, style = style)
}

/** The index of the `]` that closes the `[` at `open`, or -1. */
private fun closingBracket(source: String, open: Int): Int {
    var depth = 0
    var i = open
    while (i < source.length) {
        when (source[i]) {
            '\\' -> i++
            '[' -> depth++
            ']' -> if (--depth == 0) return i
        }
        i++
    }
    return -1
}

/**
 * Parses `**bold**`, `*italic*` / `_italic_`, `` `code` ``, `~~strike~~`, `[text](url)` and bare https
 * links. `[n]` links to the one of `sources` with that number.
 */
fun inline(source: String, linkColor: Color, codeBackground: Color, sources: Map<Int, String> = emptyMap()): AnnotatedString = buildAnnotatedString {
    val linkStyles = TextLinkStyles(SpanStyle(color = linkColor, textDecoration = TextDecoration.Underline))
    val citeStyles = TextLinkStyles(SpanStyle(color = linkColor))
    var i = 0
    val n = source.length
    fun emphasis(marker: String, style: SpanStyle): Boolean {
        if (!source.startsWith(marker, i)) return false
        val end = source.indexOf(marker, i + marker.length)
        if (end <= i + marker.length || source[i + marker.length] == ' ') return false
        withStyle(style) { append(inline(source.substring(i + marker.length, end), linkColor, codeBackground, sources)) }
        i = end + marker.length
        return true
    }
    while (i < n) {
        val c = source[i]
        when {
            c == '\\' && i + 1 < n && source[i + 1] in "\\`*_[]()~#" -> {
                append(source[i + 1])
                i += 2
            }
            c == '`' -> {
                val end = source.indexOf('`', i + 1)
                if (end > i) {
                    withStyle(SpanStyle(fontFamily = FontFamily.Monospace, background = codeBackground)) { append(source.substring(i + 1, end)) }
                    i = end + 1
                } else {
                    append(c)
                    i += 1
                }
            }
            emphasis("**", SpanStyle(fontWeight = FontWeight.Bold)) -> {}
            emphasis("__", SpanStyle(fontWeight = FontWeight.Bold)) -> {}
            emphasis("~~", SpanStyle(textDecoration = TextDecoration.LineThrough)) -> {}
            c == '*' && emphasis("*", SpanStyle(fontStyle = FontStyle.Italic)) -> {}
            c == '_' && (i == 0 || !source[i - 1].isLetterOrDigit()) && emphasis("_", SpanStyle(fontStyle = FontStyle.Italic)) -> {}
            c == '[' -> {
                val close = closingBracket(source, i)
                val end = if (close > 0 && source.startsWith("(", close + 1)) source.indexOf(')', close + 2) else -1
                val cited = if (close in (i + 2)..(i + 3) && end < 0) source.substring(i + 1, close).takeIf { it.all(Char::isDigit) }?.toIntOrNull()?.let(sources::get) else null
                if (end > 0) {
                    val label = source.substring(i + 1, close)
                    val url = source.substring(close + 2, end).trim()
                    if (url.startsWith("http://") || url.startsWith("https://") || url.startsWith("mailto:")) {
                        withLink(LinkAnnotation.Url(url, linkStyles)) { append(inline(label, linkColor, codeBackground)) }
                    } else {
                        append(inline(label, linkColor, codeBackground))
                    }
                    i = end + 1
                } else if (cited != null) {
                    withLink(LinkAnnotation.Url(cited, citeStyles)) { append(source, i, close + 1) }
                    i = close + 1
                } else {
                    append(c)
                    i += 1
                }
            }
            source.startsWith("https://", i) || source.startsWith("http://", i) -> {
                var end = i
                while (end < n && !source[end].isWhitespace() && source[end] !in "<>\"") end++
                while (end > i && source[end - 1] in ".,;:!?)") end--
                val url = source.substring(i, end)
                withLink(LinkAnnotation.Url(url, linkStyles)) { append(url) }
                i = end
            }
            else -> {
                append(c)
                i += 1
            }
        }
    }
}
