package dev.cedar.cedar.ui

import androidx.compose.animation.animateColorAsState
import androidx.compose.animation.core.animateDpAsState
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.RowScope
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.FilterChip
import androidx.compose.material3.FilterChipDefaults
import androidx.compose.material3.Icon
import androidx.compose.material3.LocalContentColor
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Shapes
import androidx.compose.material3.Text
import androidx.compose.material3.Typography
import androidx.compose.material3.darkColorScheme
import androidx.compose.material3.lightColorScheme
import androidx.compose.material3.minimumInteractiveComponentSize
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.ReadOnlyComposable
import androidx.compose.runtime.getValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.luminance
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.Font
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.TextUnit
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.em
import androidx.compose.ui.unit.sp
import dev.cedar.cedar.R

// Cedar's colours, as the web and iOS/Cedar/App/Theme.swift: ink on paper. White or stone grounds
// (light), ink ones (dark), flat fills with small corners and no outlines, and orange for the one
// thing that matters now: Cedar working or waiting on the person. Red is for what failed or
// destroys, never for attention.
private val Ink = Color(0xFF0F1413)
private val Paper = Color(0xFFF7F6F3)
private val Orange = Color(0xFFFF7A1A)
private val OrangeSoft = Color(0xFFFFB67F)
/** Orange is too light to read as small text on white: as text it is its darkest step. */
private val OrangeText = Color(0xFF4A1D06)
private val Stone = Color(0xFFDFE0DC)
private val InkSoft = Color(0xFF232A28)
private val InkLine = Color(0xFF2B3230)
private val InkRaised = Color(0xFF4B5350)
private val Muted = Color(0xFF5B615F)
/** The edge of a field, and a switch that is off: 3:1 on every ground, in the light and the dark. */
private val Edge = Color(0xFF868C89)
private val EdgeDark = Color(0xFF7B8380)
private val MutedDark = Color(0xFFA5ABA8)
private val ErrorRed = Color(0xFFC4264B)
private val ErrorRedDark = Color(0xFFFF8FA6)

private val Light = lightColorScheme(
    // Links, selection, focus, and the filled button with white text: ink.
    primary = Ink,
    onPrimary = Color.White,
    primaryContainer = Paper,
    onPrimaryContainer = Ink,
    inversePrimary = Paper,
    // What needs the person, and what is running: the signal as text, on its pale ground.
    secondary = OrangeText,
    onSecondary = Color.White,
    secondaryContainer = Color(0xFFFFE9D8),
    onSecondaryContainer = OrangeText,
    // Done, success: ink, as a finished bar is.
    tertiary = Ink,
    onTertiary = Color.White,
    tertiaryContainer = Paper,
    onTertiaryContainer = Ink,
    // What failed, and what destroys.
    error = ErrorRed,
    onError = Color.White,
    errorContainer = Color(0xFFFCE8ED),
    onErrorContainer = ErrorRed,
    background = Color.White,
    onBackground = Ink,
    surface = Color.White,
    onSurface = Ink,
    surfaceVariant = Paper,
    onSurfaceVariant = Muted,
    surfaceTint = Color.White,
    inverseSurface = Ink,
    inverseOnSurface = Paper,
    // Sheets and menus are white, as the page; cards, bubbles and dialogs are soft on it.
    surfaceContainerLowest = Color.White,
    surfaceContainerLow = Color.White,
    surfaceContainer = Paper,
    surfaceContainerHigh = Paper,
    // Code, chips and tracks that sit on a card: a step up from it.
    surfaceContainerHighest = Stone,
    outline = Edge,
    outlineVariant = Stone,
)

private val Dark = darkColorScheme(
    primary = Paper,
    onPrimary = Ink,
    primaryContainer = InkSoft,
    onPrimaryContainer = Paper,
    inversePrimary = Ink,
    secondary = OrangeSoft,
    onSecondary = Ink,
    secondaryContainer = OrangeText,
    onSecondaryContainer = OrangeSoft,
    tertiary = Paper,
    onTertiary = Ink,
    tertiaryContainer = InkSoft,
    onTertiaryContainer = Paper,
    error = ErrorRedDark,
    onError = Ink,
    errorContainer = Color(0xFF3A1622),
    onErrorContainer = ErrorRedDark,
    background = Ink,
    onBackground = Paper,
    surface = Ink,
    onSurface = Paper,
    surfaceVariant = InkSoft,
    onSurfaceVariant = MutedDark,
    surfaceTint = Ink,
    inverseSurface = Paper,
    inverseOnSurface = Ink,
    surfaceContainerLowest = Ink,
    surfaceContainerLow = Ink,
    surfaceContainer = InkSoft,
    surfaceContainerHigh = InkSoft,
    surfaceContainerHighest = InkRaised,
    outline = EdgeDark,
    outlineVariant = InkLine,
)

