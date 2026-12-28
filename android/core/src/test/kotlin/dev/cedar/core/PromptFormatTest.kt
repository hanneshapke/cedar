package dev.cedar.core

import dev.cedar.core.PromptFormat.Kind
import dev.cedar.core.PromptFormat.Part
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertNull
import kotlin.test.assertTrue

class PromptFormatTest {
    /** The text as a message box shows it. */
    private fun shown(text: String): String =
        PromptFormat.marks(text).hidden.asReversed().fold(text) { rest, span -> rest.removeRange(span.start, span.end) }

    @Test
    fun theCharactersThatMakeCodeAndQuotesAreHiddenOnceTheyTakeEffect() {
        assertEquals("Fix this now", shown("Fix `this` now"))
        assertEquals("a ` b", shown("a ` b"))
        assertEquals("a`b", shown("``a`b``"))
        assertEquals("`a\nb`", shown("`a\nb`"))
        assertEquals("quoted code\n\ndeeper", shown("> quoted `code`\n>\n>> deeper"))
        assertEquals("```js", shown("```js"))
        assertEquals("js\na `b`\n", shown("```js\na `b`\n"))
        assertEquals("\ncode\n\nafter", shown("```\ncode\n```\nafter"))
        assertEquals("\n```\n", shown("````\n```\n````"))
    }

    @Test
    fun aComparisonIsNoQuote() {
        for (text in listOf(">50% of runs", ">= 3", "2 > 1", "a -> b")) assertTrue(PromptFormat.marks(text).isEmpty, text)
    }

    private fun type(old: String, text: String): Pair<String, Int>? = PromptFormat.edited(old, old.length, old + text, old.length + text.length)
    private fun backspace(old: String, caret: Int = old.length): Pair<String, Int>? = PromptFormat.edited(old, caret, old.removeRange(caret - 1, caret), caret - 1)

    @Test
    fun aNewLineGoesOnWithAQuoteAndAnEmptyOneEndsIt() {
        assertEquals("> one\n> " to 8, type("> one", "\n"))
        assertEquals("> one\n" to 6, type("> one\n> ", "\n"))
        assertEquals("> on\n> e" to 7, PromptFormat.edited("> one", 4, "> on\ne", 5))
        assertNull(type("one", "\n"))
        assertNull(type("> one\n", "\n"))
        assertNull(type("```\n> one", "\n"))
        assertNull(type("> one", "x"))
    }

    @Test
    fun backspaceAtTheStartOfALineTakesItOutOfTheQuote() {
        assertEquals("one" to 0, backspace("> one", 2))
        assertEquals("> one\ntwo" to 6, backspace("> one\n> two", 8))
        assertNull(backspace("> one"))
        assertNull(backspace("one", 1))
    }

    @Test
    fun aSentMessageIsCutIntoItsParts() {
        assertEquals(
            listOf(
                Part(Kind.TEXT, "Why is `a` false?"),
                Part(Kind.QUOTE, "it was\nbefore"),
                Part(Kind.CODE, "if (a) {\n  run();\n}", "js"),
                Part(Kind.TEXT, ">50% of *runs* fail"),
            ),
            PromptFormat.parts("Why is `a` false?\r\n\n> it was\n> before\n\n```js\nif (a) {\n  run();\n}\n```\n\n>50% of *runs* fail\n"),
        )
        assertEquals(listOf(Part(Kind.CODE, "")), PromptFormat.parts("```"))
        assertEquals(listOf(Part(Kind.CODE, "")), PromptFormat.parts("```\n```"))
        assertEquals(emptyList(), PromptFormat.parts(""))
    }
}
