import SwiftUI

/// A `show_recipe` card: the photo, the times, the ingredients as a checklist, and the steps to
/// work through one after another.
struct RecipeCardView: View {
    let card: RecipeCard
    @State private var got: Set<Int> = []
    @State private var done: Set<Int> = []

    /// The first step not done yet, or `nil` when all are.
    private var current: Int? { card.steps.indices.first { !done.contains($0) } }

    var body: some View {
        VStack(alignment: .leading, spacing: 14) {
            header
            if !card.facts.isEmpty {
                ScrollView(.horizontal, showsIndicators: false) {
                    HStack(spacing: 6) {
                        ForEach(card.facts, id: \.self) { fact in
                            HStack(spacing: 4) {
                                Text(L10n.string(fact.label)).foregroundStyle(Theme.muted)
                                Text(fact.value).fontWeight(.medium)
                            }
                            .font(.cedar(.caption))
                            .padding(.horizontal, 9)
                            .padding(.vertical, 5)
                            .background(Color(.tertiarySystemFill), in: RoundedRectangle(cornerRadius: 3))
                        }
                    }
                }
            }
            if let description = card.description {
                Text(description).font(.cedar(.subheadline)).foregroundStyle(Theme.muted)
            }
            ingredients
            steps
            if !card.tips.isEmpty {
                VStack(alignment: .leading, spacing: 6) {
                    CardLabel(card.tips.count == 1 ? "Tip" : "Tips")
                    ForEach(card.tips, id: \.self) { tip in
                        Label(tip, systemImage: "lightbulb")
                            .font(.cedar(.subheadline))
                    }
                }
                .padding(12)
                .frame(maxWidth: .infinity, alignment: .leading)
                .background(Color.accentColor.opacity(0.08), in: RoundedRectangle(cornerRadius: 4))
            }
        }
        .cardStyle()
    }

    // MARK: Header

    @ViewBuilder private var header: some View {
        if let photo = card.photo {
            AsyncImage(url: photo.url) { phase in
                switch phase {
                case .success(let image):
                    VStack(alignment: .leading, spacing: 4) {
                        image
                            .resizable()
                            .scaledToFill()
                            .frame(height: 190)
                            .frame(maxWidth: .infinity)
                            .clipped()
                            .overlay(alignment: .bottomLeading) {
                                LinearGradient(colors: [.clear, .black.opacity(0.7)], startPoint: .center, endPoint: .bottom)
                                    .overlay(alignment: .bottomLeading) {
                                        title.foregroundStyle(.white).padding(12)
                                    }
                            }
                            .clipShape(RoundedRectangle(cornerRadius: 4))
                            .accessibilityElement(children: .combine)
                        credit(photo)
                    }
                case .failure:
                    title
                default:
                    RoundedRectangle(cornerRadius: 4)
                        .fill(Color(.tertiarySystemFill))
                        .frame(height: 190)
                        .overlay(alignment: .bottomLeading) { title.padding(12) }
                }
            }
        } else {
            title
        }
    }

    private var title: some View {
        Text(card.title)
            .font(.cedar(.title3, .semibold))
            .accessibilityAddTraits(.isHeader)
    }

    @ViewBuilder private func credit(_ photo: RecipeCard.Photo) -> some View {
        let text = Text("Photo: \(photo.source)").font(.cedar(.caption2)).foregroundStyle(Theme.muted)
        if let page = photo.pageURL {
            Link(destination: page) { text }
        } else {
            text
        }
    }

    // MARK: Ingredients

