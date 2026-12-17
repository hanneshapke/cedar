import XCTest
@testable import Cedar

final class MemoryGraphTests: XCTestCase {
    private func graph() throws -> MemoryGraph {
        try JSONDecoder.cedar.decode(MemoryGraph.self, from: Data("""
        {"supported":true,"total":9,"left_out":3,"nodes":[
          {"id":"m1","kind":"fact","text":"Lives in Zurich","pinned":true,"topics":["home"],"rank":0.9,"degree":3,
           "conversation_id":"c1","title":"Moving","created_at":"2026-10-29T08:00:00Z"},
          {"id":"m2","kind":"episode","text":"Talked about moving","rank":0.4,"created_at":"2026-10-29T08:00:00Z"},
          {"id":"m3","kind":"procedure","text":"Compare flats in a table","rank":1.2,"created_at":"2026-10-29T08:00:00Z"},
          {"id":"m4","kind":"preference","text":"Prefers metric units","rank":0.2,"created_at":"2026-10-29T08:00:00Z"},
          {"id":"m5","kind":"fact","text":"Has a cat","rank":2.0,"created_at":"2026-10-29T08:00:00Z"},
          {"id":"m6","kind":"episode","text":"Asked about trains","rank":0,"created_at":"2026-10-29T08:00:00Z"}],
         "edges":[
          {"source":"m1","target":"m2","kind":"conversation","weight":1},
          {"source":"m2","target":"m3","kind":"conversation","weight":1},
          {"source":"m1","target":"m4","kind":"topic","weight":2,"topics":["units","cooking"]},
          {"source":"m4","target":"m5","kind":"recalled","weight":3},
          {"source":"m1","target":"m5","kind":"topic","weight":1,"topics":["units"]},
          {"source":"m9","target":"m1","kind":"topic","weight":1}]}
        """.utf8))
    }

