import Foundation

/// A line of the memory graph: two memories linked by what cedar already stores. `kind` is
/// `conversation` (saved in the same conversation), `topic` (sharing tags, named in `topics`),
/// `recalled` (shown together to a run), or `superseded` and `merged`, which point from the old
/// memory (`source`) to the one that replaced it (`target`). `weight` is how many tags are
/// shared, or how often the two were shown together; otherwise 1.
struct MemoryGraphEdge: Decodable, Hashable, Sendable {
    let source: String
    let target: String
    let kind: String
    let weight: Int
    let topics: [String]

    /// Drawn with an arrowhead at `target`.
    var isDirected: Bool { kind == "superseded" || kind == "merged" }

    enum CodingKeys: String, CodingKey {
        case source, target, kind, weight, topics
    }

    init(source: String, target: String, kind: String = "conversation", weight: Int = 1, topics: [String] = []) {
        self.source = source
        self.target = target
        self.kind = kind
        self.weight = weight
        self.topics = topics
    }

    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        source = try c.decode(String.self, forKey: .source)
        target = try c.decode(String.self, forKey: .target)
        kind = try c.decodeIfPresent(String.self, forKey: .kind) ?? "conversation"
        weight = try c.decodeIfPresent(Int.self, forKey: .weight) ?? 1
        topics = try c.decodeIfPresent([String].self, forKey: .topics) ?? []
    }
}

/// Memory as a network (`GET /api/memory/graph`): every memory a node, with its `rank`, and an
/// edge wherever two are linked. `total` is how many memories there were to show and `leftOut`
/// how many of them didn't fit (the ones that weigh least). `supported` is false on a cedar from
/// before the graph.
struct MemoryGraph: Decodable, Sendable {
    let supported: Bool
    let nodes: [MemoryItem]
    let edges: [MemoryGraphEdge]
    let total: Int
    let leftOut: Int

    static let unsupported = MemoryGraph(supported: false, nodes: [], edges: [], total: 0, leftOut: 0)

    enum CodingKeys: String, CodingKey {
        case supported, nodes, edges, total
        case leftOut = "left_out"
    }

    init(supported: Bool, nodes: [MemoryItem], edges: [MemoryGraphEdge], total: Int, leftOut: Int) {
        self.supported = supported
        self.nodes = nodes
        self.edges = edges
        self.total = total
        self.leftOut = leftOut
    }

    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        supported = try c.decodeIfPresent(Bool.self, forKey: .supported) ?? false
        nodes = try c.decodeIfPresent([MemoryItem].self, forKey: .nodes) ?? []
        edges = try c.decodeIfPresent([MemoryGraphEdge].self, forKey: .edges) ?? []
        total = try c.decodeIfPresent(Int.self, forKey: .total) ?? 0
        leftOut = try c.decodeIfPresent(Int.self, forKey: .leftOut) ?? 0
    }

    /// One memory another is linked to: the lines between the two and what they weigh together.
    struct Link: Identifiable, Sendable {
        let node: MemoryItem
        let edges: [MemoryGraphEdge]
        let weight: Int

        var id: String { node.id }
    }

    /// What the memory `id` is linked to, strongest first.
    func links(of id: String) -> [Link] {
        let byId = Dictionary(nodes.map { ($0.id, $0) }, uniquingKeysWith: { first, _ in first })
        var order: [String] = []
        var found: [String: [MemoryGraphEdge]] = [:]
        for edge in edges where edge.source == id || edge.target == id {
            let other = edge.source == id ? edge.target : edge.source
            guard other != id, byId[other] != nil else { continue }
            if found[other] == nil { order.append(other) }
            found[other, default: []].append(edge)
        }
        let links = order.compactMap { other -> Link? in
            guard let node = byId[other], let lines = found[other] else { return nil }
            return Link(node: node, edges: lines, weight: lines.reduce(0) { $0 + $1.weight })
        }
        // Stable, so equals stay in the order the server sent them.
        return links.enumerated().sorted { a, b in
            if a.element.weight != b.element.weight { return a.element.weight > b.element.weight }
            if a.element.node.rank != b.element.node.rank { return a.element.node.rank > b.element.node.rank }
            return a.offset < b.offset
        }.map(\.element)
    }
}

/// Which of the three lists a memory is in; the graph gives each its own colour and shape.
enum MemoryGroup: String, CaseIterable, Sendable {
    /// What is about the user: a circle.
    case about
    /// A past conversation: a square.
    case episodes
    /// A way of working: a diamond.
    case procedures

