import SwiftUI
import UIKit

/// Settings → Memory → Graph: what Cedar remembers as a network, as the web's Graph tab draws it
/// (`chat/static/memory-graph.js`). Every memory is a mark, and a line joins two that came from
/// the same conversation, share a topic, were used together, or replaced one another.
///
/// - Colour and shape say which list a memory is in: about you (a circle), a conversation (a
///   square), a way of working (a diamond). Size is its rank. A pinned memory wears a ring; an
///   archived one is hollow.
/// - The buttons above the picture hide and show each kind of mark and line; *Include the
///   archive* adds what was replaced or archived.
/// - A tap on a mark chooses it: what it is linked to lights up and is named, and the memory
///   shows under the picture with its actions and the list of what it is linked to and why. A
///   tap on the background lets go of it.
/// - A mark dragged pulls what it is linked to along and settles back when let go; the
///   background is dragged to move the picture and pinched to zoom. Until then the view follows
///   the memories as they settle, and the button in the corner goes back to that.
///
/// With Reduce Motion on, the picture is drawn at rest and only moves by hand.
struct MemoryGraphView: View {
    @Environment(AppModel.self) private var app
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @Environment(\.colorScheme) private var colorScheme
    @State private var stage = MemoryGraphStage()
    @State private var graph: MemoryGraph?
    @State private var loadError: String?
    @State private var actionError: String?
    @State private var archived = false
    /// Bumped after a memory was changed here, to read the graph again.
    @State private var reload = 0