/** Cedar's face, everywhere but code: Instrument Sans (SIL OFL 1.1, see NOTICE). */
val InstrumentSans = FontFamily(
    Font(R.font.instrument_sans_regular, FontWeight.Normal),
    Font(R.font.instrument_sans_medium, FontWeight.Medium),
    Font(R.font.instrument_sans_semibold, FontWeight.SemiBold),
    Font(R.font.instrument_sans_bold, FontWeight.Bold),
    Font(R.font.instrument_sans_italic, FontWeight.Normal, FontStyle.Italic),
    Font(R.font.instrument_sans_bold_italic, FontWeight.Bold, FontStyle.Italic),
)

/** Material's type scale in Cedar's face: titles a little tighter, the rest without tracking. */
private val CedarTypography = Typography().run {
    fun TextStyle.text() = copy(fontFamily = InstrumentSans, letterSpacing = 0.sp)
    fun TextStyle.title() = copy(fontFamily = InstrumentSans, fontWeight = FontWeight.SemiBold, letterSpacing = (-0.02).em)
    copy(
        displayLarge = displayLarge.title(), displayMedium = displayMedium.title(), displaySmall = displaySmall.title(),
        headlineLarge = headlineLarge.title(), headlineMedium = headlineMedium.title(), headlineSmall = headlineSmall.title(),
        titleLarge = titleLarge.title(), titleMedium = titleMedium.text(), titleSmall = titleSmall.text(),
        bodyLarge = bodyLarge.text(), bodyMedium = bodyMedium.text(), bodySmall = bodySmall.text(),
        labelLarge = labelLarge.text(), labelMedium = labelMedium.text(), labelSmall = labelSmall.text(),
    )
}

/** The corner of buttons, cards and fields, and of what sits inside one (chips, tags, switches). */
val CardRadius = 4.dp
val ChipRadius = 3.dp

private val CedarShapes = Shapes(
    extraSmall = RoundedCornerShape(CardRadius),
    small = RoundedCornerShape(ChipRadius),
    medium = RoundedCornerShape(CardRadius),
    large = RoundedCornerShape(6.dp),
    extraLarge = RoundedCornerShape(6.dp),
)

/** Light and dark, following the system, in Cedar's colours, type and corners. */
@Composable
fun CedarTheme(content: @Composable () -> Unit) {
    MaterialTheme(
        colorScheme = if (isSystemInDarkTheme()) Dark else Light,
        shapes = CedarShapes,
        typography = CedarTypography,
        content = content,
    )
}

/** The page's text colour, for the Today screens, which draw on the page without a Surface around them. */
@Composable
fun TodayTheme(content: @Composable () -> Unit) {
    CompositionLocalProvider(LocalContentColor provides MaterialTheme.colorScheme.onSurface, content = content)
}

/** What a bar on the day says: over, going now, still ahead, or failed. */
enum class BarState { DONE, NOW, AHEAD, FAILED }

/** One bar of the mark, as the day draws its entries: ink when done, long and orange now, grey ahead. */
@Composable
fun CedarBar(state: BarState, modifier: Modifier = Modifier) {
    val color = when (state) {
        BarState.DONE -> MaterialTheme.colorScheme.primary
        BarState.NOW -> CedarColors.attentionFill
        BarState.AHEAD -> MaterialTheme.colorScheme.surfaceContainerHighest
        BarState.FAILED -> CedarColors.error
    }
    Box(
        modifier
            .size(width = if (state == BarState.NOW) 38.dp else 20.dp, height = 12.dp)
            .clip(RoundedCornerShape(2.dp))
            .background(color),
    )
}

