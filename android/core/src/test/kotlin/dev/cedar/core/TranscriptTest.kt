package dev.cedar.core

import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.put
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFalse
import kotlin.test.assertIs
import kotlin.test.assertNotNull
import kotlin.test.assertNull
import kotlin.test.assertTrue

/** JSON from text, for test payloads. */
fun j(text: String): JsonElement = parseJson(text) ?: error("bad JSON in test: $text")

fun event(seq: Int, type: String, data: String) = RunEvent(seq, type, j(data))

fun turn(id: String = "t1", status: TurnStatus = TurnStatus.QUEUED) =
    Turn(id = id, conversationId = "c1", runId = "r1", prompt = "hi", status = status, seq = 1)

/** A `tool.result` payload with `output` as a JSON string. */
fun result(id: String, output: String, isError: Boolean = false): String = buildJsonObject {
    put("id", id)
    put("output", JsonPrimitive(output))
    put("is_error", isError)
}.toString()

// Ported from iOS/CedarTests/TranscriptTests.swift.
class TranscriptTest {
    @Test
    fun appliesEventsInOrderAndIgnoresReplays() {
        var t = TurnTranscript(turn())
        val events = listOf(
            "run.started" to "{}",
            "assistant.reasoning" to """{"text":"Let me think.","duration_ms":1500,"done":true}""",
            "tool.call" to """{"id":"t1","name":"bash","input":{"command":"ls"}}""",
            "tool.result" to """{"id":"t1","output":"a.txt","is_error":false,"duration_ms":12}""",
            "usage" to """{"input_tokens":100,"output_tokens":7,"cost_usd":0.001}""",
            "assistant.text" to """{"text":"Done."}""",
            "run.completed" to """{"final_text":"Done.","stop_reason":"end_turn"}""",
        )
        events.forEachIndexed { offset, (type, data) -> t = t.apply(event(offset + 1, type, data)) }
        // A replayed event is ignored.
        t = t.apply(event(5, "usage", """{"input_tokens":100}"""))

        assertEquals(TurnStatus.COMPLETED, t.turn.status)
        assertEquals(100, t.usage.inputTokens)
        assertEquals(7, t.usage.outputTokens)
        assertEquals(0.001, t.usage.costUSD!!, 1e-9)
        assertEquals(3, t.items.size)
        val reasoning = assertIs<TranscriptItem.Reasoning>(t.items[0])
        assertEquals("Let me think.", reasoning.text)
        assertEquals(1500, reasoning.durationMs)
        val call = assertIs<TranscriptItem.Tool>(t.items[1]).call
        assertEquals("ls", call.summary)
        assertEquals("a.txt", call.output)
        assertEquals(12, call.durationMs)
        assertEquals("Done.", t.answer)
        assertTrue(t.images.isEmpty())
        assertNull(t.questions)
    }

    @Test
    fun askUserStopsTheRunWithQuestions() {
        var t = TurnTranscript(turn())
        val output = """{"questions":[{"question":"Which city?","header":"City","multi_select":false,"options":[{"label":"Berlin","description":"the capital"},{"label":"Munich"}]},
                      {"question":"Anything else?","multi_select":true,"options":[]}],"note":"Pick one."}"""
        t = t.apply(event(1, "tool.call", """{"id":"q","name":"ask_user","input":{}}"""))
        t = t.apply(event(2, "tool.result", result("q", output)))
        t = t.apply(event(3, "run.completed", """{"final_text":"Which city?","stop_reason":"ask_user"}"""))
        assertTrue(t.turn.needsAnswer)
        val questions = assertNotNull(t.questions)
        assertEquals(2, questions.questions.size)
        assertEquals("City", questions.questions[0].header)
        assertEquals(listOf("Berlin", "Munich"), questions.questions[0].options.map { it.label })
        assertEquals("the capital", questions.questions[0].options[0].description)
        assertTrue(questions.questions[1].multiSelect)
        assertEquals("Pick one.", questions.note)

        // The answer reads as the web UI composes it.
        val text = ClarifyAnswer.text(questions, listOf(ClarifyAnswer.Answer(listOf("Berlin"), "or nearby"), ClarifyAnswer.Answer()))
        assertEquals("1. Which city?\nBerlin, Other: or nearby\n\n2. Anything else?\nNo preference", text)
        // In the user's language, when the app gives its words.
        val german = ClarifyAnswer.text(
            questions, listOf(ClarifyAnswer.Answer(listOf("Berlin"), "oder in der Nähe"), ClarifyAnswer.Answer()),
            other = { "Anderes: $it" }, noPreference = "Keine Vorliebe",
        )
        assertEquals("1. Which city?\nBerlin, Anderes: oder in der Nähe\n\n2. Anything else?\nKeine Vorliebe", german)
        val one = Questions(listOf(questions.questions[1]), null)
        assertEquals("Anything else?\nno", ClarifyAnswer.text(one, listOf(ClarifyAnswer.Answer(emptyList(), "no"))))
        assertNull(Questions.parse("""{"questions":[]}"""))
        assertNull(Questions.parse("not json"))
    }

