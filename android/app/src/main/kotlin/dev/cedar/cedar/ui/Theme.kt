package dev.cedar.cedar.ui

import androidx.compose.foundation.Canvas
import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.material3.LocalContentColor
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.graphics.PathEffect
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.RowScope
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.ui.Alignment
import androidx.compose.ui.draw.shadow
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.TextUnit
import androidx.compose.ui.unit.sp
import dev.cedar.cedar.R
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.darkColorScheme
import androidx.compose.material3.lightColorScheme
import androidx.compose.runtime.Composable
import androidx.compose.runtime.ReadOnlyComposable
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.luminance
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.ui.unit.dp

// Cedar's colours, "Cobalt & Resin", as the web and iOS/Cedar/App/Theme.swift: a cool paper page
// with white cards (light) or a blue-black one with raised sheets (dark). Cobalt blue is what a
// person can act on (links, selection, toggles, focus, the filled button, their own bubble);
// resin orange is Cedar working or waiting on the person (running, approvals, unread); everything
// else is neutral. Red is for what failed or destroys, never for attention.
private val Cobalt = Color(0xFF2F4BFF)
private val CobaltDark = Color(0xFF93A0FF)
/** The signal as a fill (dark ink goes on it, never white), and as text on a light ground. */
private val Resin = Color(0xFFFF7A1A)
private val ResinDark = Color(0xFFFF8A3D)
private val ResinText = Color(0xFFB84A00)
private val Ink = Color(0xFF0D1020)
private val InkDark = Color(0xFFEEF0FA)
private val Paper = Color(0xFFF5F6FB)
private val PaperDark = Color(0xFF0B0D1A)
private val Ok = Color(0xFF0B7A5C)
private val OkDark = Color(0xFF4FD1A5)
private val ErrorRed = Color(0xFFC4264B)
private val ErrorRedDark = Color(0xFFFF8FA6)

private val Light = lightColorScheme(
    // Links, selection, focus, toggles, and the filled button with white text.
    primary = Cobalt,
    onPrimary = Color.White,
    primaryContainer = Color(0xFFE6EAFF),
    onPrimaryContainer = Ink,
    inversePrimary = CobaltDark,
    // What needs the person, and what is running: the signal as text, on its pale ground.
    secondary = ResinText,
    onSecondary = Color.White,
    secondaryContainer = Color(0xFFFFF0E3),
    onSecondaryContainer = ResinText,
    // Done, success.
    tertiary = Ok,
    onTertiary = Color.White,
    tertiaryContainer = Color(0xFFE0F4EC),
    onTertiaryContainer = Ok,
    // What failed, and what destroys.
    error = ErrorRed,
    onError = Color.White,
    errorContainer = Color(0xFFFCE8ED),
    onErrorContainer = ErrorRed,
    background = Paper,
    onBackground = Ink,
    surface = Paper,
    onSurface = Ink,
    surfaceVariant = Color(0xFFEEF0F9),
    onSurfaceVariant = Color(0xFF5C6380),
    inverseSurface = PaperDark,
    inverseOnSurface = InkDark,
    // Cards and panels: white on the page. Low is the desk, one step deeper than the page.
    surfaceContainerLowest = Color.White,
    surfaceContainerLow = Color(0xFFECEEF7),
    surfaceContainer = Color.White,
    surfaceContainerHigh = Color(0xFFEEF0F9),
    // Code, chips and the sidebar switch: the wash, a step up from a card.
    surfaceContainerHighest = Color(0xFFEEF0F9),
    outline = Color(0xFFDDE0EE),
    outlineVariant = Color(0xFFDDE0EE),
)

private val Dark = darkColorScheme(
    primary = CobaltDark,
    onPrimary = PaperDark,
    primaryContainer = Color(0xFF1C2250),
    onPrimaryContainer = InkDark,
    inversePrimary = Cobalt,
    secondary = ResinDark,
    onSecondary = PaperDark,
    secondaryContainer = Color(0xFF3A2210),
    onSecondaryContainer = ResinDark,
    tertiary = OkDark,
    onTertiary = PaperDark,
    tertiaryContainer = Color(0xFF0F2E26),
    onTertiaryContainer = OkDark,
    error = ErrorRedDark,
    onError = PaperDark,
    errorContainer = Color(0xFF3A1622),
    onErrorContainer = ErrorRedDark,
    background = PaperDark,
    onBackground = InkDark,
    surface = PaperDark,
    onSurface = InkDark,
    surfaceVariant = Color(0xFF1B1F36),
    onSurfaceVariant = Color(0xFFA3A9C7),
    inverseSurface = Paper,
    inverseOnSurface = Ink,
    // Lowest is the desk, one step deeper than the page; cards and sheets are raised from it.
    surfaceContainerLowest = Color(0xFF070812),
    surfaceContainerLow = Color(0xFF14172A),
    surfaceContainer = Color(0xFF14172A),
    surfaceContainerHigh = Color(0xFF1B1F36),
    surfaceContainerHighest = Color(0xFF1B1F36),
    outline = Color(0xFF262A45),
    outlineVariant = Color(0xFF262A45),
)

