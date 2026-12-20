package dev.cedar.core

import okhttp3.HttpUrl.Companion.toHttpUrl
import java.io.IOException
import java.net.UnknownServiceException
import javax.net.ssl.SSLHandshakeException
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith
import kotlin.test.assertFalse
import kotlin.test.assertNull
import kotlin.test.assertTrue

// Ported from iOS/CedarTests/APITests.swift.
class ApiTest {
    @Test
    fun decodesPrivateChatsAndTheConfigFlag() {
        val chat = CedarJson.decodeFromString(Conversation.serializer(), """{"id":"c1","title":"My secret trip","private":true,
            "created_at":"2026-10-12T03:36:00Z","updated_at":"2026-10-12T03:40:00Z"}""")
        assertTrue(chat.isPrivate)
        // A server from before private chats says nothing, in a conversation or in its config.
        val plain = CedarJson.decodeFromString(Conversation.serializer(), """{"id":"c2","created_at":"2026-10-12T03:36:00Z","updated_at":"2026-10-12T03:40:00Z"}""")
        assertFalse(plain.isPrivate)
        assertFalse(CedarJson.decodeFromString(ServerConfig.serializer(), """{"auth_required":false,"admin_enabled":false}""").privateChats)
        assertTrue(CedarJson.decodeFromString(ServerConfig.serializer(), """{"auth_required":false,"admin_enabled":false,"private_chats":true}""").privateChats)
    }

    @Test
    fun configSaysWhetherTheServerHasMemory() {
        // A server from before memory leaves the field out.
        val old = CedarJson.decodeFromString(ServerConfig.serializer(), """{"auth_required":true,"admin_enabled":false}""")
        assertFalse(old.memory)
        val new = CedarJson.decodeFromString(ServerConfig.serializer(), """{"auth_required":false,"admin_enabled":false,"memory":true}""")
        assertTrue(new.memory)
    }

    @Test
    fun decodesRecordsAndTheConfigFlag() {
        val old = CedarJson.decodeFromString(ServerConfig.serializer(), """{"auth_required":true,"admin_enabled":false,"memory":true}""")
        assertFalse(old.records)
        val new = CedarJson.decodeFromString(ServerConfig.serializer(), """{"auth_required":false,"admin_enabled":false,"memory":true,"records":true}""")
        assertTrue(new.records)

        val list = CedarJson.decodeFromString(RecordsList.serializer(), """
        {"supported":true,"limits":{"max_sets":50,"max_items":10000,"max_record_chars":8000,"max_batch":500},"sets":[
          {"id":"s1","name":"running_log","description":"Weekly runs","key_fields":["date"],"health_data":false,"count":2,
           "columns":["date","km"],"created_at":"2026-10-29T08:00:00Z","updated_at":"2026-11-05T08:00:00Z"},
          {"id":"s2","name":"weight","description":"","key_fields":[],"health_data":true,"count":0,"columns":[],
           "created_at":"2026-10-29T08:00:00Z","updated_at":"2026-10-29T08:00:00Z"}]}
        """)
        assertTrue(list.supported)
        assertEquals(50, list.limits?.maxSets)
        assertEquals(listOf("running_log", "weight"), list.sets.map { it.name })
        assertEquals(listOf("date"), list.sets[0].keyFields)
        assertEquals(listOf("date", "km"), list.sets[0].columns)
        assertTrue(list.sets[1].healthData)

        val detail = CedarJson.decodeFromString(RecordSetDetail.serializer(), """
        {"set":{"id":"s1","name":"running_log","description":"Weekly runs","key_fields":["date"],"health_data":false,"count":2,
                "columns":["date","km"],"created_at":"2026-10-29T08:00:00Z","updated_at":"2026-11-05T08:00:00Z"},
         "records":[{"id":"r1","key":"2026-10-26","data":{"date":"2026-10-26","km":31.2},"run_id":"run-1","conversation_id":"c1","title":"Week 43",
                     "created_at":"2026-10-26T08:00:00Z","updated_at":"2026-10-26T08:00:00Z"},
                    {"id":"r2","key":"2026-11-02","data":{"date":"2026-11-02","km":35,"note":null},"run_id":null,"conversation_id":null,"title":null,
                     "created_at":"2026-11-02T08:00:00Z","updated_at":"2026-11-05T08:00:00Z"}]}
        """)
        assertEquals("running_log", detail.set.name)
        assertEquals(listOf("r1", "r2"), detail.records.map { it.id })
        assertEquals("c1", detail.records[0].conversationId)
        assertEquals(31.2, detail.records[0].data["km"].dbl)
        assertEquals(null, detail.records[1].conversationId)
        assertEquals(null, detail.records[1].runId)
    }

    @Test
    fun decodesExternalRequestsAndTheConfigFlag() {
        val old = CedarJson.decodeFromString(ServerConfig.serializer(), """{"auth_required":false,"admin_enabled":false}""")
        assertFalse(old.egress)
        val new = CedarJson.decodeFromString(ServerConfig.serializer(), """{"auth_required":false,"admin_enabled":false,"egress":true}""")
        assertTrue(new.egress)

        val list = CedarJson.decodeFromString(EgressList.serializer(), """
        {"supported":true,"recording":true,"keep_days":30,"next_before":1797760800000,"calls":[
          {"id":"c7","tool":"web_search","tool_off":true,"api":"Brave Search","host":"api.search.brave.com","method":"GET",
           "url":"https://api.search.brave.com/res/v1/web/search?q=cedar","request":null,"status":200,"response":"{\"web\":{}}",
           "error":null,"started_at":"2026-12-20T10:00:00Z","started_ms":1797760800000,"duration_ms":312,"run_id":"run-1"},
          {"id":"s2","tool":null,"api":"Pushover","host":"api.pushover.net","method":"POST","url":"https://api.pushover.net/1/messages.json",
           "request":"token=%5Bredacted%5D","status":null,"response":null,"error":"timed out","started_at":"2026-12-20T09:00:00Z","duration_ms":10000}]}
        """)
        assertTrue(list.supported)
        assertEquals(1797760800000, list.nextBefore)
        assertEquals(listOf("c7", "s2"), list.calls.map { it.id })
        assertEquals("web_search", list.calls[0].tool)
        assertTrue(list.calls[0].toolOff)
        assertEquals(200, list.calls[0].status)
        assertNull(list.calls[1].tool)
        assertFalse(list.calls[1].toolOff)
        assertNull(list.calls[1].status)
        assertEquals("timed out", list.calls[1].error)
        // An older chat server's answer has none of it.
        assertEquals(EgressList(), CedarJson.decodeFromString(EgressList.serializer(), "{}"))
    }

    @Test
    fun decodesConversationsAndTurns() {
        val json = """
        {"conversation":{"id":"c1","title":"Trip","model":"m","reasoning":null,"schedule_id":null,"tools":["web_search"],
          "unread":true,"needs_answer":true,"created_at":"2026-10-12T03:36:00.5Z","updated_at":"2026-10-12T03:40:00Z"},
         "turns":[{"id":"t1","conversation_id":"c1","seq":1,"run_id":"r1","prompt":"go","status":"completed",
                   "final_text":"Which city?","error":null,"stop_reason":"ask_user","finished_at":"2026-10-12T03:40:00Z",
                   "seen":false,"attachments":[{"name":"a.pdf","media_type":"application/pdf","size":12}],
                   "created_at":"2026-10-12T03:36:00Z"},
                  {"id":"t2","conversation_id":"c1","seq":2,"run_id":"r2","prompt":"Berlin","status":"running",
                   "final_text":null,"error":null,"stop_reason":null,"finished_at":null,"seen":true,"attachments":[],
                   "created_at":"2026-10-12T03:41:00Z"}]}
        """
        val detail = CedarJson.decodeFromString(ConversationDetail.serializer(), json)
        assertEquals("Trip", detail.conversation.displayTitle)
        assertTrue(detail.conversation.unread && detail.conversation.needsAnswer)
        assertEquals(listOf("web_search"), detail.conversation.tools)
        assertEquals(1_791_776_160_500L, detail.conversation.createdAt.toEpochMilli())
        assertEquals(2, detail.turns.size)
        assertTrue(detail.turns[0].needsAnswer)
        assertFalse(detail.turns[0].isActive)
        assertEquals("application/pdf", detail.turns[0].attachments.first().mediaType)
        assertTrue(detail.turns[1].isActive)
        assertFalse(detail.turns[1].needsAnswer)
        val now = java.time.Instant.now()
        assertEquals("New chat", Conversation(id = "x", createdAt = now, updatedAt = now).displayTitle)
        assertEquals("Neuer Chat", Conversation(id = "x", title = " ", createdAt = now, updatedAt = now).titleOr("Neuer Chat"))
    }