    @Test
    fun aPlanNobodyIsAskedAboutIsNotShown() {
        val t = TurnTranscript(turn()).apply(event(1, "plan", """{"steps":["Look","Leap"],"editable":false,"awaiting":false}"""))
        assertTrue(t.items.isEmpty())
        assertNull(t.awaitingPlan)
    }

    @Test
    fun plansAndApprovalsWait() {
        var t = TurnTranscript(turn())
        t = t.apply(event(1, "run.started", "{}"))
        t = t.apply(event(2, "plan", """{"steps":[{"id":"1","title":"Look"},{"id":"2","title":"Leap"}],"editable":true,"awaiting":true}"""))
        assertEquals(listOf("Look", "Leap"), t.awaitingPlan?.steps?.map { it.title })
        t = t.apply(event(3, "plan.updated", """{"steps":["Look"],"by":"user"}"""))
        assertNull(t.awaitingPlan)
        val plan = assertIs<TranscriptItem.PlanItem>(t.items[0]).plan
        assertEquals(listOf("Look"), plan.steps.map { it.title })
        assertEquals("user", plan.by)

        t = t.apply(event(4, "approval.required", """{"id":"abc123","call_id":"t9","tool":"bash","input":{"command":"rm -rf build"},"rule":"deletes","reason":"deletes files","scope":null}"""))
        val pending = assertNotNull(t.pendingApproval)
        assertEquals("abc123", pending.id)
        assertEquals("bash", pending.tool)
        assertEquals("deletes", pending.rule)
        assertEquals("Always", pending.alwaysLabel)
        t = t.apply(event(5, "approval.resolved", """{"id":"abc123","decision":"deny","by":"user"}"""))
        assertNull(t.pendingApproval)
        assertEquals("deny", assertIs<TranscriptItem.ApprovalItem>(t.items[1]).approval.decision)
    }

    @Test
    fun aPlanCedarProposesMidRunWaitsLikeAnyOther() {
        var t = TurnTranscript(turn())
        t = t.apply(event(1, "assistant.text", """{"turn":1,"text":"Let me plan this."}"""))
        t = t.apply(event(2, "plan", """{"steps":[{"id":"1","title":"Search"},{"id":"2","title":"Write"}],"editable":true,"awaiting":true,"origin":"tool"}"""))
        val waiting = assertNotNull(t.awaitingPlan)
        assertTrue(waiting.isProposed)
        assertIs<TranscriptItem.PlanItem>(t.items[1], "the plan comes after what Cedar said first")
        t = t.apply(event(3, "plan.updated", """{"steps":["Search"],"by":"timeout"}"""))
        val plan = assertIs<TranscriptItem.PlanItem>(t.items[1]).plan
        assertTrue(plan.isProposed && !plan.awaiting)
        assertEquals("timeout", plan.by)
        val before = TurnTranscript(turn()).apply(event(1, "plan", """{"steps":["A","B"],"awaiting":true}"""))
        assertFalse(assertNotNull(before.awaitingPlan).isProposed)
    }

