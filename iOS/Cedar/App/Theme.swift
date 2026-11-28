import SwiftUI
import UIKit

/// cedar's look, "Cobalt & Resin": a cool paper page with white cards (light) or a blue-black one
/// with raised sheets (dark). Cobalt blue is what a person can act on (links, selection, toggles,
/// the filled button, their own bubble); resin orange is Cedar working or waiting on them; the
/// rest is neutral. Red is for what failed, never for attention. The same tokens as the web's.
enum Theme {
    /// Paper: the screen behind everything.
    static let canvas = dynamic(light: 0xF5F6FB, dark: 0x0B0D1A)
    /// Desk: one step deeper than the canvas.
    static let desk = dynamic(light: 0xECEEF7, dark: 0x070812)
    /// Sheet: cards, bubbles, bars and the composer's field.
    static let surface = dynamic(light: 0xFFFFFF, dark: 0x14172A)
    /// Wash, a step up from `surface`: code, chips, the sidebar switch.
    static let raised = dynamic(light: 0xEEF0F9, dark: 0x1B1F36)
    /// Primary text, secondary text, and labels (the lightest text there is).
    static let ink = dynamic(light: 0x0D1020, dark: 0xEEF0FA)
    static let ink2 = dynamic(light: 0x3A4058, dark: 0xC9CEE6)
    static let muted = dynamic(light: 0x5C6380, dark: 0xA3A9C7)
    /// Hairlines around cards and between rows, and a softer one.
    static let line = dynamic(light: 0xDDE0EE, dark: 0x262A45)
    static let lineSoft = dynamic(light: 0xE9EBF5, dark: 0x1F2340)
    /// The accent, cobalt: what a person can act on. The asset catalog's accent color, read
    /// directly so a `.tint` doesn't change it.
    static let accent = Color("AccentColor")
    /// Text on an accent fill: white on the cobalt, dark ink on the pale cobalt of dark mode.
    static let onAccent = dynamic(light: 0xFFFFFF, dark: 0x0B0D1A)
    /// A container tinted with the accent, and its hairline.
    static let accentWash = dynamic(light: 0xE6EAFF, dark: 0x1C2250)
    static let accentLine = dynamic(light: 0xC3CCFF, dark: 0x343C7A)
    /// The signal, resin orange, as text and tints: what needs the user (answers, approvals),
    /// what is running, and unread. Never red, which is for what failed.
    static let attention = dynamic(light: 0xB84A00, dark: 0xFF8A3D)
    /// The signal as a fill, with `onAttention` (dark ink, never white) on it.
    static let attentionFill = dynamic(light: 0xFF7A1A, dark: 0xFF8A3D)
    static let onAttention = dynamic(light: 0x0D1020, dark: 0x0B0D1A)
    /// A pale ground in the signal's hue, and its hairline.
    static let attentionWash = dynamic(light: 0xFFF0E3, dark: 0x3A2210)
    static let attentionLine = dynamic(light: 0xFFD2AD, dark: 0x6B3D17)
    /// Done, success.
    static let ok = dynamic(light: 0x0B7A5C, dark: 0x4FD1A5)
    static let okWash = dynamic(light: 0xE0F4EC, dark: 0x0F2E26)
    /// What failed, and what destroys. Never for attention.
    static let error = dynamic(light: 0xC4264B, dark: 0xFF8FA6)
    static let errorWash = dynamic(light: 0xFCE8ED, dark: 0x3A1622)
    static let errorLine = dynamic(light: 0xF3C2CE, dark: 0x6B2A3C)
    /// A primary action's fill and the text on it: the accent, with `onAccent`, in both modes.
    static let primaryFill = dynamic(light: 0x2F4BFF, dark: 0x93A0FF)
    static let primaryInk = dynamic(light: 0xFFFFFF, dark: 0x0B0D1A)
    /// The mark drawn on a page: cobalt bars (ink-white in the dark) and the resin dash.
    static let markInk = dynamic(light: 0x2F4BFF, dark: 0xEEF0FA)
    static let markDash = dynamic(light: 0xFF7A1A, dark: 0xFF8A3D)
    /// What a shadow is tinted with (at a low opacity): cobalt on the page, black in the dark.
    static let shadow = dynamic(light: 0x2F4BFF, dark: 0x000000)

    static let cardRadius: CGFloat = 16