    @Test
    fun decodesSearchResultsAndFindsTheirWords() {
        val list = CedarJson.decodeFromString(ConversationList.serializer(), """
        {"conversations":[{"id":"c9","title":"Weekend in Lisbon","model":null,"reasoning":null,"schedule_id":null,
           "tools":null,"unread":false,"needs_answer":false,"starred_at":null,"schedule_title":null,
           "snippet":"…take tram 28 up to the Alfama district…",
           "created_at":"2026-10-20T08:00:00Z","updated_at":"2026-10-21T08:00:00Z"},
          {"id":"c8","title":"Tax return","model":null,"reasoning":null,"schedule_id":null,"tools":null,"unread":false,
           "needs_answer":false,"starred_at":null,"schedule_title":null,"snippet":null,
           "created_at":"2026-10-20T08:00:00Z","updated_at":"2026-10-20T08:00:00Z"}]}
        """)
        assertEquals("…take tram 28 up to the Alfama district…", list.conversations[0].snippet)
        // Only the title matched.
        assertNull(list.conversations[1].snippet)

        val text = "Take tram 28 to the Alfama. TRAM again."
        assertEquals(listOf("tram", "Alfama", "TRAM"), searchRanges(text, " tram  alfama ").map { text.substring(it) })
        assertTrue(searchRanges(text, "bus").isEmpty())
        assertTrue(searchRanges(text, "  ").isEmpty())
    }

    @Test
    fun decodesStarredConversations() {
        val list = CedarJson.decodeFromString(ConversationList.serializer(), """
        {"conversations":[{"id":"c2","title":"Morning digest · Fri 23 Oct","model":null,"reasoning":null,"schedule_id":"s1",
           "tools":null,"unread":false,"needs_answer":false,"starred_at":"2026-10-23T08:00:00Z","schedule_title":"Morning digest",
           "created_at":"2026-10-23T07:00:00Z","updated_at":"2026-10-23T07:01:00Z"},
          {"id":"c1","title":"Trip","model":null,"reasoning":null,"schedule_id":null,"tools":null,"unread":true,
           "needs_answer":false,"starred_at":"2026-10-22T08:00:00Z","schedule_title":null,
           "created_at":"2026-10-12T03:36:00Z","updated_at":"2026-10-12T03:40:00Z"}]}
        """)
        assertEquals(listOf("c2", "c1"), list.conversations.map { it.id })
        assertTrue(list.conversations.all { it.isStarred })
        assertEquals("Morning digest", list.conversations[0].scheduleTitle)
        assertNull(list.conversations[1].scheduleTitle)

        // The main list sends `starred_at` but no `schedule_title`; older servers send neither.
        val plain = CedarJson.decodeFromString(Conversation.serializer(), """
        {"id":"c3","title":null,"model":null,"reasoning":null,"schedule_id":null,"tools":null,"unread":false,
         "needs_answer":false,"created_at":"2026-10-12T03:36:00Z","updated_at":"2026-10-12T03:40:00Z"}
        """)
        assertFalse(plain.isStarred)
    }

    @Test
    fun decodesInboxNoticesAndModels() {
        val inbox = CedarJson.decodeFromString(Inbox.serializer(), """
        {"items":[{"turn_id":"t1","conversation_id":"c1","title":"Trip","schedule_id":null,"status":"failed",
                   "stop_reason":null,"needs_answer":false,"finished_at":"2026-10-12T03:40:00Z"}],"unread":1}
        """)
        assertEquals(1, inbox.unread)
        assertEquals("failed", inbox.items.first().status)

        val notice = CedarJson.decodeFromString(Notice.serializer(), """
        {"type":"turn.finished","turn_id":"t1","conversation_id":"c1","run_id":"r1","status":"completed",
         "stop_reason":"ask_user","error":null,"needs_answer":true,"finished_at":"2026-10-12T03:40:00Z","title":"Trip","schedule_id":null}
        """)
        assertEquals("c1", notice.conversationId)
        assertTrue(notice.needsAnswer)

        val models = CedarJson.decodeFromString(ModelList.serializer(), """
        {"models":[{"id":"deepseek","label":"DeepSeek V4","model":"deepseek-ai/DeepSeek-V4-Flash","reasoning_levels":["low","high"],
                    "default_reasoning":"low","multimodal":false,"is_default":true,"price":{"input_usd_per_m":1,"output_usd_per_m":2}},
                   {"id":"bare"}]}
        """)
        assertEquals(listOf("deepseek", "bare"), models.models.map { it.id })
        assertEquals(listOf("low", "high"), models.models[0].reasoningLevels)
        assertTrue(models.models[0].isDefault)
        assertEquals("bare", models.models[1].label)
        // A server from before the setting has people choose the model; a newer one says.
        assertTrue(models.selection)
        assertTrue(!CedarJson.decodeFromString(ModelList.serializer(), """{"models":[],"selection":false}""").selection)
    }

    @Test
    fun decodesAgentsAndRuns() {
        val list = CedarJson.decodeFromString(AgentList.serializer(), """
        {"agents":[{"id":"a1","title":"News","prompt":"Summarize the news","model":null,"reasoning":null,
          "tools":["weather","gmail_search_threads"],"notify":"android","enabled":true,"source_conversation_id":null,"timezone":"Mars/Olympus",
          "trigger":{"kind":"time","frequency":"weekly","weekday":0,"time":"07:30","timezone":"Mars/Olympus"},
          "next_run_at":"2026-10-26T06:30:00Z","next_check_at":null,"last_run_at":"2026-10-19T06:30:00Z","last_checked_at":null,
          "last_error":null,"waiting":false,"min_interval_secs":null,"max_runs_per_day":null,"hook":null,
          "created_at":"2026-10-01T00:00:00Z","updated_at":"2026-10-01T00:00:00.123456Z",
          "last_run":{"id":"r1","schedule_id":"a1","conversation_id":"c1","turn_id":"t1","due_at":"2026-10-19T06:30:00Z",
            "started_at":"2026-10-19T06:30:05Z","manual":false,"error":null,
            "cause":{"kind":"clock","summary":"On schedule"},
            "turn":{"id":"t1","conversation_id":"c1","seq":1,"run_id":"x","prompt":"Summarize the news","status":"completed",
                    "final_text":"Done","error":null,"stop_reason":null,"finished_at":"2026-10-19T06:31:00Z","seen":false,
                    "attachments":[],"created_at":"2026-10-19T06:30:05Z"}}},
         {"id":"a2","title":"Bare"}],
         "limits":{"max_agents":100,"min_interval_secs":300,"max_runs_per_day":24,"min_interval_minutes":15,"check_minutes":5,"personal_check_minutes":5}}
        """)
        assertEquals(2, list.agents.size)
        assertEquals(100, list.limits.maxAgents)
        assertEquals(15, list.limits.minIntervalMinutes)
        val news = list.agents[0]
        assertEquals(Trigger.Time("weekly", 0, "07:30", "Mars/Olympus"), news.trigger)
        assertEquals(TriggerGroup.SCHEDULE, news.trigger.group)
        assertEquals("Mars/Olympus", news.zoneLabel(deviceZone = "UTC"))
        assertNull(news.zoneLabel(deviceZone = "Mars/Olympus"))
        assertEquals(listOf("weather", "gmail_search_threads"), news.tools)
        assertEquals(AgentRun.Outcome.COMPLETED, news.lastRun?.outcome)
        assertEquals(true, news.lastRun?.unread)
        assertEquals("On schedule", news.lastRun?.startedBy)
        assertEquals(Agent.Status.NextRun(CedarDate.parse("2026-10-26T06:30:00Z")), news.status)

        // An agent with almost everything missing still lists: an older or a newer server.
        val bare = list.agents[1]
        assertEquals("Bare", bare.title)
        assertTrue(bare.enabled)
        assertNull(bare.nextRunAt)
        assertNull(bare.lastRun)
        assertNull(bare.hook)
        assertEquals(Trigger.Unknown(""), bare.trigger)
        assertEquals(TriggerGroup.OTHER, bare.trigger.group)
        assertEquals(Agent.Status.Active, bare.status)
        assertEquals(AgentLimits(), CedarJson.decodeFromString(AgentList.serializer(), """{"agents":[]}""").limits)

        val detail = CedarJson.decodeFromString(AgentDetail.serializer(), """
        {"agent":{"id":"a1","title":"Door","prompt":"p","enabled":true,"trigger":{"kind":"webhook"},"next_run_at":null,"waiting":true,
                  "hook":{"url":"https://cedar.example/api/hooks/0123456789abcdef0123456789abcdef","path":"/api/hooks/0123456789abcdef0123456789abcdef","secret_last4":"beef"}},
         "runs":[{"id":"r3","schedule_id":"a1","conversation_id":"c3","turn_id":"t3","due_at":"2026-10-21T06:30:00Z",
                  "started_at":"2026-10-21T06:30:00Z","manual":false,"error":null,
                  "cause":{"kind":"webhook","summary":"A webhook call (18 bytes)","excerpt":"{\"door\":\"open\"}","bytes":18,"dropped":0},"turn":null},
                 {"id":"r2","schedule_id":"a1","conversation_id":null,"turn_id":null,"due_at":"2026-10-20T06:30:00Z",
                  "started_at":"2026-10-20T07:30:00Z","manual":true,"error":"cedar is busy","cause":null,"turn":null},
                 {"id":"r1","schedule_id":"a1"}]}
        """)
        assertEquals(Trigger.Webhook, detail.agent.trigger)
        assertEquals(Agent.Status.CallWaiting, detail.agent.status)
        assertEquals("beef", detail.agent.hook?.secretLast4)
        assertNull(detail.agent.hook?.secret)
        assertEquals("webhook", detail.runs[0].cause?.kind)
        assertEquals("A webhook call (18 bytes)", detail.runs[0].startedBy)
        assertEquals("""{"door":"open"}""", detail.runs[0].cause?.excerpt)
        // Run now, and a run from before triggers, have no cause.
        assertTrue(detail.runs[1].manual)
        assertNull(detail.runs[1].cause)
        assertNull(detail.runs[1].startedBy)
        assertEquals(AgentRun.Outcome.NOT_STARTED, detail.runs[1].outcome)
        assertEquals(false, detail.runs[1].unread)
        assertNull(detail.runs[1].conversationId)
        assertNull(detail.runs[2].time)

        // The secret comes once, with the answer to creating the agent or to a new secret.
        val made = CedarJson.decodeFromString(Agent.serializer(), """
        {"id":"a1","title":"Door","trigger":{"kind":"webhook"},
         "hook":{"url":"https://cedar.example/api/hooks/ab","path":"/api/hooks/ab","secret_last4":"cdef","secret":"0123cdef"}}
        """)
        assertEquals("0123cdef", made.hook?.secret)
        assertEquals(
            """curl -X POST -H "Authorization: Bearer 0123cdef" -H "content-type: application/json" -d '{"door":"open"}' https://cedar.example/api/hooks/ab""",
            made.hook?.curlExample(),
        )
        assertTrue(detail.agent.hook!!.curlExample().contains("Bearer <secret>"))
    }

