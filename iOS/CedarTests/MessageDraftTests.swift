import XCTest
@testable import Cedar

final class MessageDraftTests: XCTestCase {
    func testAMessageThatWasNotSentComesBackBeforeWhatWasTypedMeanwhile() {
        XCTAssertEqual(MessageDraft.putBack("What is 2+2?", before: "And 3+3?"), "What is 2+2?\nAnd 3+3?")
        XCTAssertEqual(MessageDraft.putBack("What is 2+2?", before: ""), "What is 2+2?")
        XCTAssertEqual(MessageDraft.putBack("What is 2+2?", before: " \n"), "What is 2+2?")
    }
}
