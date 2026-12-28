import XCTest
@testable import Cedar

@MainActor
final class PromptFieldTests: XCTestCase {
    private func box(_ text: String = "") -> PromptTextView {
        let view = PromptTextView()
        view.frame = CGRect(x: 0, y: 0, width: 300, height: 400)
        view.show(text)
        view.layoutIfNeeded()
        return view
    }

    /// Types as the keyboard does, which asks the delegate first.
    private func type(_ text: String, in view: PromptTextView) {
        if view.textView(view, shouldChangeTextIn: view.selectedRange, replacementText: text) { view.insertText(text) }
    }

    private func width(_ view: PromptTextView) -> CGFloat {
        view.layoutManager.ensureLayout(for: view.textContainer)
        return view.layoutManager.usedRect(for: view.textContainer).width
    }

    func testTheHiddenCharactersTakeNoRoomAndStayInTheText() {
        let view = box("`code`")
        XCTAssertEqual(view.text, "`code`")
        let code = NSAttributedString(string: "code", attributes: [.font: view.textStorage.attribute(.font, at: 1, effectiveRange: nil)!])
        XCTAssertEqual(width(view), code.size().width, accuracy: 1)
        XCTAssertGreaterThan(width(box("`code")), width(box("code")) + 2, "one that takes no effect is seen")
    }

    func testAClosingFenceIsStillALine() {
        let open = box("```\ncode"), closed = box("```\ncode\n```")
        let one = open.height(width: 300, lines: 1...20) / 2
        XCTAssertEqual(closed.height(width: 300, lines: 1...20), one * 3, accuracy: 3)
        XCTAssertGreaterThan(closed.caretRect(for: closed.endOfDocument).minY, open.caretRect(for: open.endOfDocument).minY + one / 2)
    }

    func testTheBoxGrowsWithItsTextUntilItScrolls() {
        let view = box("one")
        let one = view.height(width: 300, lines: 1...3)
        XCTAssertEqual(view.height(width: 300, lines: 2...3), one * 2, accuracy: 2)
        view.show("1\n2\n3\n4\n5")
        XCTAssertEqual(view.height(width: 300, lines: 1...3), one * 3, accuracy: 3)
        XCTAssertTrue(view.isScrollEnabled)
        view.show("")
        XCTAssertEqual(view.height(width: 300, lines: 1...3), one, accuracy: 1)
        XCTAssertFalse(view.isScrollEnabled)
    }

    func testAQuoteGoesOnOnANewLineAndEndsOnAnEmptyOne() {
        let view = box()
        var changed = ""
        view.onChange = { changed = $0 }
        type("> one", in: view)
        type("\n", in: view)
        XCTAssertEqual(view.text, "> one\n> ")
        XCTAssertEqual(changed, view.text)
        XCTAssertEqual(view.selectedRange, NSRange(location: 8, length: 0))
        type("\n", in: view)
        XCTAssertEqual(view.text, "> one\n")
        type("two", in: view)
        XCTAssertEqual(changed, "> one\ntwo")
    }

    func testTheCaretStaysOutOfTheHiddenMarker() {
        let view = box("one\n> two")
        view.selectedRange = NSRange(location: 4, length: 0)
        XCTAssertEqual(view.selectedRange.location, 6)
        view.selectedRange = NSRange(location: 5, length: 0)
        XCTAssertEqual(view.selectedRange.location, 3, "left from the start of the quoted text is the line before")
    }

    func testABoxWithCodeAndQuotesDraws() {
        let view = box("Why `a`?\n> quoted\n```js\nrun()\n```\n```\n")
        let image = UIGraphicsImageRenderer(bounds: view.bounds).image { view.layer.render(in: $0.cgContext) }
        XCTAssertEqual(image.size, view.bounds.size)
    }
}
