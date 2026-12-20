import XCTest
@testable import Cedar

final class APITests: XCTestCase {
    func testDecodesMemoryAndTheConfigFlag() throws {
        // A server from before memory leaves the flag out.
        let old = try JSONDecoder.cedar.decode(ServerConfig.self, from: Data(#"{"auth_required":true,"admin_enabled":false}"#.utf8))
        XCTAssertFalse(old.memory)
        let new = try JSONDecoder.cedar.decode(ServerConfig.self, from: Data(#"{"auth_required":false,"admin_enabled":false,"memory":true}"#.utf8))
        XCTAssertTrue(new.memory)

        let list = try JSONDecoder.cedar.decode(MemoryList.self, from: Data("""
        {"supported":true,"limits":{"max_items":500,"max_chars":500,"max_profile_chars":1600},
         "profile":{"text":"Ana, in Zurich.","user_edited":false,"updated_at":"2026-11-06T08:00:00Z"},"items":[
          {"id":"m1","short_id":"m1","kind":"preference","text":"Prefers metric units","support":"I always want metric units",
           "pinned":false,"source":"user","recall_count":3,"run_id":"r1","conversation_id":"c1","title":"Units",
           "valid_from":"2026-10-29T08:00:00Z","valid_until":null,"archived_at":null,"superseded_by":null,
           "created_at":"2026-10-29T08:00:00Z","updated_at":"2026-10-29T08:00:00Z"},
          {"id":"m2","text":"Has a cat","run_id":null,"conversation_id":null,"title":null,
           "created_at":"2026-10-29T09:00:00Z","updated_at":"2026-10-29T09:00:00Z"}]}
        """.utf8))
        XCTAssertTrue(list.supported)
        XCTAssertEqual(list.limits?.maxItems, 500)
        XCTAssertEqual(list.profile?.text, "Ana, in Zurich.")
        XCTAssertEqual(list.profile?.userEdited, false)
        XCTAssertEqual(list.items.map(\.id), ["m1", "m2"])
        XCTAssertEqual(list.items[0].conversationId, "c1")
        XCTAssertEqual(list.items[0].title, "Units")
        XCTAssertEqual(list.items[0].kind, "preference")
        XCTAssertEqual(list.items[0].support, "I always want metric units")
        XCTAssertEqual(list.items[0].recallCount, 3)
        XCTAssertTrue(list.items[0].isActive)
        // A cedar from before kinds: a fact, not pinned, with no quote.
        XCTAssertNil(list.items[1].conversationId)
        XCTAssertEqual(list.items[1].kind, "fact")
        XCTAssertFalse(list.items[1].pinned)
        XCTAssertNil(list.items[1].support)
        XCTAssertNil(list.items[1].validFrom)
        let unsupported = try JSONDecoder.cedar.decode(MemoryList.self, from: Data(#"{"supported":false,"items":[],"limits":null}"#.utf8))
        XCTAssertFalse(unsupported.supported)
    }

    func testDecodesRecordsAndTheConfigFlag() throws {
        let old = try JSONDecoder.cedar.decode(ServerConfig.self, from: Data(#"{"auth_required":true,"admin_enabled":false,"memory":true}"#.utf8))
        XCTAssertFalse(old.records)
        let new = try JSONDecoder.cedar.decode(ServerConfig.self, from: Data(#"{"auth_required":false,"admin_enabled":false,"memory":true,"records":true}"#.utf8))
        XCTAssertTrue(new.records)

        let list = try JSONDecoder.cedar.decode(RecordsList.self, from: Data("""
        {"supported":true,"limits":{"max_sets":50,"max_items":10000,"max_record_chars":8000,"max_batch":500},"sets":[
          {"id":"s1","name":"running_log","description":"Weekly runs","key_fields":["date"],"health_data":false,"count":2,
           "columns":["date","km"],"created_at":"2026-10-29T08:00:00Z","updated_at":"2026-11-05T08:00:00Z"},
          {"id":"s2","name":"weight","description":"","key_fields":[],"health_data":true,"count":0,"columns":[],
           "created_at":"2026-10-29T08:00:00Z","updated_at":"2026-10-29T08:00:00Z"}]}
        """.utf8))
        XCTAssertTrue(list.supported)
        XCTAssertEqual(list.limits?.maxSets, 50)
        XCTAssertEqual(list.sets.map(\.name), ["running_log", "weight"])
        XCTAssertEqual(list.sets[0].keyFields, ["date"])
        XCTAssertEqual(list.sets[0].columns, ["date", "km"])
        XCTAssertTrue(list.sets[1].healthData)
        let unsupported = try JSONDecoder.cedar.decode(RecordsList.self, from: Data(#"{"supported":false,"sets":[],"limits":null}"#.utf8))
        XCTAssertFalse(unsupported.supported)

        let detail = try JSONDecoder.cedar.decode(RecordSetDetail.self, from: Data("""
        {"set":{"id":"s1","name":"running_log","description":"Weekly runs","key_fields":["date"],"health_data":false,"count":2,
                "columns":["date","km"],"created_at":"2026-10-29T08:00:00Z","updated_at":"2026-11-05T08:00:00Z"},
         "records":[{"id":"r1","key":"2026-10-26","data":{"date":"2026-10-26","km":31.2},"run_id":"run-1","conversation_id":"c1","title":"Week 43",
                     "created_at":"2026-10-26T08:00:00Z","updated_at":"2026-10-26T08:00:00Z"},
                    {"id":"r2","key":"2026-11-02","data":{"date":"2026-11-02","km":35,"note":null},"run_id":null,"conversation_id":null,"title":null,
                     "created_at":"2026-11-02T08:00:00Z","updated_at":"2026-11-05T08:00:00Z"}]}
        """.utf8))
        XCTAssertEqual(detail.set.name, "running_log")
        XCTAssertEqual(detail.records.map(\.id), ["r1", "r2"])
        XCTAssertEqual(detail.records[0].conversationId, "c1")
        XCTAssertEqual(detail.records[0].data["km"], .number(31.2))
        XCTAssertNil(detail.records[1].conversationId)
        XCTAssertNil(detail.records[1].runId)
        XCTAssertEqual(detail.records[1].data["note"], .null)
    }

    func testDecodesExternalRequestsAndTheConfigFlag() throws {
        let old = try JSONDecoder.cedar.decode(ServerConfig.self, from: Data(#"{"auth_required":false,"admin_enabled":false}"#.utf8))
        XCTAssertFalse(old.egress)
        let new = try JSONDecoder.cedar.decode(ServerConfig.self, from: Data(#"{"auth_required":false,"admin_enabled":false,"egress":true}"#.utf8))
        XCTAssertTrue(new.egress)

        let list = try JSONDecoder.cedar.decode(EgressList.self, from: Data("""
        {"supported":true,"recording":true,"keep_days":30,"next_before":1797760800000,"calls":[
          {"id":"c7","tool":"web_search","tool_off":true,"api":"Brave Search","host":"api.search.brave.com","method":"GET",
           "url":"https://api.search.brave.com/res/v1/web/search?q=cedar","request":null,"status":200,"response":"{}",
           "error":null,"started_at":"2026-12-20T10:00:00.250Z","started_ms":1797760800250,"duration_ms":312,"run_id":"run-1"},
          {"id":"s2","tool":null,"api":"Pushover","host":"api.pushover.net","method":"POST","url":"https://api.pushover.net/1/messages.json",
           "request":"token=[redacted]","status":null,"response":null,"error":"timed out","started_at":"2026-12-20T09:00:00Z","duration_ms":10000}]}
        """.utf8))
        XCTAssertTrue(list.supported && list.recording)
        XCTAssertEqual(list.nextBefore, 1_797_760_800_000)
        XCTAssertEqual(list.keepDays, 30)
        XCTAssertEqual(list.calls.map(\.id), ["c7", "s2"])
        XCTAssertEqual(list.calls[0].tool, "web_search")
        XCTAssertTrue(list.calls[0].toolOff)
        XCTAssertEqual(list.calls[0].status, 200)
        XCTAssertNil(list.calls[1].tool)
        XCTAssertFalse(list.calls[1].toolOff)
        XCTAssertNil(list.calls[1].status)
        XCTAssertEqual(list.calls[1].error, "timed out")

        // An older chat server's cedar: only what the chat server sent itself.
        let bare = try JSONDecoder.cedar.decode(EgressList.self, from: Data(#"{"supported":false,"calls":[]}"#.utf8))
        XCTAssertFalse(bare.supported)
        XCTAssertTrue(bare.recording)
        XCTAssertNil(bare.nextBefore)
    }

    func testDecodesConversationsAndTurns() throws {
        let json = """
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
        let detail = try JSONDecoder.cedar.decode(ConversationDetail.self, from: Data(json.utf8))
        XCTAssertEqual(detail.conversation.displayTitle, "Trip")
        XCTAssertTrue(detail.conversation.unread && detail.conversation.needsAnswer)
        XCTAssertEqual(detail.conversation.tools, ["web_search"])
        XCTAssertEqual(detail.conversation.createdAt.timeIntervalSince1970, 1_791_776_160.5, accuracy: 0.001)
        XCTAssertEqual(detail.turns.count, 2)
        XCTAssertTrue(detail.turns[0].needsAnswer)
        XCTAssertFalse(detail.turns[0].isActive)
        XCTAssertEqual(detail.turns[0].attachments.first?.mediaType, "application/pdf")
        XCTAssertTrue(detail.turns[1].isActive)
        XCTAssertFalse(detail.turns[1].needsAnswer)
        XCTAssertEqual(Conversation(id: "x", unread: false, needsAnswer: false, createdAt: Date(), updatedAt: Date()).displayTitle, "New chat")
    }

    func testDecodesPrivateChatsAndTheConfigFlag() throws {
        // A private chat says so, and shows as one instead of by what was written in it.
        let json = """
        {"id":"c1","title":"My secret trip","model":null,"reasoning":null,"schedule_id":null,"tools":null,"unread":false,
         "needs_answer":false,"starred_at":null,"private":true,"created_at":"2026-10-12T03:36:00Z","updated_at":"2026-10-12T03:40:00Z"}
        """
        let chat = try JSONDecoder.cedar.decode(Conversation.self, from: Data(json.utf8))
        XCTAssertTrue(chat.isPrivate)
        XCTAssertEqual(chat.displayTitle, "Private Chat")
        // A server from before private chats says nothing, in a conversation or in its config.
        XCTAssertFalse(Conversation(id: "x", unread: false, needsAnswer: false, createdAt: Date(), updatedAt: Date()).isPrivate)
        let old = try JSONDecoder.cedar.decode(ServerConfig.self, from: Data(#"{"auth_required":false,"admin_enabled":false}"#.utf8))
        XCTAssertFalse(old.privateChats)
        let new = try JSONDecoder.cedar.decode(ServerConfig.self, from: Data(#"{"auth_required":false,"admin_enabled":false,"private_chats":true}"#.utf8))
        XCTAssertTrue(new.privateChats)
    }

    func testDecodesSearchResults() throws {
        let json = """
        {"conversations":[
          {"id":"c9","title":"Weekend in Lisbon","model":"gemma","reasoning":null,"schedule_id":null,
           "tools":null,"unread":false,"needs_answer":false,"starred_at":null,"schedule_title":null,
           "snippet":"…take tram 28 up to the Alfama district…",
           "created_at":"2026-10-20T08:00:00Z","updated_at":"2026-10-21T08:00:00Z"},
          {"id":"c8","title":"Tax return","model":null,"reasoning":null,"schedule_id":null,"tools":null,"unread":false,
           "needs_answer":false,"starred_at":null,"schedule_title":null,"snippet":null,
           "created_at":"2026-10-20T08:00:00Z","updated_at":"2026-10-20T08:00:00Z"}
        ]}
        """
        let list = try JSONDecoder.cedar.decode(ConversationList.self, from: Data(json.utf8))
        XCTAssertEqual(list.conversations[0].snippet, "…take tram 28 up to the Alfama district…")
        // Only the title matched.
        XCTAssertNil(list.conversations[1].snippet)
    }

    func testFindsTheWordsOfASearch() {
        let text = "Take tram 28 to the Alfama. TRAM again."
        let found = SearchPassage.ranges(in: text, query: " tram  alfama ").map { String(text[$0]) }
        XCTAssertEqual(found, ["tram", "Alfama", "TRAM"])
        XCTAssertTrue(SearchPassage.ranges(in: text, query: "bus").isEmpty)
    }

    func testDecodesStarredConversations() throws {
        let list = try JSONDecoder.cedar.decode(ConversationList.self, from: Data("""
        {"conversations":[{"id":"c2","title":"Morning digest · Fri 23 Oct","model":null,"reasoning":null,"schedule_id":"s1",
           "tools":null,"unread":false,"needs_answer":false,"starred_at":"2026-10-23T08:00:00Z","schedule_title":"Morning digest",
           "created_at":"2026-10-23T07:00:00Z","updated_at":"2026-10-23T07:01:00Z"},
          {"id":"c1","title":"Trip","model":null,"reasoning":null,"schedule_id":null,"tools":null,"unread":true,
           "needs_answer":false,"starred_at":"2026-10-22T08:00:00Z","schedule_title":null,
           "created_at":"2026-10-12T03:36:00Z","updated_at":"2026-10-12T03:40:00Z"}]}
        """.utf8))
        XCTAssertEqual(list.conversations.map(\.id), ["c2", "c1"])
        XCTAssertTrue(list.conversations.allSatisfy(\.isStarred))
        XCTAssertEqual(list.conversations[0].scheduleTitle, "Morning digest")
        XCTAssertNil(list.conversations[1].scheduleTitle)

        // The main list sends `starred_at` but no `schedule_title`; older servers send neither.
        let plain = try JSONDecoder.cedar.decode(Conversation.self, from: Data("""
        {"id":"c3","title":null,"model":null,"reasoning":null,"schedule_id":null,"tools":null,"unread":false,
         "needs_answer":false,"created_at":"2026-10-12T03:36:00Z","updated_at":"2026-10-12T03:40:00Z"}
        """.utf8))
        XCTAssertFalse(plain.isStarred)
    }

    func testDecodesInboxNoticesAndModels() throws {
        let inbox = try JSONDecoder.cedar.decode(Inbox.self, from: Data("""
        {"items":[{"turn_id":"t1","conversation_id":"c1","title":"Trip","schedule_id":null,"status":"failed",
                   "stop_reason":null,"needs_answer":false,"finished_at":"2026-10-12T03:40:00Z"}],"unread":1}
        """.utf8))
        XCTAssertEqual(inbox.unread, 1)
        XCTAssertEqual(inbox.items.first?.status, "failed")

        let notice = try JSONDecoder.cedar.decode(Notice.self, from: Data("""
        {"type":"turn.finished","turn_id":"t1","conversation_id":"c1","run_id":"r1","status":"completed",
         "stop_reason":"ask_user","error":null,"needs_answer":true,"finished_at":"2026-10-12T03:40:00Z","title":"Trip","schedule_id":null}
        """.utf8))
        XCTAssertEqual(notice.conversationId, "c1")
        XCTAssertTrue(notice.needsAnswer)

        let models = try JSONDecoder.cedar.decode(ModelList.self, from: Data("""
        {"models":[{"id":"deepseek","label":"DeepSeek V4","model":"deepseek-ai/DeepSeek-V4-Flash","reasoning_levels":["low","high"],
                    "default_reasoning":"low","multimodal":false,"is_default":true,"price":{"input_usd_per_m":1,"output_usd_per_m":2}},
                   {"id":"bare"}]}
        """.utf8))
        XCTAssertEqual(models.models.map(\.id), ["deepseek", "bare"])
        XCTAssertEqual(models.models[0].reasoningLevels, ["low", "high"])
        XCTAssertTrue(models.models[0].isDefault)
        XCTAssertEqual(models.models[1].label, "bare")
        // A server from before the setting has people choose the model; a newer one says.
        XCTAssertTrue(models.selection)
        let chosen = try JSONDecoder.cedar.decode(ModelList.self, from: Data(#"{"models":[],"selection":false}"#.utf8))
        XCTAssertFalse(chosen.selection)
    }

    // MARK: Agents

    /// A value as the JSON it is sent as, to compare with what the server's contract says.
    private func sent<T: Encodable>(_ value: T) throws -> NSDictionary {
        try XCTUnwrap(JSONSerialization.jsonObject(with: JSONEncoder().encode(value)) as? NSDictionary)
    }

    private func object(_ json: String) throws -> NSDictionary {
        try XCTUnwrap(JSONSerialization.jsonObject(with: Data(json.utf8)) as? NSDictionary)
    }

    private func agent(_ json: String) throws -> Agent {
        try JSONDecoder.cedar.decode(Agent.self, from: Data(json.utf8))
    }

    func testDecodesEveryKindOfTrigger() throws {
        let triggers = try JSONDecoder.cedar.decode([Trigger].self, from: Data("""
        [{"kind":"time","frequency":"weekly","weekday":0,"time":"07:30","timezone":"Mars/Olympus"},
         {"kind":"time","frequency":"weekdays","time":"09:00","timezone":"Europe/Berlin"},
         {"kind":"once","at":"2026-12-03T09:00","timezone":"Europe/Berlin"},
         {"kind":"interval","every_minutes":90},
         {"kind":"monthly","day":31,"time":"08:00","timezone":"Mars/Olympus"},
         {"kind":"condition","source":{"type":"url","url":"https://api.example.com/price","as":"json"},
          "extract":"price.eur","predicate":{"op":"gt","value":100},"every_minutes":15},
         {"kind":"condition","source":{"type":"tool","name":"weather_forecast","input":{"city":"Zurich"}},
          "predicate":{"op":"changes"}},
         {"kind":"condition","source":{"type":"records","set":"runs"},"extract":"count",
          "predicate":{"op":"contains","value":"7"},"every_minutes":60},
         {"kind":"webhook"},
         {"kind":"email","query":"from:billing@example.com","every_minutes":5},
         {"kind":"calendar","filter":"standup","minutes_before":15,"new_events":true,"every_minutes":10},
         {"kind":"calendar","calendar_id":"team","new_events":true}]
        """.utf8))
        XCTAssertEqual(triggers, [
            .time(frequency: "weekly", weekday: 0, time: "07:30", timezone: "Mars/Olympus"),
            .time(frequency: "weekdays", weekday: nil, time: "09:00", timezone: "Europe/Berlin"),
            .once(at: "2026-12-03T09:00", timezone: "Europe/Berlin"),
            .interval(everyMinutes: 90),
            .monthly(day: 31, time: "08:00", timezone: "Mars/Olympus"),
            .condition(source: .url(url: "https://api.example.com/price", format: "json"), extract: "price.eur",
                       predicate: Trigger.Predicate(op: "gt", value: .number(100)), everyMinutes: 15),
            // The server's default when a watching trigger doesn't say how often.
            .condition(source: .tool(name: "weather_forecast", input: .object(["city": .string("Zurich")])), extract: nil,
                       predicate: Trigger.Predicate(op: "changes", value: nil), everyMinutes: 5),
            .condition(source: .records(set: "runs"), extract: "count",
                       predicate: Trigger.Predicate(op: "contains", value: .string("7")), everyMinutes: 60),
            .webhook,
            .email(query: "from:billing@example.com", everyMinutes: 5),
            .calendar(calendarId: nil, filter: "standup", minutesBefore: 15, newEvents: true, everyMinutes: 10),
            .calendar(calendarId: "team", filter: nil, minutesBefore: nil, newEvents: true, everyMinutes: 5),
        ])
        XCTAssertEqual(triggers.map(\.kind), ["time", "time", "once", "interval", "monthly", "condition", "condition", "condition",
                                              "webhook", "email", "calendar", "calendar"])
        XCTAssertEqual(triggers.map(\.group), [.schedule, .schedule, .schedule, .schedule, .schedule, .change, .change, .change,
                                               .outside, .mailCalendarFiles, .mailCalendarFiles, .mailCalendarFiles])
        XCTAssertTrue(triggers[0].isClock && !triggers[0].byEvent && !triggers[0].watches)
        XCTAssertTrue(triggers[5].watches && triggers[5].byEvent)
        XCTAssertTrue(triggers[8].byEvent && !triggers[8].watches && !triggers[8].isClock)
        XCTAssertEqual(triggers[2].timezone, "Europe/Berlin")
        XCTAssertNil(triggers[3].timezone)
    }

    func testATriggerItDoesNotKnowNeverBreaksTheList() throws {
        // A kind from a newer server, a known kind with a field missing, a source it can't read,
        // something that isn't an object, and no trigger at all.
        let list = try JSONDecoder.cedar.decode(AgentList.self, from: Data("""
        {"agents":[{"id":"a1","title":"Moon","prompt":"p","trigger":{"kind":"moon_phase","phase":"full"},"next_run_at":"2026-12-03T09:00:00Z"},
                   {"id":"a2","title":"Broken","trigger":{"kind":"once"}},
                   {"id":"a3","title":"Source","trigger":{"kind":"condition","source":{"type":"sensor","pin":4},"predicate":{"op":"changes"}}},
                   {"id":"a4","title":"Text","trigger":"daily"},
                   {"id":"a5","title":"None"},
                   {"id":"a6","title":"Fine","trigger":{"kind":"webhook"}}]}
        """.utf8))
        XCTAssertEqual(list.agents.map(\.trigger), [.unknown(kind: "moon_phase"), .unknown(kind: "once"), .unknown(kind: "condition"),
                                                    .unknown(kind: ""), .unknown(kind: ""), .webhook])
        XCTAssertFalse(list.agents[0].trigger.isKnown)
        XCTAssertEqual(list.agents[0].trigger.group, .other)
        XCTAssertEqual(list.agents[0].trigger.summary, "A trigger this version of the app doesn't know (moon_phase)")
        XCTAssertEqual(list.agents[0].status, .nextRun(try XCTUnwrap(CedarDate.parse("2026-12-03T09:00:00Z"))))
        // Kept under what it would be, though it can't be read.
        XCTAssertEqual(list.agents[1].trigger.group, .schedule)
        XCTAssertEqual(list.agents[4].status, .idle)
        // No limits sent: the server's documented defaults.
        XCTAssertEqual(list.limits, AgentList.Limits())

        // The form shows such a trigger as it is and never sends it.
        let draft = AgentDraft(agent: list.agents[0])
        XCTAssertEqual(draft.fixedTrigger, .unknown(kind: "moon_phase"))
        var edited = draft
        edited.title = "Full moon"
        let body = try edited.updateBody(for: list.agents[0])
        XCTAssertNil(body.trigger)
        XCTAssertThrowsError(try edited.trigger())
    }

    func testDecodesAnAgentWithAlmostNothing() throws {
        let bare = try agent(#"{"id":"a1","title":"Bare"}"#)
        XCTAssertEqual(bare.prompt, "")
        XCTAssertTrue(bare.enabled)
        XCTAssertFalse(bare.waiting)
        XCTAssertNil(bare.nextRunAt)
        XCTAssertNil(bare.tools)
        XCTAssertNil(bare.hook)
        XCTAssertNil(bare.lastRun)
        XCTAssertEqual(bare.trigger, .unknown(kind: ""))
        XCTAssertThrowsError(try agent(#"{"title":"No id"}"#))
    }

    func testDecodesAgentsRunsAndCauses() throws {
        let list = try JSONDecoder.cedar.decode(AgentList.self, from: Data("""
        {"agents":[{"id":"a1","title":"News","prompt":"Summarize the news","model":null,"reasoning":null,"tools":null,"notify":null,
          "enabled":true,"source_conversation_id":null,"timezone":"Mars/Olympus",
          "trigger":{"kind":"time","frequency":"weekly","weekday":0,"time":"07:30","timezone":"Mars/Olympus"},
          "next_run_at":"2026-10-26T06:30:00Z","next_check_at":null,"last_run_at":"2026-10-19T06:30:00.123456789Z",
          "last_checked_at":null,"last_error":null,"waiting":false,"min_interval_secs":null,"max_runs_per_day":null,"hook":null,
          "created_at":"2026-10-01T00:00:00Z","updated_at":"2026-10-01T00:00:00Z",
          "last_run":{"id":"r1","schedule_id":"a1","conversation_id":"c1","turn_id":"t1","due_at":"2026-10-19T06:30:00Z",
            "started_at":"2026-10-19T06:30:05Z","manual":false,"error":null,
            "cause":{"kind":"clock","summary":"on schedule"},
            "turn":{"id":"t1","conversation_id":"c1","seq":1,"run_id":"x","prompt":"Summarize the news","status":"completed",
                    "final_text":"Done","error":null,"stop_reason":null,"finished_at":"2026-10-19T06:31:00Z","seen":false,
                    "attachments":[],"created_at":"2026-10-19T06:30:05Z"}}},
         {"id":"a2","title":"Door","prompt":"p","enabled":true,"trigger":{"kind":"webhook"},"next_run_at":null,"waiting":true,
          "tools":["weather","gmail_search_threads"],"notify":"ios","min_interval_secs":600,"max_runs_per_day":10,
          "hook":{"url":"https://chat.example/api/hooks/0123","path":"/api/hooks/0123","secret_last4":"abcd"},"last_run":null}],
         "limits":{"max_agents":100,"min_interval_secs":300,"max_runs_per_day":24,"min_interval_minutes":15,"check_minutes":5,
                   "personal_check_minutes":5,"something_new":1}}
        """.utf8))
        XCTAssertEqual(list.agents.count, 2)
        XCTAssertEqual(list.limits.maxAgents, 100)
        XCTAssertEqual(list.limits.minIntervalMinutes, 15)
        let news = list.agents[0]
        XCTAssertEqual(news.trigger.summary, "Mondays at 07:30 (Mars/Olympus)")
        XCTAssertEqual(news.lastRun?.outcome, .completed)
        XCTAssertEqual(news.lastRun?.unread, true)
        XCTAssertEqual(news.lastRun?.cause?.kind, "clock")
        XCTAssertEqual(news.lastRun?.startedBy, "on schedule")
        XCTAssertNotNil(news.lastRunAt)
        let door = list.agents[1]
        XCTAssertEqual(door.hook?.url, "https://chat.example/api/hooks/0123")
        XCTAssertEqual(door.hook?.secretLast4, "abcd")
        XCTAssertNil(door.hook?.secret)
        XCTAssertEqual(door.tools, ["weather", "gmail_search_threads"])
        XCTAssertEqual(door.minIntervalSecs, 600)
        XCTAssertEqual(door.status, .callWaiting)

        // The answer to creating a webhook agent, or to asking for a new secret, carries the secret.
        let made = try agent("""
        {"id":"a2","title":"Door","trigger":{"kind":"webhook"},
         "hook":{"url":"https://chat.example/api/hooks/0123","path":"/api/hooks/0123","secret_last4":"cdef","secret":"00cdef"}}
        """)
        XCTAssertEqual(made.hook?.secret, "00cdef")
        XCTAssertEqual(made.status, .waitingForCalls)

        let detail = try JSONDecoder.cedar.decode(AgentDetail.self, from: Data("""
        {"agent":{"id":"a3","title":"Price","prompt":"p","enabled":true,
                  "trigger":{"kind":"condition","source":{"type":"url","url":"https://api.example.com/price"},
                             "predicate":{"op":"lt","value":40.5},"every_minutes":5},
                  "next_run_at":null,"next_check_at":"2026-10-20T07:35:00Z","last_checked_at":"2026-10-20T07:30:00Z"},
         "runs":[{"id":"r3","schedule_id":"a3","conversation_id":"c3","turn_id":"t3","due_at":"2026-10-20T07:30:00Z",
                  "started_at":"2026-10-20T07:30:01Z","manual":false,"error":null,
                  "cause":{"kind":"holds","summary":"the watched value is 39 (< 40.5)","excerpt":"{\\"price\\":39}","value":"39","op":"lt","target":"40.5"},
                  "turn":null},
                 {"id":"r2","schedule_id":"a3","conversation_id":null,"turn_id":null,"due_at":"2026-10-20T06:30:00Z",
                  "started_at":"2026-10-20T07:30:00Z","manual":true,"error":"cedar is busy","cause":null,"turn":null},
                 {"id":"r1","schedule_id":"a3","started_at":"2026-10-19T06:30:00Z"}]}
        """.utf8))
        XCTAssertEqual(detail.agent.trigger.summary, "api.example.com: the value < 40.5")
        XCTAssertEqual(detail.agent.status, .watching(lastChecked: CedarDate.parse("2026-10-20T07:30:00Z")))
        XCTAssertEqual(detail.runs.map(\.id), ["r3", "r2", "r1"])
        XCTAssertEqual(detail.runs[0].cause?.kind, "holds")
        XCTAssertEqual(detail.runs[0].startedBy, "the watched value is 39 (< 40.5)")
        XCTAssertEqual(detail.runs[0].cause?.excerpt, #"{"price":39}"#)
        // Run Now, and a run from before causes were kept: neither says what started it.
        XCTAssertNil(detail.runs[1].cause)
        XCTAssertNil(detail.runs[1].startedBy)
        XCTAssertTrue(detail.runs[1].manual)
        XCTAssertEqual(detail.runs[1].outcome, .notStarted)
        XCTAssertEqual(detail.runs[1].unread, false)
        XCTAssertNil(detail.runs[1].conversationId)
        XCTAssertNil(detail.runs[2].cause)
        XCTAssertFalse(detail.runs[2].manual)
        XCTAssertEqual(detail.runs[2].dueAt, detail.runs[2].startedAt)
    }

    func testDecodesActivityAndAConversationsAgent() throws {
        let page = try JSONDecoder.cedar.decode(ActivityPage.self, from: Data("""
        {"items":[{"id":"r2","schedule_id":"a2","conversation_id":"c2","turn_id":"t2","due_at":"2026-10-20T07:30:00Z",
                   "started_at":"2026-10-20T07:30:01.25Z","manual":false,"error":null,
                   "cause":{"kind":"webhook","summary":"a webhook was called","bytes":14,"dropped":0},
                   "turn":{"id":"t2","conversation_id":"c2","seq":1,"run_id":"x","prompt":"p","status":"running"},
                   "agent":{"id":"a2","title":"Door","trigger_kind":"webhook"}},
                  {"id":"r1","schedule_id":"a1","conversation_id":"c1","turn_id":"t1","due_at":"2026-10-19T06:30:00Z",
                   "started_at":"2026-10-19T06:30:05Z","manual":true,"error":null,"cause":null,"turn":null,
                   "agent":{"id":"a1","title":"News","trigger_kind":"time"}}],
         "next_before":"2026-10-19T06:30:05.123456+00:00"}
        """.utf8))
        XCTAssertEqual(page.items.map(\.id), ["r2", "r1"])
        XCTAssertEqual(page.items[0].agent, AgentRef(id: "a2", title: "Door", triggerKind: "webhook"))
        XCTAssertEqual(page.items[0].run.startedBy, "a webhook was called")
        XCTAssertTrue(page.items[0].run.isActive)
        XCTAssertNil(page.items[1].run.startedBy)
        XCTAssertTrue(page.items[1].run.manual)
        // Sent back as it came, so the next page starts exactly there.
        XCTAssertEqual(page.nextBefore, "2026-10-19T06:30:05.123456+00:00")
        let last = try JSONDecoder.cedar.decode(ActivityPage.self, from: Data(#"{"items":[],"next_before":null}"#.utf8))
        XCTAssertTrue(last.items.isEmpty)
        XCTAssertNil(last.nextBefore)

        let run = try JSONDecoder.cedar.decode(ConversationDetail.self, from: Data("""
        {"conversation":{"id":"c2","title":"Door · Tue 20 Oct","schedule_id":"a2","unread":false,"needs_answer":false,
                         "created_at":"2026-10-20T07:30:01Z","updated_at":"2026-10-20T07:31:00Z"},
         "turns":[],"agent":{"id":"a2","title":"Door","trigger_kind":"webhook"}}
        """.utf8))
        XCTAssertEqual(run.agent?.title, "Door")
        XCTAssertEqual(run.agent?.triggerKind, "webhook")
        let chat = try JSONDecoder.cedar.decode(ConversationDetail.self, from: Data("""
        {"conversation":{"id":"c1","title":"Trip","schedule_id":null,"unread":false,"needs_answer":false,
                         "created_at":"2026-10-20T07:30:01Z","updated_at":"2026-10-20T07:31:00Z"},"turns":[]}
        """.utf8))
        XCTAssertNil(chat.agent)
    }

    func testDecodesWhatTryingATriggerFound() throws {
        let fires = try JSONDecoder.cedar.decode(TriggerTest.self, from: Data("""
        {"ok":true,"value":"39","would_fire":true,"summary":"the watched value is 39 (< 40.5)",
         "sample":{"text":"{\\n  \\"price\\": 39\\n}","cut":false,"json":true}}
        """.utf8))
        XCTAssertTrue(fires.ok && fires.wouldFire)
        XCTAssertEqual(fires.value, "39")
        XCTAssertEqual(fires.summary, "the watched value is 39 (< 40.5)")
        XCTAssertEqual(fires.sample?.json, true)
        XCTAssertEqual(fires.sample?.text.contains("\"price\": 39"), true)

        // A first look at something that waits for a change only learns the value.
        let learns = try JSONDecoder.cedar.decode(TriggerTest.self, from: Data("""
        {"ok":true,"value":"3 threads","would_fire":false,"summary":null,"sample":{"text":"long…","cut":true,"json":false}}
        """.utf8))
        XCTAssertTrue(learns.ok)
        XCTAssertFalse(learns.wouldFire)
        XCTAssertNil(learns.summary)
        XCTAssertEqual(learns.sample?.cut, true)

        let failed = try JSONDecoder.cedar.decode(TriggerTest.self, from: Data(#"{"ok":false,"error":"the page answered 503"}"#.utf8))
        XCTAssertFalse(failed.ok)
        XCTAssertEqual(failed.error, "the page answered 503")
        XCTAssertNil(failed.sample)
        let noPath = try JSONDecoder.cedar.decode(TriggerTest.self, from: Data("""
        {"ok":false,"error":"nothing at price.usd","sample":{"text":"{}","cut":false,"json":true}}
        """.utf8))
        XCTAssertEqual(noPath.sample?.text, "{}")
    }

    func testTriggersAreSentAsTheServerReadsThem() throws {
        // The server refuses a field it doesn't know, so each kind sends its own and no others.
        let cases: [(Trigger, String)] = [
            (.time(frequency: "weekly", weekday: 6, time: "07:30", timezone: "Europe/Berlin"),
             #"{"kind":"time","frequency":"weekly","weekday":6,"time":"07:30","timezone":"Europe/Berlin"}"#),
            (.time(frequency: "daily", weekday: nil, time: "09:00", timezone: "UTC"),
             #"{"kind":"time","frequency":"daily","time":"09:00","timezone":"UTC"}"#),
            (.once(at: "2026-12-03T09:00", timezone: "Europe/Berlin"),
             #"{"kind":"once","at":"2026-12-03T09:00","timezone":"Europe/Berlin"}"#),
            (.interval(everyMinutes: 90), #"{"kind":"interval","every_minutes":90}"#),
            (.monthly(day: 31, time: "08:00", timezone: "Europe/Berlin"),
             #"{"kind":"monthly","day":31,"time":"08:00","timezone":"Europe/Berlin"}"#),
            (.condition(source: .url(url: "https://api.example.com/price", format: "json"), extract: "price.eur",
                        predicate: Trigger.Predicate(op: "gt", value: .number(100)), everyMinutes: 15),
             #"{"kind":"condition","source":{"type":"url","url":"https://api.example.com/price","as":"json"},"extract":"price.eur","predicate":{"op":"gt","value":100},"every_minutes":15}"#),
            (.condition(source: .url(url: "https://example.com", format: nil), extract: nil,
                        predicate: Trigger.Predicate(op: "changes", value: nil), everyMinutes: 5),
             #"{"kind":"condition","source":{"type":"url","url":"https://example.com"},"predicate":{"op":"changes"},"every_minutes":5}"#),
            (.condition(source: .tool(name: "weather_forecast", input: .object(["city": .string("Zurich")])), extract: "/daily/0/rain",
                        predicate: Trigger.Predicate(op: "equals", value: .bool(true)), everyMinutes: 60),
             #"{"kind":"condition","source":{"type":"tool","name":"weather_forecast","input":{"city":"Zurich"}},"extract":"/daily/0/rain","predicate":{"op":"equals","value":true},"every_minutes":60}"#),
            (.condition(source: .records(set: "runs"), extract: "count",
                        predicate: Trigger.Predicate(op: "contains", value: .string("7")), everyMinutes: 5),
             #"{"kind":"condition","source":{"type":"records","set":"runs"},"extract":"count","predicate":{"op":"contains","value":"7"},"every_minutes":5}"#),
            (.webhook, #"{"kind":"webhook"}"#),
            (.email(query: "", everyMinutes: 5), #"{"kind":"email","query":"","every_minutes":5}"#),
            (.calendar(calendarId: nil, filter: "standup", minutesBefore: 15, newEvents: false, everyMinutes: 5),
             #"{"kind":"calendar","filter":"standup","minutes_before":15,"new_events":false,"every_minutes":5}"#),
            (.calendar(calendarId: "team", filter: nil, minutesBefore: nil, newEvents: true, everyMinutes: 10),
             #"{"kind":"calendar","calendar_id":"team","new_events":true,"every_minutes":10}"#),
        ]
        for (trigger, json) in cases {
            XCTAssertEqual(try sent(trigger), try object(json), trigger.kind)
            // And it reads back as it was.
            XCTAssertEqual(try JSONDecoder.cedar.decode(Trigger.self, from: JSONEncoder().encode(trigger)), trigger)
        }
        XCTAssertEqual(try sent(TriggerTestBody(trigger: .email(query: "is:unread", everyMinutes: 5))),
                       try object(#"{"trigger":{"kind":"email","query":"is:unread","every_minutes":5}}"#))
    }

    func testTheFormMakesTheCreateBodyForEveryKind() throws {
        let device = TimeZone.current.identifier
        let limits = AgentList.Limits()
        let now = try XCTUnwrap(CedarDate.parse("2026-11-12T10:00:00Z"))
        var draft = AgentDraft(limits: limits, now: now)
        // Nothing can be saved without a name and a prompt.
        XCTAssertThrowsError(try draft.createBody(now: now)) { XCTAssertEqual($0 as? AgentDraft.Problem, .titleMissing) }
        draft.title = "  Watcher "
        XCTAssertThrowsError(try draft.createBody(now: now)) { XCTAssertEqual($0 as? AgentDraft.Problem, .promptMissing) }
        draft.prompt = "DO: look into it\n"

        func body(_ draft: AgentDraft, conversationId: String? = nil, catalog: ToolCatalog = .empty) throws -> NSDictionary {
            try sent(draft.createBody(conversationId: conversationId, limits: limits, catalog: catalog, now: now))
        }
        func expected(_ trigger: String, _ more: String = "") throws -> NSDictionary {
            try object(#"{"title":"Watcher","prompt":"DO: look into it","model":"","reasoning":"","notify":null,"timezone":"\#(device)","trigger":\#(trigger)\#(more)}"#)
        }

        // Daily or weekly: the time as the zone's clock shows it, a weekday only when weekly.
        draft.clock = try XCTUnwrap(AgentClock.date(time: "07:30", timezone: device, on: now))
        XCTAssertEqual(try body(draft), try expected(#"{"kind":"time","frequency":"daily","time":"07:30","timezone":"\#(device)"}"#))
        draft.weekday = 4
        XCTAssertEqual(try body(draft), try expected(#"{"kind":"time","frequency":"daily","time":"07:30","timezone":"\#(device)"}"#))
        draft.frequency = "weekly"
        XCTAssertEqual(try body(draft, conversationId: "c1"),
                       try expected(#"{"kind":"time","frequency":"weekly","weekday":4,"time":"07:30","timezone":"\#(device)"}"#, #","conversation_id":"c1""#))

        // Once: a local date and time, in the future.
        draft.kind = .once
        draft.timezone = "Europe/Berlin"
        draft.onceAt = try XCTUnwrap(AgentClock.date(at: "2026-12-03T09:00", timezone: "Europe/Berlin"))
        XCTAssertEqual(try body(draft), try expected(#"{"kind":"once","at":"2026-12-03T09:00","timezone":"Europe/Berlin"}"#))
        draft.onceAt = now.addingTimeInterval(-60)
        XCTAssertThrowsError(try body(draft)) { XCTAssertEqual($0 as? AgentDraft.Problem, .oncePast) }

        // Every so often: no shorter than the server allows, no longer than a week.
        draft.kind = .interval
        draft.interval = AgentDraft.Every(amount: 90, unit: .minutes)
        XCTAssertEqual(try body(draft), try expected(#"{"kind":"interval","every_minutes":90}"#))
        draft.interval = AgentDraft.Every(amount: 2, unit: .days)
        XCTAssertEqual(try body(draft), try expected(#"{"kind":"interval","every_minutes":2880}"#))
        draft.interval = AgentDraft.Every(amount: 5, unit: .minutes)
        XCTAssertThrowsError(try body(draft)) { XCTAssertEqual($0 as? AgentDraft.Problem, .intervalTooShort(15)) }
        draft.interval = AgentDraft.Every(amount: 8, unit: .days)
        XCTAssertThrowsError(try body(draft)) { XCTAssertEqual($0 as? AgentDraft.Problem, .tooLong) }

        // Monthly.
        draft.kind = .monthly
        draft.monthDay = 31
        draft.clock = try XCTUnwrap(AgentClock.date(time: "08:05", timezone: "Europe/Berlin", on: now))
        XCTAssertEqual(try body(draft), try expected(#"{"kind":"monthly","day":31,"time":"08:05","timezone":"Europe/Berlin"}"#))

        // A condition on a web address: a number for a comparison, a decimal comma included.
        draft.kind = .condition
        draft.url = " https://api.example.com/price "
        draft.extract = " price.eur "
        draft.op = "lte"
        draft.value = "40,5"
        draft.check = AgentDraft.Every(amount: 1, unit: .hours)
        XCTAssertEqual(try body(draft), try expected(#"{"kind":"condition","source":{"type":"url","url":"https://api.example.com/price","as":"json"},"extract":"price.eur","predicate":{"op":"lte","value":40.5},"every_minutes":60}"#))
        draft.value = "cheap"
        XCTAssertThrowsError(try body(draft)) { XCTAssertEqual($0 as? AgentDraft.Problem, .numberNeeded) }
        draft.op = "contains"
        draft.urlFormat = "text"
        draft.extract = ""
        XCTAssertEqual(try body(draft), try expected(#"{"kind":"condition","source":{"type":"url","url":"https://api.example.com/price","as":"text"},"predicate":{"op":"contains","value":"cheap"},"every_minutes":60}"#))
        draft.value = " "
        XCTAssertThrowsError(try body(draft)) { XCTAssertEqual($0 as? AgentDraft.Problem, .valueNeeded) }
        draft.url = "example.com"
        draft.op = "changes"
        XCTAssertThrowsError(try body(draft)) { XCTAssertEqual($0 as? AgentDraft.Problem, .urlInvalid) }

        // On a tool: its input as JSON (the keyboard's curly quotes included); a personal tool is checked less often.
        let catalog = try JSONDecoder.cedar.decode(ToolCatalog.self, from: Data(Self.catalog.utf8))
        draft.sourceType = .tool
        XCTAssertThrowsError(try body(draft)) { XCTAssertEqual($0 as? AgentDraft.Problem, .toolMissing) }
        draft.toolName = "weather_forecast"
        draft.toolInput = "{\u{201C}city\u{201D}: \u{201C}Zurich\u{201D}}"
        draft.check = AgentDraft.Every(amount: 1, unit: .minutes)
        XCTAssertEqual(try body(draft, catalog: catalog), try expected(#"{"kind":"condition","source":{"type":"tool","name":"weather_forecast","input":{"city":"Zurich"}},"predicate":{"op":"changes"},"every_minutes":1}"#))
        draft.toolInput = ""
        XCTAssertEqual(try body(draft, catalog: catalog), try expected(#"{"kind":"condition","source":{"type":"tool","name":"weather_forecast","input":{}},"predicate":{"op":"changes"},"every_minutes":1}"#))
        draft.toolInput = "[1]"
        XCTAssertThrowsError(try body(draft, catalog: catalog)) { XCTAssertEqual($0 as? AgentDraft.Problem, .toolInputInvalid) }
        draft.toolInput = "{}"
        draft.toolName = "air_quality"
        XCTAssertThrowsError(try body(draft, catalog: catalog)) { XCTAssertEqual($0 as? AgentDraft.Problem, .checkTooOften(5)) }
        draft.check = AgentDraft.Every(amount: 0, unit: .minutes)
        XCTAssertThrowsError(try body(draft, catalog: catalog)) { XCTAssertEqual($0 as? AgentDraft.Problem, .amountMissing) }

        // On a record set.
        draft.sourceType = .records
        draft.check = AgentDraft.Every(amount: 5, unit: .minutes)
        XCTAssertThrowsError(try body(draft)) { XCTAssertEqual($0 as? AgentDraft.Problem, .recordSetMissing) }
        draft.recordSet = "runs"
        draft.extract = "count"
        XCTAssertEqual(try body(draft), try expected(#"{"kind":"condition","source":{"type":"records","set":"runs"},"extract":"count","predicate":{"op":"changes"},"every_minutes":5}"#))

        // A webhook has nothing to fill in. Limits go only when the agent sets its own, and the
        // tools as chosen: a careful list, the defaults (`null`), or picked ones.
        draft.kind = .webhook
        XCTAssertEqual(try body(draft), try expected(#"{"kind":"webhook"}"#))
        draft.customLimits = true
        draft.minInterval = AgentDraft.Every(amount: 10, unit: .minutes)
        draft.maxRunsPerDay = 12
        draft.notify = "ios"
        draft.model = "deepseek"
        draft.reasoning = "high"
        draft.toolsChoice = .all
        XCTAssertEqual(try body(draft), try object(#"{"title":"Watcher","prompt":"DO: look into it","model":"deepseek","reasoning":"high","notify":"ios","timezone":"\#(device)","trigger":{"kind":"webhook"},"tools":null,"min_interval_secs":600,"max_runs_per_day":12}"#))
        draft.customLimits = false
        draft.notify = ""
        draft.model = ""
        draft.reasoning = ""
        draft.toolsChoice = .careful
        XCTAssertThrowsError(try body(draft)) { XCTAssertEqual($0 as? AgentDraft.Problem, .toolsUnavailable) }
        XCTAssertEqual(try body(draft, catalog: catalog), try expected(#"{"kind":"webhook"}"#, #","tools":["calendar_list_events","weather"]"#))
        draft.toolsChoice = .custom
        XCTAssertThrowsError(try body(draft)) { XCTAssertEqual($0 as? AgentDraft.Problem, .noTools) }
        draft.customTools = ["web_fetch", "calendar_create_event"]
        XCTAssertEqual(try body(draft), try expected(#"{"kind":"webhook"}"#, #","tools":["calendar_create_event","web_fetch"]"#))
        draft.toolsChoice = .automatic

        // Mail: Gmail's search, or empty for any mail.
        draft.kind = .email
        draft.query = " from:billing@example.com "
        XCTAssertEqual(try body(draft), try expected(#"{"kind":"email","query":"from:billing@example.com","every_minutes":5}"#))
        draft.query = ""
        XCTAssertEqual(try body(draft), try expected(#"{"kind":"email","query":"","every_minutes":5}"#))

        // Calendar: before events, new events, or both, but one of them.
        draft.kind = .calendar
        draft.calendarFilter = " standup "
        draft.before = AgentDraft.Every(amount: 1, unit: .hours)
        XCTAssertEqual(try body(draft), try expected(#"{"kind":"calendar","filter":"standup","minutes_before":60,"new_events":false,"every_minutes":5}"#))
        draft.newEvents = true
        draft.remindBefore = false
        draft.calendarFilter = ""
        XCTAssertEqual(try body(draft), try expected(#"{"kind":"calendar","new_events":true,"every_minutes":5}"#))
        draft.newEvents = false
        XCTAssertThrowsError(try body(draft)) { XCTAssertEqual($0 as? AgentDraft.Problem, .calendarNeedsOne) }

        // Only what watches can be tried out.
        XCTAssertTrue(draft.canTest && draft.byEvent)
        draft.kind = .webhook
        XCTAssertTrue(!draft.canTest && draft.byEvent)
        draft.kind = .time
        XCTAssertTrue(!draft.canTest && !draft.byEvent)
    }

    private static let catalog = """
    {"groups":[{"id":"weather","label":"Weather","available":true,"tools":[{"name":"weather_forecast","description":"d","writes":false,"pollable":true}]},
               {"id":"web_fetch","label":"Read web pages","available":false,"tools":[{"name":"fetch_url","description":"d","writes":false,"pollable":false}]},
               {"id":"google","label":"Google","available":true,"tools":[
                 {"name":"calendar_list_events","description":"d","writes":false,"pollable":true},
                 {"name":"calendar_create_event","description":"d","writes":true,"pollable":false}]},
               {"id":"mcp","label":"MCP","available":true,"discovered":false,"tools":[]},
               {"id":"custom","label":"Personal tools","available":true,"tools":[{"name":"air_quality","writes":false,"pollable":true}]}],
     "sources":[{"name":"url","description":"a web address"}]}
    """

    func testDecodesTheToolCatalogAndNotificationMethods() throws {
        let catalog = try JSONDecoder.cedar.decode(ToolCatalog.self, from: Data(Self.catalog.utf8))
        XCTAssertEqual(catalog.groups.map(\.id), ["weather", "web_fetch", "google", "mcp", "custom"])
        XCTAssertEqual(catalog.pollableTools.map(\.name), ["weather_forecast", "calendar_list_events", "air_quality"])
        XCTAssertTrue(catalog.isPersonal(tool: "air_quality"))
        XCTAssertFalse(catalog.isPersonal(tool: "weather_forecast"))
        // As the server chooses for an agent that events start: no personal tools, none that
        // write, no group that isn't set up or whose tools aren't known yet.
        XCTAssertEqual(catalog.carefulTools, ["calendar_list_events", "weather"])
        XCTAssertTrue(try JSONDecoder.cedar.decode(ToolCatalog.self, from: Data("{}".utf8)).groups.isEmpty)

        let status = try JSONDecoder.cedar.decode(NotificationStatus.self, from: Data("""
        {"default_method":"ios","configured":["desktop","ios"],"scope":"attention","ios":{"configured":true,"devices":[]}}
        """.utf8))
        XCTAssertEqual(status.defaultMethod, "ios")
        XCTAssertEqual(status.configured, ["desktop", "ios"])
        XCTAssertEqual(NotificationStatus.label("ios"), "iPhone push")
        XCTAssertEqual(NotificationStatus.label("carrier_pigeon"), "carrier_pigeon")
        XCTAssertEqual(try JSONDecoder.cedar.decode(Compacted.self, from: Data(#"{"prompt":"DO: it","source":"run"}"#.utf8)).prompt, "DO: it")
    }

    func testAChangeSendsOnlyWhatIsSet() throws {
        // Pausing sends one field.
        XCTAssertEqual(try sent(AgentBody(enabled: false)), try object(#"{"enabled":false}"#))
        XCTAssertEqual(try sent(AgentBody()), try object("{}"))
        // `null` is sent, not left out, where it means "back to the default".
        var body = AgentBody(title: "Renamed")
        body.tools = .null
        body.notify = .null
        body.minIntervalSecs = .null
        body.maxRunsPerDay = .value(3)
        let json = try sent(body)
        XCTAssertEqual(json, try object(#"{"title":"Renamed","tools":null,"notify":null,"min_interval_secs":null,"max_runs_per_day":3}"#))
        XCTAssertTrue(json["tools"] is NSNull)
        XCTAssertNil(json["trigger"])

        // Editing in the form: the trigger goes only when it was changed, since sending one makes
        // the server forget what the old one had seen.
        let device = TimeZone.current.identifier
        let watcher = try agent("""
        {"id":"a3","title":"Price","prompt":"Tell me","model":"deepseek","reasoning":"high","notify":"ios","tools":["weather"],
         "enabled":true,"min_interval_secs":600,"max_runs_per_day":10,
         "trigger":{"kind":"condition","source":{"type":"url","url":"https://api.example.com/price","as":"json"},
                    "extract":"price","predicate":{"op":"equals","value":40},"every_minutes":120}}
        """)
        var draft = AgentDraft(agent: watcher)
        XCTAssertEqual(draft.kind, .condition)
        XCTAssertEqual(draft.value, "40")
        XCTAssertEqual(draft.check, AgentDraft.Every(amount: 2, unit: .hours))
        XCTAssertTrue(draft.customLimits)
        XCTAssertEqual(draft.minInterval, AgentDraft.Every(amount: 10, unit: .minutes))
        draft.prompt = "Tell me at once"
        XCTAssertEqual(try sent(draft.updateBody(for: watcher)), try object(#"{"title":"Price","prompt":"Tell me at once","model":"deepseek","reasoning":"high","notify":"ios","timezone":"\#(device)","min_interval_secs":600,"max_runs_per_day":10}"#))

        // The default model and method, the server's limits and tools again, and another test.
        draft.model = ""
        draft.reasoning = ""
        draft.notify = ""
        draft.customLimits = false
        draft.toolsChoice = .all
        draft.op = "gt"
        XCTAssertEqual(try sent(draft.updateBody(for: watcher)), try object(#"{"title":"Price","prompt":"Tell me at once","model":"","reasoning":"","notify":null,"timezone":"\#(device)","tools":null,"min_interval_secs":null,"max_runs_per_day":null,"trigger":{"kind":"condition","source":{"type":"url","url":"https://api.example.com/price","as":"json"},"extract":"price","predicate":{"op":"gt","value":40},"every_minutes":120}}"#))

        // A one-off that has run can still be renamed: its past time isn't checked unless changed.
        let done = try agent("""
        {"id":"a4","title":"Once","prompt":"p","enabled":false,"next_run_at":null,
         "trigger":{"kind":"once","at":"2020-01-01T09:00","timezone":"Europe/Berlin"}}
        """)
        var renamed = AgentDraft(agent: done)
        XCTAssertEqual(renamed.timezone, "Europe/Berlin")
        renamed.title = "Once more"
        XCTAssertNil(try renamed.updateBody(for: done).trigger)
        renamed.kind = .interval
        XCTAssertEqual(try renamed.updateBody(for: done).trigger, .interval(everyMinutes: 60))
        // A clock agent has no limits to send.
        XCTAssertEqual(try sent(renamed.updateBody(for: done)), try object(#"{"title":"Once more","prompt":"p","model":"","reasoning":"","notify":null,"timezone":"\#(device)","trigger":{"kind":"interval","every_minutes":60}}"#))
    }

    func testAnAgentsStatusAndWhatItsTriggerSays() throws {
        // Paused comes first, whatever else is true; a one-off that has run is done.
        XCTAssertEqual(try agent(#"{"id":"a","title":"t","enabled":false,"last_error":"x","trigger":{"kind":"interval","every_minutes":30},"next_run_at":"2026-12-03T09:00:00Z"}"#).status, .paused)
        XCTAssertEqual(try agent(#"{"id":"a","title":"t","enabled":false,"next_run_at":null,"trigger":{"kind":"once","at":"2026-01-01T09:00","timezone":"UTC"}}"#).status, .done)
        XCTAssertEqual(try agent(#"{"id":"a","title":"t","enabled":false,"next_run_at":"2026-12-03T09:00:00Z","trigger":{"kind":"once","at":"2026-12-03T09:00","timezone":"UTC"}}"#).status, .paused)
        // Then a failing check, with the server's reason.
        XCTAssertEqual(try agent(#"{"id":"a","title":"t","enabled":true,"last_error":"the page answered 503","last_checked_at":"2026-12-03T09:00:00Z","trigger":{"kind":"email","query":""}}"#).status,
                       .checkFailing("the page answered 503"))
        // A clock says when it runs next; what watches, when it last looked; a webhook waits.
        let next = try XCTUnwrap(CedarDate.parse("2026-12-03T09:00:00Z"))
        XCTAssertEqual(try agent(#"{"id":"a","title":"t","trigger":{"kind":"monthly","day":1,"time":"09:00","timezone":"UTC"},"next_run_at":"2026-12-03T09:00:00Z"}"#).status, .nextRun(next))
        XCTAssertEqual(try agent(#"{"id":"a","title":"t","trigger":{"kind":"interval","every_minutes":30}}"#).status, .idle)
        XCTAssertEqual(try agent(#"{"id":"a","title":"t","trigger":{"kind":"calendar","new_events":true},"last_checked_at":"2026-12-03T09:00:00Z","next_check_at":"2026-12-03T09:05:00Z"}"#).status,
                       .watching(lastChecked: next))
        XCTAssertEqual(try agent(#"{"id":"a","title":"t","trigger":{"kind":"email","query":""}}"#).status, .watching(lastChecked: nil))
        XCTAssertEqual(try agent(#"{"id":"a","title":"t","trigger":{"kind":"webhook"}}"#).status, .waitingForCalls)
        XCTAssertEqual(try agent(#"{"id":"a","title":"t","trigger":{"kind":"webhook"},"waiting":true}"#).status, .callWaiting)

        // One line per trigger, with the time zone when it isn't this device's.
        XCTAssertEqual(Trigger.time(frequency: "weekdays", weekday: nil, time: "07:30", timezone: "Mars/Olympus").summary, "Weekdays at 07:30 (Mars/Olympus)")
        XCTAssertEqual(Trigger.time(frequency: "daily", weekday: nil, time: "07:30", timezone: TimeZone.current.identifier).summary, "Daily at 07:30")
        XCTAssertEqual(Trigger.time(frequency: "weekly", weekday: 6, time: "18:00", timezone: "Mars/Olympus").summary, "Sundays at 18:00 (Mars/Olympus)")
        let once = Trigger.once(at: "2026-12-03T09:00", timezone: "Europe/Berlin").summary
        XCTAssertTrue(once.hasPrefix("Once, ") && once.contains("2026"), once)
        XCTAssertEqual(Trigger.once(at: "soon", timezone: "Mars/Olympus").summary, "Once, soon (Mars/Olympus)")
        XCTAssertEqual(Trigger.interval(everyMinutes: 1).summary, "Every minute")
        XCTAssertEqual(Trigger.interval(everyMinutes: 90).summary, "Every 90 minutes")
        XCTAssertEqual(Trigger.interval(everyMinutes: 60).summary, "Every hour")
        XCTAssertEqual(Trigger.interval(everyMinutes: 120).summary, "Every 2 hours")
        XCTAssertEqual(Trigger.interval(everyMinutes: 1440).summary, "Every day")
        XCTAssertEqual(Trigger.interval(everyMinutes: 10080).summary, "Every 7 days")
        XCTAssertEqual(Trigger.monthly(day: 31, time: "08:00", timezone: "Mars/Olympus").summary, "Day 31 of every month at 08:00 (Mars/Olympus)")
        XCTAssertEqual(Trigger.condition(source: .url(url: "https://api.example.com/price", format: "json"), extract: "price.eur",
                                         predicate: Trigger.Predicate(op: "gt", value: .number(100)), everyMinutes: 5).summary,
                       "api.example.com: price.eur > 100")
        XCTAssertEqual(Trigger.condition(source: .tool(name: "weather_forecast", input: .object([:])), extract: nil,
                                         predicate: Trigger.Predicate(op: "changes", value: nil), everyMinutes: 5).summary,
                       "weather_forecast: the value changes")
        XCTAssertEqual(Trigger.condition(source: .records(set: "runs"), extract: "count",
                                         predicate: Trigger.Predicate(op: "contains", value: .string("7")), everyMinutes: 5).summary,
                       "Records runs: count contains 7")
        XCTAssertEqual(Trigger.webhook.summary, "When its webhook is called")
        XCTAssertEqual(Trigger.email(query: " ", everyMinutes: 5).summary, "Any new mail")
        XCTAssertEqual(Trigger.email(query: "is:unread", everyMinutes: 5).summary, "New mail matching is:unread")
        XCTAssertEqual(Trigger.calendar(calendarId: nil, filter: "standup", minutesBefore: 15, newEvents: true, everyMinutes: 5).summary,
                       "15 minutes before an event · When an event is added · matching standup")
        XCTAssertEqual(Trigger.calendar(calendarId: nil, filter: nil, minutesBefore: 0, newEvents: false, everyMinutes: 5).summary, "When an event starts")
        XCTAssertEqual(Trigger.calendar(calendarId: nil, filter: nil, minutesBefore: 120, newEvents: false, everyMinutes: 5).summary, "2 hours before an event")
        XCTAssertEqual(Trigger.unknown(kind: "").summary, "A trigger this version of the app doesn't know")
        XCTAssertEqual(Trigger.Predicate(op: "lte", value: .number(40.5)).text(subject: "price"), "price ≤ 40.5")
        XCTAssertEqual(Trigger.Predicate(op: "equals", value: .bool(true)).valueText, "true")
        XCTAssertEqual(Trigger.Group.allCases.map(\.title), ["On a schedule", "When something changes", "Webhooks and devices", "Mail, calendar and files", "Other"])

        // Times as triggers write them, in the trigger's own zone.
        let nine = try XCTUnwrap(AgentClock.date(at: "2026-12-03T09:00", timezone: "Europe/Berlin"))
        XCTAssertEqual(nine, CedarDate.parse("2026-12-03T08:00:00Z"))
        XCTAssertEqual(AgentClock.at(nine, timezone: "Europe/Berlin"), "2026-12-03T09:00")
        XCTAssertEqual(AgentClock.time(nine, timezone: "UTC"), "08:00")
        XCTAssertNil(AgentClock.date(time: "25:00", timezone: "UTC"))
        XCTAssertEqual(AgentDraft.Every(minutes: 120), AgentDraft.Every(amount: 2, unit: .hours))
        XCTAssertEqual(AgentDraft.Every(minutes: 90).minutes, 90)

        // An agent made in another zone keeps its clock time when moved to this device's.
        var draft = AgentDraft(agent: try agent(#"{"id":"a","title":"t","prompt":"p","trigger":{"kind":"time","frequency":"daily","time":"07:30","timezone":"Pacific/Kiritimati"}}"#))
        if TimeZone.current.identifier != "Pacific/Kiritimati" {
            XCTAssertTrue(draft.hasForeignTimeZone)
            draft.useDeviceTimeZone()
            XCTAssertFalse(draft.hasForeignTimeZone)
            XCTAssertEqual(try draft.trigger(), .time(frequency: "daily", weekday: nil, time: "07:30", timezone: TimeZone.current.identifier))
        }
    }

    func testRowsFilesAndTheDeviceStartRunsToo() throws {
        let triggers = try JSONDecoder.cedar.decode([Trigger].self, from: Data("""
        [{"kind":"records","set":"runs","on":"changed","every_minutes":15},
         {"kind":"records","set":"weight"},
         {"kind":"drive","folder":"1AbCdEf","every_minutes":10},
         {"kind":"drive","folder":"1AbCdEf"},
         {"kind":"device"},
         {"kind":"records"},
         {"kind":"drive","every_minutes":5}]
        """.utf8))
        XCTAssertEqual(triggers, [
            .records(set: "runs", on: "changed", everyMinutes: 15),
            // The server's defaults: new rows only, checked every five minutes.
            .records(set: "weight", on: "added", everyMinutes: 5),
            .drive(folder: "1AbCdEf", everyMinutes: 10),
            .drive(folder: "1AbCdEf", everyMinutes: 5),
            .device,
            // Without what it watches it can't be read, and is shown as it is.
            .unknown(kind: "records"),
            .unknown(kind: "drive"),
        ])
        XCTAssertEqual(triggers.map(\.kind), ["records", "records", "drive", "drive", "device", "records", "drive"])
        XCTAssertEqual(triggers.map(\.group), [.change, .change, .mailCalendarFiles, .mailCalendarFiles, .outside, .change, .mailCalendarFiles])
        // Rows and files are watched; the device isn't, but all three are started by events.
        XCTAssertTrue(triggers[0].watches && triggers[0].byEvent && !triggers[0].isClock)
        XCTAssertTrue(triggers[2].watches && triggers[2].byEvent)
        XCTAssertTrue(!triggers[4].watches && triggers[4].byEvent && !triggers[4].isClock)
        XCTAssertNil(triggers[0].timezone)

        // Sent with their own fields and no others, and read back as they were.
        let cases: [(Trigger, String)] = [
            (.records(set: "runs", on: "added", everyMinutes: 5), #"{"kind":"records","set":"runs","on":"added","every_minutes":5}"#),
            (.records(set: "runs", on: "changed", everyMinutes: 60), #"{"kind":"records","set":"runs","on":"changed","every_minutes":60}"#),
            (.drive(folder: "https://drive.google.com/drive/folders/1AbCdEf", everyMinutes: 5),
             #"{"kind":"drive","folder":"https://drive.google.com/drive/folders/1AbCdEf","every_minutes":5}"#),
            (.device, #"{"kind":"device"}"#),
        ]
        for (trigger, json) in cases {
            XCTAssertEqual(try sent(trigger), try object(json), trigger.kind)
            XCTAssertEqual(try JSONDecoder.cedar.decode(Trigger.self, from: JSONEncoder().encode(trigger)), trigger)
        }

        XCTAssertEqual(Trigger.records(set: "runs", on: "added", everyMinutes: 5).summary, "New rows in runs")
        XCTAssertEqual(Trigger.records(set: "runs", on: "changed", everyMinutes: 5).summary, "New or changed rows in runs")
        XCTAssertEqual(Trigger.drive(folder: "1AbCdEf", everyMinutes: 5).summary, "New files in a Google Drive folder")
        XCTAssertEqual(Trigger.device.summary, "When your device asks")

        // An agent for the device waits for it: no next run, no check, no call held.
        let waits = try agent(#"{"id":"a","title":"Arrive","trigger":{"kind":"device"},"next_run_at":null,"next_check_at":null,"hook":null}"#)
        XCTAssertEqual(waits.status, .waitingForDevice)
        XCTAssertEqual(try agent(#"{"id":"a","title":"Arrive","enabled":false,"trigger":{"kind":"device"}}"#).status, .paused)
        XCTAssertEqual(try agent(#"{"id":"a","title":"Rows","trigger":{"kind":"records","set":"runs"}}"#).status, .watching(lastChecked: nil))
        XCTAssertEqual(try agent(#"{"id":"a","title":"Files","last_error":"Google is not connected","trigger":{"kind":"drive","folder":"1AbCdEf"}}"#).status,
                       .checkFailing("Google is not connected"))

        // What started such runs is the server's line, as for every other cause.
        let run = try JSONDecoder.cedar.decode(AgentRun.self, from: Data("""
        {"id":"r1","schedule_id":"a","started_at":"2026-11-12T10:00:00Z",
         "cause":{"kind":"rows","summary":"2 new rows in runs","set":"runs","added":2,"changed":0}}
        """.utf8))
        XCTAssertEqual(run.cause?.kind, "rows")
        XCTAssertEqual(run.startedBy, "2 new rows in runs")
    }

    func testTheFormMakesRowsFilesAndDeviceTriggers() throws {
        let device = TimeZone.current.identifier
        let now = try XCTUnwrap(CedarDate.parse("2026-11-12T10:00:00Z"))
        var draft = AgentDraft(now: now)
        draft.title = "Watcher"
        draft.prompt = "DO: look into it"
        func body(_ draft: AgentDraft) throws -> NSDictionary {
            try sent(draft.createBody(now: now))
        }
        func expected(_ trigger: String) throws -> NSDictionary {
            try object(#"{"title":"Watcher","prompt":"DO: look into it","model":"","reasoning":"","notify":null,"timezone":"\#(device)","trigger":\#(trigger)}"#)
        }

        // Rows of a record set: new ones, or new and changed ones.
        draft.kind = .records
        XCTAssertThrowsError(try body(draft)) { XCTAssertEqual($0 as? AgentDraft.Problem, .recordSetMissing) }
        draft.recordSet = " runs "
        XCTAssertEqual(try body(draft), try expected(#"{"kind":"records","set":"runs","on":"added","every_minutes":5}"#))
        draft.rowsOn = "changed"
        draft.check = AgentDraft.Every(amount: 1, unit: .hours)
        XCTAssertEqual(try body(draft), try expected(#"{"kind":"records","set":"runs","on":"changed","every_minutes":60}"#))
        draft.check = AgentDraft.Every(amount: 0, unit: .minutes)
        XCTAssertThrowsError(try body(draft)) { XCTAssertEqual($0 as? AgentDraft.Problem, .amountMissing) }
        XCTAssertTrue(draft.canTest && draft.byEvent)

        // A Drive folder: its address goes as typed, and the server keeps the ID.
        draft.kind = .drive
        draft.check = AgentDraft.Every(amount: 5, unit: .minutes)
        XCTAssertThrowsError(try body(draft)) { XCTAssertEqual($0 as? AgentDraft.Problem, .folderMissing) }
        draft.driveFolder = " https://drive.google.com/drive/folders/1AbCdEf\n"
        XCTAssertEqual(try body(draft), try expected(#"{"kind":"drive","folder":"https://drive.google.com/drive/folders/1AbCdEf","every_minutes":5}"#))
        XCTAssertTrue(draft.canTest && draft.byEvent)

        // The device has nothing to fill in and nothing to try out, but the limits apply.
        draft.kind = .device
        XCTAssertEqual(try body(draft), try expected(#"{"kind":"device"}"#))
        XCTAssertTrue(!draft.canTest && draft.byEvent)
        draft.customLimits = true
        draft.minInterval = AgentDraft.Every(amount: 10, unit: .minutes)
        draft.maxRunsPerDay = 12
        XCTAssertEqual(try body(draft), try object(#"{"title":"Watcher","prompt":"DO: look into it","model":"","reasoning":"","notify":null,"timezone":"\#(device)","trigger":{"kind":"device"},"min_interval_secs":600,"max_runs_per_day":12}"#))

        // Editing reads them back, and leaves the trigger out unless it was changed.
        let rows = try agent(#"{"id":"a1","title":"Rows","prompt":"p","trigger":{"kind":"records","set":"runs","on":"changed","every_minutes":120}}"#)
        var edited = AgentDraft(agent: rows)
        XCTAssertEqual(edited.kind, .records)
        XCTAssertEqual(edited.recordSet, "runs")
        XCTAssertEqual(edited.rowsOn, "changed")
        XCTAssertEqual(edited.check, AgentDraft.Every(amount: 2, unit: .hours))
        edited.title = "New rows"
        XCTAssertNil(try edited.updateBody(for: rows).trigger)
        edited.rowsOn = "added"
        XCTAssertEqual(try edited.updateBody(for: rows).trigger, .records(set: "runs", on: "added", everyMinutes: 120))
        let files = AgentDraft(agent: try agent(#"{"id":"a2","title":"Files","prompt":"p","trigger":{"kind":"drive","folder":"1AbCdEf","every_minutes":5}}"#))
        XCTAssertEqual(files.kind, .drive)
        XCTAssertEqual(files.driveFolder, "1AbCdEf")
        XCTAssertEqual(AgentDraft(agent: try agent(#"{"id":"a3","title":"Arrive","prompt":"p","trigger":{"kind":"device"}}"#)).kind, .device)
        XCTAssertEqual(AgentDraft.Kind.allCases.map(\.rawValue).sorted(),
                       ["calendar", "condition", "device", "drive", "email", "interval", "monthly", "once", "records", "time", "webhook"])
    }

    func testADeviceAsksForARun() throws {
        let started = try JSONDecoder.cedar.decode(AgentTriggerResult.self, from: Data(#"{"started":true,"conversation_id":"c9"}"#.utf8))
        XCTAssertTrue(started.started)
        XCTAssertEqual(started.conversationId, "c9")
        XCTAssertNil(started.held)
        XCTAssertEqual(started.message(agent: "Arrive"), "Arrive started.")

        // Held back, and not queued: each reason has its own words.
        let held = try JSONDecoder.cedar.decode(AgentTriggerResult.self, from: Data(#"{"started":false,"held":"too_soon"}"#.utf8))
        XCTAssertFalse(held.started)
        XCTAssertNil(held.conversationId)
        XCTAssertEqual(held.held, "too_soon")
        XCTAssertEqual(held.message(agent: "Arrive"), "Arrive ran a moment ago, and its limits don't allow another run yet.")
        let reasons = try ["busy", "too_soon", "daily_limit", "cedar_busy", "something_new"].map { reason in
            try JSONDecoder.cedar.decode(AgentTriggerResult.self, from: Data(#"{"started":false,"held":"\#(reason)"}"#.utf8)).message(agent: "Arrive")
        }
        XCTAssertEqual(Set(reasons).count, 5)
        XCTAssertTrue(reasons.allSatisfy { $0.contains("Arrive") })
        XCTAssertEqual(reasons[4], "Arrive was not started.")

        // The server refuses fields it doesn't know, so only what is set is sent.
        XCTAssertEqual(try sent(AgentTriggerBody(source: "shortcut", text: "Home in 10")), try object(#"{"source":"shortcut","text":"Home in 10"}"#))
        XCTAssertEqual(try sent(AgentTriggerBody(source: "share", title: "A page", url: "https://example.com")),
                       try object(#"{"source":"share","title":"A page","url":"https://example.com"}"#))
        XCTAssertEqual(try sent(AgentTriggerBody()), try object("{}"))
    }

    func testAFollowUpIsSuggestedDecidedAndListed() throws {
        // The tool's result is a JSON string, like `ask_user`'s; `at` is kept as it was written.
        let output = #"{"follow_up":{"title":"Check the visa status","prompt":"Look up the status again and tell me.","at":"2026-12-04T08:00:00Z"},"note":"Nothing is scheduled until the user sets it up."}"#
        let followUp = try XCTUnwrap(FollowUp.parse(output))
        XCTAssertEqual(followUp.title, "Check the visa status")
        XCTAssertEqual(followUp.prompt, "Look up the status again and tell me.")
        XCTAssertEqual(followUp.at, "2026-12-04T08:00:00Z")
        XCTAssertEqual(followUp.date, CedarDate.parse("2026-12-04T08:00:00Z"))
        // Once its time has passed it can only be dismissed.
        XCTAssertFalse(followUp.isPast(now: try XCTUnwrap(CedarDate.parse("2026-12-04T07:59:00Z"))))
        XCTAssertTrue(followUp.isPast(now: try XCTUnwrap(CedarDate.parse("2026-12-04T08:00:00Z"))))
        XCTAssertNil(FollowUp.parse(#"{"follow_up":{"title":"No time","prompt":"p"}}"#))
        XCTAssertNil(FollowUp.parse(#"{"error":"at must be in the future"}"#))
        XCTAssertNil(FollowUp.parse("not json"))
        // A time that can't be read is shown as written and left to the server to judge.
        let odd = try XCTUnwrap(FollowUp.parse(#"{"follow_up":{"title":"t","prompt":"p","at":"next week"}}"#))
        XCTAssertNil(odd.date)
        XCTAssertFalse(odd.isPast())

        // In a turn, a successful call carries the suggestion; its id is the `call_id`.
        var transcript = TurnTranscript(turn: Turn(id: "t1", conversationId: "c1", runId: "r1", prompt: "hi", status: .running))
        transcript.apply(RunEvent(seq: 1, type: "tool.call", data: .object(["id": .string("call_7"), "name": .string("suggest_follow_up"),
                                                                             "input": .object(["title": .string("Check the visa status")])])))
        XCTAssertTrue(transcript.followUps.isEmpty)
        transcript.apply(RunEvent(seq: 2, type: "tool.result", data: .object(["id": .string("call_7"), "output": .string(output), "is_error": .bool(false)])))
        transcript.apply(RunEvent(seq: 3, type: "tool.call", data: .object(["id": .string("call_8"), "name": .string("suggest_follow_up"), "input": .object([:])])))
        transcript.apply(RunEvent(seq: 4, type: "tool.result", data: .object(["id": .string("call_8"), "output": .string("at must be in the future"), "is_error": .bool(true)])))
        XCTAssertEqual(transcript.followUps.map(\.id), ["call_7"])
        XCTAssertEqual(transcript.followUps.first?.followUp, followUp)
        XCTAssertEqual(transcript.followUps.first?.summary, "Check the visa status")

        // Setting it up sends the suggestion back with this device's time zone; dismissing, nothing else.
        XCTAssertEqual(try sent(FollowUpBody.accept(followUp, timezone: "Europe/Berlin")),
                       try object(#"{"decision":"accept","title":"Check the visa status","prompt":"Look up the status again and tell me.","at":"2026-12-04T08:00:00Z","timezone":"Europe/Berlin"}"#))
        XCTAssertEqual(try sent(FollowUpBody.accept(followUp))["timezone"] as? String, TimeZone.current.identifier)
        XCTAssertEqual(try sent(FollowUpBody.dismiss), try object(#"{"decision":"dismiss"}"#))

        // The answer is the decision that stands, with the one-off agent accepting made.
        let accepted = try JSONDecoder.cedar.decode(FollowUpAnswer.self, from: Data("""
        {"followup":{"turn_id":"t1","call_id":"call_7","status":"accepted","agent_id":"a9","decided_at":"2026-11-12T10:00:00.123456Z"},
         "agent":{"id":"a9","title":"Check the visa status","prompt":"Look up the status again and tell me.","enabled":true,
                  "trigger":{"kind":"once","at":"2026-12-04T09:00","timezone":"Europe/Berlin"},"next_run_at":"2026-12-04T08:00:00Z"}}
        """.utf8))
        XCTAssertTrue(accepted.followup.isAccepted)
        XCTAssertEqual(accepted.followup.agentId, "a9")
        XCTAssertNotNil(accepted.followup.decidedAt)
        XCTAssertEqual(accepted.followup.key, FollowUpDecision.key(turnId: "t1", callId: "call_7"))
        XCTAssertEqual(accepted.agent?.trigger, .once(at: "2026-12-04T09:00", timezone: "Europe/Berlin"))
        let dismissed = try JSONDecoder.cedar.decode(FollowUpAnswer.self, from: Data("""
        {"followup":{"turn_id":"t1","call_id":"call_7","status":"dismissed","agent_id":null,"decided_at":"2026-11-12T10:00:00Z"},"agent":null}
        """.utf8))
        XCTAssertTrue(dismissed.followup.isDismissed && !dismissed.followup.isAccepted)
        XCTAssertNil(dismissed.followup.agentId)
        XCTAssertNil(dismissed.agent)

        // A conversation lists the decisions already made; a suggestion without one is open.
        let detail = try JSONDecoder.cedar.decode(ConversationDetail.self, from: Data("""
        {"conversation":{"id":"c1","title":"Visa","schedule_id":null,"unread":false,"needs_answer":false,
                         "created_at":"2026-11-12T09:00:00Z","updated_at":"2026-11-12T10:00:00Z"},
         "turns":[],
         "followups":[{"turn_id":"t1","call_id":"call_7","status":"accepted","agent_id":"a9","decided_at":"2026-11-12T10:00:00Z"},
                      {"turn_id":"t2","call_id":"call_3","status":"dismissed","agent_id":null,"decided_at":"2026-11-12T10:05:00Z"}]}
        """.utf8))
        XCTAssertEqual(detail.followups.map(\.key), ["t1/call_7", "t2/call_3"])
        XCTAssertEqual(detail.followups.map(\.status), ["accepted", "dismissed"])
        XCTAssertNil(detail.agent)
        // A server from before follow-ups sends none.
        let old = try JSONDecoder.cedar.decode(ConversationDetail.self, from: Data("""
        {"conversation":{"id":"c1","title":"Visa","unread":false,"needs_answer":false,
                         "created_at":"2026-11-12T09:00:00Z","updated_at":"2026-11-12T10:00:00Z"},"turns":[]}
        """.utf8))
        XCTAssertTrue(old.followups.isEmpty)
    }

    func testParsesDatesWithAnyPrecision() {
        XCTAssertNotNil(CedarDate.parse("2026-10-12T03:36:00Z"))
        XCTAssertNotNil(CedarDate.parse("2026-10-12T03:36:00.1Z"))
        XCTAssertNotNil(CedarDate.parse("2026-10-12T03:36:00.123456789+00:00"))
        XCTAssertNil(CedarDate.parse("yesterday"))
    }

    func testErrorEnvelope() {
        let body = Data(#"{"error":{"code":"conflict","message":"wait for the current response to finish, or stop it"}}"#.utf8)
        XCTAssertEqual(ChatClient.error(status: 409, body: body),
                       .api(status: 409, code: "conflict", message: "wait for the current response to finish, or stop it"))
        XCTAssertEqual(ChatClient.error(status: 401, body: Data()), .unauthorized)
    }

    func testTLSErrorOnExplicitPortHintsAtTailscaleServe() {
        let tls = URLError(.secureConnectionFailed)
        guard case .unreachable(let detail) = ChatClient.unreachable(tls, baseURL: URL(string: "https://spark.ts.net:3000")!) else {
            return XCTFail("expected .unreachable")
        }
        XCTAssertTrue(detail.contains("Leave off the :3000"))
        XCTAssertEqual(ChatClient.unreachable(tls, baseURL: URL(string: "https://spark.ts.net")!),
                       .unreachable(tls.localizedDescription))
        let offline = URLError(.notConnectedToInternet)
        XCTAssertEqual(ChatClient.unreachable(offline, baseURL: URL(string: "https://spark.ts.net:3000")!),
                       .unreachable(offline.localizedDescription))
    }

    func testWebURLAndFileRequests() throws {
        let client = ChatClient(baseURL: URL(string: "http://chat.local:3000/")!, accessToken: "tok")
        XCTAssertEqual(client.webURL(conversationId: "c1").absoluteString, "http://chat.local:3000/#/c/c1")
        let request = client.fileRequest(conversationId: "c1", path: "out/my chart.png")
        XCTAssertEqual(request.url?.absoluteString, "http://chat.local:3000/api/conversations/c1/files/out/my%20chart.png")
        XCTAssertEqual(request.value(forHTTPHeaderField: "Authorization"), "Bearer tok")
        let open = try ChatClient(settings: ServerSettings(serverURL: "http://x", accessToken: "", model: "", reasoning: ""))
        XCTAssertNil(open.fileRequest(conversationId: "c", path: "a").value(forHTTPHeaderField: "Authorization"))
        XCTAssertThrowsError(try ChatClient(settings: ServerSettings(serverURL: "ftp://x", accessToken: "", model: "", reasoning: "")))
    }

    func testAReportIsShownDecidedAndListedAndAHeldCallIsFoundInTheOutbox() throws {
        // What the model could not do is a JSON result; nothing of it is recorded by the tool.
        let output = #"{"limitation":{"summary":" Could not book a table: no booking tool ","category":"missing_tool","needed":"a booking tool"},"note":"Say so."}"#
        let report = try XCTUnwrap(LimitationReport.parse(output))
        XCTAssertEqual(report.summary, "Could not book a table: no booking tool")
        XCTAssertEqual(report.category, "missing_tool")
        XCTAssertEqual(report.needed, "a booking tool")
        XCTAssertEqual(LimitationReport.parse(#"{"limitation":{"summary":"x","category":"made_up","needed":" "}}"#), LimitationReport(summary: "x", category: "other", needed: nil))
        XCTAssertNil(LimitationReport.parse(#"{"limitation":{"summary":" "}}"#))
        XCTAssertNil(LimitationReport.parse(#"{"follow_up":{}}"#))
        XCTAssertNil(LimitationReport.parse("give summary"))

        // A call that was held instead of made says so in its result, whatever the tool.
        let heldOutput = #"{"held":{"id":"h-1","tool":"gmail_send_message","reason":"Send message in your Gmail to ana@example.com.","why":"timeout"},"note":"Not done yet."}"#
        let note = try XCTUnwrap(HeldNote.parse(heldOutput))
        XCTAssertEqual(note.id, "h-1")
        XCTAssertTrue(note.timedOut)
        XCTAssertNil(HeldNote.parse(#"{"held":{"tool":"gmail_send_message"}}"#), "no id, nothing to decide about")
        XCTAssertNil(HeldNote.parse(#"A page that says {"held":{"id":"h-1"}} somewhere"#))
        XCTAssertNil(HeldNote.parse("ok"))

        // In a turn, each is kept with its tool call.
        var transcript = TurnTranscript(turn: Turn(id: "t1", conversationId: "c1", runId: "r1", prompt: "hi", status: .running))
        transcript.apply(RunEvent(seq: 1, type: "tool.call", data: .object(["id": .string("call_1"), "name": .string("report_limitation"),
                                                                             "input": .object(["summary": .string("Could not book a table")])])))
        XCTAssertTrue(transcript.limitations.isEmpty)
        XCTAssertEqual(transcript.items.count, 1)
        transcript.apply(RunEvent(seq: 2, type: "tool.result", data: .object(["id": .string("call_1"), "output": .string(output), "is_error": .bool(false)])))
        transcript.apply(RunEvent(seq: 3, type: "tool.call", data: .object(["id": .string("call_2"), "name": .string("gmail_send_message"), "input": .object([:])])))
        transcript.apply(RunEvent(seq: 4, type: "tool.result", data: .object(["id": .string("call_2"), "output": .string(heldOutput), "is_error": .bool(false)])))
        transcript.apply(RunEvent(seq: 5, type: "tool.call", data: .object(["id": .string("call_3"), "name": .string("report_limitation"), "input": .object([:])])))
        transcript.apply(RunEvent(seq: 6, type: "tool.result", data: .object(["id": .string("call_3"), "output": .string("give summary"), "is_error": .bool(true)])))
        XCTAssertEqual(transcript.limitations.map(\.id), ["call_1"])
        XCTAssertEqual(transcript.limitations.first?.limitation, report)
        XCTAssertEqual(transcript.limitations.first?.summary, "Could not book a table: no booking tool")
        XCTAssertEqual(transcript.heldCalls.map(\.id), ["call_2"])
        XCTAssertEqual(transcript.heldCalls.first?.held, note)

        // Sending keeps the report as it was shown, with the note; dismissing sends nothing else.
        XCTAssertEqual(try sent(FeedbackBody.send(report, comment: " weekly ")),
                       try object(#"{"decision":"send","summary":"Could not book a table: no booking tool","category":"missing_tool","needed":"a booking tool","comment":"weekly"}"#))
        XCTAssertEqual(try sent(FeedbackBody.send(LimitationReport(summary: "x", category: "other", needed: nil))),
                       try object(#"{"decision":"send","summary":"x","category":"other"}"#))
        XCTAssertEqual(try sent(FeedbackBody.dismiss), try object(#"{"decision":"dismiss"}"#))
        let answer = try JSONDecoder.cedar.decode(FeedbackAnswer.self, from: Data("""
        {"feedback":{"id":"f1","turn_id":"t1","call_id":"call_1","status":"sent","summary":"x","category":"missing_tool","created_at":"2026-11-19T10:00:00Z"}}
        """.utf8))
        XCTAssertTrue(answer.feedback.isSent && !answer.feedback.isDismissed)
        XCTAssertEqual(answer.feedback.key, FeedbackDecision.key(turnId: "t1", callId: "call_1"))
        let detail = try JSONDecoder.cedar.decode(ConversationDetail.self, from: Data("""
        {"conversation":{"id":"c1","title":"Dinner","schedule_id":null,"unread":false,"needs_answer":false,
                         "created_at":"2026-11-12T09:00:00Z","updated_at":"2026-11-12T10:00:00Z"},
         "turns":[],
         "limitations":[{"id":"f1","turn_id":"t1","call_id":"call_1","status":"sent","summary":"x","category":"missing_tool"},
                        {"id":"f2","turn_id":"t1","call_id":"call_9","status":"dismissed","summary":null,"category":null}]}
        """.utf8))
        XCTAssertEqual(detail.limitations.map(\.callId), ["call_1", "call_9"])
        XCTAssertTrue(detail.limitations[1].isDismissed)

        // The outbox: what waits, with where it came from; a refused call can be approved again.
        let outbox = try JSONDecoder.cedar.decode(Outbox.self, from: Data("""
        {"items":[{"id":"h-1","run_id":"r1","call_id":"t1","tool":"gmail_send_message",
                   "input":{"to":"ana@example.com","subject":"Digest","cc":["bo@example.com"]},
                   "reason":"Send message in your Gmail to ana@example.com.","why":"unattended","status":"pending","edited":false,"output":null,
                   "created_at":"2026-11-19T09:30:00Z","decided_at":null,"turn_id":"t9","conversation_id":"c1","title":"Digest · Thu",
                   "agent":{"id":"a1","title":"Morning digest"}},
                  {"id":"h-2","tool":"slack_send_message","status":"failed","output":"channel_not_found","why":"timeout"}]}
        """.utf8))
        let first = outbox.items[0]
        XCTAssertTrue(first.isOpen && !first.isFailed && !first.timedOut)
        XCTAssertEqual(first.origin, "Morning digest")
        XCTAssertEqual(first.conversationId, "c1")
        XCTAssertEqual(first.fields.map(\.name), ["cc", "subject", "to"])
        XCTAssertEqual(first.fields.map(\.value), [#"["bo@example.com"]"#, "Digest", "ana@example.com"])
        XCTAssertNotNil(first.createdAt)
        let second = outbox.items[1]
        XCTAssertTrue(second.isOpen && second.isFailed && second.timedOut)
        XCTAssertNil(second.origin)
        XCTAssertTrue(second.fields.isEmpty)
        let done = try JSONDecoder.cedar.decode(OutboxItem.self, from: Data(#"{"id":"h-1","status":"sent","edited":true,"decided_at":"2026-11-19T10:00:00Z"}"#.utf8))
        XCTAssertTrue(done.isSent && !done.isOpen && done.edited)
        XCTAssertTrue(try JSONDecoder.cedar.decode(Outbox.self, from: Data("{}".utf8)).items.isEmpty)
        XCTAssertEqual(try sent(OutboxDecisionBody.approve), try object(#"{"decision":"approve"}"#))
        XCTAssertEqual(try sent(OutboxDecisionBody.discard), try object(#"{"decision":"discard"}"#))

        // An agent says whether it holds what it would send. A new one is held unless the form
        // says not to, and an edit sends the switch only when it was flipped, so a server from
        // before the outbox is never sent a field it doesn't know.
        let holding = try agent(#"{"id":"a1","title":"Digest","prompt":"p","hold_writes":true,"trigger":{"kind":"interval","every_minutes":60}}"#)
        XCTAssertTrue(holding.holdWrites)
        let older = try agent(#"{"id":"a2","title":"Digest","prompt":"p","trigger":{"kind":"interval","every_minutes":60}}"#)
        XCTAssertFalse(older.holdWrites)
        XCTAssertEqual(try sent(AgentBody(holdWrites: false)), try object(#"{"hold_writes":false}"#))
        var draft = AgentDraft(agent: holding)
        XCTAssertTrue(draft.holdWrites)
        XCTAssertNil(try draft.updateBody(for: holding).holdWrites)
        draft.holdWrites = false
        XCTAssertEqual(try draft.updateBody(for: holding).holdWrites, false)
        XCTAssertNil(try AgentDraft(agent: older).updateBody(for: older).holdWrites)
        var fresh = AgentDraft()
        fresh.title = "New"
        fresh.prompt = "p"
        XCTAssertTrue(fresh.holdWrites)
        XCTAssertNil(try fresh.createBody().holdWrites)
        fresh.holdWrites = false
        XCTAssertEqual(try fresh.createBody().holdWrites, false)
    }

    func testAMemoryExportIsRecognizedAndItsImportDecoded() throws {
        XCTAssertTrue(MemoryExport.looksLikeOne("-----BEGIN AGE ENCRYPTED FILE-----\nYWdl\n-----END AGE ENCRYPTED FILE-----\n"))
        XCTAssertTrue(MemoryExport.looksLikeOne("\n  -----BEGIN AGE ENCRYPTED FILE-----\n"))
        // A plain export from before they were encrypted, and anything else, is refused before a passphrase is asked for.
        XCTAssertFalse(MemoryExport.looksLikeOne(#"{"version":2,"items":[]}"#))
        XCTAssertFalse(MemoryExport.looksLikeOne(""))
        XCTAssertEqual(MemoryExport.filename(Date(timeIntervalSince1970: 1_797_000_000)).suffix(4), ".age")
        XCTAssertTrue(MemoryExport.filename().hasPrefix("cedar-memory-"))

        let imported = try JSONDecoder.cedar.decode(MemoryImported.self, from: Data(#"{"added":4,"archived":2}"#.utf8))
        XCTAssertEqual([imported.added, imported.archived], [4, 2])
        // A server that counts only what it added.
        let older = try JSONDecoder.cedar.decode(MemoryImported.self, from: Data(#"{"added":1}"#.utf8))
        XCTAssertEqual([older.added, older.archived], [1, 0])
    }
}
