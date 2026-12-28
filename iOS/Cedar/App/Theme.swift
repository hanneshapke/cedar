import SwiftUI
import UIKit

/// cedar's look: ink on paper. White or stone grounds (light), ink ones (dark), flat fills with
/// small corners and no outlines, and orange for the one thing that matters now: Cedar working or
/// waiting on the person. Red is for what failed, never for attention. The same tokens as the web's.
enum Theme {
    /// Paper: the screen behind everything.
    static let canvas = dynamic(light: 0xFFFFFF, dark: 0x0F1413)
    /// Desk: the soft ground beside the paper.
    static let desk = dynamic(light: 0xF7F6F3, dark: 0x0F1413)
    /// Soft: cards, bubbles, buttons and the composer's field.
    static let surface = dynamic(light: 0xF7F6F3, dark: 0x232A28)
    /// A step up from `surface`: chips, code and tracks that sit on it.
    static let raised = dynamic(light: 0xDFE0DC, dark: 0x4B5350)
    /// Primary text, secondary text, and labels (the lightest text there is).
    static let ink = dynamic(light: 0x0F1413, dark: 0xF7F6F3)
    static let ink2 = dynamic(light: 0x2B3230, dark: 0xDFE0DC)
    static let muted = dynamic(light: 0x5B615F, dark: 0xA5ABA8)
    /// Hairlines between rows, and the same line where it should recede.
    static let line = dynamic(light: 0xDFE0DC, dark: 0x2B3230)
    static let lineSoft = dynamic(light: 0xDFE0DC, dark: 0x2B3230)
    /// The accent, ink: what a person can act on. The asset catalog's accent color, read
    /// directly so a `.tint` doesn't change it.
    static let accent = Color("AccentColor")
    /// Text on an accent fill.
    static let onAccent = dynamic(light: 0xFFFFFF, dark: 0x0F1413)
    /// A quiet ground for a chosen thing, and its hairline.
    static let accentWash = dynamic(light: 0xF7F6F3, dark: 0x232A28)
    static let accentLine = dynamic(light: 0xA5ABA8, dark: 0x5B615F)
    /// The signal, orange, as text and tints: what needs the user (answers, approvals), what is
    /// running, and unread. Orange itself is too light to read as small text on white, so as text
    /// it is its darkest step. Never red, which is for what failed.
    static let attention = dynamic(light: 0x4A1D06, dark: 0xFFB67F)
    /// The signal as a fill, with `onAttention` (ink, never white) on it.
    static let attentionFill = dynamic(light: 0xFF7A1A, dark: 0xFF7A1A)
    static let onAttention = dynamic(light: 0x0F1413, dark: 0x0F1413)
    /// A pale ground in the signal's hue, and its hairline.
    static let attentionWash = dynamic(light: 0xFFE9D8, dark: 0x4A1D06)
    static let attentionLine = dynamic(light: 0xFFB67F, dark: 0xD9560A)
    /// Done, success: ink, as a finished bar is.
    static let ok = dynamic(light: 0x0F1413, dark: 0xF7F6F3)
    static let okWash = dynamic(light: 0xF7F6F3, dark: 0x232A28)
    /// What failed, and what destroys. Never for attention.
    static let error = dynamic(light: 0xC4264B, dark: 0xFF8FA6)
    static let errorWash = dynamic(light: 0xFCE8ED, dark: 0x3A1622)
    static let errorLine = dynamic(light: 0xF3C2CE, dark: 0x6B2A3C)
    /// A primary action's fill and the text on it: ink, with `onAccent`, in both modes.
    static let primaryFill = dynamic(light: 0x0F1413, dark: 0xF7F6F3)
    static let primaryInk = dynamic(light: 0xFFFFFF, dark: 0x0F1413)
    /// The mark drawn on a page: ink bars (paper in the dark) and the orange one, always orange.
    static let markInk = dynamic(light: 0x0F1413, dark: 0xF7F6F3)
    static let markDash = dynamic(light: 0xFF7A1A, dark: 0xFF7A1A)
    /// A switch that is off: 3:1 on every ground, and under its white knob.
    static let switchOff = dynamic(light: 0x868C89, dark: 0x7B8380)

