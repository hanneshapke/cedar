package dev.cedar.core

import kotlinx.serialization.SerialName
import kotlinx.serialization.Serializable
import kotlin.math.cos
import kotlin.math.max
import kotlin.math.min
import kotlin.math.sin
import kotlin.math.sqrt

/**
 * A line of the memory graph: two memories linked by what cedar already stores. `kind` is
 * `conversation` (saved in the same conversation), `topic` (sharing tags, named in `topics`),
 * `recalled` (shown together to a run), or `superseded` and `merged`, which point from the old
 * memory (`source`) to the one that replaced it (`target`). `weight` is how many tags are shared,
 * or how often the two were shown together; otherwise 1.
 */
@Serializable
data class MemoryGraphEdge(
    val source: String,
    val target: String,
    val kind: String = "conversation",
    val weight: Int = 1,
    val topics: List<String> = emptyList(),
) {
    /** Drawn with an arrowhead at `target`. */
    val isDirected: Boolean get() = kind == "superseded" || kind == "merged"
}

/**
 * Memory as a network (`GET /api/memory/graph`): every memory a node, with its `rank`, and an
 * edge wherever two are linked. `total` is how many memories there were to show and `leftOut`
 * how many of them didn't fit (the ones that weigh least). `supported` is false on a cedar from
 * before the graph.
 */
@Serializable
data class MemoryGraph(
    val supported: Boolean = false,
    val nodes: List<MemoryItem> = emptyList(),
    val edges: List<MemoryGraphEdge> = emptyList(),
    val total: Int = 0,
    @SerialName("left_out") val leftOut: Int = 0,
) {
    /** One memory `id` is linked to: the lines between the two and what they weigh together. */
    data class Link(val node: MemoryItem, val edges: List<MemoryGraphEdge>, val weight: Int)

    /** What the memory `id` is linked to, strongest first. */
    fun links(id: String): List<Link> {
        val byId = nodes.associateBy { it.id }
        val found = LinkedHashMap<String, MutableList<MemoryGraphEdge>>()
        for (e in edges) {
            if (e.source != id && e.target != id) continue
            val other = if (e.source == id) e.target else e.source
            if (other == id || other !in byId) continue
            found.getOrPut(other) { mutableListOf() }.add(e)
        }
        return found.map { (other, lines) -> Link(byId.getValue(other), lines, lines.sumOf { it.weight }) }
            .sortedWith(compareByDescending<Link> { it.weight }.thenByDescending { it.node.rank })
    }
}

/** Which of the three lists a memory is in; the graph gives each its own colour and shape. */
enum class MemoryGroup {
    /** What is about the user: a circle. */
    ABOUT,

    /** A past conversation: a square. */
    EPISODES,

    /** A way of working: a diamond. */
    PROCEDURES;

    companion object {
        fun of(item: MemoryItem): MemoryGroup = when (item.kind) {
            "episode" -> EPISODES
            "procedure" -> PROCEDURES
            else -> ABOUT
        }
    }
}

/**
 * Where the memory graph's marks go, as the web's `memory-graph.js` works it out, so the same
 * graph makes the same picture everywhere. Every mark pushes the others away, a line pulls the
 * two it joins together, a weak pull to the middle keeps the unlinked from drifting off, and no
 * two marks overlap. It is worked one [tick] at a time, so the picture can be watched settling
 * and pulled about: [alpha] is its heat, which cools as it settles; at rest nothing moves until
 * something warms it ([heat]). The same graph starts from the same places, and so ends in them.
 *
 * `placed` is where memories were in the last picture, by id: those start there, and a memory
 * new to the picture starts beside what it is linked to, so nothing jumps on a reload.
 */