/** Whether the colours in force are the dark ones (the dark theme). */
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
    val star = Orange

    val secondaryText: Color
        @Composable @ReadOnlyComposable get() = MaterialTheme.colorScheme.onSurfaceVariant

    /** What needs the user (answers, approvals, held calls), what is running, and unread counts: the orange, as text or a tint. */
    val signal: Color
        @Composable @ReadOnlyComposable get() = MaterialTheme.colorScheme.secondary

    /** The signal as a fill (a badge, a bar), and the ink that goes on it. */
    val attentionFill: Color
        @Composable @ReadOnlyComposable get() = Orange
    val onAttentionFill: Color
        @Composable @ReadOnlyComposable get() = Ink

    /** The fill of a view's main action, and its text: the accent, with the on-accent text. */
    val actionFill: Color
        @Composable @ReadOnlyComposable get() = MaterialTheme.colorScheme.primary
    val onActionFill: Color
        @Composable @ReadOnlyComposable get() = MaterialTheme.colorScheme.onPrimary

    /** What the person wrote, in the chat: a soft fill, with the page's text. */
    val bubble: Color
        @Composable @ReadOnlyComposable get() = MaterialTheme.colorScheme.surfaceContainer
    val onBubble: Color
        @Composable @ReadOnlyComposable get() = MaterialTheme.colorScheme.onSurface

    /** The mark's bars, drawn on a page: ink on a light ground, paper on a dark one. */
    val markInk: Color
        @Composable @ReadOnlyComposable get() = if (onDarkGround) Paper else Ink

    /** The mark's short bar: orange on any ground. */
    val markDash: Color
        @Composable @ReadOnlyComposable get() = Orange
}

/** The frame tool calls and cards sit in, as the iOS app's `cardStyle()`. */
@Composable
fun Modifier.cardFrame(): Modifier = this
    .fillMaxWidth()
    .surfaceCard()
    .padding(14.dp)

/** A card: a flat soft fill, and an outline only where one is asked for. */
@Composable
fun Modifier.surfaceCard(
    fill: Color = MaterialTheme.colorScheme.surfaceContainer,
    stroke: Color = Color.Transparent,
): Modifier {
    val shape = RoundedCornerShape(CardRadius)
    return this
        .clip(shape)
        .background(fill)
        .border(1.dp, stroke, shape)
}

/** Cedar's mark: a "c" of four bars with the orange one, drawn from docs/assets/cedar-mark.svg. */
@Composable
fun CedarMark(size: Dp = 28.dp) {
    val ink = CedarColors.markInk
    val dash = CedarColors.markDash
    Canvas(Modifier.size(size)) {
        // The mark is 100 by 102.5 units, centred in the square.
        val s = this.size.height / 102.5f
        val left = (this.size.width - 100 * s) / 2
        fun bar(x: Float, y: Float, width: Float, color: Color) = drawRoundRect(
            color, topLeft = Offset(left + x * s, y * s), size = Size(width * s, 20 * s), cornerRadius = CornerRadius(2.5f * s),
        )
        bar(0f, 0f, 100f, ink)
        bar(0f, 27.5f, 35f, ink)
        bar(0f, 55f, 35f, ink)
        bar(0f, 82.5f, 100f, ink)
        bar(70f, 41.25f, 30f, dash)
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
        CedarMark(with(LocalDensity.current) { (size * 0.95f).toDp() })
        Spacer(Modifier.width(with(LocalDensity.current) { (size * 0.3f).toDp() }))
        Text(
            brand,
            fontSize = size,
            fontWeight = FontWeight.Medium,
            letterSpacing = (-0.03).em,
            color = CedarColors.markInk,
        )
    }
}

/** The mark on a soft tile, for welcomes and empty screens. */
@Composable
fun CedarBadge(size: Dp = 72.dp) {
    Box(
        Modifier.size(size).surfaceCard(),
        contentAlignment = Alignment.Center,
    ) { CedarMark(size * 0.5f) }
}

/** A row's leading tile: what the row is, or a spinner while its agent runs. */
@Composable
fun RowIcon(icon: ImageVector, tint: Color = MaterialTheme.colorScheme.primary, running: Boolean = false) {
    Box(
        Modifier.size(42.dp).clip(RoundedCornerShape(CardRadius)).background(tint.copy(alpha = 0.08f)),
        contentAlignment = Alignment.Center,
    ) {
        if (running) {
            CircularProgressIndicator(Modifier.size(18.dp), color = tint, strokeWidth = 2.dp)
        } else {
            Icon(icon, null, Modifier.size(20.dp), tint = tint)
        }
    }
}

