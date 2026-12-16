import XCTest
@testable import Cedar

final class SkillsTests: XCTestCase {
    private let catalog = SkillCatalog(skills: [
        .init(name: "csv-report", description: "Profile a CSV file."),
        .init(name: "contract-review", description: "Review a contract."),
        .init(name: "old-thing", description: "Switched off.", enabled: false),
    ])

    func testTheCatalogDecodesAsTheServerSendsIt() throws {
        let json = #"{"enabled": true, "limits": {"named_per_run": 3}, "skills": [{"name": "csv-report", "description": "d", "version": "1.0", "files": [{"path": "a.py", "bytes": 3}], "enabled": false}, {"name": "b"}]}"#
        let decoded = try JSONDecoder().decode(SkillCatalog.self, from: Data(json.utf8))
        XCTAssertEqual(decoded.skills.map(\.name), ["csv-report", "b"])
        XCTAssertEqual(decoded.skills.map(\.enabled), [false, true])
        XCTAssertEqual(decoded.skills[1].description, "")
        XCTAssertEqual(decoded.maxPerMessage, 3)
        XCTAssertEqual(SkillCatalog.empty.maxPerMessage, 5)
    }

    func testALoneSlashListsTheSkillsThatAreOn() {
        XCTAssertEqual(SlashCommands.query("/"), "")
        XCTAssertEqual(SlashCommands.query("/cs"), "cs")
        XCTAssertNil(SlashCommands.query("hello"))
        XCTAssertNil(SlashCommands.query("/csv report"))
        XCTAssertNil(SlashCommands.query("/CSV"))
        // At the start of a later word too, but not inside one.
        XCTAssertEqual(SlashCommands.query("profile it /cs"), "cs")
        XCTAssertEqual(SlashCommands.query("line one\n/"), "")
        XCTAssertNil(SlashCommands.query("a/cs"))
        XCTAssertEqual(SlashCommands.complete("profile it /cs", with: "csv-report"), "profile it /csv-report ")
        XCTAssertEqual(SlashCommands.complete("hello", with: "csv-report"), "hello")
        XCTAssertEqual(SlashCommands.suggestions(catalog, query: "").map(\.name), ["csv-report", "contract-review"])
        XCTAssertEqual(SlashCommands.suggestions(catalog, query: "cs").map(\.name), ["csv-report"])
        XCTAssertEqual(SlashCommands.suggestions(catalog, query: "", excluding: ["csv-report"]).map(\.name), ["contract-review"])
        XCTAssertTrue(SlashCommands.suggestions(catalog, query: "old").isEmpty, "a skill that is off isn't suggested")
    }

    func testFinishedCommandsBecomeTokens() {
        var result = SlashCommands.absorb("/csv-report profile sales.csv", into: [], catalog: catalog)
        XCTAssertEqual(result.commands, ["csv-report"])
        XCTAssertEqual(result.draft, "profile sales.csv")

        // Not until a space ends the name.
        result = SlashCommands.absorb("/csv-report", into: [], catalog: catalog)
        XCTAssertEqual(result.commands, [])
        XCTAssertEqual(result.draft, "/csv-report")

        // Several, each once; one that is off still counts when typed; an unknown one stops it.
        result = SlashCommands.absorb("/old-thing /csv-report /csv-report /nope rest", into: ["contract-review"], catalog: catalog)
        XCTAssertEqual(result.commands, ["contract-review", "old-thing", "csv-report"])
        XCTAssertEqual(result.draft, "/nope rest")

        // Only at the start.
        result = SlashCommands.absorb("please /csv-report ", into: [], catalog: catalog)
        XCTAssertEqual(result.commands, [])

        // No more than the server allows.
        let small = SkillCatalog(skills: catalog.skills, limits: .init(namedPerRun: 1))
        result = SlashCommands.absorb("/csv-report /contract-review x", into: [], catalog: small)
        XCTAssertEqual(result.commands, ["csv-report"])
        XCTAssertEqual(result.draft, "/contract-review x")
    }

    func testSkillsNamedFurtherOnAreFound() {
        XCTAssertEqual(SlashCommands.mentions("Write a synopsis of Bach\nuse /csv-report", catalog: catalog), ["csv-report"])
        XCTAssertEqual(SlashCommands.mentions("use /contract-review, then /csv-report. And /csv-report", catalog: catalog),
                       ["contract-review", "csv-report"])
        // A switched-off skill counts when typed; unknown names and partial words don't.
        XCTAssertEqual(SlashCommands.mentions("/nope /old-thing", catalog: catalog), ["old-thing"])
        XCTAssertEqual(SlashCommands.mentions("a/csv-report /csv-reports /csv-report/x", catalog: catalog), [])
    }

    func testRemovingASkillTakesItOutOfTheText() {
        XCTAssertEqual(SlashCommands.removing("csv-report", from: "use /csv-report now"), "use now")
        XCTAssertEqual(SlashCommands.removing("csv-report", from: "please use /csv-report."), "please use.")
        XCTAssertEqual(SlashCommands.removing("csv-report", from: "/csv-report a /csv-report"), "a")
        XCTAssertEqual(SlashCommands.removing("csv-report", from: "keep /csv-reports"), "keep /csv-reports")
    }

    func testSkillCommandsAloneAskNothing() {
        XCTAssertFalse(SlashCommands.asksSomething("", besides: []))
        XCTAssertFalse(SlashCommands.asksSomething(" /csv-report.", besides: ["csv-report"]))
        XCTAssertTrue(SlashCommands.asksSomething("profile it /csv-report", besides: ["csv-report"]))
        XCTAssertTrue(SlashCommands.asksSomething("/nope", besides: []), "a name that is no skill is text")
    }

    func testTheMessageCarriesTheCommandsFirst() {
        XCTAssertEqual(SlashCommands.content(commands: ["csv-report"], text: "profile it"), "/csv-report profile it")
        XCTAssertEqual(SlashCommands.content(commands: ["a", "b"], text: ""), "/a /b")
        XCTAssertEqual(SlashCommands.content(commands: [], text: "hi"), "hi")
    }
}