    init(of item: MemoryItem) {
        switch item.kind {
        case "episode": self = .episodes
        case "procedure": self = .procedures
        default: self = .about
        }
    }
}

/// Where the memory graph's marks go, as the web's `memory-graph.js` works it out, so the same
/// graph makes the same picture everywhere. Every mark pushes the others away, a line pulls the
/// two it joins together, a weak pull to the middle keeps the unlinked from drifting off, and no
/// two marks overlap. It is worked one `tick` at a time, so the picture can be watched settling
/// and pulled about: `alpha` is its heat, which cools as it settles; at rest nothing moves until
/// something warms it (`heat`). The same graph starts from the same places, and so ends in them.
///
/// `placed` is where memories were in the last picture, by id: those start there, and a memory
/// new to the picture starts beside what it is linked to, so nothing jumps on a reload.
final class MemoryGraphLayout {
    struct Point: Equatable, Sendable {
        var x: Double
        var y: Double
    }

    /// A line both of whose ends are in the picture, with the places of its ends in `nodes`.
    struct Line: Sendable {
        let edge: MemoryGraphEdge
        let a: Int
        let b: Int
    }

    private struct Spring {
        let a: Int
        let b: Int
        let strength: Double
        let bias: Double
        let length: Double
    }

    let nodes: [MemoryItem]
    let lines: [Line]
    private let index: [String: Int]
    private let springs: [Spring]
    private let size: [Double]

    private(set) var x: [Double]
    private(set) var y: [Double]
    private var vx: [Double]
    private var vy: [Double]

    /// What is hidden neither pushes nor pulls, and stays where it is.
    var active: [Bool]
    /// The mark a finger holds, which stays under it whatever the forces say; `nil` for none.
    private(set) var held: Int?
    private(set) var alpha = 0.0
    /// The heat it cools down to: above zero while a mark is dragged, so the rest keeps following.
    var target = 0.0
    /// How many of the memories had a place in the last picture.
    let known: Int

    var settled: Bool { alpha < 0.004 && target == 0 }

    private static let goldenAngle = 2.399963
    private static let charge = -75.0
    private static let gravity = 0.05

    /// A mark's radius: its rank, how much the memory weighs when Cedar decides what to recall.
    static func radius(_ node: MemoryItem) -> Double {
        4.5 + 5 * min(max(node.rank, 0), 1.5)
    }

    init(nodes: [MemoryItem], edges: [MemoryGraphEdge], placed: [String: Point] = [:]) {
        let n = nodes.count
        var index: [String: Int] = [:]
        for (i, node) in nodes.enumerated() where index[node.id] == nil { index[node.id] = i }
        let lines = edges.compactMap { edge -> Line? in
            guard let a = index[edge.source], let b = index[edge.target], a != b else { return nil }
            return Line(edge: edge, a: a, b: b)
        }
        var degree = [Int](repeating: 0, count: n)
        var near = [[Int]](repeating: [], count: n)
        for line in lines {
            degree[line.a] += 1
            degree[line.b] += 1
            near[line.a].append(line.b)
            near[line.b].append(line.a)
        }
        springs = lines.map { line in
            let topic = line.edge.kind == "topic"
            // A hub's lines each pull less, so it does not crush what hangs off it.
            return Spring(a: line.a, b: line.b,
                          strength: (topic ? 0.5 : 1) / Double(min(degree[line.a], degree[line.b])),
                          bias: Double(degree[line.a]) / Double(degree[line.a] + degree[line.b]),
                          length: topic ? 46 : 34)
        }
        var x = [Double](repeating: 0, count: n)
        var y = [Double](repeating: 0, count: n)
        var seen = 0
        for i in 0..<n {
            let turn = Double(i) * Self.goldenAngle
            if let was = placed[nodes[i].id] {
                seen += 1
                x[i] = was.x
                y[i] = was.y
                continue
            }
            let by = near[i].compactMap { placed[nodes[$0].id] }
            if !by.isEmpty {
                x[i] = by.reduce(0) { $0 + $1.x } / Double(by.count) + 12 * cos(turn)
                y[i] = by.reduce(0) { $0 + $1.y } / Double(by.count) + 12 * sin(turn)
            } else {
                // A tight sunflower spiral that the forces open out: spread, and the same for the same graph.
                let r = 9 * (Double(i) + 0.5).squareRoot()
                x[i] = r * cos(turn)
                y[i] = r * sin(turn)
            }
        }
        self.nodes = nodes
        self.lines = lines
        self.index = index
        self.size = nodes.map { Self.radius($0) + 3 }
        self.x = x
        self.y = y
        self.vx = [Double](repeating: 0, count: n)
        self.vy = [Double](repeating: 0, count: n)
        self.active = [Bool](repeating: true, count: n)
        self.known = seen
    }

