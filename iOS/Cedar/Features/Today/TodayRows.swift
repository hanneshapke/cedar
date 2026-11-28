import SwiftUI

/// Which ask's outcome to show, in a sheet.
struct OutcomeSelection: Identifiable, Hashable {
    /// The turn's id.
    let id: String
}

/// The sidebar's Today list: one day as a river. What is going or waits on you comes first
/// (Now): a risky call is allowed or denied right there, a held call approved or discarded, and
/// a plan or a question opens its conversation. Earlier is what Cedar did today, newest first,
/// each opening its outcome; Ahead is the agents due next and the ones that keep watch. The bar
/// on top moves to other days, which show what happened or is due then; Now and asking are
/// today's.
struct TodayRows: View {
    @Environment(AppModel.self) private var app
    @Environment(\.colorScheme) private var scheme
    @Binding var actionError: String?
    /// Opens an ask's outcome, by its turn's id.
    let showOutcome: (String) -> Void
    /// Opens an agent's detail.
    let showAgent: (TimelineAgent) -> Void
    /// Opens the sheet to ask with a When.
    let ask: () -> Void

    var body: some View {
        Section {
            if let timeline = app.timeline {
                TodayDayBar(day: timeline.day, isToday: timeline.today)
                    .listRowSeparator(.hidden)
                    .sidebarRow()
            }
        }
        // Now and asking are today's (and shown while the day is still being read).
        if app.timeline?.today != false {
            nowBlock(app.timeline)
        }
        if let error = app.todayError {
            Section {
                Label(error, systemImage: "exclamationmark.triangle")
                    .foregroundStyle(Theme.muted)
                    .font(.footnote)
                    .sidebarRow()
            }
        }
        if let timeline = app.timeline {
            river(timeline)
        } else if app.todayError == nil {
            ProgressView()
                .frame(maxWidth: .infinity)
                .listRowSeparator(.hidden)
                .sidebarRow()
        }
    }

    /// The Now block's surfaces for this colour scheme.
    private var palette: TodayColors.Now { TodayColors.now(scheme) }

    /// Now, as one dark block: its label, the way to ask, and what is going or waits on the
    /// person. A header row carries the block's top corners and a thin last row its bottom ones,
    /// so whichever rows are between them, the block is whole.
    private func nowBlock(_ timeline: Timeline?) -> some View {
        Section {
            TodayNowHeader(needsYou: timeline?.needsYou ?? 0)
                .todayNowRow(.top, palette: palette)
            Button {
                ask()
            } label: {
                Label("Ask for Something", systemImage: "square.and.pencil")
            }
            .buttonStyle(TodayPrimaryButtonStyle(onDark: true))
            .disabled(!app.settings.isConfigured)
            .todayNowRow(.middle, palette: palette)
            ForEach(timeline?.now ?? []) { turn in
                TodayNowRow(turn: turn, palette: palette, actionError: $actionError)
                    .todayNowRow(.middle, palette: palette)
            }
            ForEach(timeline?.outbox ?? []) { held in
                heldRow(held)
                    .todayNowRow(.middle, palette: palette)
            }
            Color.clear
                .frame(height: 4)
                .accessibilityHidden(true)
                .todayNowRow(.bottom, palette: palette)
        }
    }

