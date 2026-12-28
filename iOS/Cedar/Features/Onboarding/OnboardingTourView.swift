import SwiftUI

/// The feature tour a new install sees once, after picking a language: seven pages, how it stays private first, each a
/// picture of the app doing the thing, a title and two lines. Swipe or Continue; Skip ends it
/// early. Settings → About shows it again.
struct OnboardingTourView: View {
    let done: () -> Void
    @State private var page = 0
    private let pages = TourPage.all

    var body: some View {
        VStack(spacing: 0) {
            HStack {
                CedarWordmark(size: 18)
                Spacer()
                Button("Skip") { done() }
                    .font(.cedar(.subheadline, .medium))
                    .opacity(isLast ? 0 : 1)
                    .disabled(isLast)
            }
            .padding(.horizontal, 20)
            .padding(.top, 12)

            TabView(selection: $page) {
                ForEach(Array(pages.enumerated()), id: \.offset) { index, item in
                    TourPageView(page: item, active: page == index)
                        .tag(index)
                }
            }
            .tabViewStyle(.page(indexDisplayMode: .never))

            PageDots(count: pages.count, index: page)
                .padding(.bottom, 16)

            Button {
                if isLast {
                    done()
                } else {
                    withAnimation(Animation.snappy(duration: 0.35).unlessReduced) { page += 1 }
                }
            } label: {
                Text(isLast ? "Get Started" : "Continue")
            }
            .buttonStyle(ProminentButtonStyle())
            .padding(.horizontal)
            .padding(.bottom)
        }
        .frame(maxWidth: 620)
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background(Theme.canvas)
    }

    private var isLast: Bool {
        page == pages.count - 1
    }
}

/// One page: the picture above, the words below.
private struct TourPageView: View {
    let page: TourPage
    /// Whether this is the page on screen; the picture builds up when it becomes so.
    let active: Bool
    @State private var shown = false

    var body: some View {
        VStack(spacing: 0) {
            page.illustration.view(shown: shown)
                .frame(maxWidth: .infinity, maxHeight: .infinity)
                .padding(.horizontal, 12)
            VStack(spacing: 10) {
                Text(page.title)
                    .font(.cedar(.title2, .bold))
                    .foregroundStyle(Theme.ink)
                    .accessibilityAddTraits(.isHeader)
                Text(page.text)
                    .font(.cedar(.body))
                    .foregroundStyle(Theme.muted)
                    .fixedSize(horizontal: false, vertical: true)
            }
            .multilineTextAlignment(.center)
            .frame(maxWidth: 420)
            .frame(minHeight: 120, alignment: .top)
            .padding(.horizontal, 28)
            .padding(.vertical, 12)
            .accessibilityElement(children: .combine)
        }
        .onChange(of: active, initial: true) { _, active in
            // The page beside the one on screen is built ahead of time; its picture waits.
            shown = active
        }
    }
}

/// The dots under the pages: the current one long and in the accent.
private struct PageDots: View {
    let count: Int
    let index: Int

    var body: some View {
        HStack(spacing: 6) {
            ForEach(0..<count, id: \.self) { i in
                RoundedRectangle(cornerRadius: 3)
                    .fill(i == index ? Theme.accent : Theme.line)
                    .frame(width: i == index ? 22 : 7, height: 7)
                    .animation(Animation.snappy(duration: 0.3).unlessReduced, value: index)
            }
        }
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(Text(verbatim: L10n.format("Page %lld of %lld", index + 1, count)))
    }
}

/// A page's words and picture.
struct TourPage {
    let title: LocalizedStringKey
    let text: LocalizedStringKey
    let illustration: TourIllustration

    /// Privacy first (where things are kept, the encryption, asking, the memory), then what Cedar
    /// does with it.
    static let all: [TourPage] = [
        TourPage(title: "Your assistant, on your own computer",
                 text: "Cedar runs on a computer you choose, and keeps your conversations, files and keys there. No account, no Cedar cloud.",
                 illustration: .server),
        TourPage(title: "Encrypted, and you hold the key",
                 text: "Set a password and Cedar encrypts what it keeps with AES-256. It starts locked, and opens here with Face ID or Touch ID.",
                 illustration: .lock),
        TourPage(title: "It asks before it acts",
                 text: "Cedar works in a sealed box, apart from the rest of your computer. For anything big or risky it waits for your go-ahead.",
                 illustration: .plans),
        TourPage(title: "It remembers, privately",
                 text: "What Cedar learns about you is kept on your computer, with everything else. See all of it, and delete any of it.",
                 illustration: .memory),
        TourPage(title: "Watch it work",
                 text: "Replies stream in as Cedar thinks, searches the web, works with your files and reads your mail. Every step is there to open.",
                 illustration: .work),
        TourPage(title: "Agents that work on their own",
                 text: "Set up an agent that runs on a schedule, when something changes, or when mail arrives. A push tells you when it has something, and the result is here.",
                 illustration: .agents),
        TourPage(title: "Connect to your Cedar",
                 text: "Scan the QR code under Settings → Phone in the chat on your computer, or the one the Cedar desktop app shows. That is the whole setup.",
                 illustration: .connect),
    ]
}
