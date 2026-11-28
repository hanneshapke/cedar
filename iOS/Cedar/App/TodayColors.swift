import SwiftUI
import UIKit

/// Today's own colours ("Now in the dark"): a neutral page where Earlier and Ahead sit quietly,
/// and the Now section as one blue-black block with the pale cobalt, the way the dark theme looks.
/// What needs the person is the signal orange (`Theme.attention` elsewhere in the app), never red.
/// In dark mode the app's dark surfaces stay, with the same accent and signal.
enum TodayColors {
    // MARK: On the page (light), or the app's dark surfaces

    /// The ground behind an outcome.
    static let page = Theme.canvas
    /// What needs the person, as text on `needSoft`.
    static let needText = dynamic(light: 0xB84A00, dark: 0xFF8A3D)
    static let needSoft = dynamic(light: 0xFFF0E3, dark: 0x3A2210)
    /// A primary action on the page: the accent fill with the on-accent text, in both modes.
    static let primaryFill = dynamic(light: 0x2F4BFF, dark: 0x93A0FF)
    static let primaryInk = dynamic(light: 0xFFFFFF, dark: 0x0B0D1A)

    // MARK: In the Now block, which is dark in both modes

    /// The Now label, its line and the primary action: the dark theme's accent, and the ink on it.
    static let accent = fixed(0x93A0FF)
    static let onAccent = fixed(0x0B0D1A)
    /// What needs the person, and what is running: a card's border, a button's fill, a chip's
    /// text. The dark theme's signal, the ink that goes on it as a fill, and its pale ground.
    static let signal = fixed(0xFF8A3D)
    static let onSignal = fixed(0x0B0D1A)
    static let signalSoft = fixed(0x3A2210)

    /// The block's own surfaces. In light mode it is the blue-black block; in dark mode the Now
    /// rows sit on the app's dark surfaces, with no block of their own.
    struct Now {
        let block: Color
        let card: Color
        let line: Color
    }

    static func now(_ scheme: ColorScheme) -> Now {
        scheme == .dark
            ? Now(block: fixed(0x0B0D1A), card: fixed(0x14172A), line: fixed(0x262A45))
            : Now(block: fixed(0x0B0D1A), card: fixed(0x14172A), line: fixed(0x262A45))
    }

    /// How round the block's outer corners are.
    static let blockRadius: CGFloat = 24

    private static func fixed(_ rgb: UInt32) -> Color {
        Color(uiColor(rgb))
    }

    private static func dynamic(light: UInt32, dark: UInt32) -> Color {
        Color(UIColor { traits in
            uiColor(traits.userInterfaceStyle == .dark ? dark : light)
        })
    }

    private static func uiColor(_ rgb: UInt32) -> UIColor {
        UIColor(red: CGFloat((rgb >> 16) & 0xFF) / 255,
                green: CGFloat((rgb >> 8) & 0xFF) / 255,
                blue: CGFloat(rgb & 0xFF) / 255,
                alpha: 1)
    }
}

/// Where a row sits in the Now block: its first row has the block's top corners, its last the
/// bottom ones.
enum TodayNowEdge {
    case top, middle, bottom
}

extension View {
    /// A row of the Now block: the block's fill behind it (rounded at the block's ends), no
    /// separators, and the dark scheme for what it holds, so text and the shared cards (a held
    /// call's) read on it. The fill is given outside that scheme: it is the palette's own.
    func todayNowRow(_ edge: TodayNowEdge, palette: TodayColors.Now) -> some View {
        let top: CGFloat = edge == .top ? TodayColors.blockRadius : 0
        let bottom: CGFloat = edge == .bottom ? TodayColors.blockRadius : 0
        return tint(TodayColors.accent)
            .environment(\.colorScheme, .dark)
            .listRowSeparator(.hidden)
            .listRowBackground(
                UnevenRoundedRectangle(topLeadingRadius: top, bottomLeadingRadius: bottom,
                                       bottomTrailingRadius: bottom, topTrailingRadius: top, style: .continuous)
                    .fill(palette.block)
                    .padding(.horizontal, 8)
                    .background(Theme.canvas)
            )
    }
}

/// Today's primary action, full width: the dark theme's accent with dark ink in the Now block
/// (`onDark`), and the page's accent fill with its on-accent text elsewhere.
struct TodayPrimaryButtonStyle: ButtonStyle {
    var onDark = false
    @Environment(\.isEnabled) private var isEnabled

    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .font(.headline)
            .foregroundStyle(onDark ? TodayColors.onAccent : TodayColors.primaryInk)
            .frame(maxWidth: .infinity)
            .padding(.vertical, 15)
            .background(onDark ? TodayColors.accent : TodayColors.primaryFill,
                        in: RoundedRectangle(cornerRadius: 14, style: .continuous))
            .opacity(isEnabled ? (configuration.isPressed ? 0.85 : 1) : 0.4)
            .scaleEffect(configuration.isPressed ? 0.98 : 1)
            .animation(.snappy(duration: 0.15), value: configuration.isPressed)
    }
}