    @ViewBuilder
    private func river(_ timeline: Timeline) -> some View {
        if timeline.isEmpty {
            empty(today: timeline.today)
                .listRowSeparator(.hidden)
                .sidebarRow()
        }
        if !timeline.earlier.isEmpty {
            Section {
                // Newest first: what just finished is what is looked for.
                ForEach(timeline.earlier.reversed()) { turn in
                    Button {
                        showOutcome(turn.turnId)
                    } label: {
                        TodayEarlierRow(turn: turn)
                            .contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                    .sidebarRow()
                }
            } header: {
                Text("Earlier")
            }
        }
        if !timeline.ahead.isEmpty || !timeline.watching.isEmpty {
            Section {
                ForEach(timeline.ahead + timeline.watching) { agent in
                    Button {
                        showAgent(agent)
                    } label: {
                        TodayAheadRow(agent: agent)
                            .contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                    .sidebarRow()
                }
            } header: {
                Text("Ahead")
            }
        }
    }

    @ViewBuilder
    private func empty(today: Bool) -> some View {
        if today {
            ContentUnavailableView("Nothing Yet Today", systemImage: "calendar",
                                   description: Text("Ask for something, and it lands here."))
        } else {
            ContentUnavailableView("Nothing on This Day", systemImage: "calendar",
                                   description: Text("Cedar did nothing on this day, and nothing is due."))
        }
    }

    /// A call an unattended run held: who wanted it (opening that run's outcome), and the card
    /// that approves or discards it.
    private func heldRow(_ held: TimelineHeld) -> some View {
        VStack(alignment: .leading, spacing: 6) {
            let origin = held.item.origin ?? L10n.string("Held for your OK")
            if let turnId = held.turnId {
                Button {
                    showOutcome(turnId)
                } label: {
                    Text(verbatim: origin)
                        .font(.footnote.weight(.medium))
                }
                .buttonStyle(.borderless)
            } else {
                Text(verbatim: origin)
                    .font(.footnote.weight(.medium))
                    .foregroundStyle(Theme.muted)
            }
            HeldCallCard(id: held.item.id)
        }
    }
}

/// A turn under Now: still going, waiting on a go-ahead or an OK, or asking a question.
private struct TodayNowRow: View {
    @Environment(AppModel.self) private var app
    let turn: TimelineTurn
    /// The Now block's surfaces: the row is drawn on them, in the dark scheme.
    let palette: TodayColors.Now
    @Binding var actionError: String?
    @State private var busy = false

    private var needsYou: Bool { turn.state.needsYou }

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack(alignment: .firstTextBaseline, spacing: 8) {
                Button {
                    app.open(conversationId: turn.conversationId)
                } label: {
                    Text(verbatim: turn.displayTitle)
                        .font(.subheadline.weight(.semibold))
                        .multilineTextAlignment(.leading)
                        .lineLimit(3)
                }
                .buttonStyle(.borderless)
                .tint(Theme.ink)
                Spacer(minLength: 4)
                Text(verbatim: pill)
                    .font(.caption2.weight(.semibold))
                    .padding(.horizontal, 8)
                    .padding(.vertical, 3)
                    .background(needsYou ? TodayColors.signal : TodayColors.signalSoft, in: Capsule())
                    .foregroundStyle(needsYou ? TodayColors.onSignal : TodayColors.signal)
            }
            switch turn.state {
            case .waiting:
                ForEach(turn.waits) { wait in
                    waiting(wait)
                }
            case .asking:
                if let question = turn.summary, !question.isEmpty {
                    Text(verbatim: question)
                        .font(.subheadline)
                        .foregroundStyle(Theme.muted)
                }
                Button {
                    app.open(conversationId: turn.conversationId)
                } label: {
                    Text("Answer").foregroundStyle(TodayColors.onSignal)
                }
                .buttonStyle(.borderedProminent)
                .tint(TodayColors.signal)
            default:
                HStack(spacing: 10) {
                    ProgressView().controlSize(.small)
                    Text(verbatim: working)
                        .font(.footnote)
                        .foregroundStyle(Theme.muted)
                    Spacer(minLength: 4)
                    Button("Stop") { stop() }
                        .buttonStyle(.bordered)
                        .controlSize(.small)
                        .disabled(busy)
                }
            }
        }
        .padding(14)
        .frame(maxWidth: .infinity, alignment: .leading)
        .surfaceCard(fill: palette.card, stroke: needsYou ? TodayColors.signal : palette.line)
    }

    /// Where it is: what it is doing and how many steps it has taken, once it has taken one.
    private var working: String {
        guard let progress = turn.progress, progress.steps > 0 else { return L10n.string("Working on it") }
        let count = progress.steps == 1 ? L10n.string("1 step so far") : L10n.format("%lld steps so far", progress.steps)
        guard let doing = progress.doing, !doing.isEmpty else { return count }
        return "\(stepLabel(doing)) · \(count)"
    }

    private var pill: String {
        switch turn.state {
        case .waiting: return L10n.string("Waiting for you")
        case .asking: return L10n.string("Cedar asks")
        default: return L10n.string("Working")
        }
    }

    /// A call is decided here, and so is a plan whose steps came with it; changing the steps
    /// is the conversation's. A plan without its steps (an older server) opens the conversation.
    @ViewBuilder
    private func waiting(_ wait: TimelineWait) -> some View {
        if wait.isPlan, !wait.steps.isEmpty {
            plan(wait.steps)
        } else {
            decision(wait)
        }
    }