    @Test
    fun decodesEveryKindOfTrigger() {
        fun trigger(json: String): Trigger = CedarJson.decodeFromString(Agent.serializer(), """{"id":"a","title":"t","trigger":$json}""").trigger

        assertEquals(Trigger.Time("daily", null, "09:00", "UTC"), trigger("""{"kind":"time","frequency":"daily","time":"09:00","timezone":"UTC"}"""))
        assertEquals(Trigger.Once("2026-12-03T09:00", "Europe/Berlin"), trigger("""{"kind":"once","at":"2026-12-03T09:00","timezone":"Europe/Berlin"}"""))
        assertEquals(Trigger.Interval(90), trigger("""{"kind":"interval","every_minutes":90}"""))
        assertEquals(Trigger.Monthly(31, "18:15", "UTC"), trigger("""{"kind":"monthly","day":31,"time":"18:15","timezone":"UTC"}"""))
        assertEquals(
            Trigger.Condition(WatchSource.Url("https://example.com/price", "json"), "/price/eur", Predicate("lt", j("40.0")), 10),
            trigger("""{"kind":"condition","source":{"type":"url","url":"https://example.com/price","as":"json"},"extract":"/price/eur",
                        "predicate":{"op":"lt","value":40.0},"every_minutes":10}"""),
        )
        val tool = trigger("""{"kind":"condition","source":{"type":"tool","name":"weather","input":{"place":"Bern"}},
                               "predicate":{"op":"changes"},"every_minutes":5}""") as Trigger.Condition
        assertEquals(WatchSource.Tool("weather", j("""{"place":"Bern"}""") as kotlinx.serialization.json.JsonObject), tool.source)
        assertEquals(Predicate("changes"), tool.predicate)
        assertNull(tool.extract)
        val records = trigger("""{"kind":"condition","source":{"type":"records","set":"running_log"},"extract":"count",
                                  "predicate":{"op":"gte","value":10}}""") as Trigger.Condition
        assertEquals(WatchSource.Records("running_log"), records.source)
        assertEquals(5, records.everyMinutes, "the server's default")
        assertEquals("10", records.predicate.valueText)
        assertEquals("40", Predicate("lt", j("40.0")).valueText)
        assertEquals("sold out", Predicate("contains", j("\"sold out\"")).valueText)
        assertEquals(Trigger.Webhook, trigger("""{"kind":"webhook"}"""))
        assertEquals(Trigger.Email("from:boss@example.com is:unread", 5), trigger("""{"kind":"email","query":"from:boss@example.com is:unread","every_minutes":5}"""))
        assertEquals(
            Trigger.Calendar(null, "standup", 15, true, 5),
            trigger("""{"kind":"calendar","filter":"standup","minutes_before":15,"new_events":true,"every_minutes":5}"""),
        )
        assertEquals(Trigger.Calendar(calendarId = "work", newEvents = true), trigger("""{"kind":"calendar","calendar_id":"work","new_events":true}"""))
        // New rows unless it says, and the server's default for how often.
        assertEquals(Trigger.Records("expenses", "added", 5), trigger("""{"kind":"records","set":"expenses"}"""))
        assertEquals(Trigger.Records("expenses", "changed", 30), trigger("""{"kind":"records","set":"expenses","on":"changed","every_minutes":30}"""))
        assertEquals(Trigger.Drive("1AbC_def-123", 15), trigger("""{"kind":"drive","folder":"1AbC_def-123","every_minutes":15}"""))
        assertEquals(Trigger.Device, trigger("""{"kind":"device"}"""))

        assertEquals(
            listOf(
                TriggerGroup.SCHEDULE, TriggerGroup.SCHEDULE, TriggerGroup.SCHEDULE, TriggerGroup.SCHEDULE, TriggerGroup.CONDITION, TriggerGroup.CONDITION,
                TriggerGroup.WEBHOOK, TriggerGroup.WEBHOOK, TriggerGroup.MAIL_CALENDAR, TriggerGroup.MAIL_CALENDAR, TriggerGroup.MAIL_CALENDAR,
            ),
            listOf("time", "once", "interval", "monthly", "condition", "records", "webhook", "device", "email", "calendar", "drive").map { TriggerKind.of(it)!!.group },
        )
        assertEquals(TriggerKind.entries.map { it.group }, TriggerKind.entries.map { kind -> trigger("""{"kind":"${kind.id}","set":"s","folder":"folder1","frequency":"daily","time":"09:00","timezone":"UTC","at":"2026-12-03T09:00","every_minutes":60,"day":1,"source":{"type":"records","set":"s"},"predicate":{"op":"changes"}}""").group })
        assertTrue(tool.watches && tool.byEvent && !tool.isClock)
        assertTrue(Trigger.Webhook.byEvent && !Trigger.Webhook.watches)
        // Records and a folder are watched (and can be tried out); a device only starts runs.
        assertTrue(Trigger.Records("expenses").watches && Trigger.Records("expenses").byEvent && TriggerKind.RECORDS.watches)
        assertTrue(Trigger.Drive("folder1").watches && Trigger.Drive("folder1").byEvent && TriggerKind.DRIVE.watches)
        assertTrue(Trigger.Device.byEvent && !Trigger.Device.watches && !Trigger.Device.isClock)
        assertTrue(TriggerKind.DEVICE.byEvent && !TriggerKind.DEVICE.watches)
        assertEquals(listOf(30, 15, null), listOf(Trigger.Records("s", "changed", 30), Trigger.Drive("folder1", 15), Trigger.Device).map { it.checkMinutes })
        assertTrue(Trigger.Interval(15).isClock && !Trigger.Interval(15).byEvent)
        assertEquals("Europe/Berlin", Trigger.Once("2026-12-03T09:00", "Europe/Berlin").timezone)
        assertNull(Trigger.Interval(15).timezone)
    }

    @Test
    fun aTriggerThisAppDoesNotKnowStillDecodes() {
        // A newer server's kind must not break the list: it is kept as it came, and shown read-only.
        val list = CedarJson.decodeFromString(AgentList.serializer(), """
        {"agents":[{"id":"a1","title":"Tides","enabled":true,"trigger":{"kind":"tide","station":"Brest","above_m":4.5}},
                   {"id":"a2","title":"Odd clock","trigger":{"kind":"time","frequency":"daily"}},
                   {"id":"a3","title":"Odd source","trigger":{"kind":"condition","source":{"type":"sensor","pin":4},"predicate":{"op":"changes"}}},
                   {"id":"a4","title":"No trigger","trigger":null},
                   {"id":"a5","title":"Not an object","trigger":"soon"},
                   {"id":"a6","title":"News","trigger":{"kind":"interval","every_minutes":60}},
                   {"id":"a7","title":"Odd rows","trigger":{"kind":"records","set":"expenses","on":"deleted"}},
                   {"id":"a8","title":"No folder","trigger":{"kind":"drive","every_minutes":5}}]}
        """)
        assertEquals(8, list.agents.size)
        // A way of watching records this app doesn't know is not shown as one it does.
        assertEquals("records", (list.agents[6].trigger as Trigger.Unknown).kind)
        assertEquals("drive", (list.agents[7].trigger as Trigger.Unknown).kind)
        val tide = list.agents[0].trigger as Trigger.Unknown
        assertEquals("tide", tide.kind)
        assertEquals(4.5, tide.raw["above_m"].dbl)
        assertEquals(TriggerGroup.OTHER, tide.group)
        assertEquals(Agent.Status.Active, list.agents[0].status)
        assertNull(TriggerDraft.from(tide, "UTC"), "it can't be edited here")
        // One of ours that doesn't read as it should is kept the same way.
        assertEquals("time", (list.agents[1].trigger as Trigger.Unknown).kind)
        assertEquals(TriggerGroup.OTHER, list.agents[1].trigger.group)
        assertEquals("condition", (list.agents[2].trigger as Trigger.Unknown).kind)
        assertEquals(Trigger.Unknown(""), list.agents[3].trigger)
        assertEquals(Trigger.Unknown(""), list.agents[4].trigger)
        assertEquals(Trigger.Interval(60), list.agents[5].trigger)
        // And goes back out as it came, were it ever sent.
        assertEquals(j("""{"kind":"tide","station":"Brest","above_m":4.5}"""), tide.toJson())
    }

