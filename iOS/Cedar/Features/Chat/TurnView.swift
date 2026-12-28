import SwiftUI
import UIKit

/// A message and everything the agent did to answer it.
struct TurnView: View {
    let turn: TurnTranscript
    let chat: ChatModel
    /// The conversation in the web UI, for what the app doesn't draw itself.
    let webURL: URL?
    let isLast: Bool
    /// Opens the agent a follow-up was set up as: its id, and a title to show until it is loaded.
    var openAgent: (String, String) -> Void = { _, _ in }

    var body: some View {
        let citations = turn.citations
        VStack(alignment: .leading, spacing: 12) {
            UserBubble(text: turn.prompt, attachments: turn.turn.attachments)
            ForEach(turn.items) { item in
                switch item {
                case .text(_, let text):
                    MarkdownView(text: text, sources: citations)
                case .reasoning(_, let text, let durationMs):
                    ReasoningView(text: text, durationMs: durationMs)
                case .plan(_, let plan):
                    PlanView(plan: plan, canAgree: isLast && turn.isActive) {
                        Task { await chat.agree(to: plan, in: turn) }
                    }
                case .approval(let approval):
                    ApprovalView(approval: approval, canDecide: isLast && turn.isActive) { decision in
                        Task { await chat.decide(approval, in: turn, decision: decision) }
                    }
                case .tool(let call):
                    ToolCallView(call: call, webURL: webURL)
                    if let card = call.card {
                        CardView(card: card)
                    }
                    ForEach(Array(call.charts.enumerated()), id: \.offset) { _, chart in
                        ChartCardView(card: chart)
                    }
                }
            }
            if turn.items.isEmpty, let final = turn.turn.finalText, !final.isEmpty {
                MarkdownView(text: final)
            }
            if !turn.isActive, let conversationId = chat.conversationId, let client = chat.client {
                let images = turn.images
                if !images.isEmpty {
                    ImagesView(paths: images, conversationId: conversationId, client: client)
                }
                let documents = turn.documents
                if !documents.isEmpty {
                    DocumentsView(paths: documents, conversationId: conversationId, client: client)
                }
            }
            // What the model suggested for later (`suggest_follow_up`): nothing is scheduled
            // until one is set up here.
            ForEach(turn.followUps) { call in
                if let followUp = call.followUp {
                    FollowUpCard(followUp: followUp,
                                 decision: chat.followUpDecision(for: call, in: turn),
                                 decide: { accept in try await chat.decideFollowUp(call, in: turn, accept: accept) },
                                 openAgent: { agentId in openAgent(agentId, followUp.title) })
                }
            }
            // What the model said it could not do (`report_limitation`): nothing is recorded
            // until it is sent from here.
            ForEach(turn.limitations) { call in
                if let report = call.limitation {
                    LimitationCard(report: report,
                                   decision: chat.feedbackDecision(for: call, in: turn),
                                   decide: { send, comment in try await chat.decideLimitation(call, in: turn, send: send, comment: comment) })
                }
            }
            // What the run would have sent or changed and held instead: nothing goes out until
            // it is approved.
            ForEach(turn.heldCalls) { call in
                if let held = call.held {
                    HeldCallCard(id: held.id, note: held)
                }
            }
            StatusFooter(turn: turn)
        }
    }
}

private struct StatusFooter: View {
    let turn: TurnTranscript
    @State private var copied = false