class MemoryGraphLayout(
    val nodes: List<MemoryItem>,
    edges: List<MemoryGraphEdge>,
    placed: Map<String, Pair<Double, Double>> = emptyMap(),
) {
    private class Spring(val a: Int, val b: Int, val strength: Double, val bias: Double, val length: Double)

    private val index: Map<String, Int> = nodes.withIndex().associate { (i, node) -> node.id to i }
    private val n = nodes.size

    /** The lines both of whose ends are in the picture, with the places of their ends in [nodes]. */
    val lines: List<Triple<MemoryGraphEdge, Int, Int>> = edges.mapNotNull { e ->
        val a = index[e.source]
        val b = index[e.target]
        if (a == null || b == null || a == b) null else Triple(e, a, b)
    }
    private val springs: List<Spring>
    private val size = DoubleArray(n) { radius(nodes[it]) + 3 }

    val x = DoubleArray(n)
    val y = DoubleArray(n)
    private val vx = DoubleArray(n)
    private val vy = DoubleArray(n)

    /** What is hidden neither pushes nor pulls, and stays where it is. */
    val active = BooleanArray(n) { true }

    /** The mark a finger holds, which stays under it whatever the forces say; -1 for none. */
    var held = -1
        private set
    var alpha = 0.0
        private set

    /** The heat it cools down to: above zero while a mark is dragged, so the rest keeps following. */
    var target = 0.0

    /** How many of the memories had a place in the last picture. */
    val known: Int

    val settled: Boolean get() = alpha < 0.004 && target == 0.0

    init {
        val degree = IntArray(n)
        for ((_, a, b) in lines) {
            degree[a] += 1
            degree[b] += 1
        }
        springs = lines.map { (e, a, b) ->
            val topic = e.kind == "topic"
            // A hub's lines each pull less, so it does not crush what hangs off it.
            Spring(
                a, b,
                strength = (if (topic) 0.5 else 1.0) / min(degree[a], degree[b]),
                bias = degree[a].toDouble() / (degree[a] + degree[b]),
                length = if (topic) 46.0 else 34.0,
            )
        }
        val near = Array(n) { mutableListOf<Int>() }
        for ((_, a, b) in lines) {
            near[a].add(b)
            near[b].add(a)
        }
        var seen = 0
        for (i in 0 until n) {
            val was = placed[nodes[i].id]
            val turn = i * GOLDEN_ANGLE
            if (was != null) {
                seen += 1
                x[i] = was.first
                y[i] = was.second
                continue
            }
            val by = near[i].mapNotNull { placed[nodes[it].id] }
            if (by.isNotEmpty()) {
                x[i] = by.sumOf { it.first } / by.size + 12 * cos(turn)
                y[i] = by.sumOf { it.second } / by.size + 12 * sin(turn)
            } else {
                // A tight sunflower spiral that the forces open out: spread, and the same for the same graph.
                val r = 9 * sqrt(i + 0.5)
                x[i] = r * cos(turn)
                y[i] = r * sin(turn)
            }
        }
        known = seen
    }

    /** Warm the picture up to `a`, so it moves again. */
    fun heat(a: Double) {
        alpha = max(alpha, a)
    }

    /** Hold the mark `i` at a place, or let go of it with `i` = -1. */
    fun hold(i: Int, atX: Double = 0.0, atY: Double = 0.0) {
        held = if (i in 0 until n) i else -1
        if (held >= 0) {
            x[held] = atX
            y[held] = atY
            vx[held] = 0.0
            vy[held] = 0.0
        }
    }

    /** One step of the forces. */
    fun tick() {
        val alpha = alpha
        val fx = if (held >= 0) x[held] else 0.0
        val fy = if (held >= 0) y[held] else 0.0
        for (i in 0 until n) {
            if (!active[i]) continue
            for (j in i + 1 until n) {
                if (!active[j]) continue
                var dx = x[j] - x[i]
                var dy = y[j] - y[i]
                var d2 = dx * dx + dy * dy
                if (d2 < 1e-4) {
                    dx = 0.01 * ((i % 7) - 3) + 0.003
                    dy = 0.01 * ((j % 5) - 2) + 0.002
                    d2 = dx * dx + dy * dy
                }
                // Push apart, weaker with distance, and not at all from far off, which would send
                // the unlinked to the rim.
                if (d2 > 90000) continue
                val f = (CHARGE * alpha) / max(d2, 25.0)
                vx[i] += dx * f
                vy[i] += dy * f
                vx[j] -= dx * f
                vy[j] -= dy * f
                // And never on top of each other.
                val r = size[i] + size[j]
                if (d2 < r * r) {
                    val d = sqrt(d2)
                    val push = ((r - d) / d) * 0.35
                    vx[i] -= dx * push
                    vy[i] -= dy * push
                    vx[j] += dx * push
                    vy[j] += dy * push
                }
            }
        }
        for (l in springs) {
            if (!active[l.a] || !active[l.b]) continue
            val dx = (x[l.b] + vx[l.b] - x[l.a] - vx[l.a]).let { if (it == 0.0) 0.01 else it }
            val dy = (y[l.b] + vy[l.b] - y[l.a] - vy[l.a]).let { if (it == 0.0) 0.01 else it }
            val d = sqrt(dx * dx + dy * dy)
            val f = ((d - l.length) / d) * alpha * l.strength
            vx[l.b] -= dx * f * l.bias
            vy[l.b] -= dy * f * l.bias
            vx[l.a] += dx * f * (1 - l.bias)
            vy[l.a] += dy * f * (1 - l.bias)
        }
        for (i in 0 until n) {
            if (i == held) {
                x[i] = fx
                y[i] = fy
                vx[i] = 0.0
                vy[i] = 0.0
                continue
            }
            if (!active[i]) {
                vx[i] = 0.0
                vy[i] = 0.0
                continue
            }
            vx[i] = (vx[i] - x[i] * GRAVITY * alpha) * 0.6
            vy[i] = (vy[i] - y[i] * GRAVITY * alpha) * 0.6
            x[i] += vx[i]
            y[i] += vy[i]
        }
        this.alpha += (target - alpha) * 0.025
    }

    /** Run until it is at rest, without drawing in between. */
    fun settle(most: Int = 400) {
        var k = 0
        while (k < most && !settled) {
            tick()
            k += 1
        }
        if (target == 0.0 && settled) alpha = 0.0
    }

    /** The place of the memory `id` in [nodes], or -1. */
    fun indexOf(id: String?): Int = index[id] ?: -1

    /** Where every memory is now, by id, for the next picture to start from. */
    fun places(): Map<String, Pair<Double, Double>> = nodes.indices.associate { nodes[it].id to (x[it] to y[it]) }

    /** The box around the marks that are shown, as `[left, top, right, bottom]`; all zero when none is. */
    fun extent(): DoubleArray {
        var x0 = Double.POSITIVE_INFINITY
        var y0 = Double.POSITIVE_INFINITY
        var x1 = Double.NEGATIVE_INFINITY
        var y1 = Double.NEGATIVE_INFINITY
        for (i in 0 until n) {
            if (!active[i]) continue
            x0 = min(x0, x[i])
            x1 = max(x1, x[i])
            y0 = min(y0, y[i])
            y1 = max(y1, y[i])
        }
        return if (x0 == Double.POSITIVE_INFINITY) DoubleArray(4) else doubleArrayOf(x0, y0, x1, y1)
    }

    companion object {
        private const val GOLDEN_ANGLE = 2.399963
        private const val CHARGE = -75.0
        private const val GRAVITY = 0.05

        /** A mark's radius: its rank, how much the memory weighs when Cedar decides what to recall. */
        fun radius(node: MemoryItem): Double = 4.5 + 5 * node.rank.coerceIn(0.0, 1.5)
    }
}