    @Test
    fun derivesWhatAnAgentIsDoing() {
        fun agent(json: String): Agent = CedarJson.decodeFromString(Agent.serializer(), """{"id":"a","title":"t",$json}""")
        val interval = """"trigger":{"kind":"interval","every_minutes":60}"""
        val once = """"trigger":{"kind":"once","at":"2026-12-03T09:00","timezone":"UTC"}"""
        val email = """"trigger":{"kind":"email","query":"","every_minutes":5}"""

        assertEquals(Agent.Status.Paused, agent(""""enabled":false,"next_run_at":"2026-12-03T09:00:00Z",$interval""").status)
        assertEquals(Agent.Status.Paused, agent(""""enabled":false,"next_run_at":"2026-12-03T09:00:00Z",$once""").status)
        // A one-off that has run switched itself off, and has no next run.
        assertEquals(Agent.Status.Done, agent(""""enabled":false,"next_run_at":null,"last_run_at":"2026-12-03T09:00:02Z",$once""").status)
        // Paused wins over a failing check.
        assertEquals(Agent.Status.Paused, agent(""""enabled":false,"last_error":"timeout",$email""").status)
        assertEquals(Agent.Status.CheckFailing("Gmail is not connected"), agent(""""enabled":true,"last_error":"Gmail is not connected",$email""").status)
        assertEquals(Agent.Status.NextRun(CedarDate.parse("2026-12-03T09:00:00Z")), agent(""""next_run_at":"2026-12-03T09:00:00Z",$once""").status)
        assertEquals(Agent.Status.NextRun(null), agent(interval).status)
        assertEquals(
            Agent.Status.Watching(CedarDate.parse("2026-11-12T10:00:00Z")),
            agent(""""next_check_at":"2026-11-12T10:05:00Z","last_checked_at":"2026-11-12T10:00:00Z",$email""").status,
        )
        assertEquals(Agent.Status.Watching(null), agent(email).status)
        assertEquals(Agent.Status.WaitingForCalls, agent(""""trigger":{"kind":"webhook"}""").status)
        assertEquals(Agent.Status.CallWaiting, agent(""""waiting":true,"trigger":{"kind":"webhook"}""").status)
        // A device agent has no next run and no next check: it waits to be asked.
        assertEquals(Agent.Status.WaitingForDevice, agent(""""next_run_at":null,"next_check_at":null,"trigger":{"kind":"device"}""").status)
        assertEquals(Agent.Status.Paused, agent(""""enabled":false,"trigger":{"kind":"device"}""").status)
        assertEquals(
            Agent.Status.Watching(CedarDate.parse("2026-11-12T10:00:00Z")),
            agent(""""last_checked_at":"2026-11-12T10:00:00Z","trigger":{"kind":"records","set":"expenses"}""").status,
        )
        assertEquals(Agent.Status.Watching(null), agent(""""trigger":{"kind":"drive","folder":"1AbC_def-123"}""").status)
        assertEquals(
            Agent.Status.CheckFailing("Google is not connected"),
            agent(""""last_error":"Google is not connected","trigger":{"kind":"drive","folder":"1AbC_def-123"}""").status,
        )
    }

    @Test
    fun decodesTheActivityFeedAndATriedTrigger() {
        val page = CedarJson.decodeFromString(ActivityPage.serializer(), """
        {"items":[{"id":"r9","schedule_id":"a1","conversation_id":"c9","turn_id":"t9","due_at":"2026-11-12T08:00:00Z",
                   "started_at":"2026-11-12T08:00:01.5Z","manual":false,"error":null,
                   "cause":{"kind":"mail","summary":"New mail from Ada: Invoice","excerpt":"From: Ada","count":1},
                   "turn":{"id":"t9","conversation_id":"c9","seq":1,"run_id":"x","status":"running"},
                   "agent":{"id":"a1","title":"Invoices","trigger_kind":"email"}},
                  {"id":"r8","schedule_id":"a2","conversation_id":"c8","turn_id":"t8","due_at":"2026-11-12T07:00:00Z",
                   "started_at":"2026-11-12T07:00:00Z","manual":true,"error":null,"cause":null,"turn":null,
                   "agent":{"id":"a2","title":"News","trigger_kind":"tide"}}],
         "next_before":"2026-11-12T07:00:00.123456Z"}
        """)
        assertEquals(listOf("Invoices", "News"), page.items.map { it.agent?.title })
        assertEquals("email", page.items[0].agent?.triggerKind)
        assertEquals("New mail from Ada: Invoice", page.items[0].startedBy)
        assertTrue(page.items[0].isActive)
        assertTrue(page.items[1].manual)
        assertNull(page.items[1].startedBy)
        // Handed back as it came, so the next page starts exactly there.
        assertEquals("2026-11-12T07:00:00.123456Z", page.nextBefore)
        assertNull(CedarJson.decodeFromString(ActivityPage.serializer(), """{"items":[],"next_before":null}""").nextBefore)

        val fires = CedarJson.decodeFromString(TriggerTest.serializer(), """
        {"ok":true,"value":"38.5","would_fire":true,"summary":"The value is 38.5 (below 40)","sample":{"text":"{\n  \"price\": 38.5\n}","cut":false,"json":true}}
        """)
        assertTrue(fires.ok && fires.wouldFire)
        assertEquals("38.5", fires.valueText)
        assertEquals("The value is 38.5 (below 40)", fires.summary)
        assertEquals(true, fires.sample?.json)
        val waits = CedarJson.decodeFromString(TriggerTest.serializer(), """
        {"ok":true,"value":"3 threads","would_fire":false,"summary":null,"sample":{"text":"…","cut":true,"json":false}}
        """)
        assertFalse(waits.wouldFire)
        assertNull(waits.summary)
        assertEquals(true, waits.sample?.cut)
        val failed = CedarJson.decodeFromString(TriggerTest.serializer(), """{"ok":false,"error":"nothing at /price/usd","sample":{"text":"{}","cut":false,"json":true}}""")
        assertFalse(failed.ok)
        assertEquals("nothing at /price/usd", failed.error)
        assertEquals("{}", failed.sample?.text)
        assertNull(CedarJson.decodeFromString(TriggerTest.serializer(), """{"ok":false,"error":"HTTP 500"}""").sample)

        // A conversation that is an agent's run says whose.
        val conversation = CedarJson.decodeFromString(ConversationDetail.serializer(), """
        {"conversation":{"id":"c9","title":"Invoices · Thu 12 Nov","schedule_id":"a1","created_at":"2026-11-12T08:00:00Z","updated_at":"2026-11-12T08:00:00Z"},
         "turns":[],"agent":{"id":"a1","title":"Invoices","trigger_kind":"email"}}
        """)
        assertEquals(AgentRef("a1", "Invoices", "email"), conversation.agent)

        val catalog = CedarJson.decodeFromString(ToolCatalog.serializer(), """
        {"groups":[{"id":"weather","label":"Weather","available":true,"tools":[{"name":"weather","description":"The forecast","writes":false,"pollable":true}]},
                   {"id":"gmail","label":"Gmail","available":false,"reason":"Google is not connected","tools":[
                      {"name":"gmail_search_threads","description":"Search","writes":false,"pollable":true},{"name":"gmail_send","description":"Send","writes":true}]},
                   {"id":"custom","label":"Your tools","available":true,"tools":[{"name":"door_sensor","description":"","pollable":true}]},
                   {"id":"mcp_notes","available":true,"discovered":false,"tools":[]}],
         "sources":[{"name":"url","description":"A web address"}]}
        """)
        assertEquals(listOf("weather", "gmail_search_threads", "door_sensor"), catalog.pollable.map { it.second.name })
        assertTrue(catalog.isPersonal("door_sensor"))
        assertFalse(catalog.isPersonal("weather"))
        assertEquals("mcp_notes", catalog.groups[3].label)
        assertEquals(false, catalog.groups[3].discovered)

        val notifications = CedarJson.decodeFromString(NotificationStatus.serializer(), """{"default_method":"android","scope":"attention","configured":["android","email"],"desktop":{"listening":false}}""")
        assertEquals("android", notifications.defaultMethod)
        assertEquals(listOf("android", "email"), notifications.configured)
    }