    /// The plan's steps, with the go-ahead.
    private func plan(_ steps: [PlanStep]) -> some View {
        VStack(alignment: .leading, spacing: 8) {
            ForEach(Array(steps.enumerated()), id: \.offset) { index, step in
                HStack(alignment: .firstTextBaseline, spacing: 8) {
                    Text(verbatim: "\(index + 1).")
                        .monospacedDigit()
                        .foregroundStyle(Theme.muted)
                    Text(verbatim: step.title)
                }
                .font(.subheadline)
            }
            HStack(spacing: 8) {
                Button {
                    agree(steps)
                } label: {
                    Text("Go ahead").foregroundStyle(TodayColors.onSignal)
                }
                .buttonStyle(.borderedProminent)
                .tint(TodayColors.signal)
                .disabled(busy)
                Button("Change the Plan") { app.open(conversationId: turn.conversationId) }
                    .buttonStyle(.bordered)
                    .disabled(busy)
                if busy { ProgressView().controlSize(.small) }
            }
        }
    }

    @ViewBuilder
    private func decision(_ wait: TimelineWait) -> some View {
        if let approvalId = wait.approvalId {
            let reason = (wait.reason ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
            Text(verbatim: reason.isEmpty ? L10n.string("Cedar wants to do something that needs your OK.") : reason)
                .font(.subheadline)
                .foregroundStyle(Theme.muted)
                .textSelection(.enabled)
            HStack(spacing: 8) {
                Button {
                    decide(approvalId, allow: true)
                } label: {
                    Text("Allow").foregroundStyle(TodayColors.onSignal)
                }
                .buttonStyle(.borderedProminent)
                .tint(TodayColors.signal)
                .disabled(busy)
                Button("Deny") { decide(approvalId, allow: false) }
                    .buttonStyle(.bordered)
                    .disabled(busy)
                if busy { ProgressView().controlSize(.small) }
            }
        } else {
            Text("Cedar wrote a plan and waits for your go-ahead.")
                .font(.subheadline)
                .foregroundStyle(Theme.muted)
            Button {
                app.open(conversationId: turn.conversationId)
            } label: {
                Text("Review the Plan").foregroundStyle(TodayColors.onSignal)
            }
            .buttonStyle(.borderedProminent)
            .tint(TodayColors.signal)
        }
    }

    private func decide(_ approvalId: String, allow: Bool) {
        busy = true
        Task {
            defer { busy = false }
            do {
                try await app.decideApproval(turnId: turn.turnId, approvalId: approvalId, allow: allow)
            } catch is CancellationError {
            } catch {
                actionError = error.localizedDescription
                await app.refreshToday()
            }
        }
    }

    private func agree(_ steps: [PlanStep]) {
        busy = true
        Task {
            defer { busy = false }
            do {
                try await app.agreePlan(turnId: turn.turnId, steps: steps)
            } catch is CancellationError {
            } catch {
                // Agreed elsewhere meanwhile, or the wait ran out: the river says which.
                actionError = error.localizedDescription
                await app.refreshToday()
            }
        }
    }

    private func stop() {
        busy = true
        Task {
            defer { busy = false }
            do {
                try await app.stop(turnId: turn.turnId)
            } catch is CancellationError {
            } catch {
                actionError = error.localizedDescription
                await app.refreshToday()
            }
        }
    }
}

/// The Now block's first row: the label and its line in the accent, and how many things need the person.
private struct TodayNowHeader: View {
    let needsYou: Int

    var body: some View {
        HStack(spacing: 10) {
            Text("Now")
                .font(.caption.weight(.bold))
                .kerning(1.2)
                .textCase(.uppercase)
                .foregroundStyle(TodayColors.accent)
            Rectangle()
                .fill(TodayColors.accent)
                .frame(height: 2)
                .accessibilityHidden(true)
            if needsYou > 0 {
                Text(verbatim: needsYou == 1
                     ? L10n.string("1 thing needs you")
                     : L10n.format("%lld things need you", needsYou))
                    .font(.caption.weight(.semibold))
                    .foregroundStyle(TodayColors.signal)
                    .fixedSize()
            }
        }
        .padding(.top, 6)
        .accessibilityAddTraits(.isHeader)
    }
}

/// The bar over the river: the day it shows, the days before and after, and the way back.
private struct TodayDayBar: View {
    @Environment(AppModel.self) private var app
    /// `YYYY-MM-DD`, as the river says it.
    let day: String
    let isToday: Bool
    @State private var moving = false