    /// Buttons, cards and fields. What sits inside one (chips, tags) is a step tighter.
    static let cardRadius: CGFloat = 4
    static let chipRadius: CGFloat = 3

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

extension Font {
    /// Instrument Sans at a system text style's size, growing with the text size setting. The
    /// faces are bundled (Fonts/, Info.plist). `.headline` is semibold on its own.
    static func cedar(_ style: TextStyle, _ weight: Weight = .regular) -> Font {
        let size: CGFloat
        switch style {
        case .largeTitle: size = 34
        case .title: size = 28
        case .title2: size = 22
        case .title3: size = 20
        case .headline, .body: size = 17
        case .callout: size = 16
        case .subheadline: size = 15
        case .footnote: size = 13
        case .caption: size = 12
        case .caption2: size = 11
        default: size = 17
        }
        let weight = style == .headline && weight == .regular ? .semibold : weight
        return .custom(CedarFace.name(weight), size: size, relativeTo: style)
    }

    /// Instrument Sans at a fixed size, for drawings that don't grow with the text size setting.
    static func cedar(size: CGFloat, _ weight: Weight = .regular) -> Font {
        .custom(CedarFace.name(weight), fixedSize: size)
    }
}

/// The bundled faces of Instrument Sans. Semibold is the heaviest the interface uses; Bold and the
/// italics are there for emphasis in an answer's Markdown.
enum CedarFace {
    static func name(_ weight: Font.Weight) -> String {
        switch weight {
        case .semibold, .bold, .heavy, .black: return "InstrumentSans-SemiBold"
        case .medium: return "InstrumentSans-Medium"
        default: return "InstrumentSans-Regular"
        }
    }

    /// The navigation bar and segmented pickers draw their own text, outside SwiftUI's font
    /// environment.
    static func styleBars() {
        let bar = UINavigationBar.appearance()
        if let title = UIFont(name: name(.semibold), size: 17) {
            bar.titleTextAttributes = [.font: UIFontMetrics(forTextStyle: .headline).scaledFont(for: title)]
        }
        if let large = UIFont(name: name(.medium), size: 32) {
            bar.largeTitleTextAttributes = [.font: UIFontMetrics(forTextStyle: .largeTitle).scaledFont(for: large), .kern: -1]
        }
        let segments = UISegmentedControl.appearance()
        segments.selectedSegmentTintColor = UIColor(Theme.ink)
        if let label = UIFont(name: name(.medium), size: 14) {
            segments.setTitleTextAttributes([.font: label, .foregroundColor: UIColor(Theme.ink)], for: .normal)
            segments.setTitleTextAttributes([.font: label, .foregroundColor: UIColor(Theme.onAccent)], for: .selected)
        }
    }
}

extension Animation {
    /// This animation, or none for whoever turned on Reduce Motion (Settings, Accessibility).
    @MainActor
    var unlessReduced: Animation? { UIAccessibility.isReduceMotionEnabled ? nil : self }
}

extension View {
    /// Takes a tap in 44pt, what a finger needs, around a button drawn smaller.
    func tapTarget() -> some View {
        frame(minWidth: 44, minHeight: 44).contentShape(Rectangle())
    }

    /// What every screen starts from: the typeface, square buttons, and the switch.
    func cedarStyle() -> some View {
        font(.cedar(.body))
            .buttonBorderShape(.roundedRectangle(radius: Theme.cardRadius))
            .toggleStyle(CedarToggleStyle())
    }

    /// A card: a flat fill. It has no outline unless it needs one (`stroke`), such as the signal
    /// around what waits for the person.
    func surfaceCard(radius: CGFloat = Theme.cardRadius, fill: Color = Theme.surface, stroke: Color = .clear) -> some View {
        background(fill, in: RoundedRectangle(cornerRadius: radius))
            .overlay(RoundedRectangle(cornerRadius: radius).strokeBorder(stroke, lineWidth: 1))
    }
}

/// The switch: a flat track with a square knob, orange when on. VoiceOver reads and works it as the
/// system's own.
struct CedarToggleStyle: ToggleStyle {
    @Environment(\.isEnabled) private var isEnabled