    @Test
    fun encodesAnAgentForEveryKindOfTrigger() {
        fun body(trigger: Trigger) = AgentBody(title = "T", prompt = "P", trigger = trigger, timezone = "Europe/Zurich").toJson()
        fun expect(trigger: String, value: Trigger) =
            assertEquals(j("""{"title":"T","prompt":"P","trigger":$trigger,"timezone":"Europe/Zurich"}"""), body(value))

        expect("""{"kind":"time","frequency":"weekly","weekday":2,"time":"07:30","timezone":"Europe/Zurich"}""", Trigger.Time("weekly", 2, "07:30", "Europe/Zurich"))
        // No weekday unless it is weekly: the server refuses what it doesn't expect.
        expect("""{"kind":"time","frequency":"daily","time":"07:30","timezone":"Europe/Zurich"}""", Trigger.Time("daily", null, "07:30", "Europe/Zurich"))
        expect("""{"kind":"once","at":"2026-12-03T09:00","timezone":"Europe/Zurich"}""", Trigger.Once("2026-12-03T09:00", "Europe/Zurich"))
        expect("""{"kind":"interval","every_minutes":45}""", Trigger.Interval(45))
        expect("""{"kind":"monthly","day":1,"time":"08:00","timezone":"Europe/Zurich"}""", Trigger.Monthly(1, "08:00", "Europe/Zurich"))
        // A URL source's format is called `as`, and is left out when the server is to tell.
        expect(
            """{"kind":"condition","source":{"type":"url","url":"https://example.com/p","as":"json"},"extract":"price.eur","predicate":{"op":"lt","value":40},"every_minutes":10}""",
            Trigger.Condition(WatchSource.Url("https://example.com/p", "json"), "price.eur", Predicate.of("lt", "40")!!, 10),
        )
        expect(
            """{"kind":"condition","source":{"type":"url","url":"https://example.com/p"},"predicate":{"op":"changes"},"every_minutes":5}""",
            Trigger.Condition(WatchSource.Url("https://example.com/p"), null, Predicate.of("changes", "ignored")!!),
        )
        expect(
            """{"kind":"condition","source":{"type":"tool","name":"weather","input":{"place":"Bern"}},"extract":"/now/temp","predicate":{"op":"gte","value":30.5},"every_minutes":60}""",
            Trigger.Condition(WatchSource.Tool("weather", j("""{"place":"Bern"}""") as kotlinx.serialization.json.JsonObject), "/now/temp", Predicate.of("gte", "30,5")!!, 60),
        )
        expect(
            """{"kind":"condition","source":{"type":"records","set":"running_log"},"extract":"count","predicate":{"op":"contains","value":"12"},"every_minutes":5}""",
            Trigger.Condition(WatchSource.Records("running_log"), "count", Predicate.of("contains", " 12 ")!!),
        )
        expect("""{"kind":"webhook"}""", Trigger.Webhook)
        expect("""{"kind":"email","query":"is:unread","every_minutes":5}""", Trigger.Email("is:unread"))
        expect("""{"kind":"calendar","filter":"standup","minutes_before":15,"new_events":false,"every_minutes":5}""", Trigger.Calendar(filter = "standup", minutesBefore = 15))
        expect("""{"kind":"calendar","calendar_id":"work","new_events":true,"every_minutes":30}""", Trigger.Calendar(calendarId = "work", newEvents = true, everyMinutes = 30))
        expect("""{"kind":"records","set":"expenses","on":"added","every_minutes":5}""", Trigger.Records("expenses"))
        expect("""{"kind":"records","set":"expenses","on":"changed","every_minutes":60}""", Trigger.Records("expenses", Trigger.Records.CHANGED, 60))
        expect("""{"kind":"drive","folder":"1AbC_def-123","every_minutes":5}""", Trigger.Drive("1AbC_def-123"))
        expect("""{"kind":"device"}""", Trigger.Device)

        assertNull(Predicate.of("gt", "warm"), "a threshold needs a number")
        assertNull(Predicate.of("equals", "  "), "equals needs something to compare with")

        // Everything a body can carry; `null` is told from absent.
        assertEquals(
            j("""{"title":"T","prompt":"P","model":"m1","reasoning":"high","enabled":false,"conversation_id":"c1","tools":["weather","web"],"notify":"none",
                  "trigger":{"kind":"webhook"},"timezone":"UTC","min_interval_secs":600,"max_runs_per_day":10}"""),
            AgentBody(
                title = "T", prompt = "P", model = "m1", reasoning = "high", enabled = false, conversationId = "c1",
                tools = Change.Set(listOf("weather", "web")), notify = Change.Set("none"), trigger = Trigger.Webhook, timezone = "UTC",
                minIntervalSecs = Change.Set(600), maxRunsPerDay = Change.Set(10),
            ).toJson(),
        )
        assertEquals(
            j("""{"model":"","reasoning":"","tools":null,"notify":null,"min_interval_secs":null,"max_runs_per_day":null}"""),
            AgentBody(model = "", reasoning = "", tools = Change.Clear, notify = Change.Clear, minIntervalSecs = Change.Clear, maxRunsPerDay = Change.Clear).toJson(),
        )
        assertEquals(j("""{"enabled":true}"""), AgentBody(enabled = true).toJson())
    }

    @Test
    fun buildsATriggerFromWhatTheFormHolds() {
        fun ready(draft: TriggerDraft, personalTool: Boolean = false): Trigger = (draft.build(personalTool = personalTool) as TriggerDraft.Built.Ready).trigger
        fun problem(draft: TriggerDraft, personalTool: Boolean = false, now: java.time.LocalDateTime? = null): TriggerProblem =
            (draft.build(personalTool = personalTool, now = now) as TriggerDraft.Built.Invalid).problem
        val draft = TriggerDraft(timezone = "Europe/Zurich")

        assertEquals(Trigger.Time("daily", null, "08:00", "Europe/Zurich"), ready(draft))
        assertEquals(Trigger.Time("weekly", 4, "07:05", "Europe/Zurich"), ready(draft.copy(frequency = "weekly", weekday = 4, time = "7:05")))
        assertEquals(TriggerProblem.Time, problem(draft.copy(time = "25:00")))
        assertEquals(TriggerProblem.Time, problem(draft.copy(time = "soon")))

        val once = draft.copy(kind = TriggerKind.ONCE, date = "2026-12-03", time = "09:00")
        assertEquals(Trigger.Once("2026-12-03T09:00", "Europe/Zurich"), ready(once))
        assertEquals(TriggerProblem.Date, problem(once.copy(date = "")))
        assertEquals(TriggerProblem.InThePast, problem(once, now = java.time.LocalDateTime.parse("2026-12-03T09:00:00")))
        assertEquals(Trigger.Once("2026-12-03T09:00", "Europe/Zurich"), (once.build(now = java.time.LocalDateTime.parse("2026-12-03T08:59:00")) as TriggerDraft.Built.Ready).trigger)

        val interval = draft.copy(kind = TriggerKind.INTERVAL)
        assertEquals(Trigger.Interval(60), ready(interval))
        assertEquals(Trigger.Interval(2880), ready(interval.copy(every = "2", everyUnit = Span.DAYS)))
        assertEquals(TriggerProblem.Every(15, 10080), problem(interval.copy(every = "10", everyUnit = Span.MINUTES)))
        assertEquals(TriggerProblem.Every(15, 10080), problem(interval.copy(every = "8", everyUnit = Span.DAYS)))
        assertEquals(TriggerProblem.Every(15, 10080), problem(interval.copy(every = "")))

        assertEquals(Trigger.Monthly(31, "08:00", "Europe/Zurich"), ready(draft.copy(kind = TriggerKind.MONTHLY, day = "31")))
        assertEquals(TriggerProblem.Day, problem(draft.copy(kind = TriggerKind.MONTHLY, day = "32")))

        val condition = draft.copy(kind = TriggerKind.CONDITION, url = " https://example.com/p ", urlFormat = "json", extract = " price ", op = "lt", value = "40")
        assertEquals(Trigger.Condition(WatchSource.Url("https://example.com/p", "json"), "price", Predicate("lt", j("40")), 5), ready(condition))
        assertEquals(WatchSource.Url("https://example.com/p", null), (ready(condition.copy(urlFormat = "")) as Trigger.Condition).source)
        assertEquals(TriggerProblem.Url, problem(condition.copy(url = "example.com")))
        assertEquals(TriggerProblem.Number, problem(condition.copy(value = "cheap")))
        assertEquals(TriggerProblem.Value, problem(condition.copy(op = "equals", value = "")))
        assertEquals(Predicate("changes"), (ready(condition.copy(op = "changes")) as Trigger.Condition).predicate)
        assertEquals(TriggerProblem.Every(1, 10080), problem(condition.copy(check = "0")))
        val tool = condition.copy(sourceType = TriggerDraft.SOURCE_TOOL, tool = "door_sensor", toolInput = "", check = "2")
        assertEquals(WatchSource.Tool("door_sensor"), (ready(tool) as Trigger.Condition).source)
        assertEquals(TriggerProblem.Tool, problem(tool.copy(tool = "")))
        assertEquals(TriggerProblem.ToolInput, problem(tool.copy(toolInput = "[1]")))
        assertEquals(TriggerProblem.ToolInput, problem(tool.copy(toolInput = "{place")))
        // A personal tool starts a container for every check, so it is checked less often.
        assertEquals(TriggerProblem.Every(5, 10080), problem(tool, personalTool = true))
        assertEquals(2, (ready(tool) as Trigger.Condition).everyMinutes)
        val records = condition.copy(sourceType = TriggerDraft.SOURCE_RECORDS, recordSet = "running_log", extract = "count", op = "gte", value = "10")
        assertEquals(Trigger.Condition(WatchSource.Records("running_log"), "count", Predicate("gte", j("10")), 5), ready(records))
        assertEquals(TriggerProblem.RecordSet, problem(records.copy(recordSet = " ")))

        assertEquals(Trigger.Webhook, ready(draft.copy(kind = TriggerKind.WEBHOOK)))
        assertEquals(Trigger.Email("is:unread", 120), ready(draft.copy(kind = TriggerKind.EMAIL, query = " is:unread ", check = "2", checkUnit = Span.HOURS)))
        assertEquals(Trigger.Email("", 5), ready(draft.copy(kind = TriggerKind.EMAIL)), "an empty query is any mail")

        val calendar = draft.copy(kind = TriggerKind.CALENDAR, filter = " standup ")
        assertEquals(Trigger.Calendar(null, "standup", 30, false, 5), ready(calendar))
        assertEquals(Trigger.Calendar(null, null, null, true, 5), ready(calendar.copy(filter = "", beforeEvents = false, newEvents = true)))
        assertEquals(TriggerProblem.CalendarNeedsOne, problem(calendar.copy(beforeEvents = false)))
        assertEquals(TriggerProblem.MinutesBefore(10080), problem(calendar.copy(minutesBefore = "20000")))

        val rows = draft.copy(kind = TriggerKind.RECORDS, recordSet = " expenses ")
        assertEquals(Trigger.Records("expenses", "added", 5), ready(rows))
        assertEquals(Trigger.Records("expenses", "changed", 60), ready(rows.copy(recordsOn = "changed", check = "1", checkUnit = Span.HOURS)))
        assertEquals(TriggerProblem.RecordSet, problem(rows.copy(recordSet = "")))
        assertEquals(TriggerProblem.Every(1, 10080), problem(rows.copy(check = "")))

        // A folder's address in the browser, or its ID; the ID is what is sent.
        val folder = draft.copy(kind = TriggerKind.DRIVE, folder = " https://drive.google.com/drive/folders/1AbC_def-123?usp=sharing ")
        assertEquals(Trigger.Drive("1AbC_def-123", 5), ready(folder))
        assertEquals(Trigger.Drive("1AbC_def-123", 30), ready(folder.copy(folder = "1AbC_def-123", check = "30")))
        assertEquals("1AbC_def-123", Trigger.Drive.folderId("https://drive.google.com/drive/u/0/folders/1AbC_def-123/"))
        assertEquals(TriggerProblem.Folder, problem(folder.copy(folder = "my receipts")))
        assertEquals(TriggerProblem.Folder, problem(folder.copy(folder = "")))
        assertEquals(TriggerProblem.Folder, problem(folder.copy(folder = "https://drive.google.com/drive/folders/")))
        assertEquals(TriggerProblem.Folder, problem(folder.copy(folder = "a' or name contains '")))
        assertEquals(TriggerProblem.Every(1, 10080), problem(folder.copy(check = "8", checkUnit = Span.DAYS)))

        assertEquals(Trigger.Device, ready(draft.copy(kind = TriggerKind.DEVICE)))

        // Editing: the draft of a trigger builds that trigger again, in the trigger's own zone.
        val triggers = listOf(
            Trigger.Time("weekly", 6, "07:30", "Asia/Tokyo"),
            Trigger.Time("weekdays", null, "18:00", "Asia/Tokyo"),
            Trigger.Once("2026-12-03T09:00", "Asia/Tokyo"),
            Trigger.Interval(90),
            Trigger.Interval(10080),
            Trigger.Monthly(15, "06:45", "Asia/Tokyo"),
            Trigger.Condition(WatchSource.Url("https://example.com/p", "text"), null, Predicate("contains", j("\"sold out\"")), 1440),
            Trigger.Condition(WatchSource.Tool("weather", j("""{"place":"Bern"}""") as kotlinx.serialization.json.JsonObject), "/now/temp", Predicate("gt", j("30")), 60),
            Trigger.Condition(WatchSource.Records("running_log"), "count", Predicate("changes"), 5),
            Trigger.Webhook,
            Trigger.Email("label:invoices", 15),
            Trigger.Calendar("work", "standup", 0, true, 5),
            Trigger.Calendar(null, null, null, true, 5),
            Trigger.Records("expenses", "changed", 120),
            Trigger.Records("expenses"),
            Trigger.Drive("1AbC_def-123", 15),
            Trigger.Device,
        )
        for (trigger in triggers) {
            assertEquals(trigger, ready(TriggerDraft.from(trigger, "Europe/Zurich")!!), "$trigger")
        }
        assertEquals("Asia/Tokyo", TriggerDraft.from(triggers[0], "Europe/Zurich")!!.timezone)
        assertEquals("Europe/Zurich", TriggerDraft.from(Trigger.Webhook, "Europe/Zurich")!!.timezone)
        assertEquals(90 to Span.MINUTES, Span.split(90))
        assertEquals(2 to Span.HOURS, Span.split(120))
        assertEquals(7 to Span.DAYS, Span.split(10080))
    }

