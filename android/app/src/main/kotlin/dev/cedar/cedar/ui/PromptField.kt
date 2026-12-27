package dev.cedar.cedar.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.IntrinsicSize
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.LocalTextStyle
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextFieldDefaults
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.graphics.drawscope.DrawScope
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.TextLayoutResult
import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.input.OffsetMapping
import androidx.compose.ui.text.input.TextFieldValue
import androidx.compose.ui.text.input.TransformedText
import androidx.compose.ui.text.input.VisualTransformation
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.unit.dp
import dev.cedar.core.PromptFormat
import dev.cedar.core.SkillCatalog
import dev.cedar.core.SlashCommands

/**
 * How a prompt looks in its box: code and quotes without the characters that make them
 * ([PromptFormat]), and the slash commands (`/csv-report`, each a skill the server has) in the
 * accent colour, on a tint of it: what the message will invoke. The text itself is unchanged.
 */
private data class PromptLook(private val catalog: SkillCatalog, private val accent: Color, private val tint: Color, private val muted: Color) : VisualTransformation {
    override fun filter(text: AnnotatedString): TransformedText {
        val marks = PromptFormat.marks(text.text)
        val commands = SlashCommands.commands(text.text, catalog)
        if (marks.isEmpty && commands.isEmpty()) return TransformedText(text, OffsetMapping.Identity)
        val seen = Seen(marks.hidden, text.length)
        val styled = AnnotatedString.Builder().apply {
            var at = 0
            marks.hidden.forEach {
                append(text.text.substring(at, it.start))
                at = it.end
            }
            append(text.text.substring(at))
            fun style(style: SpanStyle, start: Int, end: Int) = addStyle(style, seen.originalToTransformed(start), seen.originalToTransformed(end))
            marks.inline.forEach { style(SpanStyle(fontFamily = FontFamily.Monospace, background = tint), it.start, it.end) }
            marks.blocks.forEach { style(SpanStyle(fontFamily = FontFamily.Monospace), it.start, it.end) }
            marks.languages.forEach { style(SpanStyle(color = muted), it.start, it.end) }
            commands.forEach { style(SpanStyle(color = accent, background = accent.copy(alpha = 0.12f)), it.start, it.end) }
        }.toAnnotatedString()
        return TransformedText(styled, seen)
    }
}

/** Between the text as typed and as seen. A place where characters are hidden is after them. */
private class Seen(private val hidden: List<PromptFormat.Span>, private val length: Int) : OffsetMapping {
    override fun originalToTransformed(offset: Int): Int = offset - hidden.sumOf { (minOf(offset, it.end) - it.start).coerceAtLeast(0) }

    override fun transformedToOriginal(offset: Int): Int {
        var at = offset
        for (span in hidden) if (span.start <= at) at += span.end - span.start else break
        return at.coerceAtMost(length)
    }
}

/**
 * The text of a prompt's box: as long as `maxLines`, then it scrolls. `decoration` puts the rest of
 * the box around it. A new line goes on with a quote and Backspace at its start leaves it.
 */
@Composable
fun PromptInput(
    value: TextFieldValue,
    onValueChange: (TextFieldValue) -> Unit,
    modifier: Modifier = Modifier,
    textStyle: TextStyle = LocalTextStyle.current,
    catalog: SkillCatalog = SkillCatalog(),
    minLines: Int = 1,
    maxLines: Int = Int.MAX_VALUE,
    keyboardOptions: KeyboardOptions = KeyboardOptions.Default,
    interactionSource: MutableInteractionSource = remember { MutableInteractionSource() },
    decoration: @Composable (field: @Composable () -> Unit) -> Unit,
) {
    val accent = MaterialTheme.colorScheme.primary
    val ink = MaterialTheme.colorScheme.onSurface
    val muted = CedarColors.secondaryText
    val tint = ink.copy(alpha = 0.09f)
    val look = remember(catalog, accent, tint, muted) { PromptLook(catalog, accent, tint, muted) }
    val marks = remember(value.text) { PromptFormat.marks(value.text) }
    var layout by remember { mutableStateOf<TextLayoutResult?>(null) }
    val scroll = rememberScrollState()
    // The box scrolls here and not by the field's own maxLines, so what is drawn behind the text goes with it.
    val tallest = if (maxLines == Int.MAX_VALUE) null else with(LocalDensity.current) { textStyle.lineHeight.toDp() * maxLines }
    BasicTextField(
        value = value,
        onValueChange = { new ->
            val edited = if (value.selection.collapsed && new.selection.collapsed) PromptFormat.edited(value.text, value.selection.end, new.text, new.selection.end) else null
            onValueChange(edited?.let { (text, caret) -> TextFieldValue(text, TextRange(caret)) } ?: new)
        },
        modifier = modifier,
        textStyle = textStyle.copy(color = ink),
        keyboardOptions = keyboardOptions,
        minLines = minLines,
        visualTransformation = look,
        onTextLayout = { layout = it },
        interactionSource = interactionSource,
        cursorBrush = SolidColor(accent),
        decorationBox = { field ->
            decoration {
                Box((if (tallest != null) Modifier.heightIn(max = tallest) else Modifier).verticalScroll(scroll)) {
                    Box(Modifier.fillMaxWidth().drawBehind { layout?.let { drawPrompt(value.text, marks, it, tint, ink.copy(alpha = 0.4f)) } }) { field() }
                }
            }
        },
    )
}

