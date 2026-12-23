import SwiftUI

/// Today's own colours: one timeline on the page, where Now is marked by the orange bar and what
/// needs the person by an orange button. Earlier and Ahead sit quietly around it.
enum TodayColors {
    // MARK: On the page

    /// The ground behind an outcome.
    static let page = Theme.canvas
    /// What needs the person, as text on `needSoft`.
    static let needText = Theme.attention
    static let needSoft = Theme.attentionWash
    /// A primary action on the page: ink, with the text that goes on it, in both modes.
    static let primaryFill = Theme.primaryFill
    static let primaryInk = Theme.primaryInk

    // MARK: Under Now

    /// The Now bar and the one action that matters: orange, with ink on it.
    static let signal = Theme.attentionFill
    static let onSignal = Theme.onAttention
    static let signalSoft = Theme.attentionWash

    /// The surfaces of the rows under Now: the page, and flat cards on it.
    struct Now {
        let block: Color
        let card: Color
    }

    static let now = Now(block: Theme.canvas, card: Theme.surface)
}

extension View {
    /// A row under Now: on the page, with no separators.
    func todayNowRow(palette: TodayColors.Now) -> some View {
        tint(Theme.accent)
            .listRowSeparator(.hidden)
            .listRowBackground(palette.block)
    }
}

/// Today's primary action, full width: orange with ink text under Now (`signal`), and the page's ink
/// fill elsewhere.
struct TodayPrimaryButtonStyle: ButtonStyle {
    var signal = false
    @Environment(\.isEnabled) private var isEnabled

    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .font(.cedar(.headline))
            .foregroundStyle(signal ? TodayColors.onSignal : TodayColors.primaryInk)
            .frame(maxWidth: .infinity)
            .padding(.vertical, 15)
            .background(signal ? TodayColors.signal : TodayColors.primaryFill,
                        in: RoundedRectangle(cornerRadius: Theme.cardRadius))
            .opacity(isEnabled ? (configuration.isPressed ? 0.85 : 1) : 0.4)
            .animation(.snappy(duration: 0.15), value: configuration.isPressed)
    }
}