    @Test
    fun decodesWhatADeviceGetsWhenItAsksForARun() {
        val started = CedarJson.decodeFromString(DeviceStart.serializer(), """{"started":true,"conversation_id":"c9"}""")
        assertTrue(started.started)
        assertEquals("c9", started.conversationId)
        assertNull(started.held)
        for (why in listOf(DeviceStart.BUSY, DeviceStart.TOO_SOON, DeviceStart.DAILY_LIMIT, DeviceStart.CEDAR_BUSY, "something_new")) {
            val held = CedarJson.decodeFromString(DeviceStart.serializer(), """{"started":false,"held":"$why"}""")
            assertFalse(held.started)
            assertEquals(why, held.held)
            assertNull(held.conversationId)
        }
        assertEquals(listOf("busy", "too_soon", "daily_limit", "cedar_busy"), listOf(DeviceStart.BUSY, DeviceStart.TOO_SOON, DeviceStart.DAILY_LIMIT, DeviceStart.CEDAR_BUSY))

        // What goes along: blank fields are left out, and nothing at all is an empty object.
        assertEquals(j("{}"), DeviceRequest().toJson())
        assertEquals(j("""{"source":"automation"}"""), DeviceRequest(source = "automation", text = "  ", title = "", url = null).toJson())
        assertEquals(
            j("""{"source":"share","text":"Read this","title":"An article","url":"https://example.com/a"}"""),
            DeviceRequest("share", " Read this ", " An article ", "https://example.com/a").toJson(),
        )

        // Shared from another app: the subject is the title, and the first link in the text the URL.
        assertEquals(
            DeviceRequest("share", "Worth a look: https://example.com/a?b=1. And https://example.org", "An article", "https://example.com/a?b=1"),
            DeviceRequest.shared("  Worth a look: https://example.com/a?b=1. And https://example.org ", " An article "),
        )
        // A browser shares the address alone: it is not sent twice.
        assertEquals(DeviceRequest("share", null, "Cedars", "https://example.com/cedars"), DeviceRequest.shared("https://example.com/cedars", "Cedars"))
        assertEquals(DeviceRequest("share", "Buy milk", null, null), DeviceRequest.shared("Buy milk", " "))
        assertEquals(DeviceRequest("share", "(see http://example.com/x)", null, "http://example.com/x"), DeviceRequest.shared("(see http://example.com/x)", null))
        assertEquals("https://en.wikipedia.org/wiki/Cedar_(plant)", DeviceRequest.shared("Cedars: https://en.wikipedia.org/wiki/Cedar_(plant).", null).url)
        assertEquals(DeviceRequest("share"), DeviceRequest.shared(null, null))
        assertEquals(16384, DeviceRequest.MAX_BYTES)

        // An id another app hands over is used in a path: only what an id can be gets through.
        assertEquals("3f2b8c1e-5d4a-4f6b-9c7d-0a1b2c3d4e5f", DeviceRequest.agentId(" 3f2b8c1e-5d4a-4f6b-9c7d-0a1b2c3d4e5f "))
        for (bad in listOf(null, "", " ", "..", "a1/run", "../conversations/c1", "a1?x=1", "a1#", "a%2F", "a b", "ä1", "a".repeat(65))) {
            assertNull(DeviceRequest.agentId(bad), "$bad")
        }
    }

    @Test
    fun decodesAndEncodesFollowupDecisions() {
        val accepted = CedarJson.decodeFromString(FollowupDecision.serializer(), """
        {"followup":{"turn_id":"t1","call_id":"call_7","status":"accepted","agent_id":"a9","decided_at":"2026-11-12T10:00:00.123456Z"},
         "agent":{"id":"a9","title":"Has the package shipped?","prompt":"Check the tracking page.","enabled":true,"timezone":"Europe/Zurich",
                  "trigger":{"kind":"once","at":"2026-12-04T09:00","timezone":"Europe/Zurich"},"next_run_at":"2026-12-04T08:00:00Z"}}
        """)
        assertTrue(accepted.followup.isAccepted && !accepted.followup.isDismissed)
        assertEquals("call_7", accepted.followup.callId)
        assertEquals("a9", accepted.followup.agentId)
        assertEquals(CedarDate.parse("2026-11-12T10:00:00.123456Z"), accepted.followup.decidedAt)
        assertEquals(Trigger.Once("2026-12-04T09:00", "Europe/Zurich"), accepted.agent?.trigger)

        val dismissed = CedarJson.decodeFromString(
            FollowupDecision.serializer(),
            """{"followup":{"turn_id":"t1","call_id":"call_8","status":"dismissed","agent_id":null,"decided_at":"2026-11-12T10:00:00Z"},"agent":null}""",
        )
        assertTrue(dismissed.followup.isDismissed && !dismissed.followup.isAccepted)
        assertNull(dismissed.followup.agentId)
        assertNull(dismissed.agent)
        // Accepted, and the agent deleted since: there is nothing to open.
        val gone = CedarJson.decodeFromString(FollowupDecision.serializer(), """{"followup":{"turn_id":"t1","call_id":"c","status":"accepted","agent_id":null},"agent":null}""")
        assertTrue(gone.followup.isAccepted)
        assertNull(gone.followup.agentId)

        assertEquals(j("""{"decision":"dismiss"}"""), FollowupChoice.Dismiss.toJson())
        assertEquals(
            j("""{"decision":"accept","title":"Has the package shipped?","prompt":"Check the tracking page.","at":"2026-12-04T08:00:00Z","timezone":"Europe/Zurich"}"""),
            FollowupChoice.Accept("Has the package shipped?", "Check the tracking page.", "2026-12-04T08:00:00Z", "Europe/Zurich").toJson(),
        )
    }