    var body: some View {
        VStack(spacing: 0) {
            if let loadError {
                Label(loadError, systemImage: "exclamationmark.triangle")
                    .foregroundStyle(Theme.muted)
                    .font(.cedar(.footnote))
                    .padding()
            }
            if let graph {
                if graph.supported {
                    loaded(graph)
                } else {
                    ContentUnavailableView("Graph", systemImage: "point.3.connected.trianglepath.dotted",
                                           description: Text("This Cedar server can't draw memory as a graph yet. Update it to see one."))
                }
            } else if loadError == nil {
                ProgressView().frame(maxWidth: .infinity, maxHeight: .infinity)
            } else {
                Spacer()
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background(Theme.canvas)
        .navigationTitle("Graph")
        .navigationBarTitleDisplayMode(.inline)
        .task(id: [archived ? 1 : 0, reload]) { await load() }
        .onDisappear { stage.rest() }
        .alert("Could Not Do That", isPresented: Binding(
            get: { actionError != nil },
            set: { if !$0 { actionError = nil } }
        )) {
            Button("OK", role: .cancel) {}
        } message: {
            Text(actionError ?? "")
        }
    }

    @ViewBuilder
    private func loaded(_ graph: MemoryGraph) -> some View {
        HStack {
            Text(verbatim: L10n.format("Memories: %lld · Links: %lld", graph.nodes.count, graph.edges.count))
                .font(.cedar(.footnote))
                .foregroundStyle(Theme.muted)
            Spacer()
            Toggle("Include the archive", isOn: $archived)
                .toggleStyle(.button)
                .font(.cedar(.footnote))
        }
        .padding(.horizontal)
        .padding(.vertical, 6)
        if graph.nodes.isEmpty {
            note(L10n.string("Nothing to draw yet. Once Cedar remembers a few things, they appear here with what links them."))
            Spacer()
        } else {
            if graph.leftOut > 0 {
                note(L10n.format("Showing the %lld memories that weigh most, of %lld.", graph.nodes.count, graph.total))
            }
            legend(graph)
            picture(graph)
            if let item = graph.nodes.first(where: { $0.id == stage.selected }) {
                Divider()
                // As tall as what it says, and scrolling once that is more than its share.
                ViewThatFits(in: .vertical) {
                    chosen(item, links: graph.links(of: item.id))
                    ScrollView { chosen(item, links: graph.links(of: item.id)) }
                }
                .frame(maxHeight: 300)
            } else {
                note(L10n.string("Every memory is a mark; a line joins two that came from the same conversation, share a topic, were used together, or replaced one another. Bigger marks weigh more when Cedar decides what to recall. Choose one to see it and what it is linked to."))
            }
        }
    }

    private func note(_ text: String) -> some View {
        Text(verbatim: text)
            .font(.cedar(.footnote))
            .foregroundStyle(Theme.muted)
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(.horizontal)
            .padding(.vertical, 6)
    }

    // MARK: The legend

    /// What the marks and lines mean, each a switch that hides and shows its kind.
    private func legend(_ graph: MemoryGraph) -> some View {
        let palette = MemoryGraphPalette(dark: colorScheme == .dark)
        let kinds = ["conversation", "topic", "recalled", "superseded", "merged"].filter { kind in
            graph.edges.contains { $0.kind == kind }
        }
        return ScrollView(.horizontal, showsIndicators: false) {
            HStack(spacing: 8) {
                ForEach(MemoryGroup.allCases, id: \.self) { group in
                    let count = graph.nodes.filter { MemoryGroup(of: $0) == group }.count
                    if count > 0 {
                        key(MemoryGraphStage.key(group), label: "\(groupLabel(group)) \(count)") {
                            MemoryGraphSwatch(group: group, palette: palette)
                        }
                    }
                }
                ForEach(kinds, id: \.self) { kind in
                    key(MemoryGraphStage.key(edge: kind), label: edgeLabel(kind)) {
                        Canvas { context, size in
                            let directed = kind == "superseded" || kind == "merged"
                            let line = MemoryGraphScene.Line(from: CGPoint(x: 1, y: size.height / 2),
                                                             to: CGPoint(x: directed ? size.width - 7 : size.width - 1, y: size.height / 2),
                                                             kind: kind, weight: 1, directed: directed, color: palette.edge)
                            MemoryGraphScene.draw(line, mark: 1, in: &context)
                        }
                        .frame(width: 22, height: 10)
                    }
                }
            }
            .padding(.horizontal)
        }
        .padding(.bottom, 6)
    }

    private func key<Sample: View>(_ key: String, label: String, @ViewBuilder sample: () -> Sample) -> some View {
        let on = !stage.hidden.contains(key)
        return Button {
            stage.toggle(key)
        } label: {
            HStack(spacing: 6) {
                sample()
                Text(verbatim: label).strikethrough(!on)
            }
            .font(.cedar(.footnote))
            .foregroundStyle(on ? Theme.ink : Theme.muted)
            .padding(.horizontal, 10)
            .padding(.vertical, 6)
            .background(Theme.surface, in: RoundedRectangle(cornerRadius: 3))
            .overlay(RoundedRectangle(cornerRadius: 3).stroke(Theme.line))
            .opacity(on ? 1 : 0.6)
        }
        .buttonStyle(.plain)
        .accessibilityAddTraits(on ? .isSelected : [])
    }

    private func groupLabel(_ group: MemoryGroup) -> String {
        switch group {
        case .about: return L10n.string("About You")
        case .episodes: return L10n.string("Conversations")
        case .procedures: return L10n.string("Ways of Working")
        }
    }

    private func edgeLabel(_ kind: String) -> String {
        switch kind {
        case "topic": return L10n.string("Shared topic")
        case "recalled": return L10n.string("Used together")
        case "superseded": return L10n.string("Replaced by")
        case "merged": return L10n.string("Merged into")
        default: return L10n.string("Same conversation")
        }
    }

    // MARK: The picture

    private func picture(_ graph: MemoryGraph) -> some View {
        GeometryReader { geo in
            MemoryGraphCanvas(stage: stage, palette: MemoryGraphPalette(dark: colorScheme == .dark))
                .contentShape(Rectangle())
                .gesture(
                    DragGesture(minimumDistance: 0)
                        .onChanged { stage.touch(at: $0.location, start: $0.startLocation) }
                        .onEnded { _ in stage.lift() }
                        .simultaneously(with: MagnifyGesture()
                            .onChanged { stage.pinch($0.magnification, around: $0.startLocation) }
                            .onEnded { _ in stage.pinchEnded() })
                )
                .onAppear { stage.resize(geo.size) }
                .onChange(of: geo.size) { stage.resize(geo.size) }
        }
        .accessibilityElement()
        .accessibilityLabel(Text(verbatim: L10n.format("Memory graph: %lld memories, %lld links", graph.nodes.count, graph.edges.count)))
        .background(Theme.surface)
        .clipShape(RoundedRectangle(cornerRadius: 4))
        .overlay(RoundedRectangle(cornerRadius: 4).stroke(Theme.line))
        .overlay(alignment: .bottomTrailing) {
            Button {
                stage.fit()
            } label: {
                Image(systemName: "arrow.up.left.and.arrow.down.right")
                    .font(.cedar(.footnote, .semibold))
                    .frame(width: 34, height: 34)
                    .background(Theme.raised, in: RoundedRectangle(cornerRadius: 4))
            }
            .buttonStyle(.plain)
            .foregroundStyle(Theme.ink)
            .accessibilityLabel(Text("Show everything"))
            .padding(8)
        }
        .padding(.horizontal)
        .padding(.bottom, 8)
    }

    // MARK: The chosen memory

    /// The chosen memory under the picture: its text and where it came from, its actions, and
    /// what it is linked to and why.
    private func chosen(_ item: MemoryItem, links: [MemoryGraph.Link]) -> some View {
        let palette = MemoryGraphPalette(dark: colorScheme == .dark)
        return VStack(alignment: .leading, spacing: 6) {
            HStack(spacing: 6) {
                MemoryGraphSwatch(group: MemoryGroup(of: item), palette: palette)
                Text(verbatim: item.kindLabel)
                    .font(.cedar(.caption))
                    .foregroundStyle(Theme.muted)
                if item.pinned {
                    Image(systemName: "pin.fill").font(.cedar(.caption2)).foregroundStyle(Theme.muted)
                }
                Spacer()
                Button {
                    stage.choose(nil)
                } label: {
                    Image(systemName: "xmark.circle.fill").foregroundStyle(Theme.muted)
                }
                .buttonStyle(.plain)
                .accessibilityLabel(Text("Close"))
            }
            Text(verbatim: item.text)
            if let support = item.support, support != item.text {
                Text(verbatim: L10n.format("You said: “%@”", support))
                    .font(.cedar(.footnote))
                    .foregroundStyle(Theme.muted)
                    .lineLimit(2)
            }
            if !item.topics.isEmpty {
                Text(verbatim: item.topics.joined(separator: " · "))
                    .font(.cedar(.footnote))
                    .foregroundStyle(Theme.muted)
                    .lineLimit(1)
            }
            Text(verbatim: item.detailLine)
                .font(.cedar(.footnote))
                .foregroundStyle(Theme.muted)
            ScrollView(.horizontal, showsIndicators: false) {
                HStack(spacing: 18) {
                    if let conversationId = item.conversationId {
                        Button("Open Conversation") {
                            app.showingSettings = false
                            app.selection = conversationId
                            app.compactColumn = .detail
                        }
                    }
                    if item.isActive && item.isAboutUser {
                        Button(item.pinned ? "Unpin" : "Pin") { change(item, pinned: !item.pinned) }
                    }
                    if item.isActive {
                        Button("Archive") { change(item, archived: true) }
                    } else if item.supersededBy == nil {
                        Button("Restore") { change(item, archived: false) }
                    }
                    Button("Delete", role: .destructive) { delete(item) }
                }
                .font(.cedar(.subheadline))
                .buttonStyle(.borderless)
                .padding(.vertical, 4)
            }
            if links.isEmpty {
                Text("Not linked to another memory yet.")
                    .font(.cedar(.footnote))
                    .foregroundStyle(Theme.muted)
            } else {
                Text(verbatim: L10n.format("Linked to: %lld", links.count))
                    .font(.cedar(.caption))
                    .foregroundStyle(Theme.muted)
                    .padding(.top, 2)
                ForEach(links) { link in
                    Button {
                        stage.choose(link.node.id, reveal: true)
                    } label: {
                        HStack(spacing: 8) {
                            MemoryGraphSwatch(group: MemoryGroup(of: link.node), palette: palette)
                            VStack(alignment: .leading, spacing: 1) {
                                Text(verbatim: link.node.text)
                                    .font(.cedar(.subheadline))
                                    .foregroundStyle(Theme.ink)
                                    .lineLimit(1)
                                Text(verbatim: reasons(link, from: item.id))
                                    .font(.cedar(.footnote))
                                    .foregroundStyle(Theme.muted)
                                    .lineLimit(1)
                            }
                            Spacer(minLength: 0)
                        }
                        .padding(.vertical, 3)
                        .contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                }
            }
        }
        .padding(.horizontal)
        .padding(.vertical, 10)
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    /// Why two memories are linked, in words, as seen from the memory `id`.
    private func reasons(_ link: MemoryGraph.Link, from id: String) -> String {
        var said: [String] = []
        for edge in link.edges {
            let reason: String
            switch edge.kind {
            case "topic":
                reason = L10n.format("topic: %@", edge.topics.joined(separator: ", "))
            case "recalled":
                reason = L10n.format(edge.weight == 1 ? "used together %lld time" : "used together %lld times", edge.weight)
            case "superseded":
                reason = L10n.string(edge.source == id ? "replaced by this" : "replaces this")
            case "merged":
                reason = L10n.string(edge.source == id ? "merged into this" : "took this in")
            default:
                reason = L10n.string("same conversation")
            }
            if !said.contains(reason) { said.append(reason) }
        }
        return said.joined(separator: " · ")
    }

    // MARK: Loading and changing

    private func load() async {
        stage.calm = reduceMotion
        do {
            let loaded = try await app.memoryGraph(archived: archived)
            graph = loaded
            stage.show(loaded)
            loadError = nil
        } catch is CancellationError {
        } catch let error as URLError where error.code == .cancelled {
        } catch {
            loadError = error.localizedDescription
        }
    }

    private func change(_ item: MemoryItem, pinned: Bool? = nil, archived: Bool? = nil) {
        Task {
            do {
                try await app.updateMemory(item, pinned: pinned, archived: archived)
            } catch {
                actionError = error.localizedDescription
            }
            reload += 1
        }
    }

    private func delete(_ item: MemoryItem) {
        stage.choose(nil)
        Task {
            do {
                try await app.deleteMemory(item)
            } catch {
                actionError = error.localizedDescription
            }
            reload += 1
        }
    }
}

/// The picture itself, a view of its own so that a new frame draws it again and nothing else.
private struct MemoryGraphCanvas: View {
    let stage: MemoryGraphStage
    let palette: MemoryGraphPalette

    var body: some View {
        // Made here, where a new frame is seen, and only read while drawing.
        let scene = stage.scene(palette)
        Canvas { context, _ in
            scene.draw(in: &context)
        }
    }
}

// MARK: - Colours

/// The picture's colours: the first three colours of the chart palette for the marks, stepped for light
/// and dark, grey for the lines, and the theme's for the rest.
struct MemoryGraphPalette {
    let about: Color
    let episodes: Color
    let procedures: Color
    let edge: Color
    let surface = Theme.surface
    let ink = Theme.ink
    let muted = Theme.muted

    init(dark: Bool) {
        about = dark ? Self.rgb(0xF7, 0xF6, 0xF3) : Self.rgb(0x0F, 0x14, 0x13)
        episodes = dark ? Self.rgb(0xFF, 0x7A, 0x1A) : Self.rgb(0xFF, 0x7A, 0x1A)
        procedures = dark ? Self.rgb(0x19, 0x9E, 0x70) : Self.rgb(0x1B, 0xAF, 0x7A)
        edge = (dark ? Self.rgb(0xA5, 0xAB, 0xA8) : Self.rgb(0x5B, 0x61, 0x5F)).opacity(0.5)
    }

    func color(of group: MemoryGroup) -> Color {
        switch group {
        case .about: return about
        case .episodes: return episodes
        case .procedures: return procedures
        }
    }

    private static func rgb(_ r: Int, _ g: Int, _ b: Int) -> Color {
        Color(red: Double(r) / 255, green: Double(g) / 255, blue: Double(b) / 255)
    }
}

/// A mark like the ones in the picture, for the legend and the list of links.
struct MemoryGraphSwatch: View {
    let group: MemoryGroup
    let palette: MemoryGraphPalette

    var body: some View {
        Canvas { context, size in
            let mark = MemoryGraphScene.Mark(at: CGPoint(x: size.width / 2, y: size.height / 2), radius: 5, group: group,
                                             color: palette.color(of: group), hollow: false, pinned: false, chosen: false, name: nil, main: false)
            MemoryGraphScene.draw(mark, surface: nil, ink: palette.ink, in: &context)
        }
        .frame(width: 14, height: 14)
        .accessibilityHidden(true)
    }
}

// MARK: - What is drawn

/// One frame of the picture, in the canvas's points: plain values, made by the stage and only
/// read while drawing.
struct MemoryGraphScene {
    struct Mark {
        let at: CGPoint
        let radius: Double
        let group: MemoryGroup
        let color: Color
        /// Archived or replaced: out of Cedar's prompt.
        let hollow: Bool
        let pinned: Bool
        let chosen: Bool
        /// Shown beside the mark: the chosen memory's text and that of a few it is linked to.
        let name: String?
        /// The chosen memory itself, whose name is set in ink.
        let main: Bool
    }

    struct Line {
        let from: CGPoint
        let to: CGPoint
        let kind: String
        let weight: Int
        let directed: Bool
        let color: Color
    }

    var lines: [Line] = []
    var marks: [Mark] = []
    /// How big arrowheads are drawn: their own size however far out, growing when zoomed in.
    var mark = 1.0
    var width = 0.0
    var height = 0.0
    var surface = Theme.surface
    var ink = Theme.ink
    var muted = Theme.muted

    func draw(in context: inout GraphicsContext) {
        for line in lines { Self.draw(line, mark: mark, in: &context) }
        for mark in marks { Self.draw(mark, surface: surface, ink: ink, in: &context) }
        // Names: the chosen memory's first, so it always has one.
        var taken: [CGRect] = []
        let lit = marks.filter { $0.name != nil }
        for mark in lit.filter(\.main) + lit.filter({ !$0.main }) {
            guard let name = mark.name else { continue }
            let text = context.resolve(Text(verbatim: name)
                .font(.cedar(size: 11, mark.main ? .semibold : .regular))
                .foregroundStyle(mark.main ? ink : muted))
            let measured = text.measure(in: CGSize(width: 400, height: 40))
            let w = Double(measured.width) + 6
            let h = Double(measured.height) + 2
            let x = Double(mark.at.x)
            let y = Double(mark.at.y)
            let gap = mark.radius + 5
            // Beside the mark, or under or over it: the first place that is on the picture and
            // covers neither another name nor a mark that is lit.
            let spots = [
                CGRect(x: x + gap, y: y - h / 2, width: w, height: h), CGRect(x: x - gap - w, y: y - h / 2, width: w, height: h),
                CGRect(x: x - w / 2, y: y + gap, width: w, height: h), CGRect(x: x - w / 2, y: y - gap - h, width: w, height: h),
            ]
            let free = spots.first { spot in
                Double(spot.minX) >= 0 && Double(spot.minY) >= 0 && Double(spot.maxX) <= width && Double(spot.maxY) <= height
                    && !taken.contains { $0.intersects(spot) }
                    && !lit.contains { $0.at != mark.at && spot.contains($0.at) }
            }
            // One with no room goes without; the chosen memory's is drawn all the same.
            guard let spot = free ?? (mark.main ? spots[0] : nil) else { continue }
            taken.append(spot)
            context.fill(Path(roundedRect: spot, cornerRadius: 4), with: .color(surface.opacity(0.85)))
            context.draw(text, at: CGPoint(x: Double(spot.minX) + 3, y: Double(spot.minY) + 1), anchor: .topLeading)
        }
    }

    /// A line of the graph, drawn as its kind is, with an arrowhead at its end when directed.
    static func draw(_ line: Line, mark: Double, in context: inout GraphicsContext) {
        let width: Double
        var dash: [CGFloat] = []
        switch line.kind {
        case "conversation":
            width = 1.5
        case "merged":
            width = 2
            dash = [1, 4]
        case "superseded":
            width = 1
            dash = [1, 4]
        case "recalled":
            width = 1 + Double(min(line.weight - 1, 3)) * 0.6
            dash = [5, 4]
        default:
            width = 1 + Double(min(line.weight - 1, 3)) * 0.6
        }
        var path = Path()
        path.move(to: line.from)
        path.addLine(to: line.to)
        context.stroke(path, with: .color(line.color), style: StrokeStyle(lineWidth: width, lineCap: .round, dash: dash))
        guard line.directed else { return }
        let turn = atan2(Double(line.to.y - line.from.y), Double(line.to.x - line.from.x))
        var head = Path()
        head.move(to: CGPoint(x: 0, y: -3 * mark))
        head.addLine(to: CGPoint(x: 6 * mark, y: 0))
        head.addLine(to: CGPoint(x: 0, y: 3 * mark))
        head.closeSubpath()
        let placed = head.applying(CGAffineTransform(rotationAngle: turn).concatenating(CGAffineTransform(translationX: line.to.x, y: line.to.y)))
        context.fill(placed, with: .color(line.color))
    }

    /// A circle, a square or a diamond; with a `surface` it is outlined in it, as on the picture.
    static func draw(_ mark: Mark, surface: Color?, ink: Color, in context: inout GraphicsContext) {
        let r = mark.radius
        if mark.chosen {
            let halo = Path(ellipseIn: CGRect(x: Double(mark.at.x) - r - 6, y: Double(mark.at.y) - r - 6, width: 2 * r + 12, height: 2 * r + 12))
            context.fill(halo, with: .color(mark.color.opacity(0.22)))
            context.stroke(halo, with: .color(mark.color), lineWidth: 1.5)
        }
        if mark.pinned {
            let ring = Path(ellipseIn: CGRect(x: Double(mark.at.x) - r - 3.5, y: Double(mark.at.y) - r - 3.5, width: 2 * r + 7, height: 2 * r + 7))
            context.stroke(ring, with: .color(ink), lineWidth: 1.25)
        }
        var shape: Path
        if mark.group == .about {
            shape = Path(ellipseIn: CGRect(x: Double(mark.at.x) - r, y: Double(mark.at.y) - r, width: 2 * r, height: 2 * r))
        } else {
            let side = r * 1.7
            shape = Path(roundedRect: CGRect(x: -side / 2, y: -side / 2, width: side, height: side), cornerRadius: r * 0.3)
            let turn = CGAffineTransform(rotationAngle: mark.group == .procedures ? .pi / 4 : 0)
            shape = shape.applying(turn.concatenating(CGAffineTransform(translationX: mark.at.x, y: mark.at.y)))
        }
        if mark.hollow, let surface {
            context.fill(shape, with: .color(surface))
            context.stroke(shape, with: .color(mark.color), lineWidth: 1.5)
        } else {
            context.fill(shape, with: .color(mark.color))
            if let surface { context.stroke(shape, with: .color(surface), lineWidth: 2) }
        }
    }
}

// MARK: - The picture's state

/// The picture between frames: where the forces have each mark (`layout`), the part of it in
/// view (`zoom` in points per unit of the layout, around the layout's point `cx`, `cy` in the
/// middle), what the legend hides and which memory is chosen. It lives as long as the screen,
/// so a reload (after a pin, with the archive) starts from the picture as it was and keeps the
/// view. A display link steps it while something moves, and rests otherwise.
@MainActor
@Observable
final class MemoryGraphStage {
    /// Counts the frames; the view reads it (in `scene`), so a new one draws again.
    private(set) var frame = 0
    private(set) var selected: String?
    private(set) var hidden: Set<String> = []

    /// Reduce Motion: drawn at rest, moving only by hand.
    @ObservationIgnored var calm = false
    @ObservationIgnored private var layout: MemoryGraphLayout?
    @ObservationIgnored private var places: [String: MemoryGraphLayout.Point] = [:]
    @ObservationIgnored private var width = 0.0
    @ObservationIgnored private var height = 0.0
    @ObservationIgnored private var zoom = 1.0
    @ObservationIgnored private var cx = 0.0
    @ObservationIgnored private var cy = 0.0
    @ObservationIgnored private var goalZoom = 1.0
    @ObservationIgnored private var goalX = 0.0
    @ObservationIgnored private var goalY = 0.0
    @ObservationIgnored private var fitZoom = 1.0
    /// While it holds, the view keeps the whole picture in frame as it settles; moving it by
    /// hand ends that.
    @ObservationIgnored private var follow = true
    @ObservationIgnored private var sized = false
    @ObservationIgnored private var link: CADisplayLink?
    @ObservationIgnored private var finger: Touch?
    @ObservationIgnored private var pinchZoom: Double?

    /// One finger on the picture, from down to up.
    private struct Touch {
        let start: CGPoint
        /// The mark it came down on.
        let hit: Int?
        var last: CGPoint
        var moved = false
        /// A pinch took over: it neither drags nor chooses any more.
        var spoiled = false
    }

    static func key(_ group: MemoryGroup) -> String { "g:\(group.rawValue)" }
    static func key(edge kind: String) -> String { "e:\(kind)" }

    // MARK: Frames

    private func wake() {
        frame &+= 1
        guard link == nil else { return }
        let link = CADisplayLink(target: MemoryGraphTicker(self), selector: #selector(MemoryGraphTicker.tick(_:)))
        link.add(to: .main, forMode: .common)
        self.link = link
    }

    /// Stop stepping, when the screen goes away or nothing moves any more.
    func rest() {
        link?.invalidate()
        link = nil
    }

    /// One frame: the forces, and the view gliding to its goal.
    fileprivate func step() {
        guard let layout else {
            rest()
            return
        }
        let moving = !layout.settled
        if moving { layout.tick() }
        if follow { aim() }
        var gliding = false
        if calm {
            zoom = goalZoom
            cx = goalX
            cy = goalY
        } else {
            if abs(goalZoom - zoom) > 0.002 * zoom {
                zoom += (goalZoom - zoom) * 0.16
                gliding = true
            } else {
                zoom = goalZoom
            }
            if abs(goalX - cx) * zoom > 0.05 || abs(goalY - cy) * zoom > 0.05 {
                cx += (goalX - cx) * 0.16
                cy += (goalY - cy) * 0.16
                gliding = true
            } else {
                cx = goalX
                cy = goalY
            }
        }
        frame &+= 1
        if !moving && !gliding && layout.held == nil { rest() }
    }

    /// Draw `graph`, starting from where the last picture left each memory.
    func show(_ graph: MemoryGraph) {
        if let layout { places = layout.places() }
        let next = MemoryGraphLayout(nodes: graph.nodes, edges: graph.edges, placed: places)
        layout = next
        finger = nil
        if next.index(of: selected) == nil { selected = nil }
        applyHidden(to: next)
        // A picture seen before only settles what is new in it; a new one unfolds from the middle.
        if next.known < next.nodes.count { next.heat(next.known > 0 ? 0.35 : 1) }
        if calm { next.settle() }
        if next.known == 0 { snap() }
        wake()
    }

    func resize(_ size: CGSize) {
        width = Double(size.width)
        height = Double(size.height)
        // The first size is where the view starts; later ones (the panel under it opening) glide.
        if !sized, width > 0, height > 0 {
            sized = true
            snap()
        }
        wake()
    }

    // MARK: The view

    /// Set the goal to the whole of what is shown, with room around it.
    private func aim() {
        guard let layout, width > 0, height > 0 else { return }
        let box = layout.extent()
        // Room for the marks, which keep their size however far out the view is.
        let pad = 28.0
        let w = max(box.maxX - box.minX, 120)
        let h = max(box.maxY - box.minY, 120)
        // A handful sit in the middle at about their own size rather than blown up.
        fitZoom = max(0.05, min(1.5, (width - 2 * pad) / w, (height - 2 * pad) / h))
        goalZoom = fitZoom
        goalX = (box.minX + box.maxX) / 2
        goalY = (box.minY + box.maxY) / 2
    }

    /// Go straight to the whole picture.
    private func snap() {
        follow = true
        aim()
        zoom = goalZoom
        cx = goalX
        cy = goalY
    }

    /// Show everything again, and keep doing so.
    func fit() {
        follow = true
        wake()
    }

    private func byHand() {
        follow = false
        goalZoom = zoom
        goalX = cx
        goalY = cy
    }

    private func warm(_ a: Double) {
        guard let layout else { return }
        layout.heat(a)
        if calm && layout.held == nil { layout.settle() }
        wake()
    }

    private func screen(_ i: Int, in layout: MemoryGraphLayout) -> CGPoint {
        CGPoint(x: width / 2 + (layout.x[i] - cx) * zoom, y: height / 2 + (layout.y[i] - cy) * zoom)
    }

    private func world(_ point: CGPoint) -> MemoryGraphLayout.Point {
        MemoryGraphLayout.Point(x: cx + (Double(point.x) - width / 2) / zoom, y: cy + (Double(point.y) - height / 2) / zoom)
    }

    /// How big marks are drawn, in points per unit: their own size however far out, growing
    /// when zoomed in; smaller in a crowded picture.
    private var mark: Double {
        max(1, zoom) * ((layout?.nodes.count ?? 0) > 150 ? 0.7 : 1)
    }

    // MARK: What is shown, and what is lit

    private func applyHidden(to layout: MemoryGraphLayout) {
        for (i, node) in layout.nodes.enumerated() {
            layout.active[i] = !hidden.contains(Self.key(MemoryGroup(of: node)))
        }
    }

    /// Hide or show a kind of mark or line; what is left closes up around what went.
    func toggle(_ key: String) {
        if hidden.contains(key) { hidden.remove(key) } else { hidden.insert(key) }
        if let layout { applyHidden(to: layout) }
        warm(0.4)
    }

    /// Choose the memory `id`, or none; `reveal` brings it into view when it is near the edge
    /// or out of it.
    func choose(_ id: String?, reveal: Bool = false) {
        selected = id
        if reveal, let layout, let i = layout.index(of: id), width > 0 {
            let at = screen(i, in: layout)
            let mx = width * 0.18
            let my = height * 0.18
            if Double(at.x) < mx || Double(at.x) > width - mx || Double(at.y) < my || Double(at.y) > height - my {
                follow = false
                goalZoom = zoom
                goalX = layout.x[i]
                goalY = layout.y[i]
            }
        }
        wake()
    }

    /// This frame, as plain values to draw.
    func scene(_ palette: MemoryGraphPalette) -> MemoryGraphScene {
        // Read so that every frame is drawn.
        _ = frame
        var scene = MemoryGraphScene()
        guard let layout else { return scene }
        let mark = self.mark
        scene.mark = mark
        scene.width = width
        scene.height = height
        let at = layout.nodes.indices.map { screen($0, in: layout) }
        let lit = layout.index(of: selected).flatMap { layout.active[$0] ? $0 : nil }
        var near: Set<Int> = []
        if let lit { near.insert(lit) }

        for line in layout.lines {
            guard layout.active[line.a], layout.active[line.b], !hidden.contains(Self.key(edge: line.edge.kind)) else { continue }
            let hot = lit != nil && (line.a == lit || line.b == lit)
            if hot { near.insert(line.a == lit ? line.b : line.a) }
            var color = hot ? palette.muted : palette.edge
            if !hot && line.edge.kind == "topic" { color = color.opacity(0.6) }
            // One memory lit: the rest steps back.
            if lit != nil && !hot { color = color.opacity(0.24) }
            var to = at[line.b]
            if line.edge.isDirected {
                // Stop at the edge of the mark, where the arrowhead goes.
                let dx = Double(at[line.b].x - at[line.a].x)
                let dy = Double(at[line.b].y - at[line.a].y)
                let d = max((dx * dx + dy * dy).squareRoot(), 1)
                let back = (MemoryGraphLayout.radius(layout.nodes[line.b]) + 2) * mark + 6 * mark
                to = CGPoint(x: Double(at[line.b].x) - dx / d * back, y: Double(at[line.b].y) - dy / d * back)
            }
            scene.lines.append(.init(from: at[line.a], to: to, kind: line.edge.kind, weight: line.edge.weight,
                                     directed: line.edge.isDirected, color: color))
        }

        var named = 0
        for (i, node) in layout.nodes.enumerated() where layout.active[i] {
            let isNear = near.contains(i)
            let fade = lit != nil && !isNear ? 0.22 : 1
            // Names for the chosen memory and a few of what it is linked to; the list under the
            // picture has them all.
            var name: String?
            if lit != nil, isNear, i == lit || named < 7 {
                named += 1
                name = node.text.count > 26 ? node.text.prefix(25).trimmingCharacters(in: .whitespaces) + "…" : node.text
            }
            scene.marks.append(.init(at: at[i],
                                     // The chosen mark is a little bigger.
                                     radius: MemoryGraphLayout.radius(node) * mark * (i == lit ? 1.3 : 1),
                                     group: MemoryGroup(of: node),
                                     color: palette.color(of: MemoryGroup(of: node)).opacity(fade),
                                     hollow: !node.isActive, pinned: node.pinned, chosen: node.id == selected,
                                     name: name, main: i == lit))
        }
        return scene
    }

    // MARK: Touches

    /// The mark under a finger, with room around it for a fingertip.
    private func node(at point: CGPoint) -> Int? {
        guard let layout else { return nil }
        var best: Int?
        var bestD = Double.infinity
        for i in layout.nodes.indices where layout.active[i] {
            let p = screen(i, in: layout)
            let d = hypot(Double(p.x - point.x), Double(p.y - point.y))
            let reach = max((MemoryGraphLayout.radius(layout.nodes[i]) + 6) * mark, 22)
            if d <= reach && d < bestD {
                best = i
                bestD = d
            }
        }
        return best
    }

    /// A finger on the picture moved (or came down): it drags the mark it came down on, with
    /// what that is linked to following, or else the picture.
    func touch(at point: CGPoint, start: CGPoint) {
        // A touch that never reported its end is over once another starts.
        if finger?.start != start {
            finger = Touch(start: start, hit: node(at: start), last: start, spoiled: pinchZoom != nil)
        }
        guard var now = finger, let layout else { return }
        defer { finger = now }
        if pinchZoom != nil { now.spoiled = true }
        if now.spoiled { return }
        if !now.moved, hypot(Double(point.x - start.x), Double(point.y - start.y)) > 8 {
            now.moved = true
            // The view stops following, so it does not slide away under the finger.
            byHand()
            if let hit = now.hit {
                layout.hold(hit, at: .init(x: layout.x[hit], y: layout.y[hit]))
                layout.target = 0.25
                layout.heat(0.25)
            }
        }
        if now.moved {
            if let hit = now.hit {
                layout.hold(hit, at: world(point))
            } else {
                cx -= Double(point.x - now.last.x) / zoom
                cy -= Double(point.y - now.last.y) / zoom
                byHand()
            }
            wake()
        }
        now.last = point
    }

    /// The finger came up: a mark that was dragged settles back among what it is linked to, and
    /// a touch that went nowhere chooses the mark under it, or lets go of the choice.
    func lift() {
        guard let was = finger else { return }
        finger = nil
        release()
        guard !was.moved, !was.spoiled, let layout else { return }
        choose(was.hit.map { layout.nodes[$0].id })
    }

    private func release() {
        guard let layout, layout.held != nil else { return }
        layout.hold(nil)
        layout.target = 0
        warm(0.2)
    }

    /// Two fingers: zoom around where they came down.
    func pinch(_ magnification: CGFloat, around anchor: CGPoint) {
        if pinchZoom == nil {
            pinchZoom = zoom
            // The mark is let go, and the touch that held it does nothing more.
            release()
            finger?.spoiled = true
        }
        guard let from = pinchZoom else { return }
        let fixed = world(anchor)
        zoom = min(max(from * Double(magnification), fitZoom / 2.5), max(fitZoom * 12, 4))
        cx = fixed.x - (Double(anchor.x) - width / 2) / zoom
        cy = fixed.y - (Double(anchor.y) - height / 2) / zoom
        byHand()
        wake()
    }

    func pinchEnded() {
        pinchZoom = nil
    }
}

/// What the display link calls each frame. It holds the stage weakly, so a picture that is gone
/// stops being stepped.
@MainActor
private final class MemoryGraphTicker: NSObject {
    private weak var stage: MemoryGraphStage?

    init(_ stage: MemoryGraphStage) {
        self.stage = stage
    }

    @objc func tick(_ link: CADisplayLink) {
        guard let stage else {
            link.invalidate()
            return
        }
        stage.step()
    }
}