/** Light and dark, following the system, in Cedar's colours. */
@Composable
fun CedarTheme(content: @Composable () -> Unit) {
    MaterialTheme(colorScheme = if (isSystemInDarkTheme()) Dark else Light, content = content)
}

// -- Today's own colours -------------------------------------------------------------------------
//
// The Today screens (the river, the ask sheet, an outcome) use the app's colours, with one thing
// of their own in light mode: what is now sits in one blue-black block drawn in the dark theme's
// colours. Everything resolves through MaterialTheme, so the cards the chat shares (a held call,
// a follow-up) take the colours of wherever they are put.

/** The Today screens' colours over the app's, with the text colour that goes with them. */
@Composable
fun TodayTheme(content: @Composable () -> Unit) {
    val scheme = if (isSystemInDarkTheme()) Dark else Light
    MaterialTheme(colorScheme = scheme) {
        CompositionLocalProvider(LocalContentColor provides scheme.onSurface, content = content)
    }
}

/**
 * The block what is now sits in: blue-black in light mode, with everything inside it (the shared
 * cards too) drawn in the dark theme's colours; in dark mode the desk, a step deeper than the page.
 */
@Composable
fun TodayNowBlock(modifier: Modifier = Modifier, content: @Composable ColumnScope.() -> Unit) {
    val dark = isSystemInDarkTheme()
    val scheme = Dark
    MaterialTheme(colorScheme = scheme) {
        CompositionLocalProvider(LocalContentColor provides scheme.onSurface) {
            Column(
                modifier
                    .fillMaxWidth()
                    .clip(RoundedCornerShape(24.dp))
                    .background(if (dark) scheme.surfaceContainerLowest else scheme.background)
                    .padding(vertical = 10.dp),
                content = content,
            )
        }
    }
}

/** A dashed outline, for what hasn't happened yet. */
fun Modifier.dashedOutline(color: Color, radius: Dp = 16.dp): Modifier = drawBehind {
    val stroke = 1.dp.toPx()
    drawRoundRect(
        color,
        topLeft = Offset(stroke / 2, stroke / 2),
        size = Size(size.width - stroke, size.height - stroke),
        cornerRadius = CornerRadius(radius.toPx()),
        style = Stroke(stroke, pathEffect = PathEffect.dashPathEffect(floatArrayOf(4.dp.toPx(), 4.dp.toPx()))),
    )
}

/** Whether the colours in force are the dark ones (the dark theme, or the Now block in light mode). */
private val onDarkGround: Boolean
    @Composable @ReadOnlyComposable get() = MaterialTheme.colorScheme.background.luminance() < 0.5f

/** The colours the cards and turns use beyond Material's roles. */
object CedarColors {
    /** Done, success, a gain. */
    val ok: Color
        @Composable @ReadOnlyComposable get() = MaterialTheme.colorScheme.tertiary

    /** What failed, what destroys, a loss. Never for attention. */
    val error: Color
        @Composable @ReadOnlyComposable get() = MaterialTheme.colorScheme.error

    /** A caution in a card's data (a mixed verdict, a high price): the signal's hue, as text or a tint. */
    val orange: Color
        @Composable @ReadOnlyComposable get() = MaterialTheme.colorScheme.secondary

    /** A star. */
    val yellow = Color(0xFFE8B416)

    val secondaryText: Color
        @Composable @ReadOnlyComposable get() = MaterialTheme.colorScheme.onSurfaceVariant

    /** What needs the user (answers, approvals, held calls), what is running, and unread counts: the resin orange, as text or a tint. */
    val signal: Color
        @Composable @ReadOnlyComposable get() = MaterialTheme.colorScheme.secondary

    /** The signal as a fill (a badge, a dot), and the dark ink that goes on it. */
    val attentionFill: Color
        @Composable @ReadOnlyComposable get() = if (onDarkGround) ResinDark else Resin
    val onAttentionFill: Color
        @Composable @ReadOnlyComposable get() = if (onDarkGround) PaperDark else Ink

    /** The fill of a view's main action, and its text: the accent, with the on-accent text. */
    val actionFill: Color
        @Composable @ReadOnlyComposable get() = MaterialTheme.colorScheme.primary
    val onActionFill: Color
        @Composable @ReadOnlyComposable get() = MaterialTheme.colorScheme.onPrimary

    /** What the person wrote, in the chat: the accent, with the on-accent text. */
    val bubble: Color
        @Composable @ReadOnlyComposable get() = MaterialTheme.colorScheme.primary
    val onBubble: Color
        @Composable @ReadOnlyComposable get() = MaterialTheme.colorScheme.onPrimary