    @Test
    fun imagesComeFromFileToolsAndChangedFiles() {
        var t = TurnTranscript(turn())
        val calls = listOf(
            Triple("write_file", """{"path":"/workspace/out/chart.png"}""", "ok"),
            Triple("generate_chart", """{"path":"./plot.svg"}""", "ok"),
            Triple("write_file", """{"path":"notes.md"}""", "ok"),
            Triple("bash", """{"command":"python draw.py"}""", "drew\n[files created or modified]\n- a.png\n- data.csv\n- ../escape.png\n- b.jpeg\nnot a file"),
            Triple("write_file", """{"path":"out/chart.png"}""", "ok"),
        )
        calls.forEachIndexed { offset, (name, input, output) ->
            val id = "c$offset"
            t = t.apply(event(offset * 2 + 1, "tool.call", """{"id":"$id","name":"$name","input":$input}"""))
            t = t.apply(event(offset * 2 + 2, "tool.result", result(id, output)))
        }
        assertEquals(listOf("out/chart.png", "plot.svg", "a.png", "b.jpeg"), t.images)
        assertNull(WorkspaceImages.workspacePath("/etc/passwd"))
        assertNull(WorkspaceImages.workspacePath("a//b.png"))
        assertTrue(!WorkspaceImages.isImage("photo"))
    }

    @Test
    fun pdfsComeFromFileToolsAndChangedFiles() {
        var t = TurnTranscript(turn())
        t = t.apply(event(1, "tool.call", """{"id":"c0","name":"write_file","input":{"path":"/workspace/report.pdf"}}"""))
        t = t.apply(event(2, "tool.result", result("c0", "ok")))
        t = t.apply(event(3, "tool.call", """{"id":"c1","name":"bash","input":{"command":"make"}}"""))
        t = t.apply(event(4, "tool.result", result("c1", "built\n[files created or modified]\n- out/Slides.PDF\n- out/a.png\n- report.pdf")))
        t = t.apply(event(5, "tool.call", """{"id":"c2","name":"write_file","input":{"path":"failed.pdf"}}"""))
        t = t.apply(event(6, "tool.result", result("c2", "disk full", isError = true)))
        // generate_pdf names its file in `path` too, and says what it wrote in its output.
        t = t.apply(event(7, "tool.call", """{"id":"c3","name":"generate_pdf","input":{"path":"out/summary.pdf","content":"# Hi"}}"""))
        t = t.apply(event(8, "tool.result", result("c3", "wrote out/summary.pdf: 2 pages, 9000 bytes")))
        assertEquals(listOf("report.pdf", "out/Slides.PDF", "out/summary.pdf"), t.documents)
        assertEquals(listOf("out/a.png"), t.images)
    }

    @Test
    fun theViewerKnowsEveryFile() {
        assertEquals(WorkspaceFileKind.IMAGE, WorkspaceFileKind.of("out/chart.PNG"))
        assertEquals(WorkspaceFileKind.PDF, WorkspaceFileKind.of("docs/report.pdf"))
        assertEquals(WorkspaceFileKind.MARKDOWN, WorkspaceFileKind.of("notes.md"))
        assertEquals(WorkspaceFileKind.MARKDOWN, WorkspaceFileKind.of("README.Markdown"))
        // Another app draws what the app doesn't itself.
        assertEquals(WorkspaceFileKind.OTHER, WorkspaceFileKind.of("plot.svg"))
        assertEquals(WorkspaceFileKind.OTHER, WorkspaceFileKind.of("Makefile"))
        assertEquals(WorkspaceFileKind.OTHER, WorkspaceFileKind.of("data.csv"))
    }

    @Test
    fun everyFileButPicturesIsListedUnderTheReply() {
        var t = TurnTranscript(turn())
        t = t.apply(event(1, "tool.call", """{"id":"c0","name":"write_file","input":{"path":"notes.md"}}"""))
        t = t.apply(event(2, "tool.result", result("c0", "ok")))
        t = t.apply(event(3, "tool.call", """{"id":"c1","name":"bash","input":{"command":"make"}}"""))
        t = t.apply(event(4, "tool.result", result("c1", "built\n[files created or modified]\n- out/a.png\n- data.csv\n- report.pdf\n- notes.md")))
        assertEquals(listOf("notes.md", "data.csv", "report.pdf"), t.documents)
        assertEquals(listOf("out/a.png"), t.images)
    }