    @Test
    fun decodesAConversationWithItsFollowups() {
        val turn = """{"id":"t1","conversation_id":"c1","seq":1,"run_id":"r1","prompt":"Track my package","status":"completed"}"""
        val conversation = """{"id":"c1","title":"Package","created_at":"2026-11-12T09:00:00Z","updated_at":"2026-11-12T09:05:00Z"}"""
        val detail = CedarJson.decodeFromString(ConversationDetail.serializer(), """
        {"conversation":$conversation,"turns":[$turn],
         "followups":[{"turn_id":"t1","call_id":"call_7","status":"accepted","agent_id":"a9","decided_at":"2026-11-12T10:00:00Z"},
                      {"turn_id":"t1","call_id":"call_8","status":"dismissed","agent_id":null,"decided_at":"2026-11-12T10:01:00Z"}]}
        """)
        assertEquals(listOf("call_7" to "accepted", "call_8" to "dismissed"), detail.followups.map { it.callId to it.status })
        assertEquals(listOf("t1", "t1"), detail.followups.map { it.turnId })
        assertEquals("a9", detail.followups[0].agentId)
        assertNull(detail.agent)
        // A server from before follow-ups leaves the field out: every suggestion is still open.
        val old = CedarJson.decodeFromString(ConversationDetail.serializer(), """{"conversation":$conversation,"turns":[$turn]}""")
        assertEquals(emptyList(), old.followups)
    }

    @Test
    fun parsesASuggestedFollowUp() {
        val output = """{"follow_up":{"title":" Has the package shipped? ","prompt":"Check https://example.com/track/123 and say whether it shipped.","at":"2026-12-04T08:00:00Z"},
                         "note":"Tell the user what you suggested and when; don't say it is scheduled."}"""
        val suggestion = FollowUpSuggestion.parse(output)!!
        assertEquals("Has the package shipped?", suggestion.title)
        assertEquals("Check https://example.com/track/123 and say whether it shipped.", suggestion.prompt)
        assertEquals(CedarDate.parse("2026-12-04T08:00:00Z"), suggestion.at)
        assertEquals("2026-12-04T08:00:00Z", suggestion.atText, "accepting sends the time back as the tool gave it")
        assertEquals("Tell the user what you suggested and when; don't say it is scheduled.", suggestion.note)
        // One whose time has passed can only be dismissed.
        assertFalse(suggestion.isPast(CedarDate.parse("2026-12-04T07:59:59Z")!!))
        assertTrue(suggestion.isPast(CedarDate.parse("2026-12-04T08:00:00Z")!!))
        assertTrue(suggestion.isPast(CedarDate.parse("2026-12-05T08:00:00Z")!!))
        // A time with an offset or fractional seconds reads too.
        assertEquals(suggestion.at, FollowUpSuggestion.parse("""{"follow_up":{"title":"t","prompt":"p","at":"2026-12-04T09:00:00.000+01:00"}}""")?.at)

        assertNull(FollowUpSuggestion.parse("""{"follow_up":{"title":"t","prompt":"p"}}"""), "no time")
        assertNull(FollowUpSuggestion.parse("""{"follow_up":{"title":"t","prompt":"p","at":"on Friday"}}"""))
        assertNull(FollowUpSuggestion.parse("""{"follow_up":{"title":" ","prompt":"p","at":"2026-12-04T08:00:00Z"}}"""))
        assertNull(FollowUpSuggestion.parse("""{"follow_up":{"title":"t","prompt":"","at":"2026-12-04T08:00:00Z"}}"""))
        assertNull(FollowUpSuggestion.parse("""{"questions":[]}"""))
        assertNull(FollowUpSuggestion.parse("give title as text"))
    }

    @Test
    fun parsesDatesWithAnyPrecision() {
        assertTrue(CedarDate.parse("2026-10-12T03:36:00Z") != null)
        assertTrue(CedarDate.parse("2026-10-12T03:36:00.1Z") != null)
        assertTrue(CedarDate.parse("2026-10-12T03:36:00.123456789+00:00") != null)
        assertNull(CedarDate.parse("yesterday"))
    }

    @Test
    fun errorEnvelope() {
        val body = """{"error":{"code":"conflict","message":"wait for the current response to finish, or stop it"}}""".toByteArray()
        assertEquals(
            ChatException.Api(409, "conflict", "wait for the current response to finish, or stop it"),
            ChatClient.error(409, body),
        )
        assertEquals(ChatException.Unauthorized, ChatClient.error(401, ByteArray(0)))
        assertEquals(ChatException.Api(502, "http_502", "cedar-chat returned HTTP 502"), ChatClient.error(502, "<html>".toByteArray()))
    }

    @Test
    fun tlsErrorOnExplicitPortHintsAtTailscaleServe() {
        val tls = SSLHandshakeException("handshake failed")
        val hinted = ChatClient.unreachable(tls, "https://spark.ts.net:3000".toHttpUrl()) as ChatException.Unreachable
        assertTrue(hinted.detail.contains("Port 3000 may serve plain HTTP"))
        assertEquals(ChatException.Unreachable("handshake failed"), ChatClient.unreachable(tls, "https://spark.ts.net".toHttpUrl()))
        val offline = IOException("offline")
        assertEquals(ChatException.Unreachable("offline"), ChatClient.unreachable(offline, "https://spark.ts.net:3000".toHttpUrl()))
        // Android's network security config refuses cleartext: the error says to use HTTPS.
        val cleartext = UnknownServiceException("CLEARTEXT communication to chat.local not permitted by network security policy")
        assertEquals(
            ChatException.Unreachable(ServerSettings.HTTPS_ONLY, ChatException.Unreachable.Hint.HttpsOnly),
            ChatClient.unreachable(cleartext, "http://chat.local".toHttpUrl()),
        )
        assertEquals(ChatException.Unreachable.Hint.PlainHttpPort(3000, "handshake failed"), hinted.hint, "the app words the hint itself")
    }

    @Test
    fun webURLAndFileRequests() {
        val client = ChatClient("http://chat.local:3000/".toHttpUrl(), "tok")
        assertEquals("http://chat.local:3000/#/c/c1", client.webURL("c1"))
        val request = client.fileRequest("c1", "out/my chart.png")
        assertEquals("http://chat.local:3000/api/conversations/c1/files/out/my%20chart.png", request.url.toString())
        assertEquals("Bearer tok", request.header("Authorization"))
        val open = ChatClient.from(ServerSettings(serverURL = "http://x"))
        assertNull(open.fileRequest("c", "a").header("Authorization"))
        assertFailsWith<ChatException.InvalidURL> { ChatClient.from(ServerSettings(serverURL = "ftp://x")) }
        assertFailsWith<ChatException.NotConfigured> { ChatClient.from(ServerSettings(serverURL = " ")) }
    }

    @Test
    fun httpsOnly() {
        assertEquals(ServerSettings.HTTPS_ONLY, ServerSettings(serverURL = "http://127.0.0.1:3000").urlProblem())
        assertNull(ServerSettings(serverURL = "https://m.t.ts.net").urlProblem())
        assertEquals(ChatException.InvalidURL.message, ServerSettings(serverURL = "m.t.ts.net").urlProblem())
        assertEquals(ChatException.NotConfigured.message, ServerSettings().urlProblem())
        assertEquals(ServerSettings.UrlProblem.NOT_HTTPS, ServerSettings(serverURL = "http://127.0.0.1:3000").urlIssue())
        assertEquals(ServerSettings.UrlProblem.INVALID, ServerSettings(serverURL = "m.t.ts.net").urlIssue())
        assertEquals(ServerSettings.UrlProblem.NOT_CONFIGURED, ServerSettings().urlIssue())
        assertTrue(ServerSettings("https://a", "t").sameServer(ServerSettings(" https://a ", "t ", model = "m")))
        assertFalse(ServerSettings("https://a", "t").sameServer(ServerSettings("https://a", "u")))
    }

    @Test
    fun saysWhenTheServerIsReachedThroughTailscale() {
        assertTrue(ServerSettings.isTailnetHost("m.tail1234.ts.net"))
        assertTrue(ServerSettings.isTailnetHost("M.Tail1234.TS.NET."))
        assertTrue(ServerSettings.isTailnetHost("100.64.0.1"))
        assertTrue(ServerSettings.isTailnetHost("100.127.255.254"))
        assertTrue(ServerSettings.isTailnetHost("[fd7a:115c:a1e0::1]"))
        assertFalse(ServerSettings.isTailnetHost("100.128.0.1"))
        assertFalse(ServerSettings.isTailnetHost("100.63.0.1"))
        assertFalse(ServerSettings.isTailnetHost("192.168.1.10"))
        assertFalse(ServerSettings.isTailnetHost("chat.example.com"))
        assertFalse(ServerSettings.isTailnetHost("ts.net.example.com"))

        assertTrue(ServerSettings(serverURL = "https://m.t.ts.net").needsTailscale)
        assertTrue(ServerSettings(serverURL = "https://100.101.102.103").needsTailscale)
        assertTrue(ServerSettings(serverURL = "https://[fd7a:115c:a1e0::1]").needsTailscale)
        // Nothing usable yet, or the phone's own address: the usual setup is tailscale serve.
        assertTrue(ServerSettings().needsTailscale)
        assertTrue(ServerSettings(serverURL = "http://127.0.0.1:3000").needsTailscale)
        assertTrue(ServerSettings(serverURL = "m.t.ts.net").needsTailscale)
        // A public HTTPS server (Caddy, Let's Encrypt) needs no Tailscale.
        assertFalse(ServerSettings(serverURL = "https://chat.example.com").needsTailscale)
        assertFalse(ServerSettings(serverURL = "https://192.168.1.10").needsTailscale)
    }