    /// Warm the picture up to `a`, so it moves again.
    func heat(_ a: Double) {
        alpha = max(alpha, a)
    }

    /// Hold the mark `i` at a place, or let go of it with `nil`.
    func hold(_ i: Int?, at point: Point = Point(x: 0, y: 0)) {
        guard let i, nodes.indices.contains(i) else {
            held = nil
            return
        }
        held = i
        x[i] = point.x
        y[i] = point.y
        vx[i] = 0
        vy[i] = 0
    }

    /// One step of the forces.
    func tick() {
        let n = nodes.count
        let alpha = alpha
        let fixed = held.map { Point(x: x[$0], y: y[$0]) }
        for i in 0..<n where active[i] {
            for j in (i + 1)..<max(n, i + 1) where active[j] {
                var dx = x[j] - x[i]
                var dy = y[j] - y[i]
                var d2 = dx * dx + dy * dy
                if d2 < 1e-4 {
                    dx = 0.01 * Double(i % 7 - 3) + 0.003
                    dy = 0.01 * Double(j % 5 - 2) + 0.002
                    d2 = dx * dx + dy * dy
                }
                // Push apart, weaker with distance, and not at all from far off, which would
                // send the unlinked to the rim.
                if d2 > 90000 { continue }
                let f = (Self.charge * alpha) / max(d2, 25)
                vx[i] += dx * f
                vy[i] += dy * f
                vx[j] -= dx * f
                vy[j] -= dy * f
                // And never on top of each other.
                let r = size[i] + size[j]
                if d2 < r * r {
                    let d = d2.squareRoot()
                    let push = ((r - d) / d) * 0.35
                    vx[i] -= dx * push
                    vy[i] -= dy * push
                    vx[j] += dx * push
                    vy[j] += dy * push
                }
            }
        }
        for l in springs where active[l.a] && active[l.b] {
            var dx = x[l.b] + vx[l.b] - x[l.a] - vx[l.a]
            var dy = y[l.b] + vy[l.b] - y[l.a] - vy[l.a]
            if dx == 0 { dx = 0.01 }
            if dy == 0 { dy = 0.01 }
            let d = (dx * dx + dy * dy).squareRoot()
            let f = ((d - l.length) / d) * alpha * l.strength
            vx[l.b] -= dx * f * l.bias
            vy[l.b] -= dy * f * l.bias
            vx[l.a] += dx * f * (1 - l.bias)
            vy[l.a] += dy * f * (1 - l.bias)
        }
        for i in 0..<n {
            if i == held, let fixed {
                x[i] = fixed.x
                y[i] = fixed.y
                vx[i] = 0
                vy[i] = 0
                continue
            }
            if !active[i] {
                vx[i] = 0
                vy[i] = 0
                continue
            }
            vx[i] = (vx[i] - x[i] * Self.gravity * alpha) * 0.6
            vy[i] = (vy[i] - y[i] * Self.gravity * alpha) * 0.6
            x[i] += vx[i]
            y[i] += vy[i]
        }
        self.alpha += (target - alpha) * 0.025
    }

    /// Run until it is at rest, without drawing in between.
    func settle(most: Int = 400) {
        var k = 0
        while k < most && !settled {
            tick()
            k += 1
        }
        if target == 0 && settled { alpha = 0 }
    }

    /// The place of the memory `id` in `nodes`.
    func index(of id: String?) -> Int? {
        id.flatMap { index[$0] }
    }

    /// Where every memory is now, by id, for the next picture to start from.
    func places() -> [String: Point] {
        var places: [String: Point] = [:]
        for (i, node) in nodes.enumerated() { places[node.id] = Point(x: x[i], y: y[i]) }
        return places
    }

    /// The box around the marks that are shown; all zero when none is.
    func extent() -> (minX: Double, minY: Double, maxX: Double, maxY: Double) {
        var box = (minX: Double.infinity, minY: Double.infinity, maxX: -Double.infinity, maxY: -Double.infinity)
        for i in nodes.indices where active[i] {
            box.minX = min(box.minX, x[i])
            box.maxX = max(box.maxX, x[i])
            box.minY = min(box.minY, y[i])
            box.maxY = max(box.maxY, y[i])
        }
        return box.minX == .infinity ? (0, 0, 0, 0) : box
    }
}
