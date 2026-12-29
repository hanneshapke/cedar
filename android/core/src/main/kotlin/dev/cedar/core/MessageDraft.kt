package dev.cedar.core

/** The text of the message box. */
object MessageDraft {
    /** The draft after a message that wasn't sent: its [text] again, then what was [typed] while it was on its way. */
    fun putBack(text: String, typed: String): String = if (typed.isBlank()) text else "$text\n$typed"
}