    @Test
    fun memoryStepsShowTheFact() {
        assertEquals("Prefers metric units", ToolCall("1", "remember", j("""{"text":"Prefers metric units"}""")).summary)
        assertEquals("", ToolCall("2", "forget", j("""{"id":"m1"}""")).summary)
        assertEquals("the primes script", ToolCall("3", "recall", j("""{"query":"the primes script"}""")).summary)
    }

    @Test
    fun cardTitles() {
        var call = ToolCall("1", "compare_stocks", j("""{"symbols":["AAPL","MSFT"]}"""))
        assertEquals("AAPL, MSFT", call.summary)
        assertTrue(call.isCard)
        call = call.copy(output = """{"symbols":[{"symbol":"AAPL"}],"news":[]}""")
        assertEquals("AAPL", call.summary)
        val trip = ToolCall("2", "plan_trip", j("""{"from":"Home","to":"Work"}"""))
        assertEquals("Home → Work", trip.summary)
        val map = ToolCall("3", "show_map", j("{}"), output = """{"title":"Cafés","markers":[]}""")
        assertEquals("Cafés", map.summary)
        val shop = ToolCall("4", "search_products", j("""{"query":"headphones"}"""))
        assertTrue(shop.isCard)
        assertEquals("headphones", shop.summary)
        val flights = ToolCall("5", "search_flights", j("""{"from":["SFO"],"to":["MUC"],"date":"2026-12-01"}"""))
        assertTrue(flights.isCard)
        assertEquals("SFO → MUC", flights.summary)
        assertEquals("SFO/OAK → MUC/FRA", ToolCall("6", "search_flights", j("""{"from":"sfo, oak","to":["MUC","FRA"]}""")).summary)
        // A return leg's result names the airports the other way round; the line keeps the route asked for.
        val back = flights.copy(output = """{"kind":"flights","leg":"return","from":["MUC"],"to":["SFO"],"options":[]}""")
        assertEquals("SFO → MUC", back.summary)
        assertEquals("MUC → SFO", ToolCall("7", "search_flights", j("{}"), output = back.output).summary)
        assertEquals("", ToolCall("8", "search_flights", j("{}")).summary)
    }

    @Test
    fun aSuggestedFollowUpIsKeptWithItsToolCallsId() {
        var t = TurnTranscript(turn())
        val input = """{"title":"Has the package shipped?","prompt":"Check the tracking page.","in_minutes":1440}"""
        val output = """{"follow_up":{"title":"Has the package shipped?","prompt":"Check the tracking page.","at":"2026-12-04T08:00:00Z"},"note":"Say what you suggested."}"""
        t = t.apply(event(1, "tool.call", """{"id":"call_7","name":"suggest_follow_up","input":$input}"""))
        assertEquals(emptyList(), t.followUps, "nothing to decide before the result")
        assertEquals("Has the package shipped?", assertIs<TranscriptItem.Tool>(t.items.last()).call.summary)
        t = t.apply(event(2, "tool.result", result("call_7", output)))
        // The id the server knows the suggestion by is the tool call's.
        val (callId, suggestion) = t.followUps.single()
        assertEquals("call_7", callId)
        assertEquals("Check the tracking page.", suggestion.prompt)
        assertEquals(CedarDate.parse("2026-12-04T08:00:00Z"), suggestion.at)
        assertNull(t.questions)

        // A call that failed suggested nothing, and neither did another tool with the same words.
        t = t.apply(event(3, "tool.call", """{"id":"call_8","name":"suggest_follow_up","input":{"title":"x"}}"""))
        t = t.apply(event(4, "tool.result", result("call_8", "give the prompt as text", isError = true)))
        t = t.apply(event(5, "tool.call", """{"id":"call_9","name":"bash","input":{"command":"cat out.json"}}"""))
        t = t.apply(event(6, "tool.result", result("call_9", output)))
        assertEquals(listOf("call_7"), t.followUps.map { it.first })
    }