    var body: some View {
        switch turn.turn.status {
        case .queued:
            Label { Text("Queued") } icon: { ProgressView().controlSize(.small) }
                .font(.cedar(.footnote))
                .foregroundStyle(Theme.muted)
        case .running:
            Label { Text(turn.pendingApproval != nil ? "Needs your OK" : turn.awaitingPlan != nil ? "Waiting for the plan" : "Working…") } icon: { ProgressView().controlSize(.small) }
                .font(.cedar(.footnote))
                .foregroundStyle(Theme.muted)
        case .failed:
            Label(turn.turn.error ?? L10n.string("Cedar couldn't finish this."), systemImage: "exclamationmark.triangle.fill")
                .font(.cedar(.footnote))
                .foregroundStyle(Theme.error)
                .textSelection(.enabled)
        case .cancelled:
            Label(turn.cancelReason.map { L10n.format("Stopped: %@", $0) } ?? L10n.string("Stopped"), systemImage: "stop.circle")
                .font(.cedar(.footnote))
                .foregroundStyle(Theme.muted)
        case .completed:
            HStack(spacing: 12) {
                Button {
                    UIPasteboard.general.string = turn.answer
                    copied = true
                    Task {
                        try? await Task.sleep(for: .seconds(1.5))
                        copied = false
                    }
                } label: {
                    Image(systemName: copied ? "checkmark" : "doc.on.doc")
                }
                .buttonStyle(.plain)
                .accessibilityLabel("Copy answer")
                // What a reply cost is shown when cedar prices it. How many tokens it took is not:
                // that number means nothing to the person reading the reply.
                if let cost = turn.usage.costUSD {
                    Text(cost, format: .currency(code: "USD").precision(.fractionLength(cost < 0.01 ? 4 : 2)).locale(L10n.locale))
                }
                if turn.turn.needsAnswer {
                    Label("Needs your answer", systemImage: "questionmark.bubble")
                        .foregroundStyle(Theme.attention)
                } else if turn.turn.stopReason == "max_tokens" {
                    Text("Cut short")
                }
            }
            .font(.cedar(.caption))
            .foregroundStyle(Theme.muted)
        }
    }
}

/// The model's reasoning, folded to one line.
private struct ReasoningView: View {
    let text: String
    let durationMs: Int?
    @State private var expanded = false

    var body: some View {
        DisclosureGroup(isExpanded: $expanded) {
            Text(text)
                .font(.cedar(.footnote))
                .foregroundStyle(Theme.muted)
                .textSelection(.enabled)
                .padding(.top, 4)
        } label: {
            Label(title, systemImage: "brain")
                .font(.cedar(.footnote))
                .foregroundStyle(Theme.muted)
        }
    }

    private var title: String {
        guard let ms = durationMs, ms > 0 else { return L10n.string("Thought it through") }
        return L10n.format("Thought for %@", Duration.milliseconds(ms).formatted(.units(allowed: [.seconds], width: .abbreviated).locale(L10n.locale)))
    }
}

/// The steps the agent proposed; "Go ahead" when it waits for them.
private struct PlanView: View {
    let plan: Plan
    let canAgree: Bool
    let agree: () -> Void
    @State private var sent = false

    private var title: String {
        if plan.awaiting {
            return L10n.string(plan.isProposed ? "Cedar planned this, waiting for your go-ahead" : "Plan, waiting for your go-ahead")
        }
        if plan.by == "timeout" { return L10n.string("Plan (followed as proposed)") }
        return L10n.string(plan.isProposed ? "Cedar's plan" : "Plan")
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            Label(title, systemImage: "list.number")
                .font(.cedar(.subheadline, .semibold))
                .foregroundStyle(Theme.accent)
            ForEach(Array(plan.steps.enumerated()), id: \.offset) { offset, step in
                HStack(alignment: .firstTextBaseline, spacing: 8) {
                    Text(verbatim: "\(offset + 1).")
                        .monospacedDigit()
                        .foregroundStyle(Theme.muted)
                    Text(step.title)
                }
                .font(.cedar(.subheadline))
            }
            if plan.awaiting && canAgree {
                Button(sent ? "Sent" : plan.isProposed ? "Go on" : "Go ahead") {
                    sent = true
                    agree()
                }
                .primaryButton()
                .disabled(sent)
                .padding(.top, 4)
            }
        }
        .padding(14)
        .frame(maxWidth: .infinity, alignment: .leading)
        .surfaceCard()
    }
}