    private var ingredients: some View {
        VStack(alignment: .leading, spacing: 8) {
            CardLabel("Ingredients")
            ForEach(Array(card.ingredients.enumerated()), id: \.offset) { index, ingredient in
                let checked = got.contains(index)
                Button {
                    if checked { got.remove(index) } else { got.insert(index) }
                } label: {
                    HStack(alignment: .firstTextBaseline, spacing: 8) {
                        Image(systemName: checked ? "checkmark.circle.fill" : "circle")
                            .foregroundStyle(checked ? Color.accentColor : Theme.muted)
                        Group {
                            if let quantity = ingredient.quantity {
                                Text(quantity).fontWeight(.semibold) + Text(verbatim: " ") + Text(ingredient.item)
                            } else {
                                Text(ingredient.item)
                            }
                        }
                        .font(.cedar(.subheadline))
                        .strikethrough(checked)
                        .foregroundStyle(checked ? Theme.muted : Theme.ink)
                        .multilineTextAlignment(.leading)
                        Spacer(minLength: 0)
                    }
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityAddTraits(checked ? .isSelected : [])
            }
        }
    }

    // MARK: Steps

    private var steps: some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack {
                CardLabel("Steps")
                Spacer()
                Text(progress)
                    .font(.cedar(.caption))
                    .foregroundStyle(Theme.muted)
            }
            ForEach(Array(card.steps.enumerated()), id: \.offset) { index, step in
                stepRow(index: index, step: step)
            }
            Button {
                withAnimation(Animation.snappy.unlessReduced) {
                    if let current { done.insert(current) } else { done.removeAll() }
                }
            } label: {
                Text(nextLabel).frame(maxWidth: .infinity)
            }
            .buttonStyle(.borderedProminent)
            // Done: a quiet grey to start over. Otherwise the primary colours, so the label reads
            // on the fill (the system draws it white, which the paper of dark mode doesn't carry).
            .tint(current == nil ? Color.secondary : Theme.primaryFill)
            .foregroundStyle(current == nil ? Color.white : Theme.primaryInk)
        }
    }

    /// How many steps there are, or how many are done.
    private var progress: LocalizedStringKey {
        let count = card.steps.count
        if !done.isEmpty { return "\(done.count) of \(count) done" }
        return count == 1 ? "\(count) step" : "\(count) steps"
    }

    private var nextLabel: String {
        guard let current else { return L10n.string("All done. Start over") }
        return current == card.steps.count - 1 ? L10n.string("Finish") : L10n.format("Done with step %lld", current + 1)
    }

    private func stepRow(index: Int, step: RecipeCard.Step) -> some View {
        let isDone = done.contains(index)
        let isCurrent = index == current
        return HStack(alignment: .top, spacing: 10) {
            Button {
                withAnimation(Animation.snappy.unlessReduced) {
                    if isDone { done.remove(index) } else { done.insert(index) }
                }
            } label: {
                ZStack {
                    Circle()
                        .fill(isDone ? Color.accentColor : isCurrent ? Color.accentColor.opacity(0.15) : Color(.tertiarySystemFill))
                    if isDone {
                        Image(systemName: "checkmark").font(.cedar(.caption, .bold)).foregroundStyle(Theme.onAccent)
                    } else {
                        Text(verbatim: "\(index + 1)").font(.cedar(.caption, .bold))
                            .foregroundStyle(isCurrent ? Color.accentColor : Theme.muted)
                    }
                }
                .frame(width: 26, height: 26)
            }
            .buttonStyle(.plain)
            .accessibilityLabel(isDone ? "Step \(index + 1): done, mark as not done" : "Step \(index + 1): mark as done")
            VStack(alignment: .leading, spacing: 3) {
                if step.title != nil || step.duration != nil {
                    HStack(spacing: 8) {
                        if let title = step.title {
                            Text(title).font(.cedar(.subheadline, .semibold))
                        }
                        if let duration = step.duration {
                            Label(duration, systemImage: "clock")
                                .font(.cedar(.caption))
                                .foregroundStyle(Theme.muted)
                        }
                    }
                }
                Text(step.text)
                    .font(.cedar(.subheadline))
                    .foregroundStyle(isDone ? Theme.muted : Theme.ink)
                    .fixedSize(horizontal: false, vertical: true)
            }
            .opacity(isDone ? 0.7 : 1)
        }
    }
}