/** A view's main action: the accent fill with the on-accent text, tall, as the iOS app's `ProminentButtonStyle`. */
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
        shape = RoundedCornerShape(CardRadius),
        colors = ButtonDefaults.buttonColors(containerColor = CedarColors.actionFill, contentColor = CedarColors.onActionFill),
        content = content,
    )
}

/** A primary button: ink with paper text, or orange with ink text for what needs the person. */
@Composable
fun CedarButton(
    onClick: () -> Unit,
    modifier: Modifier = Modifier,
    enabled: Boolean = true,
    signal: Boolean = false,
    content: @Composable RowScope.() -> Unit,
) {
    Button(
        onClick = onClick,
        modifier = modifier,
        enabled = enabled,
        shape = RoundedCornerShape(CardRadius),
        colors = ButtonDefaults.buttonColors(
            containerColor = if (signal) CedarColors.attentionFill else CedarColors.actionFill,
            contentColor = if (signal) CedarColors.onAttentionFill else CedarColors.onActionFill,
        ),
        contentPadding = PaddingValues(horizontal = 18.dp, vertical = 8.dp),
        content = content,
    )
}

/** The button beside it: a quiet fill, no outline. */
@Composable
fun QuietButton(
    onClick: () -> Unit,
    modifier: Modifier = Modifier,
    enabled: Boolean = true,
    content: @Composable RowScope.() -> Unit,
) {
    Button(
        onClick = onClick,
        modifier = modifier,
        enabled = enabled,
        shape = RoundedCornerShape(CardRadius),
        colors = ButtonDefaults.buttonColors(
            containerColor = MaterialTheme.colorScheme.surfaceContainerHighest,
            contentColor = MaterialTheme.colorScheme.onSurface,
        ),
        contentPadding = PaddingValues(horizontal = 18.dp, vertical = 8.dp),
        content = content,
    )
}

/** A switch: a square knob on a flat track, orange when on. */
@Composable
fun CedarSwitch(checked: Boolean, onCheckedChange: (Boolean) -> Unit, modifier: Modifier = Modifier, enabled: Boolean = true) {
    val track by animateColorAsState(
        if (checked) CedarColors.attentionFill else MaterialTheme.colorScheme.outline,
        label = "track",
    )
    val x by animateDpAsState(if (checked) 25.dp else 3.dp, label = "knob")
    Box(
        modifier
            .minimumInteractiveComponentSize()
            .toggleable(value = checked, enabled = enabled, role = Role.Switch, onValueChange = onCheckedChange)
            .alpha(if (enabled) 1f else 0.4f)
            .size(width = 44.dp, height = 22.dp)
            .clip(RoundedCornerShape(ChipRadius))
            .background(track),
        contentAlignment = Alignment.CenterStart,
    ) {
        Box(
            Modifier
                .offset(x = x)
                .size(16.dp)
                .clip(RoundedCornerShape(2.dp))
                .background(if (checked) CedarColors.onAttentionFill else Color.White),
        )
    }
}

/**
 * A choice among a few: flat, and ink when chosen. `quiet` keeps a chosen one soft, for a chip
 * whose icon carries a colour of its own.
 */
@Composable
fun ChoiceChip(
    selected: Boolean,
    onClick: () -> Unit,
    label: @Composable () -> Unit,
    leadingIcon: (@Composable () -> Unit)? = null,
    quiet: Boolean = false,
) {
    val scheme = MaterialTheme.colorScheme
    FilterChip(
        selected = selected,
        onClick = onClick,
        label = label,
        leadingIcon = leadingIcon,
        shape = RoundedCornerShape(ChipRadius),
        border = null,
        colors = FilterChipDefaults.filterChipColors(
            containerColor = if (quiet) Color.Transparent else scheme.surfaceContainer,
            labelColor = scheme.onSurfaceVariant,
            selectedContainerColor = if (quiet) scheme.surfaceContainer else scheme.primary,
            selectedLabelColor = if (quiet) scheme.onSurface else scheme.onPrimary,
        ),
    )
}