/// A tool call waiting for the user's say-so, with what it would do.
private struct ApprovalView: View {
    let approval: Approval
    let canDecide: Bool
    let decide: (String) -> Void

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            Label(approval.isPending ? "May Cedar do this?" : "Asked: \(approval.reason)", systemImage: "hand.raised")
                .font(.cedar(.subheadline, .semibold))
                .foregroundStyle(approval.isPending ? Theme.attention : Theme.ink)
            if approval.isPending {
                Text(approval.reason)
                    .font(.cedar(.subheadline))
            }
            CodeBox(label: stepLabel(approval.tool), text: summary)
            if approval.isPending {
                if canDecide {
                    HStack(spacing: 8) {
                        Button("Allow") { decide("allow") }
                            .primaryButton()
                        Button(approval.alwaysLabel) { decide("allow_always") }
                            .buttonStyle(.bordered)
                        Button("Deny", role: .destructive) { decide("deny") }
                            .buttonStyle(.bordered)
                    }
                    .padding(.top, 4)
                }
            } else {
                Text(decisionText)
                    .font(.cedar(.caption))
                    .foregroundStyle(Theme.muted)
            }
        }
        .padding(12)
        .frame(maxWidth: .infinity, alignment: .leading)
        .surfaceCard(fill: Theme.surface,
                   stroke: approval.isPending ? Theme.attentionFill : .clear)
    }

    private var summary: String {
        switch approval.tool {
        case "bash": return approval.input["command"]?.stringValue ?? approval.input.prettyPrinted
        case "run_python": return approval.input["code"]?.stringValue ?? approval.input.prettyPrinted
        case "download_file": return approval.input["url"]?.stringValue ?? approval.input.prettyPrinted
        default: return approval.input.prettyPrinted
        }
    }

    private var decisionText: String {
        switch approval.decision {
        case "allow": return L10n.string("Allowed")
        case "allow_always": return L10n.string("Allowed, and remembered")
        case "deny": return L10n.string("Denied")
        case "timeout": return L10n.string("No answer in time; not done")
        default: return approval.decision ?? ""
        }
    }
}

/// The clarifying questions the agent asked, as a form whose answer is the next message.
struct QuestionsView: View {
    let questions: Questions
    let submit: ([ClarifyAnswer.Answer]) -> Void
    @State private var answers: [ClarifyAnswer.Answer]
    @State private var sent = false

    init(questions: Questions, submit: @escaping ([ClarifyAnswer.Answer]) -> Void) {
        self.questions = questions
        self.submit = submit
        _answers = State(initialValue: Array(repeating: ClarifyAnswer.Answer(), count: questions.questions.count))
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 14) {
            Label("Cedar asks", systemImage: "questionmark.bubble")
                .font(.cedar(.subheadline, .semibold))
                .foregroundStyle(Theme.attention)
            ForEach(Array(questions.questions.enumerated()), id: \.offset) { index, question in
                VStack(alignment: .leading, spacing: 8) {
                    if let header = question.header, !header.isEmpty {
                        Text(header.uppercased())
                            .font(.cedar(.caption2, .semibold))
                            .foregroundStyle(Theme.muted)
                    }
                    Text(question.question)
                        .font(.cedar(.subheadline))
                    ForEach(question.options, id: \.self) { option in
                        let chosen = answers[index].chosen.contains(option.label)
                        Button {
                            toggle(option.label, at: index, multi: question.multiSelect)
                        } label: {
                            HStack(alignment: .firstTextBaseline, spacing: 8) {
                                Image(systemName: chosen ? (question.multiSelect ? "checkmark.square.fill" : "largecircle.fill.circle") : (question.multiSelect ? "square" : "circle"))
                                    .foregroundStyle(chosen ? Color.accentColor : Theme.muted)
                                VStack(alignment: .leading, spacing: 2) {
                                    Text(option.label)
                                    if let description = option.description, !description.isEmpty {
                                        Text(description)
                                            .font(.cedar(.caption))
                                            .foregroundStyle(Theme.muted)
                                    }
                                }
                                Spacer(minLength: 0)
                            }
                            .contentShape(Rectangle())
                        }
                        .buttonStyle(.plain)
                    }
                    TextField(question.options.isEmpty ? "Your answer" : "Other", text: $answers[index].own, axis: .vertical)
                        .lineLimit(1...4)
                        .padding(.horizontal, 12)
                        .padding(.vertical, 9)
                        .background(Theme.raised, in: RoundedRectangle(cornerRadius: 4, style: .continuous))
                }
            }
            if let note = questions.note, !note.isEmpty {
                Text(note)
                    .font(.cedar(.caption))
                    .foregroundStyle(Theme.muted)
            }
            Button(sent ? "Sent" : "Answer") {
                sent = true
                submit(answers)
            }
            .primaryButton()
            .disabled(sent)
        }
        .padding(14)
        .frame(maxWidth: .infinity, alignment: .leading)
        .surfaceCard()
    }

    private func toggle(_ label: String, at index: Int, multi: Bool) {
        if multi {
            if let at = answers[index].chosen.firstIndex(of: label) {
                answers[index].chosen.remove(at: at)
            } else {
                answers[index].chosen.append(label)
            }
        } else {
            answers[index].chosen = answers[index].chosen == [label] ? [] : [label]
        }
    }
}