/** Behind the text, 8dp out to its left: the tint of each code block and the bar of each quote. */
private fun DrawScope.drawPrompt(text: String, marks: PromptFormat.Marks, layout: TextLayoutResult, tint: Color, bar: Color) {
    val seen = Seen(marks.hidden, text.length)
    // A layout of an earlier text: the one of this text draws again.
    if (layout.layoutInput.text.length != seen.originalToTransformed(text.length)) return
    fun line(offset: Int) = layout.getLineForOffset(seen.originalToTransformed(offset))
    val out = 8.dp.toPx()
    for (block in marks.blocks) {
        // The empty lines left by the fences are half as high, as room above and below the code.
        val first = line(block.start)
        val last = line(block.fence ?: block.end)
        val half = (layout.getLineBottom(first) - layout.getLineTop(first)) / 2
        val unnamed = block.language.start == block.language.end && block.from <= text.length && text.getOrNull(block.from - 1) == '\n'
        val top = layout.getLineTop(first) + if (unnamed) half else 0f
        val bottom = layout.getLineBottom(last) - if (block.fence != null) half else 0f
        drawRoundRect(tint, Offset(-out, top), Size(size.width + 2 * out, bottom - top), CornerRadius(3.dp.toPx()))
    }
    for (quote in marks.quotes) {
        val end = if (text[quote.end - 1] == '\n') quote.end - 1 else quote.end
        val top = layout.getLineTop(line(quote.start))
        drawRect(bar, Offset(-out, top), Size(3.dp.toPx(), layout.getLineBottom(line(end)) - top))
    }
}

/** An outlined field for a prompt, with a label or a placeholder. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun PromptField(
    value: String,
    onValueChange: (String) -> Unit,
    modifier: Modifier = Modifier,
    label: String? = null,
    placeholder: String? = null,
    minLines: Int = 1,
    maxLines: Int = Int.MAX_VALUE,
    keyboardOptions: KeyboardOptions = KeyboardOptions.Default,
) {
    var field by remember { mutableStateOf(TextFieldValue(value)) }
    // Text set from elsewhere takes the caret to its end.
    val shown = if (field.text == value) field else TextFieldValue(value, TextRange(value.length))
    val interactions = remember { MutableInteractionSource() }
    PromptInput(
        value = shown,
        onValueChange = {
            field = it
            if (it.text != value) onValueChange(it.text)
        },
        modifier = modifier,
        textStyle = MaterialTheme.typography.bodyLarge,
        minLines = minLines,
        maxLines = maxLines,
        keyboardOptions = keyboardOptions,
        interactionSource = interactions,
    ) { text ->
        OutlinedTextFieldDefaults.DecorationBox(
            value = value,
            innerTextField = text,
            enabled = true,
            singleLine = false,
            visualTransformation = VisualTransformation.None,
            interactionSource = interactions,
            label = label?.let { { Text(it) } },
            placeholder = placeholder?.let { { Text(it) } },
        )
    }
}

/** A sent message's text, its code and quotes set as such; the rest of Markdown stays as typed. */
@Composable
fun PromptText(text: String, color: Color) {
    val parts = remember(text) { PromptFormat.parts(text) }
    val background = MaterialTheme.colorScheme.surfaceContainerHighest
    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
        for (part in parts) {
            when (part.kind) {
                PromptFormat.Kind.TEXT -> SelectionContainer { Text(withCode(part.text, background), color = color) }
                PromptFormat.Kind.CODE -> CodeBox(part.language.ifEmpty { null }, part.text)
                PromptFormat.Kind.QUOTE -> Row(Modifier.height(IntrinsicSize.Min)) {
                    Spacer(Modifier.width(3.dp).fillMaxHeight().background(color.copy(alpha = 0.4f)))
                    Spacer(Modifier.width(12.dp))
                    SelectionContainer { Text(withCode(part.text, background), color = color.copy(alpha = 0.8f)) }
                }
            }
        }
    }
}

private fun withCode(text: String, background: Color): AnnotatedString = buildAnnotatedString {
    var at = 0
    for (code in PromptFormat.inlineCode(text)) {
        append(text.substring(at, code.start))
        withStyle(SpanStyle(fontFamily = FontFamily.Monospace, background = background)) { append(text.substring(code.start + code.ticks, code.end - code.ticks)) }
        at = code.end
    }
    append(text.substring(at))
}
