package dev.cedar.core

import kotlin.test.Test
import kotlin.test.assertEquals

class MessageDraftTest {
    @Test
    fun aMessageThatWasNotSentComesBackBeforeWhatWasTypedMeanwhile() {
        assertEquals("What is 2+2?\nAnd 3+3?", MessageDraft.putBack("What is 2+2?", "And 3+3?"))
        assertEquals("What is 2+2?", MessageDraft.putBack("What is 2+2?", ""))
        assertEquals("What is 2+2?", MessageDraft.putBack("What is 2+2?", " \n"))
    }
}
