import XCTest
@testable import Cedar

final class PromptFormatTests: XCTestCase {
    /// The text as a message box shows it.
    private func shown(_ text: String) -> String {
        let out = NSMutableString(string: text)
        for range in PromptFormat.marks(text).hidden.reversed() { out.deleteCharacters(in: NSRange(range)) }
        return out as String
    }

    func testTheCharactersThatMakeCodeAndQuotesAreHiddenOnceTheyTakeEffect() {
        XCTAssertEqual(shown("Fix `this` now"), "Fix this now")
        XCTAssertEqual(shown("a ` b"), "a ` b")
        XCTAssertEqual(shown("``a`b``"), "a`b")
        XCTAssertEqual(shown("`a\nb`"), "`a\nb`")
        XCTAssertEqual(shown("> quoted `code`\n>\n>> deeper"), "quoted code\n\ndeeper")
        XCTAssertEqual(shown("```js"), "```js")
        XCTAssertEqual(shown("```js\na `b`\n"), "js\na `b`\n")
        XCTAssertEqual(shown("```\ncode\n```\nafter"), "\ncode\n\nafter")
        XCTAssertEqual(shown("````\n```\n````"), "\n```\n")
        XCTAssertEqual(shown("👩‍👩‍👧 `x`"), "👩‍👩‍👧 x")
    }

    func testAComparisonIsNoQuote() {
        for text in [">50% of runs", ">= 3", "2 > 1", "a -> b"] {
            XCTAssertEqual(PromptFormat.marks(text), PromptFormat.Marks(), text)
        }
    }

    /// The text after an edit the message box makes instead of the one asked for; nil when it makes none.
    private func edited(_ text: String, _ range: Range<Int>, _ replacement: String) -> String? {
        guard let edit = PromptFormat.edit(text, replacing: range, with: replacement) else { return nil }
        return (text as NSString).replacingCharacters(in: NSRange(edit.range), with: edit.text)
    }

    func testANewLineGoesOnWithAQuoteAndAnEmptyOneEndsIt() {
        XCTAssertEqual(edited("> one", 5..<5, "\n"), "> one\n> ")
        XCTAssertEqual(edited("> one\n> ", 8..<8, "\n"), "> one\n")
        XCTAssertEqual(edited("> one", 4..<4, "\n"), "> on\n> e")
        XCTAssertNil(edited("one", 3..<3, "\n"))
        XCTAssertNil(edited("> one\n", 6..<6, "\n"))
        XCTAssertNil(edited("```\n> one", 9..<9, "\n"))
        XCTAssertNil(edited("> one", 5..<5, "x"))
    }

    func testBackspaceAtTheStartOfALineTakesItOutOfTheQuote() {
        XCTAssertEqual(edited("> one", 1..<2, ""), "one")
        XCTAssertEqual(edited("> one\n> two", 7..<8, ""), "> one\ntwo")
        XCTAssertNil(edited("> one", 4..<5, ""))
        XCTAssertNil(edited("one", 0..<1, ""))
    }

    func testASentMessageIsCutIntoItsParts() {
        XCTAssertEqual(
            PromptFormat.parts("Why is `a` false?\r\n\n> it was\n> before\n\n```js\nif (a) {\n  run();\n}\n```\n\n>50% of *runs* fail\n"),
            [
                .init(kind: .text, text: "Why is `a` false?"),
                .init(kind: .quote, text: "it was\nbefore"),
                .init(kind: .code, text: "if (a) {\n  run();\n}", language: "js"),
                .init(kind: .text, text: ">50% of *runs* fail"),
            ])
        XCTAssertEqual(PromptFormat.parts("```"), [.init(kind: .code, text: "")])
        XCTAssertEqual(PromptFormat.parts("```\n```"), [.init(kind: .code, text: "")])
        XCTAssertEqual(PromptFormat.parts(""), [])
    }
}