    @Test
    fun aChartDrawnAsACardIsNotShownAgainAsAPicture() {
        var t = TurnTranscript(turn())
        val input = """{"path":"chart.png","kind":"bar","labels":["a"],"series":[{"values":[1]}]}"""
        t = t.apply(event(1, "tool.call", """{"id":"c1","name":"generate_chart","input":$input}"""))
        t = t.apply(event(2, "tool.result", result("c1", "wrote chart.png")))
        val call = assertIs<TranscriptItem.Tool>(t.items.last()).call
        assertIs<Card.Chart>(call.card)
        assertEquals("chart.png", call.summary)
        assertEquals(emptyList(), t.images)
    }

    @Test
    fun chartsAnyToolPrintsAreDrawn() {
        var t = TurnTranscript(turn())
        val output = "Glucose report\n[chart] {\"kind\":\"bar\",\"labels\":[\"a\"],\"series\":[{\"values\":[1]}]}"
        t = t.apply(event(1, "tool.call", """{"id":"g1","name":"tandem_glucose","input":{}}"""))
        t = t.apply(event(2, "tool.result", result("g1", output)))
        val call = assertIs<TranscriptItem.Tool>(t.items.last()).call
        assertNull(call.card)
        assertEquals(1, call.charts.size)
    }

    @Test
    fun aReportAndAHeldCallAreKeptWithTheirToolCalls() {
        var t = TurnTranscript(turn())
        val report = """{"limitation":{"summary":"Could not book a table: no booking tool","category":"missing_tool","needed":"a booking tool"},"note":"Say so."}"""
        t = t.apply(event(1, "tool.call", """{"id":"call_1","name":"report_limitation","input":{"summary":"Could not book a table: no booking tool","category":"missing_tool"}}"""))
        assertEquals("Could not book a table: no booking tool", assertIs<TranscriptItem.Tool>(t.items.last()).call.summary)
        assertEquals(emptyList(), t.limitations, "nothing to decide before the result")
        t = t.apply(event(2, "tool.result", result("call_1", report)))
        val (callId, limitation) = t.limitations.single()
        assertEquals("call_1", callId)
        assertEquals("missing_tool", limitation.category)
        assertEquals("a booking tool", limitation.needed)

        // A mail the run wanted to send was held: its result is the note, whatever the tool.
        val held = """{"held":{"id":"h-1","tool":"gmail_send_message","reason":"Send message in your Gmail to ana@example.com.","why":"unattended"},"note":"Not done yet."}"""
        t = t.apply(event(3, "tool.call", """{"id":"call_2","name":"gmail_send_message","input":{"to":"ana@example.com"}}"""))
        t = t.apply(event(4, "tool.result", result("call_2", held)))
        val note = t.heldCalls.single()
        assertEquals("h-1", note.id)
        assertEquals("gmail_send_message", note.tool)
        assertEquals(false, note.timedOut)

        // A failed report reported nothing, and the same words from another tool are just output.
        t = t.apply(event(5, "tool.call", """{"id":"call_3","name":"report_limitation","input":{}}"""))
        t = t.apply(event(6, "tool.result", result("call_3", "give summary", isError = true)))
        t = t.apply(event(7, "tool.call", """{"id":"call_4","name":"bash","input":{"command":"cat out.json"}}"""))
        t = t.apply(event(8, "tool.result", result("call_4", report)))
        assertEquals(listOf("call_1"), t.limitations.map { it.first })
        assertEquals(1, t.heldCalls.size)
    }

    @Test
    fun citationsPointAtTheSourcesTheRunNumbered() {
        var t = TurnTranscript(turn())
        t = t.apply(event(1, "tool.call", """{"id":"a","name":"web_search","input":{"query":"cedar"}}"""))
        t = t.apply(event(2, "tool.result", """{"id":"a","output":"","sources":[{"n":1,"url":"https://one.example","title":"One"},{"n":2,"url":"https://two.example"}]}"""))
        t = t.apply(event(3, "tool.call", """{"id":"b","name":"fetch_url","input":{"url":"https://two.example"}}"""))
        t = t.apply(event(4, "tool.result", """{"id":"b","output":"","sources":[{"n":2,"url":"https://two.example","title":"Two"},{"n":3,"url":"file:///etc/passwd"}]}"""))
        assertEquals(mapOf(1 to "https://one.example", 2 to "https://two.example"), t.citations)
    }
}
