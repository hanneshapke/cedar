package dev.cedar.core

import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertNull

class SkillsTest {
    private val catalog = SkillCatalog(listOf(
        SkillCatalog.Skill("csv-report", "Profile a CSV file."),
        SkillCatalog.Skill("contract-review", "Review a contract."),
        SkillCatalog.Skill("old-thing", "Switched off.", enabled = false),
    ))

    @Test
    fun theCatalogDecodesAsTheServerSendsIt() {
        val decoded = CedarJson.decodeFromString(SkillCatalog.serializer(), """{"enabled":true,"limits":{"named_per_run":3},
            "skills":[{"name":"csv-report","description":"d","version":"1.0","files":[{"path":"a.py","bytes":3}],"enabled":false},{"name":"b"}]}""")
        assertEquals(listOf("csv-report", "b"), decoded.skills.map { it.name })
        assertEquals(listOf(false, true), decoded.skills.map { it.enabled })
        assertEquals(3, decoded.maxPerMessage)
        assertEquals(5, SkillCatalog.EMPTY.maxPerMessage)
    }

    @Test
    fun commandsOfInstalledSkillsAreRecognisedAnywhere() {
        val text = "/csv-report /old-thing /csv-report /nope profile it"
        assertEquals(
            listOf(SlashCommands.Command(0, 11, "csv-report"), SlashCommands.Command(12, 22, "old-thing"), SlashCommands.Command(23, 34, "csv-report")),
            SlashCommands.commands(text, catalog),
        )
        assertEquals(listOf("csv-report", "old-thing"), SlashCommands.invoked(text, catalog))
        // Anywhere in the text, also after an unknown one, and before punctuation.
        assertEquals(listOf("csv-report"), SlashCommands.invoked("please /csv-report", catalog))
        assertEquals(listOf("csv-report"), SlashCommands.invoked("/nope then /csv-report", catalog))
        assertEquals(
            listOf(SlashCommands.Command(30, 46, "contract-review")),
            SlashCommands.commands("Write a synopsis of Bach, use /contract-review.", catalog),
        )
        assertEquals(listOf("csv-report"), SlashCommands.invoked("first line\n/csv-report, then more", catalog))
        // Only whole names, starting a word.
        assertEquals(emptyList(), SlashCommands.invoked("/csv-reports", catalog))
        assertEquals(emptyList(), SlashCommands.invoked("a/csv-report", catalog))
        assertEquals(emptyList(), SlashCommands.invoked("/csv-report/x", catalog))
        assertEquals(listOf("csv-report"), SlashCommands.invoked("  /csv-report", catalog))
        assertEquals(listOf("csv-report"), SlashCommands.invoked("/csv-report\nline two", catalog))
        // No more than the server allows.
        val small = catalog.copy(limits = SkillCatalog.Limits(1))
        assertEquals(listOf("csv-report"), SlashCommands.invoked("/csv-report /contract-review", small))
        assertEquals(
            listOf(SlashCommands.Command(4, 15, "csv-report"), SlashCommands.Command(37, 48, "csv-report")),
            SlashCommands.commands("use /csv-report and /contract-review /csv-report", small),
        )
    }

    @Test
    fun onlySkillCommandsAskNothing() {
        assertEquals(true, SlashCommands.onlyCommands("/csv-report ", catalog))
        assertEquals(true, SlashCommands.onlyCommands(" /csv-report /contract-review.", catalog))
        assertEquals(false, SlashCommands.onlyCommands("/csv-report profile it", catalog))
        assertEquals(false, SlashCommands.onlyCommands("profile it, /csv-report", catalog))
        assertEquals(false, SlashCommands.onlyCommands("/nope", catalog), "no skill named: plain text")
        assertEquals(false, SlashCommands.onlyCommands("", catalog))
    }

    @Test
    fun aSlashStartingAWordListsTheSkillsThatAreOn() {
        assertEquals(SlashCommands.Query(0, 3, "cs"), SlashCommands.query("/cs"))
        assertEquals(SlashCommands.Query(0, 1, ""), SlashCommands.query("/"))
        // After other commands too, and with the caret inside a name.
        assertEquals(SlashCommands.Query(12, 16, "co"), SlashCommands.query("/csv-report /con", 15))
        assertEquals(SlashCommands.Query(0, 11, "csv"), SlashCommands.query("/csv-report x", 4))
        assertEquals(SlashCommands.Query(6, 9, "cs"), SlashCommands.query("hello /cs"))
        assertNull(SlashCommands.query("a/cs"))
        assertNull(SlashCommands.query("/csv-report x", 13))
        assertEquals(listOf("csv-report", "contract-review"), SlashCommands.suggestions(catalog, "").map { it.name })
        assertEquals(listOf("contract-review"), SlashCommands.suggestions(catalog, "co").map { it.name })
        assertEquals(emptyList(), SlashCommands.suggestions(catalog, "old"), "a skill that is off isn't suggested")
    }

    @Test
    fun pickingASuggestionCompletesTheName() {
        val query = SlashCommands.query("/cs")!!
        assertEquals("/csv-report " to 12, SlashCommands.complete("/cs", query, "csv-report"))
        val inside = SlashCommands.query("/csv rest", 3)!!
        assertEquals("/csv-report rest" to 12, SlashCommands.complete("/csv rest", inside, "csv-report"))
    }
}