    func testDecodesTheGraph() throws {
        let graph = try graph()
        XCTAssertTrue(graph.supported)
        XCTAssertEqual(graph.nodes.map(\.id), ["m1", "m2", "m3", "m4", "m5", "m6"])
        XCTAssertEqual(graph.nodes[0].rank, 0.9)
        XCTAssertEqual(graph.nodes[0].topics, ["home"])
        XCTAssertEqual(graph.nodes[0].title, "Moving")
        XCTAssertEqual(graph.edges[2], MemoryGraphEdge(source: "m1", target: "m4", kind: "topic", weight: 2, topics: ["units", "cooking"]))
        XCTAssertEqual(graph.total, 9)
        XCTAssertEqual(graph.leftOut, 3)
        // A memory from the list has no rank or topics.
        XCTAssertEqual(graph.nodes[5].topics, [])
        // A cedar from before the graph, as cedar-chat reports it.
        let old = try JSONDecoder.cedar.decode(MemoryGraph.self, from: Data(#"{"supported":false,"nodes":[],"edges":[],"total":0,"left_out":0}"#.utf8))
        XCTAssertFalse(old.supported)
        XCTAssertFalse(MemoryGraph.unsupported.supported)
    }

    func testMarksLandWhereTheWebPutsThem() throws {
        let graph = try graph()
        let layout = MemoryGraphLayout(nodes: graph.nodes, edges: graph.edges)
        XCTAssertEqual(layout.known, 0)
        // The line to a memory that is not in the picture is not drawn, and pulls nothing.
        XCTAssertEqual(layout.lines.count, 5)
        layout.heat(1)
        layout.settle()
        XCTAssertTrue(layout.settled)
        // What chat/static/memory-graph.js's layout() gives for the same graph.
        let web: [(Double, Double)] = [(23.424, 24.374), (8.681, -13.311), (-18.595, -39.529), (-7.264, 64.714), (-31.85, 34.641), (63.129, -46.455)]
        for (i, at) in web.enumerated() {
            XCTAssertEqual(layout.x[i], at.0, accuracy: 0.01, "m\(i + 1)")
            XCTAssertEqual(layout.y[i], at.1, accuracy: 0.01, "m\(i + 1)")
        }
        // No two marks overlap.
        for i in graph.nodes.indices {
            for j in graph.nodes.indices where j > i {
                let apart = hypot(layout.x[i] - layout.x[j], layout.y[i] - layout.y[j])
                XCTAssertGreaterThanOrEqual(apart, MemoryGraphLayout.radius(graph.nodes[i]) + MemoryGraphLayout.radius(graph.nodes[j]))
            }
        }
        let box = layout.extent()
        XCTAssertLessThan(box.minX, -31)
        XCTAssertGreaterThan(box.maxY, 64)
    }

    func testAReloadStartsFromTheLastPicture() throws {
        let graph = try graph()
        let first = MemoryGraphLayout(nodes: graph.nodes, edges: graph.edges)
        first.heat(1)
        first.settle()
        // The same memories again: all known, nothing to settle.
        let again = MemoryGraphLayout(nodes: graph.nodes, edges: graph.edges, placed: first.places())
        XCTAssertEqual(again.known, graph.nodes.count)
        XCTAssertEqual(again.x, first.x)
        XCTAssertTrue(again.settled)
        // Without m1, and with only m2's place known: m3 starts beside m2.
        let fewer = Array(graph.nodes.dropFirst())
        let places = first.places().filter { $0.key == "m2" }
        let next = MemoryGraphLayout(nodes: fewer, edges: graph.edges, placed: places)
        XCTAssertEqual(next.known, 1)
        XCTAssertEqual(hypot(next.x[1] - first.x[1], next.y[1] - first.y[1]), 12, accuracy: 0.01)
    }

    func testAHeldMarkStaysPutAndAHiddenOneIsLeftAlone() throws {
        let graph = try graph()
        let layout = MemoryGraphLayout(nodes: graph.nodes, edges: graph.edges)
        layout.heat(1)
        layout.settle()
        let was = layout.x
        layout.active[5] = false
        layout.hold(0, at: .init(x: 200, y: 0))
        layout.target = 0.25
        layout.heat(0.25)
        for _ in 0..<120 { layout.tick() }
        XCTAssertEqual(layout.x[0], 200)
        XCTAssertEqual(layout.y[0], 0)
        // What it is linked to came along; the hidden one did not move.
        XCTAssertGreaterThan(layout.x[1], was[1] + 20)
        XCTAssertEqual(layout.x[5], was[5])
        XCTAssertFalse(layout.settled)
        layout.hold(nil)
        layout.target = 0
        layout.settle()
        XCTAssertTrue(layout.settled)
        XCTAssertLessThan(layout.x[0], 200)
        XCTAssertEqual(MemoryGraphLayout(nodes: [], edges: []).extent().maxX, 0)
    }

    func testMarksAreSizedByRankAndGroupedByKind() throws {
        let nodes = try graph().nodes
        XCTAssertEqual(MemoryGraphLayout.radius(nodes[5]), 4.5)
        XCTAssertEqual(MemoryGraphLayout.radius(nodes[0]), 9)
        // Capped, so one heavy memory does not cover the rest.
        XCTAssertEqual(MemoryGraphLayout.radius(nodes[4]), 12)
        XCTAssertEqual(nodes.prefix(4).map { MemoryGroup(of: $0) }, [.about, .episodes, .procedures, .about])
    }

    func testLinksAreListedStrongestFirst() throws {
        let graph = try graph()
        let more = MemoryGraph(supported: true, nodes: graph.nodes,
                               edges: graph.edges + [MemoryGraphEdge(source: "m5", target: "m1", kind: "superseded")], total: 6, leftOut: 0)
        let links = more.links(of: "m1")
        // m5 by a topic and a replacement (2), m4 by two topics (2) but lighter, then m2; m9 is not there.
        XCTAssertEqual(links.map(\.node.id), ["m5", "m4", "m2"])
        XCTAssertEqual(links[0].edges.map(\.kind), ["topic", "superseded"])
        XCTAssertEqual(links.map(\.weight), [2, 2, 1])
        XCTAssertTrue(links[0].edges[1].isDirected)
        XCTAssertTrue(more.links(of: "m6").isEmpty)
    }
}