/// A collapsible tool call: a one-line summary, and the input and output when expanded. The
/// card a card tool draws comes after it; when its result can't be drawn, this offers the web UI.
struct ToolCallView: View {
    let call: ToolCall
    var webURL: URL?
    @State private var expanded = false

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            Button {
                withAnimation(Animation.snappy(duration: 0.2).unlessReduced) { expanded.toggle() }
            } label: {
                HStack(spacing: 8) {
                    Image(systemName: icon)
                        .font(.cedar(.footnote, .medium))
                        .foregroundStyle(Theme.accent)
                        .frame(width: 28, height: 28)
                        .background(Theme.accent.opacity(0.12), in: RoundedRectangle(cornerRadius: 4, style: .continuous))
                    Text(label)
                        .font(.cedar(.subheadline, .medium))
                    Text(call.summary)
                        .font(call.isCard ? .cedar(.caption) : .caption.monospaced())
                        .foregroundStyle(Theme.muted)
                        .lineLimit(1)
                        .truncationMode(.middle)
                    Spacer(minLength: 4)
                    statusIcon
                    Image(systemName: "chevron.right")
                        .font(.cedar(.caption, .semibold))
                        .foregroundStyle(.tertiary)
                        .rotationEffect(.degrees(expanded ? 90 : 0))
                }
                .contentShape(Rectangle())
                .padding(.horizontal, 10)
                .padding(.vertical, 8)
            }
            .buttonStyle(.plain)

            if expanded {
                Divider()
                VStack(alignment: .leading, spacing: 10) {
                    // A chart that can't be drawn is still shown as the picture it saved.
                    if call.isCard, call.name != "generate_chart", call.isFinished, !call.isError, call.card == nil, let webURL {
                        Link(destination: webURL) {
                            Label(openOnTheWeb, systemImage: "safari")
                                .font(.cedar(.subheadline))
                        }
                    }
                    CodeBox(label: L10n.string("Input"), text: inputText)
                    if let output = call.output {
                        // Charts the tool printed are drawn under it, so they're left out here.
                        let text = call.charts.isEmpty ? output : ChartCard.inOutput(output).text
                        CodeBox(label: L10n.string(call.isError ? "Error" : "Output"),
                                text: text.isEmpty ? L10n.string("(no output)") : text,
                                isError: call.isError)
                    }
                    if !call.sources.isEmpty {
                        VStack(alignment: .leading, spacing: 2) {
                            ForEach(call.sources, id: \.n) { source in
                                if let url = URL(string: source.url) {
                                    Link("[\(source.n)] \(source.title ?? source.url)" as String, destination: url)
                                        .font(.cedar(.caption))
                                        .lineLimit(1)
                                }
                            }
                        }
                    }
                    if let ms = call.durationMs {
                        Text(Duration.milliseconds(ms).formatted(.units(allowed: [.seconds, .milliseconds], width: .abbreviated).locale(L10n.locale)))
                            .font(.cedar(.caption2))
                            .foregroundStyle(Theme.muted)
                    }
                }
                .padding(12)
            }
        }
        .surfaceCard()
    }

    private var label: String { stepLabel(call.name) }

    private var icon: String {
        switch call.name {
        case "bash": return "terminal"
        case "run_python": return "chevron.left.forwardslash.chevron.right"
        case "read_file", "read_document": return "doc.text"
        case "write_file": return "square.and.pencil"
        case "web_search": return "magnifyingglass"
        case "fetch_url", "download_file": return "globe"
        case "generate_chart": return "chart.bar"
        case "generate_pdf": return "doc.richtext"
        case "weather_forecast": return "cloud.sun"
        case "show_map": return "map"
        case "show_recipe": return "fork.knife"
        case "plan_trip": return "tram"
        case "compare_stocks": return "chart.line.uptrend.xyaxis"
        case "search_products": return "bag"
        case "search_flights": return "airplane"
        case "ask_user": return "questionmark.bubble"
        case FollowUp.tool: return "calendar.badge.plus"
        case LimitationReport.tool: return "hand.raised"
        case "remember", "forget", "recall": return "lightbulb"
        case "browser": return "safari"
        default: return "wrench.and.screwdriver"
        }
    }

    /// "Open the map on the web", for a card that couldn't be drawn.
    private var openOnTheWeb: String {
        switch call.name {
        case "show_map": return L10n.string("Open the map on the web")
        case "show_recipe": return L10n.string("Open the recipe on the web")
        case "plan_trip": return L10n.string("Open the route on the web")
        case "compare_stocks": return L10n.string("Open the comparison on the web")
        case "search_products": return L10n.string("Open the products on the web")
        case "search_flights": return L10n.string("Open the flights on the web")
        case "weather_forecast": return L10n.string("Open the weather on the web")
        case "generate_chart": return L10n.string("Open the chart on the web")
        default: return L10n.string("Open the result on the web")
        }
    }

    @ViewBuilder private var statusIcon: some View {
        if !call.isFinished {
            ProgressView().controlSize(.small)
        } else if call.isError {
            Image(systemName: "xmark.circle.fill").foregroundStyle(Theme.error)
        } else {
            Image(systemName: "checkmark.circle.fill").foregroundStyle(Theme.accent)
        }
    }

    private var inputText: String {
        switch call.name {
        case "bash":
            return call.input["command"]?.stringValue ?? call.input.prettyPrinted
        case "run_python":
            return call.input["code"]?.stringValue ?? call.input.prettyPrinted
        case "write_file":
            let path = call.input["path"]?.stringValue ?? ""
            let content = call.input["content"]?.stringValue ?? ""
            return "\(path)\n\n\(content)"
        default:
            return call.input.prettyPrinted
        }
    }
}