    /** The mark's bars, drawn on a page: cobalt on a light ground, ink-white on a dark one. */
    val markInk: Color
        @Composable @ReadOnlyComposable get() = if (onDarkGround) InkDark else Cobalt

    /** The mark's dash: the resin orange. */
    val markDash: Color
        @Composable @ReadOnlyComposable get() = if (onDarkGround) ResinDark else Resin

    /** What a shadow is tinted with: cobalt on a light ground, black on a dark one. */
    val shadow: Color
        @Composable @ReadOnlyComposable get() = if (onDarkGround) Color.Black else Cobalt
}

/** The frame tool calls and cards sit in, as the iOS app's `cardStyle()`. */
@Composable
fun Modifier.cardFrame(): Modifier = this
    .fillMaxWidth()
    .surfaceCard()
    .padding(14.dp)

/** A card: the card surface, a hairline and a soft shadow, as the iOS app's `surfaceCard()`. */
@Composable
fun Modifier.surfaceCard(
    radius: Dp = 16.dp,
    fill: Color = MaterialTheme.colorScheme.surfaceContainer,
    stroke: Color = MaterialTheme.colorScheme.outlineVariant,
): Modifier {
    val shape = RoundedCornerShape(radius)
    val tint = CedarColors.shadow.copy(alpha = 0.08f)
    return this
        .shadow(2.dp, shape, ambientColor = tint, spotColor = tint)
        .clip(shape)
        .background(fill)
        .border(1.dp, stroke, shape)
}

/** Cedar's mark: a "c" of four bars with the resin dash, drawn from docs/assets/cedar-mark.svg. */
@Composable
fun CedarMark(size: Dp = 28.dp) {
    val ink = CedarColors.markInk
    val dash = CedarColors.markDash
    Canvas(Modifier.size(size)) {
        val s = this.size.width / 48f
        fun bar(x: Float, y: Float, width: Float, color: Color) = drawRoundRect(
            color, topLeft = Offset(x * s, y * s), size = Size(width * s, 6 * s), cornerRadius = CornerRadius(2 * s),
        )
        bar(6f, 6f, 36f, ink)
        bar(6f, 16f, 12f, ink)
        bar(6f, 26f, 12f, ink)
        bar(6f, 36f, 36f, ink)
        bar(33f, 21f, 9f, dash)
    }
}

/** The mark and the name, as the top bar shows them. */
@Composable
fun CedarWordmark(size: TextUnit = 22.sp) {
    val brand = stringResource(R.string.brand)
    Row(
        Modifier.semantics(mergeDescendants = true) { heading() },
        verticalAlignment = Alignment.CenterVertically,
    ) {
        CedarMark(with(LocalDensity.current) { (size * 1.15f).toDp() })
        Spacer(Modifier.width(with(LocalDensity.current) { (size * 0.3f).toDp() }))
        Text(
            brand,
            fontSize = size,
            fontWeight = FontWeight.SemiBold,
            letterSpacing = (-0.4).sp,
            color = CedarColors.markInk,
        )
    }
}

/** The mark on a soft tile, for welcomes and empty screens. */
@Composable
fun CedarBadge(size: Dp = 72.dp) {
    Box(
        Modifier.size(size).surfaceCard(radius = size * 0.28f),
        contentAlignment = Alignment.Center,
    ) { CedarMark(size * 0.62f) }
}

/** A row's leading tile: what the row is, or a spinner while its agent runs. */
@Composable
fun RowIcon(icon: ImageVector, tint: Color = MaterialTheme.colorScheme.primary, running: Boolean = false) {
    Box(
        Modifier.size(42.dp).clip(RoundedCornerShape(12.dp)).background(tint.copy(alpha = 0.13f)),
        contentAlignment = Alignment.Center,
    ) {
        if (running) {
            CircularProgressIndicator(Modifier.size(18.dp), color = tint, strokeWidth = 2.dp)
        } else {
            Icon(icon, null, Modifier.size(20.dp), tint = tint)
        }
    }
}

/** A view's main action: the accent fill with the on-accent text, tall and softly rounded, as the iOS app's `ProminentButtonStyle`. */
@Composable
fun ProminentButton(
    onClick: () -> Unit,
    modifier: Modifier = Modifier,
    enabled: Boolean = true,
    content: @Composable RowScope.() -> Unit,
) {
    Button(
        onClick = onClick,
        modifier = modifier.heightIn(min = 52.dp),
        enabled = enabled,
        shape = RoundedCornerShape(14.dp),
        colors = ButtonDefaults.buttonColors(containerColor = CedarColors.actionFill, contentColor = CedarColors.onActionFill),
        content = content,
    )
}