    var body: some View {
        VStack(spacing: 6) {
            HStack(spacing: 8) {
                Button {
                    move(by: -1)
                } label: {
                    Image(systemName: "chevron.left")
                        .frame(width: 44, height: 36)
                }
                .buttonStyle(.borderless)
                .accessibilityLabel(Text("Previous day"))
                Spacer(minLength: 0)
                Text(verbatim: Timeline.title(of: day, locale: L10n.locale))
                    .font(.subheadline.weight(.semibold))
                    .multilineTextAlignment(.center)
                    .lineLimit(2)
                Spacer(minLength: 0)
                Button {
                    move(by: 1)
                } label: {
                    Image(systemName: "chevron.right")
                        .frame(width: 44, height: 36)
                }
                .buttonStyle(.borderless)
                .accessibilityLabel(Text("Next day"))
            }
            .disabled(moving)
            if !isToday {
                Button("Back to Today") { back() }
                    .buttonStyle(.borderless)
                    .font(.footnote)
                    .disabled(moving)
            }
        }
    }

    private func move(by offset: Int) {
        moving = true
        Task {
            await app.moveToday(by: offset)
            moving = false
        }
    }

    private func back() {
        moving = true
        Task {
            await app.backToToday()
            moving = false
        }
    }
}

/// A turn under Earlier: when, what, and how it went in one line.
private struct TodayEarlierRow: View {
    let turn: TimelineTurn

    var body: some View {
        HStack(alignment: .firstTextBaseline, spacing: 12) {
            Text(turn.createdAt, format: .dateTime.hour().minute().locale(L10n.locale))
                .font(.caption.monospacedDigit())
                .foregroundStyle(Theme.muted)
                .frame(width: 58, alignment: .leading)
            VStack(alignment: .leading, spacing: 3) {
                Text(verbatim: turn.displayTitle)
                    .font(.body)
                    .foregroundStyle(Theme.ink)
                    .lineLimit(2)
                HStack(spacing: 6) {
                    if let agent = turn.agent, !agent.title.isEmpty, agent.title != turn.displayTitle {
                        Label(agent.title, systemImage: "clock")
                            .labelStyle(.titleAndIcon)
                            .lineLimit(1)
                    }
                    if turn.state == .failed {
                        Text("Failed").foregroundStyle(Theme.error)
                    } else if turn.state == .stopped {
                        Text("Stopped")
                    }
                }
                .font(.caption)
                .foregroundStyle(Theme.muted)
                if let line = turn.line {
                    Text(verbatim: line)
                        .font(.caption)
                        .foregroundStyle(Theme.muted)
                        .lineLimit(2)
                }
            }
            Spacer(minLength: 0)
        }
        .padding(.vertical, 6)
        .accessibilityElement(children: .combine)
    }
}

/// An agent under Ahead: when it runs next, or "any time" for one that something outside starts,
/// and what starts it.
private struct TodayAheadRow: View {
    let agent: TimelineAgent

    var body: some View {
        HStack(alignment: .firstTextBaseline, spacing: 12) {
            Group {
                if let next = agent.nextRunAt, !agent.watches {
                    if Calendar.current.isDateInToday(next) {
                        Text(next, format: .dateTime.hour().minute().locale(L10n.locale))
                    } else {
                        Text(next, format: .dateTime.weekday(.abbreviated).hour().minute().locale(L10n.locale))
                    }
                } else {
                    Text("any time")
                }
            }
            .font(.caption.monospacedDigit())
            .foregroundStyle(Theme.muted)
            .frame(width: 58, alignment: .leading)
            VStack(alignment: .leading, spacing: 3) {
                Text(verbatim: agent.title)
                    .font(.body)
                    .foregroundStyle(Theme.ink)
                    .lineLimit(2)
                Label(agent.trigger.summary, systemImage: agent.trigger.systemImage)
                    .labelStyle(.titleAndIcon)
                    .font(.caption)
                    .foregroundStyle(Theme.muted)
                    .lineLimit(1)
            }
            Spacer(minLength: 0)
        }
        .padding(.vertical, 6)
        .accessibilityElement(children: .combine)
    }
}

/// What the Today list presents over the sidebar: an ask's outcome, the sheet to ask with a
/// When, and the periodic refresh while Today is the list on screen.
struct TodayPresentation: ViewModifier {
    @Environment(AppModel.self) private var app
    @Binding var outcome: OutcomeSelection?
    @Binding var asking: Bool
    /// How often the river is read again while it shows.
    private static let refreshSeconds = 20

    func body(content: Content) -> some View {
        content
            .sheet(item: $outcome) { selection in
                OutcomeView(turnId: selection.id)
            }
            .sheet(isPresented: $asking) {
                AskView()
            }
            .task(id: app.sidebarMode) {
                // Cancelled when the list leaves the screen or shows something else.
                while app.sidebarMode == .today, !Task.isCancelled {
                    await app.refreshToday()
                    try? await Task.sleep(for: .seconds(Self.refreshSeconds))
                }
            }
    }
}