    private static func dynamic(light: UInt32, dark: UInt32) -> Color {
        Color(UIColor { traits in
            UIColor(rgb: traits.userInterfaceStyle == .dark ? dark : light)
        })
    }
}

private extension UIColor {
    convenience init(rgb: UInt32) {
        self.init(red: CGFloat((rgb >> 16) & 0xFF) / 255,
                  green: CGFloat((rgb >> 8) & 0xFF) / 255,
                  blue: CGFloat(rgb & 0xFF) / 255,
                  alpha: 1)
    }
}

extension View {
    /// A card: surface fill, a hairline and a soft shadow.
    func surfaceCard(radius: CGFloat = Theme.cardRadius, fill: Color = Theme.surface, stroke: Color = Theme.line) -> some View {
        background(fill, in: RoundedRectangle(cornerRadius: radius, style: .continuous))
            .overlay(RoundedRectangle(cornerRadius: radius, style: .continuous).strokeBorder(stroke, lineWidth: 1))
            .shadow(color: Theme.shadow.opacity(0.05), radius: 8, y: 2)
    }
}

/// cedar's mark: a "c" of four bars with the resin dash, drawn from docs/assets/cedar-mark.svg.
struct CedarMark: View {
    var size: CGFloat = 28

    var body: some View {
        let s = size / 48
        ZStack(alignment: .topLeading) {
            bar(x: 6, y: 6, width: 36, Theme.markInk, s)
            bar(x: 6, y: 16, width: 12, Theme.markInk, s)
            bar(x: 6, y: 26, width: 12, Theme.markInk, s)
            bar(x: 6, y: 36, width: 36, Theme.markInk, s)
            bar(x: 33, y: 21, width: 9, Theme.markDash, s)
        }
        .frame(width: size, height: size, alignment: .topLeading)
        .accessibilityHidden(true)
    }

    private func bar(x: CGFloat, y: CGFloat, width: CGFloat, _ color: Color, _ s: CGFloat) -> some View {
        RoundedRectangle(cornerRadius: 2 * s, style: .continuous)
            .fill(color)
            .frame(width: width * s, height: 6 * s)
            .offset(x: x * s, y: y * s)
    }
}

/// The mark and the name, as the navigation bar shows them.
struct CedarWordmark: View {
    var size: CGFloat = 22

    var body: some View {
        HStack(spacing: size * 0.3) {
            CedarMark(size: size * 1.15)
            Text(verbatim: "cedar")
                .font(.system(size: size, weight: .semibold))
                .kerning(-0.4)
                .foregroundStyle(Theme.markInk)
        }
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(Text(verbatim: "cedar"))
        .accessibilityAddTraits(.isHeader)
    }
}

/// The mark on a soft tile, for welcomes and empty screens.
struct CedarBadge: View {
    var size: CGFloat = 72

    var body: some View {
        CedarMark(size: size * 0.62)
            .frame(width: size, height: size)
            .background(
                RoundedRectangle(cornerRadius: size * 0.28, style: .continuous)
                    .fill(Theme.surface)
                    .shadow(color: Theme.shadow.opacity(0.08), radius: 14, y: 6)
            )
            .overlay(RoundedRectangle(cornerRadius: size * 0.28, style: .continuous).strokeBorder(Theme.line))
    }
}

extension View {
    /// The app's filled button: the system's `.borderedProminent` in the primary colours, the
    /// accent with `onAccent` text. On its own the system style draws its label white, which
    /// can't be read on the pale cobalt the accent is in dark mode.
    func primaryButton() -> some View {
        buttonStyle(.borderedProminent)
            .tint(Theme.primaryFill)
            .foregroundStyle(Theme.primaryInk)
    }
}

/// A primary action, full width: the accent fill with `onAccent` text, in both modes.
struct ProminentButtonStyle: ButtonStyle {
    @Environment(\.isEnabled) private var isEnabled

    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .font(.headline)
            .foregroundStyle(Theme.primaryInk)
            .frame(maxWidth: .infinity)
            .padding(.vertical, 15)
            .background(Theme.primaryFill, in: RoundedRectangle(cornerRadius: 14, style: .continuous))
            .opacity(isEnabled ? (configuration.isPressed ? 0.85 : 1) : 0.4)
            .scaleEffect(configuration.isPressed ? 0.98 : 1)
            .animation(.snappy(duration: 0.15), value: configuration.isPressed)
    }
}