    func makeBody(configuration: Configuration) -> some View {
        HStack(spacing: 12) {
            configuration.label
            Spacer(minLength: 0)
            Button {
                configuration.isOn.toggle()
            } label: {
                RoundedRectangle(cornerRadius: Theme.chipRadius)
                    .fill(configuration.isOn ? Theme.attentionFill : Theme.switchOff)
                    .frame(width: 48, height: 26)
                    .overlay(alignment: configuration.isOn ? .trailing : .leading) {
                        RoundedRectangle(cornerRadius: 2)
                            .fill(configuration.isOn ? Theme.onAttention : Color.white)
                            .frame(width: 20, height: 20)
                            .padding(3)
                    }
                    .padding(.vertical, 9)
                    .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
        }
        .padding(.vertical, -9)
        .opacity(isEnabled ? 1 : 0.4)
        .animation(Animation.snappy(duration: 0.15).unlessReduced, value: configuration.isOn)
        .accessibilityRepresentation {
            Toggle(isOn: configuration.$isOn) { configuration.label }
                .toggleStyle(.switch)
        }
    }
}

/// How a thing stands, as one of the mark's bars: ink when done, orange and longer while it is on,
/// grey while it is ahead.
struct CedarBar: View {
    enum State { case done, now, ahead, failed }
    let state: State

    var body: some View {
        RoundedRectangle(cornerRadius: 2)
            .fill(color)
            .frame(width: state == .now ? 38 : 20, height: 12)
            .accessibilityHidden(true)
    }

    private var color: Color {
        switch state {
        case .done: return Theme.ink
        case .now: return Theme.attentionFill
        case .ahead: return Theme.raised
        case .failed: return Theme.error
        }
    }
}

/// cedar's mark: a "c" of four bars with the orange one, drawn from docs/assets/cedar-mark.svg.
struct CedarMark: View {
    var size: CGFloat = 28

    var body: some View {
        let s = size / 102.5
        ZStack(alignment: .topLeading) {
            bar(x: 0, y: 0, width: 100, Theme.markInk, s)
            bar(x: 0, y: 27.5, width: 35, Theme.markInk, s)
            bar(x: 0, y: 55, width: 35, Theme.markInk, s)
            bar(x: 0, y: 82.5, width: 100, Theme.markInk, s)
            bar(x: 70, y: 41.25, width: 30, Theme.markDash, s)
        }
        .frame(width: 100 * s, height: size, alignment: .topLeading)
        .accessibilityHidden(true)
    }

    private func bar(x: CGFloat, y: CGFloat, width: CGFloat, _ color: Color, _ s: CGFloat) -> some View {
        RoundedRectangle(cornerRadius: 2.5 * s)
            .fill(color)
            .frame(width: width * s, height: 20 * s)
            .offset(x: x * s, y: y * s)
    }
}

/// The mark and the name, as the navigation bar shows them.
struct CedarWordmark: View {
    var size: CGFloat = 22

    var body: some View {
        HStack(spacing: size * 0.4) {
            CedarMark(size: size * 0.82)
            Text(verbatim: "Cedar")
                .font(.cedar(size: size, .medium))
                .kerning(-0.03 * size)
                .foregroundStyle(Theme.markInk)
        }
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(Text(verbatim: "Cedar"))
        .accessibilityAddTraits(.isHeader)
    }
}

/// The mark on a soft tile, for welcomes and empty screens.
struct CedarBadge: View {
    var size: CGFloat = 72

    var body: some View {
        CedarMark(size: size * 0.5)
            .frame(width: size, height: size)
            .background(Theme.surface, in: RoundedRectangle(cornerRadius: Theme.cardRadius))
    }
}

extension View {
    /// The app's filled button: the system's `.borderedProminent` in the primary colours, the
    /// ink with `onAccent` text. On its own the system style draws its label white, which can't be
    /// read on the paper the accent is in dark mode.
    func primaryButton() -> some View {
        buttonStyle(.borderedProminent)
            .tint(Theme.primaryFill)
            .foregroundStyle(Theme.primaryInk)
    }
}

/// A primary action, full width: the ink fill with `onAccent` text, in both modes.
struct ProminentButtonStyle: ButtonStyle {
    @Environment(\.isEnabled) private var isEnabled

    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .font(.cedar(.headline))
            .foregroundStyle(Theme.primaryInk)
            .frame(maxWidth: .infinity)
            .padding(.vertical, 15)
            .background(Theme.primaryFill, in: RoundedRectangle(cornerRadius: Theme.cardRadius))
            .opacity(isEnabled ? (configuration.isPressed ? 0.85 : 1) : 0.4)
            .animation(.snappy(duration: 0.15), value: configuration.isPressed)
    }
}
