package dev.cedar.cedar.ui

import android.provider.Settings
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.gestures.calculateCentroid
import androidx.compose.foundation.gestures.calculatePan
import androidx.compose.foundation.gestures.calculateZoom
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material.icons.outlined.Close
import androidx.compose.material.icons.outlined.FitScreen
import androidx.compose.material.icons.outlined.Hub
import androidx.compose.material.icons.outlined.PushPin
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.FilledTonalIconButton
import androidx.compose.material3.FilterChip
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.TopAppBar
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.runtime.withFrameNanos
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Rect
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.PathEffect
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.drawscope.DrawScope
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.graphics.drawscope.rotate
import androidx.compose.ui.graphics.luminance
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.input.pointer.positionChanged
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.TextMeasurer
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.drawText
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.rememberTextMeasurer
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import dev.cedar.cedar.AppModel
import dev.cedar.cedar.R
import dev.cedar.core.MemoryGraph
import dev.cedar.core.MemoryGraphEdge
import dev.cedar.core.MemoryGraphLayout
import dev.cedar.core.MemoryGroup
import dev.cedar.core.MemoryItem
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.launch
import kotlin.math.abs
import kotlin.math.atan2
import kotlin.math.hypot
import kotlin.math.max
import kotlin.math.min

/**
 * Settings → Memory → Graph: what Cedar remembers as a network, as the web's Graph tab draws it
 * (chat/static/memory-graph.js). Every memory is a mark, and a line joins two that came from the
 * same conversation, share a topic, were used together, or replaced one another.
 *
 * - Colour and shape say which list a memory is in: about you (a circle), a conversation (a
 *   square), a way of working (a diamond). Size is its rank. A pinned memory wears a ring; an
 *   archived one is hollow.
 * - The chips above the picture hide and show each kind of mark and line; *Include the archive*
 *   adds what was replaced or archived.
 * - A tap on a mark chooses it: what it is linked to lights up and is named, and the memory shows
 *   under the picture with its actions and the list of what it is linked to and why. A tap on
 *   the background lets go of it.
 * - A mark dragged pulls what it is linked to along and settles back when let go; the background
 *   is dragged to move the picture and pinched to zoom. Until then the view follows the memories
 *   as they settle, and the button in the corner goes back to that.
 *
 * With animations turned off on the phone, the picture is drawn at rest and only moves by hand.
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun MemoryGraphScreen(app: AppModel) {
    val scope = rememberCoroutineScope()
    val context = LocalContext.current
    val calm = remember { Settings.Global.getFloat(context.contentResolver, Settings.Global.ANIMATOR_DURATION_SCALE, 1f) == 0f }
    val stage = rememberMemoryGraphStage(calm)
    var graph by remember { mutableStateOf<MemoryGraph?>(null) }
    var error by remember { mutableStateOf<String?>(null) }
    var actionError by remember { mutableStateOf<String?>(null) }
    var archived by remember { mutableStateOf(false) }
    // Bumped after a memory was changed here, to read the graph again.
    var reload by remember { mutableIntStateOf(0) }

    LaunchedEffect(archived, reload) {
        try {
            val loaded = app.memoryGraph(archived)
            graph = loaded
            stage.show(loaded)
            error = null
        } catch (e: CancellationException) {
            throw e
        } catch (e: Exception) {
            error = app.describe(e)
        }
    }

    fun act(block: suspend () -> Unit) {
        scope.launch {
            try {
                block()
            } catch (e: CancellationException) {
                throw e
            } catch (e: Exception) {
                actionError = app.describe(e)
            }
            reload += 1
        }
    }

    Scaffold(
        topBar = {
            TopAppBar(
                title = { Text(stringResource(R.string.memory_view_graph)) },
                navigationIcon = {
                    IconButton(onClick = { app.showingMemoryGraph = false }) {
                        Icon(Icons.AutoMirrored.Filled.ArrowBack, stringResource(R.string.back))
                    }
                },
            )
        },
    ) { padding ->
        Box(Modifier.padding(padding).fillMaxSize(), contentAlignment = Alignment.TopCenter) {
            Column(Modifier.widthIn(max = 840.dp).fillMaxSize()) {
                error?.let { ErrorLine(it) }
                val shown = graph
                when {
                    shown == null -> if (error == null) Loading()
                    else -> MemoryGraphContent(
                        shown, stage, archived,
                        onArchived = { archived = it },
                        onOpen = { id ->
                            app.showingMemoryGraph = false
                            app.showingMemory = false
                            app.showingSettings = false
                            app.selection = id
                        },
                        onPin = { item -> act { app.updateMemory(item, pinned = !item.pinned) } },
                        onArchive = { item -> act { app.updateMemory(item, archived = item.isActive) } },
                        onDelete = { item ->
                            stage.choose(null)
                            act { app.deleteMemory(item) }
                        },
                    )
                }
            }
        }
    }
    ErrorDialog(stringResource(R.string.could_not_do_that), actionError) { actionError = null }
}

/** The stage a screen keeps for as long as it shows; `calm` draws the picture at rest. */
@Composable
internal fun rememberMemoryGraphStage(calm: Boolean): MemoryGraphStage = remember { MemoryGraphStage(calm) }