/// Monospaced, selectable, horizontally scrolling text with a copy button.
struct CodeBox: View {
    var label: String?
    let text: String
    var isError = false

    /// Very long outputs are cut for display; the copy button still copies everything.
    private static let displayLimit = 20_000

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            HStack {
                if let label {
                    Text(label)
                        .font(.cedar(.caption, .medium))
                        .foregroundStyle(isError ? Theme.error : Theme.muted)
                }
                Spacer()
                Button {
                    UIPasteboard.general.string = text
                } label: {
                    Image(systemName: "doc.on.doc").font(.cedar(.caption))
                }
                .buttonStyle(.plain)
                .foregroundStyle(Theme.muted)
                .accessibilityLabel("Copy")
            }
            .padding(.horizontal, 10)
            .padding(.top, 6)
            ScrollView(.horizontal) {
                Text(displayText)
                    .font(.system(.footnote, design: .monospaced))
                    .textSelection(.enabled)
                    .fixedSize(horizontal: true, vertical: false)
                    .padding(10)
            }
        }
        .background(Theme.raised, in: RoundedRectangle(cornerRadius: 4, style: .continuous))
    }

    private var displayText: String {
        guard text.count > Self.displayLimit else { return text }
        return String(text.prefix(Self.displayLimit)) + "\n… " + L10n.format("(%lld more characters)", text.count - Self.displayLimit)
    }
}

/// What the step is called: "Web search" or "Chart", not the tool's function name
/// (`web_search`, `generate_chart`). A tool the app has no word for (one of Google's, a personal
/// or community tool) is shown by its own name with the underscores taken out: `gmail_search`
/// reads "Gmail search". Today's rows and outcomes name a run's steps the same way.
func stepLabel(_ name: String) -> String {
    switch name {
    case "web_search": return L10n.string("Web search")
    case "bash": return L10n.string("Command")
    case "run_python": return L10n.string("Code")
    case "read_file", "read_document": return L10n.string("Read a file")
    case "write_file": return L10n.string("File")
    case "generate_pdf": return "PDF"
    case "fetch_url": return L10n.string("Web page")
    case "download_file": return L10n.string("Download")
    case "browser": return L10n.string("Browser")
    case "generate_chart": return L10n.string("Chart")
    case "weather_forecast": return L10n.string("Weather")
    case "show_map": return L10n.string("Map")
    case "show_recipe": return L10n.string("Recipe")
    case "plan_trip": return L10n.string("Route")
    case "compare_stocks": return L10n.string("Stocks")
    case "search_products": return L10n.string("Products")
    case "search_flights": return L10n.string("Flights")
    case "ask_user": return L10n.string("Question")
    case "remember", "forget", "recall": return L10n.string("Memory")
    default:
        let words = name.replacingOccurrences(of: "_", with: " ")
        return words.prefix(1).uppercased() + words.dropFirst()
    }
}