    @Test
    fun decodesAContributionPreviewAndRebuildsTheBundleToSend() {
        val json = """
        {"bundle":{"schema_version":1,"model":{"id":"m","name":"org/model-a"},"redactions":{"EMAIL":["maya.lindqvist@example.net"],"USER":["theo"]},
          "dropped":{"attachments":1,"memory":true,"fetched_bodies":0,"reasoning":1},
          "turns":[{"seq":1,"prompt":"list my files, I am maya.lindqvist@example.net","status":"completed","day":"2026-10-31","rating":1,
            "messages":[{"role":"user","content":[{"type":"text","text":"list my files"}]},
                        {"role":"assistant","content":[{"type":"tool_use","id":"t1","name":"bash","input":{"command":"ls /Users/theo"}}]},
                        {"role":"user","content":[{"type":"tool_result","tool_use_id":"t1","content":"a.txt"}]},
                        {"role":"assistant","content":[{"type":"text","text":"One file."}]}]}]},
         "blocked":[],"secrets":[],"problems":[],"can_send":true,"accepted":false,"private_tools":[],"turn_ids":["turn-1"]}
        """
        val p = CedarJson.decodeFromString(ContributionPreview.serializer(), json)
        assertTrue(p.canSend)
        assertFalse(p.accepted)
        assertEquals("org/model-a", p.modelName)
        assertEquals(2, p.standInCount)
        assertEquals(listOf("maya.lindqvist@example.net"), p.standIns["EMAIL"])
        val turns = p.turns()
        assertEquals(1, turns.size)
        assertEquals(1, turns[0].rating)
        assertEquals(listOf("One file."), turns[0].agentText)
        assertEquals("bash", turns[0].toolCalls[0].first)
        val sent = p.bundleWith("partly", " it missed b.txt ", mapOf(1 to -1))
        assertEquals("partly", sent["outcome"]["result"].str)
        assertEquals("it missed b.txt", sent["outcome"]["notes"].str)
        assertEquals(-1, sent["turns"].arr!![0]["rating"].int)
        assertEquals(1, sent["schema_version"].int)
        val cleared = p.bundleWith(null, null, mapOf(1 to null))
        assertNull(cleared["outcome"])
        assertNull(cleared["turns"].arr!![0]["rating"])
    }

    @Test
    fun decodesContributionSettingsAndReceipts() {
        val s = CedarJson.decodeFromString(
            ContributionSettings.serializer(),
            """{"license":"cc-by-4.0","pseudonym":"p_0123456789abcdef","include_reasoning":false,"include_fetched":true,
                "accepted_at":"2026-10-31T10:00:00Z","available":true,"host":"contrib.example.org","licenses":["cc0","cc-by-4.0"]}""",
        )
        assertTrue(s.enabled)
        assertEquals("contrib.example.org", s.host)
        val off = CedarJson.decodeFromString(ContributionSettings.serializer(), """{"license":"cc0","available":false,"licenses":[]}""")
        assertFalse(off.enabled)
        assertNull(off.host)
        val list = CedarJson.decodeFromString(
            ContributionList.serializer(),
            """{"contributions":[{"id":"r-1","conversation_id":"c1","title":"Files","content_sha256":"ab","license":"cc0","url":"https://x",
                "submitted_at":"2026-10-31T10:00:00Z","withdrawn_at":null,"status":"released","released_in":["v2026.11"],"checked_at":"2026-11-03T00:00:00Z"}]}""",
        )
        assertEquals("released", list.contributions[0].status)
        assertEquals(listOf("v2026.11"), list.contributions[0].releasedIn)
        assertNull(list.contributions[0].withdrawnAt)
        val cfg = CedarJson.decodeFromString(ServerConfig.serializer(), """{"auth_required":false,"admin_enabled":false,"memory":true,"contributions":true}""")
        assertTrue(cfg.contributions)
    }

    @Test
    fun parsesAReportAndAHeldNote() {
        val report = LimitationReport.parse("""{"limitation":{"summary":" Ran out of turns ","category":"limit"},"note":"x"}""")!!
        assertEquals("Ran out of turns", report.summary)
        assertEquals("limit", report.category)
        assertNull(report.needed)
        assertEquals("other", LimitationReport.parse("""{"limitation":{"summary":"x","category":"made_up"}}""")?.category)
        assertNull(LimitationReport.parse("""{"limitation":{"summary":" "}}"""))
        assertNull(LimitationReport.parse("""{"follow_up":{}}"""))
        assertNull(LimitationReport.parse("give summary"))

        val held = HeldNote.parse("""{"held":{"id":"h-1","tool":"slack_send_message","reason":"Send message in Slack to #launch.","why":"timeout"},"note":"x"}""")!!
        assertEquals("h-1", held.id)
        assertTrue(held.timedOut)
        assertNull(HeldNote.parse("""{"held":{"tool":"slack_send_message"}}"""), "no id, nothing to decide about")
        assertNull(HeldNote.parse("""A page that says {"held":{"id":"h-1"}} somewhere"""))
        assertNull(HeldNote.parse("ok"))
    }

    @Test
    fun decodesTheOutboxAndFeedback() {
        val outbox = CedarJson.decodeFromString(Outbox.serializer(), """
        {"items":[{"id":"h-1","run_id":"r1","call_id":"t1","tool":"gmail_send_message",
                   "input":{"to":"ana@example.com","subject":"Digest","cc":["bo@example.com"]},
                   "reason":"Send message in your Gmail to ana@example.com.","why":"unattended","status":"pending","edited":false,"output":null,
                   "created_at":"2026-11-19T09:30:00Z","decided_at":null,"turn_id":"t9","conversation_id":"c1","title":"Digest · Thu",
                   "agent":{"id":"a1","title":"Morning digest"}},
                  {"id":"h-2","tool":"slack_send_message","status":"failed","output":"channel_not_found","why":"timeout"}]}""")
        val first = outbox.items[0]
        assertTrue(first.isOpen && !first.isFailed && !first.timedOut)
        assertEquals("Morning digest", first.origin)
        assertEquals(listOf("to" to "ana@example.com", "subject" to "Digest", "cc" to """["bo@example.com"]"""), first.fields)
        assertEquals(CedarDate.parse("2026-11-19T09:30:00Z"), first.createdAt)
        val second = outbox.items[1]
        assertTrue(second.isOpen && second.isFailed && second.timedOut, "a refused call can be approved again")
        assertNull(second.origin)
        val sent = CedarJson.decodeFromString(OutboxItem.serializer(), """{"id":"h-1","status":"sent","edited":true,"decided_at":"2026-11-19T10:00:00Z"}""")
        assertTrue(sent.isSent && !sent.isOpen && sent.edited)

        val detail = CedarJson.decodeFromString(ConversationDetail.serializer(), """
        {"conversation":{"id":"c1","created_at":"2026-11-12T09:00:00Z","updated_at":"2026-11-12T09:05:00Z"},"turns":[],
         "limitations":[{"id":"f1","turn_id":"t1","call_id":"call_1","status":"sent","summary":"No booking tool","category":"missing_tool","needed":null,"comment":"weekly","created_at":"2026-11-12T10:00:00Z"},
                        {"id":"f2","turn_id":"t1","call_id":"call_2","status":"dismissed","summary":null,"category":null,"needed":null,"comment":null,"created_at":"2026-11-12T10:01:00Z"}]}""")
        assertEquals(listOf("call_1" to true, "call_2" to false), detail.limitations.map { it.callId to it.isSent })
        assertTrue(detail.limitations[1].isDismissed)
        assertEquals(emptyList(), CedarJson.decodeFromString(ConversationDetail.serializer(), """{"conversation":{"id":"c1","created_at":"2026-11-12T09:00:00Z","updated_at":"2026-11-12T09:05:00Z"}}""").limitations)

        assertEquals(j("""{"decision":"dismiss"}"""), FeedbackChoice.Dismiss.toJson())
        assertEquals(
            j("""{"decision":"send","summary":"No booking tool","category":"missing_tool","needed":"a booking tool","comment":"weekly"}"""),
            FeedbackChoice.Send(LimitationReport("No booking tool", "missing_tool", "a booking tool"), " weekly ").toJson(),
        )
        assertEquals(j("""{"decision":"send","summary":"x","category":"other"}"""), FeedbackChoice.Send(LimitationReport("x", "other"), "  ").toJson())

        // An agent says whether it holds what it would send; one from an older server doesn't.
        val agent = CedarJson.decodeFromString(Agent.serializer(), """{"id":"a1","title":"Digest","hold_writes":true}""")
        assertTrue(agent.holdWrites)
        assertEquals(false, CedarJson.decodeFromString(Agent.serializer(), """{"id":"a1","title":"Digest"}""").holdWrites)
        assertEquals(j("""{"hold_writes":false}"""), AgentBody(holdWrites = false).toJson())
    }
}