/**
 * The graph screen under its top bar: the count and *Include the archive*, the legend, the
 * picture, and the chosen memory (or what the picture shows, in words).
 */
@Composable
internal fun ColumnScope.MemoryGraphContent(
    graph: MemoryGraph,
    stage: MemoryGraphStage,
    archived: Boolean,
    onArchived: (Boolean) -> Unit,
    onOpen: (String) -> Unit,
    onPin: (MemoryItem) -> Unit,
    onArchive: (MemoryItem) -> Unit,
    onDelete: (MemoryItem) -> Unit,
) {
    // The frame loop: runs while something moves, and rests otherwise.
    LaunchedEffect(stage.awake) {
        if (!stage.awake) return@LaunchedEffect
        while (true) {
            withFrameNanos { }
            if (!stage.step()) break
        }
        stage.awake = false
    }
    if (!graph.supported) {
        EmptyState(
            Icons.Outlined.Hub, stringResource(R.string.memory_view_graph), stringResource(R.string.memory_graph_unsupported),
            Modifier.padding(top = 80.dp),
        )
        return
    }
    Row(
        Modifier.fillMaxWidth().padding(horizontal = 16.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        Text(
            stringResource(R.string.memory_graph_count, graph.nodes.size, graph.edges.size),
            Modifier.weight(1f),
            style = MaterialTheme.typography.labelMedium,
            color = CedarColors.secondaryText,
        )
        FilterChip(
            selected = archived,
            onClick = { onArchived(!archived) },
            label = { Text(stringResource(R.string.memory_graph_include_archive)) },
        )
    }
    if (graph.nodes.isEmpty()) {
        Note(stringResource(R.string.memory_graph_empty))
        return
    }
    if (graph.leftOut > 0) Note(stringResource(R.string.memory_graph_left_out, graph.nodes.size, graph.total))
    Legend(stage, graph)
    Picture(stage, graph, Modifier.weight(1f))
    val item = graph.nodes.firstOrNull { it.id == stage.selected }
    if (item == null) {
        Note(stringResource(R.string.memory_graph_intro))
    } else {
        Chosen(
            item, graph.links(item.id),
            onChoose = { stage.choose(it, reveal = true) },
            onOpen = onOpen,
            onPin = { onPin(item) },
            onArchive = { onArchive(item) },
            onDelete = { onDelete(item) },
        )
    }
}

@Composable
private fun Note(text: String) {
    Text(
        text,
        style = MaterialTheme.typography.bodySmall,
        color = CedarColors.secondaryText,
        modifier = Modifier.padding(horizontal = 16.dp, vertical = 6.dp),
    )
}

// ---- the picture's state ------------------------------------------------------------------------

/** How much of a mark's own size the dimmed rest keeps when one memory is lit, as the web's. */
private const val DIM_NODE = 0.22f
private const val DIM_EDGE = 0.24f

/** The legend's key for a kind of mark, and for a kind of line. */
private fun key(group: MemoryGroup) = "g:${group.name}"
private fun key(edge: MemoryGraphEdge) = "e:${edge.kind}"

/**
 * The picture between frames: where the forces have each mark ([layout]), the part of it in view
 * (`zoom` in dp per unit of the layout, around the layout's point `cx`, `cy` in the middle), what
 * the legend hides and which memory is chosen. It lives as long as the screen, so a reload (after
 * a pin, with the archive) starts from the picture as it was and keeps the view.
 */
internal class MemoryGraphStage(private val calm: Boolean) {
    var layout: MemoryGraphLayout? = null
        private set

    /** Counts the frames drawn; the canvas reads it, so a new one draws again. */
    var frame by mutableIntStateOf(0)
        private set

    /** Whether the frame loop runs. */
    var awake by mutableStateOf(false)
    var selected by mutableStateOf<String?>(null)
        private set
    var hidden by mutableStateOf(emptySet<String>())
        private set

    /** The canvas, in pixels, and how many pixels a dp is. */
    var width = 0f
    var height = 0f
    var density = 1f

    var zoom = 1.0
    var cx = 0.0
    var cy = 0.0
    private var goalZoom = 1.0
    private var goalX = 0.0
    private var goalY = 0.0

    /** While it holds, the view keeps the whole picture in frame as it settles; moving it by hand ends that. */
    var follow = true
        private set
    private var fitZoom = 1.0
    private var places = emptyMap<String, Pair<Double, Double>>()
    private var sized = false

    fun wake() {
        frame += 1
        awake = true
    }

    /** Draw `graph`, starting from where the last picture left each memory. */
    fun show(graph: MemoryGraph) {
        layout?.let { places = it.places() }
        val next = MemoryGraphLayout(graph.nodes, graph.edges, places)
        layout = next
        if (next.indexOf(selected) < 0) selected = null
        applyHidden(next)
        // A picture seen before only settles what is new in it; a new one unfolds from the middle.
        if (next.known < next.nodes.size) next.heat(if (next.known > 0) 0.35 else 1.0)
        if (calm) next.settle()
        if (next.known == 0) snap()
        wake()
    }

    fun resize(w: Int, h: Int, density: Float) {
        width = w.toFloat()
        height = h.toFloat()
        this.density = density
        // The first size is where the view starts; later ones (the panel under it opening) glide.
        if (!sized && w > 0 && h > 0) {
            sized = true
            snap()
        }
        wake()
    }

    /** One frame: the forces, and the view gliding to its goal. False once nothing moves. */
    fun step(): Boolean {
        val layout = layout ?: return false
        val moving = !layout.settled
        if (moving) layout.tick()
        if (follow) aim()
        var gliding = false
        if (calm) {
            zoom = goalZoom
            cx = goalX
            cy = goalY
        } else {
            if (abs(goalZoom - zoom) > 0.002 * zoom) {
                zoom += (goalZoom - zoom) * 0.16
                gliding = true
            } else zoom = goalZoom
            if (abs(goalX - cx) * zoom > 0.05 || abs(goalY - cy) * zoom > 0.05) {
                cx += (goalX - cx) * 0.16
                cy += (goalY - cy) * 0.16
                gliding = true
            } else {
                cx = goalX
                cy = goalY
            }
        }
        frame += 1
        return moving || gliding || layout.held >= 0
    }

    /** Set the goal to the whole of what is shown, with room around it. */
    private fun aim() {
        val layout = layout ?: return
        if (width <= 0f || height <= 0f) return
        val box = layout.extent()
        // Room for the marks, which keep their size however far out the view is.
        val pad = 28 * density
        val w = max(box[2] - box[0], 120.0)
        val h = max(box[3] - box[1], 120.0)
        // A handful sit in the middle at about their own size rather than blown up.
        fitZoom = min(1.5, min((width - 2 * pad) / w, (height - 2 * pad) / h) / density).coerceAtLeast(0.05)
        goalZoom = fitZoom
        goalX = (box[0] + box[2]) / 2
        goalY = (box[1] + box[3]) / 2
    }

    /** Go straight to the whole picture. */
    private fun snap() {
        follow = true
        aim()
        zoom = goalZoom
        cx = goalX
        cy = goalY
    }

    /** Show everything again, and keep doing so. */
    fun fit() {
        follow = true
        wake()
    }

    private fun warm(a: Double) {
        val layout = layout ?: return
        layout.heat(a)
        if (calm && layout.held < 0) layout.settle()
        wake()
    }

    // -- what is shown, and what is lit --

    fun shown(i: Int): Boolean = layout?.active?.getOrNull(i) == true

    fun shown(line: Triple<MemoryGraphEdge, Int, Int>): Boolean = key(line.first) !in hidden && shown(line.second) && shown(line.third)

    private fun applyHidden(layout: MemoryGraphLayout) {
        for (i in layout.nodes.indices) layout.active[i] = key(MemoryGroup.of(layout.nodes[i])) !in hidden
    }

    /** Hide or show a kind of mark or line; what is left closes up around what went. */
    fun toggle(key: String) {
        hidden = if (key in hidden) hidden - key else hidden + key
        layout?.let(::applyHidden)
        warm(0.4)
    }

    /** The mark that is lit with what it is linked to: the chosen one, while the legend shows it; else -1. */
    fun lit(): Int {
        val i = layout?.indexOf(selected) ?: -1
        return if (i >= 0 && shown(i)) i else -1
    }

    /** Choose the memory `id`, or none; `reveal` brings it into view when it is near the edge or out of it. */
    fun choose(id: String?, reveal: Boolean = false) {
        selected = id
        val layout = layout
        val i = layout?.indexOf(id) ?: -1
        if (reveal && layout != null && i >= 0 && width > 0f) {
            val at = toScreen(layout.x[i], layout.y[i])
            val mx = width * 0.18f
            val my = height * 0.18f
            if (at.x < mx || at.x > width - mx || at.y < my || at.y > height - my) {
                follow = false
                goalZoom = zoom
                goalX = layout.x[i]
                goalY = layout.y[i]
            }
        }
        wake()
    }

    // -- between the layout's units and the screen's pixels --

    private val scale: Double get() = zoom * density

    fun toScreen(x: Double, y: Double): Offset =
        Offset((width / 2 + (x - cx) * scale).toFloat(), (height / 2 + (y - cy) * scale).toFloat())

    /** How big marks, arrowheads and names are drawn, in pixels per unit: their own size however far out, growing when zoomed in. */
    val mark: Float
        get() = (max(1.0, zoom) * density * (if ((layout?.nodes?.size ?: 0) > 150) 0.7 else 1.0)).toFloat()

    /** The mark under a finger, with room around it for a fingertip; -1 for the background. */
    fun nodeAt(at: Offset): Int {
        val layout = layout ?: return -1
        var best = -1
        var bestD = Float.MAX_VALUE
        for (i in layout.nodes.indices) {
            if (!shown(i)) continue
            val p = toScreen(layout.x[i], layout.y[i])
            val d = hypot(p.x - at.x, p.y - at.y)
            val reach = max((MemoryGraphLayout.radius(layout.nodes[i]).toFloat() + 6) * mark, 22 * density)
            if (d <= reach && d < bestD) {
                best = i
                bestD = d
            }
        }
        return best
    }

    // -- moving the picture, and the marks in it --

    private fun byHand() {
        follow = false
        goalZoom = zoom
        goalX = cx
        goalY = cy
    }

    /** Take hold of the mark `i`: what it is linked to follows while it is dragged. */
    fun grab(i: Int) {
        val layout = layout ?: return
        // The view stops following, so it does not slide away under the finger.
        byHand()
        layout.hold(i, layout.x[i], layout.y[i])
        layout.target = 0.25
        layout.heat(0.25)
        wake()
    }

    fun dragTo(at: Offset) {
        val layout = layout ?: return
        if (layout.held < 0) return
        layout.hold(layout.held, cx + (at.x - width / 2) / scale, cy + (at.y - height / 2) / scale)
        wake()
    }

    /** Let go: the mark settles back among what it is linked to. */
    fun release() {
        val layout = layout ?: return
        if (layout.held < 0) return
        layout.hold(-1)
        layout.target = 0.0
        warm(0.2)
    }

    fun pan(by: Offset) {
        cx -= by.x / scale
        cy -= by.y / scale
        byHand()
        wake()
    }

    /** Zoom by `factor` around the point between the fingers, which moved by `pan`. */
    fun pinch(centroid: Offset, factor: Float, pan: Offset) {
        val was = centroid - pan
        val x = cx + (was.x - width / 2) / scale
        val y = cy + (was.y - height / 2) / scale
        zoom = (zoom * factor).coerceIn(fitZoom / 2.5, max(fitZoom * 12, 4.0))
        cx = x - (centroid.x - width / 2) / scale
        cy = y - (centroid.y - height / 2) / scale
        byHand()
        wake()
    }
}

// ---- colours --------------------------------------------------------------------------------------

/** The picture's colours: three hues of the chart palette for the marks, grey for the lines, the theme's for the rest. */
private class GraphColors(val about: Color, val episodes: Color, val procedures: Color, val edge: Color, val surface: Color, val ink: Color, val muted: Color) {
    fun of(group: MemoryGroup): Color = when (group) {
        MemoryGroup.ABOUT -> about
        MemoryGroup.EPISODES -> episodes
        MemoryGroup.PROCEDURES -> procedures
    }
}

@Composable
private fun graphColors(): GraphColors {
    val scheme = MaterialTheme.colorScheme
    val dark = scheme.background.luminance() < 0.5f
    return GraphColors(
        about = if (dark) Color(0xFF3987E5) else Color(0xFF2A78D6),
        episodes = if (dark) Color(0xFFD95926) else Color(0xFFEB6834),
        procedures = if (dark) Color(0xFF199E70) else Color(0xFF1BAF7A),
        edge = if (dark) Color(0x80AAA8A0) else Color(0x806E6C64),
        surface = scheme.surfaceContainer,
        ink = scheme.onSurface,
        muted = scheme.onSurfaceVariant,
    )
}

// ---- the legend -----------------------------------------------------------------------------------

private val EDGE_KINDS = listOf("conversation", "topic", "recalled", "superseded", "merged")

private fun edgeLabel(kind: String): Int = when (kind) {
    "topic" -> R.string.memory_graph_edge_topic
    "recalled" -> R.string.memory_graph_edge_recalled
    "superseded" -> R.string.memory_graph_edge_superseded
    "merged" -> R.string.memory_graph_edge_merged
    else -> R.string.memory_graph_edge_conversation
}

private fun groupLabel(group: MemoryGroup): Int = when (group) {
    MemoryGroup.ABOUT -> R.string.memory_view_about
    MemoryGroup.EPISODES -> R.string.memory_view_conversations
    MemoryGroup.PROCEDURES -> R.string.memory_view_procedures
}

/** What the marks and lines mean, each a switch that hides and shows its kind. */
@Composable
private fun Legend(stage: MemoryGraphStage, graph: MemoryGraph) {
    val colors = graphColors()
    Row(
        Modifier.fillMaxWidth().horizontalScroll(rememberScrollState()).padding(horizontal = 16.dp),
        horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        for (group in MemoryGroup.entries) {
            val count = graph.nodes.count { MemoryGroup.of(it) == group }
            if (count == 0) continue
            val on = key(group) !in stage.hidden
            FilterChip(
                selected = on,
                onClick = { stage.toggle(key(group)) },
                label = { Text("${stringResource(groupLabel(group))} $count") },
                leadingIcon = { Swatch(group, colors, on) },
            )
        }
        for (kind in EDGE_KINDS) {
            val sample = graph.edges.firstOrNull { it.kind == kind } ?: continue
            val on = key(sample) !in stage.hidden
            FilterChip(
                selected = on,
                onClick = { stage.toggle(key(sample)) },
                label = { Text(stringResource(edgeLabel(kind))) },
                leadingIcon = {
                    Canvas(Modifier.size(22.dp, 10.dp)) {
                        val y = size.height / 2
                        val end = if (sample.isDirected) size.width - 7.dp.toPx() else size.width
                        edge(sample, Offset(0f, y), Offset(end, y), colors.edge.copy(alpha = if (on) 1f else 0.3f), directed = sample.isDirected, mark = density)
                    }
                },
            )
        }
    }
}

/** A mark like the ones in the picture, for the legend and the list of links. */
@Composable
private fun Swatch(group: MemoryGroup, colors: GraphColors, on: Boolean = true) {
    Canvas(Modifier.size(14.dp)) {
        shape(group, center, 5.dp.toPx(), colors.of(group).copy(alpha = if (on) 1f else 0.3f), null)
    }
}

// ---- drawing --------------------------------------------------------------------------------------

/** A circle, a square or a diamond of radius `r` at `at`, filled, with an outline when `stroke` is given. */
private fun DrawScope.shape(group: MemoryGroup, at: Offset, r: Float, fill: Color, stroke: Pair<Color, Float>?) {
    if (group == MemoryGroup.ABOUT) {
        drawCircle(fill, r, at)
        stroke?.let { drawCircle(it.first, r, at, style = Stroke(it.second)) }
        return
    }
    val side = r * 1.7f
    val corner = CornerRadius(r * 0.3f)
    val topLeft = Offset(at.x - side / 2, at.y - side / 2)
    rotate(if (group == MemoryGroup.PROCEDURES) 45f else 0f, at) {
        drawRoundRect(fill, topLeft, Size(side, side), corner)
        stroke?.let { drawRoundRect(it.first, topLeft, Size(side, side), corner, style = Stroke(it.second)) }
    }
}

/** A line of the graph from `from` to `to`, drawn as its kind is, with an arrowhead at `to` when `directed`. */
private fun DrawScope.edge(edge: MemoryGraphEdge, from: Offset, to: Offset, color: Color, directed: Boolean, mark: Float) {
    val dp = density
    val width = when (edge.kind) {
        "conversation" -> 1.5f
        "merged" -> 2f
        else -> 1f + min(edge.weight - 1, 3) * 0.6f
    } * dp
    val effect = when (edge.kind) {
        "recalled" -> PathEffect.dashPathEffect(floatArrayOf(5 * dp, 4 * dp))
        "superseded", "merged" -> PathEffect.dashPathEffect(floatArrayOf(1 * dp, 4 * dp))
        else -> null
    }
    drawLine(color, from, to, width, StrokeCap.Round, effect)
    if (!directed) return
    val turn = atan2(to.y - from.y, to.x - from.x) * 180f / Math.PI.toFloat()
    rotate(turn, to) {
        drawPath(
            Path().apply {
                moveTo(to.x, to.y - 3 * mark)
                lineTo(to.x + 6 * mark, to.y)
                lineTo(to.x, to.y + 3 * mark)
                close()
            },
            color,
        )
    }
}

private fun short(text: String, most: Int): String = if (text.length > most) text.take(most - 1).trimEnd() + "…" else text

/** The picture: lines, marks, and the names of the chosen memory and what it is linked to. */
@Composable
private fun Picture(stage: MemoryGraphStage, graph: MemoryGraph, modifier: Modifier = Modifier) {
    val colors = graphColors()
    val density = LocalDensity.current.density
    val measurer = rememberTextMeasurer()
    val label = stringResource(R.string.memory_graph_label, graph.nodes.size, graph.edges.size)
    val names = TextStyle(fontSize = 11.sp, color = colors.muted)
    Box(
        modifier
            .fillMaxWidth()
            .padding(horizontal = 16.dp, vertical = 8.dp)
            .clip(RoundedCornerShape(12.dp))
            .background(colors.surface)
            .border(1.dp, MaterialTheme.colorScheme.outline, RoundedCornerShape(12.dp)),
    ) {
        Canvas(
            Modifier
                .fillMaxSize()
                .onSizeChanged { stage.resize(it.width, it.height, density) }
                .semantics { contentDescription = label }
                .pointerInput(stage) {
                    awaitEachGesture {
                        val down = awaitFirstDown(requireUnconsumed = false)
                        val hit = stage.nodeAt(down.position)
                        var moved = false
                        var pinched = false
                        var travelled = Offset.Zero
                        while (true) {
                            val event = awaitPointerEvent()
                            val pressed = event.changes.filter { it.pressed }
                            if (pressed.isEmpty()) break
                            if (pressed.size >= 2) {
                                // A second finger: the mark is let go, and the two zoom and move the picture.
                                if (!pinched) {
                                    pinched = true
                                    stage.release()
                                }
                                stage.pinch(event.calculateCentroid(useCurrent = true), event.calculateZoom(), event.calculatePan())
                            } else {
                                val pan = event.calculatePan()
                                travelled += pan
                                val held = hit >= 0 && !pinched
                                if (!moved && travelled.getDistance() > viewConfiguration.touchSlop) {
                                    moved = true
                                    if (held) stage.grab(hit)
                                }
                                if (moved || pinched) {
                                    if (held) stage.dragTo(pressed[0].position) else stage.pan(pan)
                                }
                            }
                            event.changes.forEach { if (it.positionChanged()) it.consume() }
                        }
                        stage.release()
                        // A touch that went nowhere chooses the mark under it, or lets go of the choice.
                        if (!moved && !pinched) stage.choose(stage.layout?.nodes?.getOrNull(hit)?.id)
                    }
                },
        ) {
            // Read so that every frame draws.
            stage.frame
            val layout = stage.layout ?: return@Canvas
            draw(stage, layout, colors, measurer, names)
        }
        FilledTonalIconButton(onClick = { stage.fit() }, modifier = Modifier.align(Alignment.BottomEnd).padding(8.dp)) {
            Icon(Icons.Outlined.FitScreen, stringResource(R.string.memory_graph_fit))
        }
    }
}

private fun DrawScope.draw(stage: MemoryGraphStage, layout: MemoryGraphLayout, colors: GraphColors, measurer: TextMeasurer, names: TextStyle) {
    val dp = density
    val mark = stage.mark
    val lit = stage.lit()
    val at = Array(layout.nodes.size) { stage.toScreen(layout.x[it], layout.y[it]) }
    val near = HashSet<Int>()
    if (lit >= 0) near.add(lit)

    for (line in layout.lines) {
        if (!stage.shown(line)) continue
        val (edge, a, b) = line
        val hot = lit >= 0 && (a == lit || b == lit)
        if (hot) near.add(if (a == lit) b else a)
        var color = if (hot) colors.muted else colors.edge
        if (!hot && edge.kind == "topic") color = color.copy(alpha = color.alpha * 0.6f)
        if (lit >= 0 && !hot) color = color.copy(alpha = color.alpha * DIM_EDGE)
        var to = at[b]
        if (edge.isDirected) {
            // Stop at the edge of the mark, where the arrowhead goes.
            val d = hypot(at[b].x - at[a].x, at[b].y - at[a].y).coerceAtLeast(1f)
            val back = (MemoryGraphLayout.radius(layout.nodes[b]).toFloat() + 2) * mark + 6 * mark
            to = Offset(at[b].x - (at[b].x - at[a].x) / d * back, at[b].y - (at[b].y - at[a].y) / d * back)
        }
        edge(edge, at[a], to, color, edge.isDirected, mark)
    }

    for (i in layout.nodes.indices) {
        if (!stage.shown(i)) continue
        val node = layout.nodes[i]
        val group = MemoryGroup.of(node)
        val fade = if (lit >= 0 && i !in near) DIM_NODE else 1f
        val color = colors.of(group).copy(alpha = fade)
        // The chosen mark is a little bigger.
        val r = MemoryGraphLayout.radius(node).toFloat() * mark * (if (i == lit) 1.3f else 1f)
        if (node.id == stage.selected) {
            drawCircle(color.copy(alpha = 0.22f), r + 6 * dp, at[i])
            drawCircle(color, r + 6 * dp, at[i], style = Stroke(1.5f * dp))
        }
        if (node.pinned) drawCircle(colors.ink.copy(alpha = fade), r + 3.5f * dp, at[i], style = Stroke(1.25f * dp))
        if (node.isActive) {
            shape(group, at[i], r, color, colors.surface to 2 * dp)
        } else {
            // Hollow: out of Cedar's prompt.
            shape(group, at[i], r, colors.surface, color to 1.5f * dp)
        }
    }

    // Names for the chosen memory and a few of what it is linked to; the list under the picture has them all.
    if (lit < 0) return
    val taken = ArrayList<Rect>()
    var named = 0
    // The chosen one first, so it always has its name.
    for (i in listOf(lit) + layout.nodes.indices.filter { it != lit }) {
        if (i !in near || !stage.shown(i) || (i != lit && named >= 7)) continue
        val node = layout.nodes[i]
        val text = measurer.measure(
            AnnotatedString(short(node.text, 26)),
            if (i == lit) names.copy(color = colors.ink, fontWeight = FontWeight.SemiBold) else names,
            maxLines = 1,
        )
        val r = MemoryGraphLayout.radius(node).toFloat() * mark * (if (i == lit) 1.3f else 1f)
        val w = text.size.width + 6 * dp
        val h = text.size.height + 2 * dp
        val gap = r + 5 * dp
        // Beside the mark, or under or over it: the first place that is on the picture and covers
        // neither another name nor a mark that is lit.
        val spots = listOf(
            Offset(at[i].x + gap, at[i].y - h / 2), Offset(at[i].x - gap - w, at[i].y - h / 2),
            Offset(at[i].x - w / 2, at[i].y + gap), Offset(at[i].x - w / 2, at[i].y - gap - h),
        ).map { Rect(it, Size(w, h)) }
        val free = spots.firstOrNull { spot ->
            spot.left >= 0 && spot.top >= 0 && spot.right <= size.width && spot.bottom <= size.height &&
                taken.none { it.overlaps(spot) } && near.none { it != i && spot.contains(at[it]) }
        }
        // One with no room goes without; the chosen memory's is drawn all the same.
        val spot = free ?: if (i == lit) spots[0] else continue
        taken.add(spot)
        named += 1
        drawRoundRect(colors.surface.copy(alpha = 0.85f), spot.topLeft, spot.size, CornerRadius(4 * dp))
        drawText(text, topLeft = Offset(spot.left + 3 * dp, spot.top + 1 * dp))
    }
}

// ---- the chosen memory ----------------------------------------------------------------------------

/** Why two memories are linked, in words, as seen from the memory `id`. */
@Composable
private fun reason(edge: MemoryGraphEdge, id: String): String = when (edge.kind) {
    "topic" -> stringResource(R.string.memory_graph_why_topic, edge.topics.joinToString(", "))
    "recalled" -> plural(R.plurals.memory_graph_why_recalled, edge.weight, edge.weight)
    "superseded" -> stringResource(if (edge.source == id) R.string.memory_graph_why_replaced_by else R.string.memory_graph_why_replaces)
    "merged" -> stringResource(if (edge.source == id) R.string.memory_graph_why_merged_into else R.string.memory_graph_why_absorbed)
    else -> stringResource(R.string.memory_graph_why_conversation)
}

/** The chosen memory under the picture: its text and where it came from, its actions, and what it is linked to and why. */
@Composable
private fun Chosen(
    item: MemoryItem,
    links: List<MemoryGraph.Link>,
    onChoose: (String?) -> Unit,
    onOpen: (String) -> Unit,
    onPin: () -> Unit,
    onArchive: () -> Unit,
    onDelete: () -> Unit,
) {
    val colors = graphColors()
    HorizontalDivider()
    Column(
        Modifier.fillMaxWidth().heightIn(max = 300.dp).verticalScroll(rememberScrollState()).padding(start = 16.dp, end = 4.dp, bottom = 8.dp),
        verticalArrangement = Arrangement.spacedBy(3.dp),
    ) {
        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
            Swatch(MemoryGroup.of(item), colors)
            Text(stringResource(memoryKindLabel(item.kind)), style = MaterialTheme.typography.labelMedium, color = CedarColors.secondaryText)
            if (item.pinned) Icon(Icons.Outlined.PushPin, stringResource(R.string.memory_pinned), Modifier.size(16.dp), tint = CedarColors.secondaryText)
            Spacer(Modifier.weight(1f))
            IconButton(onClick = { onChoose(null) }) { Icon(Icons.Outlined.Close, stringResource(R.string.close)) }
        }
        Column(Modifier.padding(end = 12.dp), verticalArrangement = Arrangement.spacedBy(3.dp)) {
            Text(item.text)
            item.support?.takeIf { it != item.text }?.let { quote ->
                Text(stringResource(R.string.memory_said, quote), style = MaterialTheme.typography.bodySmall, color = CedarColors.secondaryText, maxLines = 2)
            }
            if (item.topics.isNotEmpty()) {
                Text(item.topics.joinToString(" · "), style = MaterialTheme.typography.bodySmall, color = CedarColors.secondaryText, maxLines = 1, overflow = TextOverflow.Ellipsis)
            }
            Text(memoryDetail(item), style = MaterialTheme.typography.bodySmall, color = CedarColors.secondaryText)
        }
        Row(Modifier.horizontalScroll(rememberScrollState())) {
            item.conversationId?.let { id ->
                TextButton(onClick = { onOpen(id) }) { Text(stringResource(R.string.memory_graph_open_conversation)) }
            }
            if (item.isActive && item.isAboutUser) {
                TextButton(onClick = onPin) { Text(stringResource(if (item.pinned) R.string.memory_unpin else R.string.memory_pin)) }
            }
            if (item.isActive) {
                TextButton(onClick = onArchive) { Text(stringResource(R.string.memory_archive)) }
            } else if (item.supersededBy == null) {
                TextButton(onClick = onArchive) { Text(stringResource(R.string.memory_restore)) }
            }
            TextButton(onClick = onDelete) { Text(stringResource(R.string.delete), color = CedarColors.error) }
        }
        if (links.isEmpty()) {
            Text(stringResource(R.string.memory_graph_no_links), style = MaterialTheme.typography.bodySmall, color = CedarColors.secondaryText)
        } else {
            Text(
                stringResource(R.string.memory_graph_linked_to, links.size),
                style = MaterialTheme.typography.labelMedium,
                color = CedarColors.secondaryText,
                modifier = Modifier.padding(top = 4.dp),
            )
            for (link in links) {
                Row(
                    Modifier.fillMaxWidth().clip(RoundedCornerShape(8.dp)).clickable { onChoose(link.node.id) }.padding(vertical = 8.dp).padding(end = 12.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    Swatch(MemoryGroup.of(link.node), colors)
                    Column(Modifier.weight(1f)) {
                        Text(link.node.text, maxLines = 1, overflow = TextOverflow.Ellipsis, style = MaterialTheme.typography.bodyMedium)
                        val why = link.edges.map { reason(it, item.id) }.distinct().joinToString(" · ")
                        Text(why, maxLines = 1, overflow = TextOverflow.Ellipsis, style = MaterialTheme.typography.bodySmall, color = CedarColors.secondaryText)
                    }
                }
            }
        }
    }
}
