package dev.cedar.core

import kotlin.math.abs
import kotlin.math.hypot
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertTrue

class MemoryGraphTest {
    private fun node(id: String, kind: String, rank: Double) = MemoryItem(id = id, text = id, kind = kind, rank = rank)

    private val nodes = listOf(
        node("m1", "fact", 0.9), node("m2", "episode", 0.4), node("m3", "procedure", 1.2),
        node("m4", "preference", 0.2), node("m5", "fact", 2.0), node("m6", "episode", 0.0),
    )
    private val edges = listOf(
        MemoryGraphEdge("m1", "m2", "conversation"), MemoryGraphEdge("m2", "m3", "conversation"),
        MemoryGraphEdge("m1", "m4", "topic", 2, listOf("units", "cooking")), MemoryGraphEdge("m4", "m5", "recalled", 3),
        MemoryGraphEdge("m1", "m5", "topic", 1, listOf("units")),
        // One end is not in the picture: not drawn, and it pulls nothing.
        MemoryGraphEdge("m9", "m1", "topic"),
    )

    @Test
    fun marksLandWhereTheWebPutsThem() {
        val layout = MemoryGraphLayout(nodes, edges)
        assertEquals(0, layout.known)
        assertEquals(5, layout.lines.size)
        layout.heat(1.0)
        layout.settle()
        assertTrue(layout.settled)
        // What chat/static/memory-graph.js's layout() gives for the same graph.
        val web = listOf(23.424 to 24.374, 8.681 to -13.311, -18.595 to -39.529, -7.264 to 64.714, -31.85 to 34.641, 63.129 to -46.455)
        for ((i, at) in web.withIndex()) {
            assertTrue(abs(layout.x[i] - at.first) < 0.01 && abs(layout.y[i] - at.second) < 0.01, "m${i + 1} at ${layout.x[i]}, ${layout.y[i]}")
        }
        // No two marks overlap.
        for (i in nodes.indices) for (j in i + 1 until nodes.size) {
            val apart = hypot(layout.x[i] - layout.x[j], layout.y[i] - layout.y[j])
            assertTrue(apart >= MemoryGraphLayout.radius(nodes[i]) + MemoryGraphLayout.radius(nodes[j]), "m${i + 1} and m${j + 1} are $apart apart")
        }
        val box = layout.extent()
        assertTrue(box[0] < -31 && box[2] > 63 && box[1] < -46 && box[3] > 64)
    }

    @Test
    fun aReloadStartsFromTheLastPicture() {
        val first = MemoryGraphLayout(nodes, edges)
        first.heat(1.0)
        first.settle()
        val places = first.places()
        // The same memories again: all known, nothing to settle.
        val again = MemoryGraphLayout(nodes, edges, places)
        assertEquals(nodes.size, again.known)
        assertEquals(first.x.toList(), again.x.toList())
        assertTrue(again.settled)
        // One more, linked to m3: it starts beside it.
        val more = MemoryGraphLayout(nodes + node("m7", "fact", 0.5), edges + MemoryGraphEdge("m3", "m7", "conversation"), places)
        assertEquals(nodes.size, more.known)
        assertTrue(hypot(more.x[6] - first.x[2], more.y[6] - first.y[2]) < 12.01)
    }

    @Test
    fun aHeldMarkStaysPutAndAHiddenOneIsLeftAlone() {
        val layout = MemoryGraphLayout(nodes, edges)
        layout.heat(1.0)
        layout.settle()
        val wasX = layout.x.toList()
        layout.active[5] = false
        layout.hold(0, 200.0, 0.0)
        layout.target = 0.25
        layout.heat(0.25)
        repeat(120) { layout.tick() }
        assertEquals(200.0, layout.x[0])
        assertEquals(0.0, layout.y[0])
        // What it is linked to came along; the hidden one did not move.
        assertTrue(layout.x[1] > wasX[1] + 20)
        assertEquals(wasX[5], layout.x[5])
        assertEquals(false, layout.settled)
        layout.hold(-1)
        layout.target = 0.0
        layout.settle()
        assertTrue(layout.settled)
        assertTrue(layout.x[0] < 200.0)
        assertEquals(doubleArrayOf(0.0, 0.0, 0.0, 0.0).toList(), MemoryGraphLayout(emptyList(), emptyList()).extent().toList())
    }

    @Test
    fun marksAreSizedByRankAndGroupedByKind() {
        assertEquals(4.5, MemoryGraphLayout.radius(nodes[5]))
        assertEquals(9.0, MemoryGraphLayout.radius(nodes[0]))
        // Capped, so one heavy memory does not cover the rest.
        assertEquals(12.0, MemoryGraphLayout.radius(nodes[4]))
        assertEquals(
            listOf(MemoryGroup.ABOUT, MemoryGroup.EPISODES, MemoryGroup.PROCEDURES, MemoryGroup.ABOUT),
            nodes.take(4).map(MemoryGroup::of),
        )
    }

    @Test
    fun linksAreListedStrongestFirst() {
        val graph = MemoryGraph(supported = true, nodes = nodes, edges = edges + MemoryGraphEdge("m5", "m1", "superseded"))
        val links = graph.links("m1")
        // m5 by a topic and a replacement (2), m4 by two topics (2) but lighter, then m2; m9 is not there.
        assertEquals(listOf("m5", "m4", "m2"), links.map { it.node.id })
        assertEquals(listOf("topic", "superseded"), links[0].edges.map { it.kind })
        assertEquals(listOf(2, 2, 1), links.map { it.weight })
        assertEquals(true, links[0].edges[1].isDirected)
        assertEquals(emptyList(), graph.links("m6"))
    }
}
