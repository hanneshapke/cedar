package dev.cedar.core

import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertNotNull
import kotlin.test.assertNull
import kotlin.test.assertTrue

// Ported from iOS/CedarTests/SSEParserTests.swift, MarkdownBlockTests.swift, ConnectionCodeTests.swift
// and AttachmentsTests.swift.

class SseTest {
    private fun messages(raw: String): List<SSEMessage> {
        val splitter = SSELineSplitter()
        val parser = SSEParser()
        val out = mutableListOf<SSEMessage>()
        for (byte in raw.toByteArray()) {
            val line = splitter.feed(byte) ?: continue
            parser.feed(line)?.let(out::add)
        }
        return out
    }

    @Test
    fun parsesEventsSeparatedByBlankLines() {
        val raw = "id: 1\nevent: run.started\ndata: {\"seq\":1}\n\n: keep-alive\n\nid: 2\nevent: usage\ndata: {\"seq\":2}\n\n"
        assertEquals(
            listOf(SSEMessage("run.started", "{\"seq\":1}", "1"), SSEMessage("usage", "{\"seq\":2}", "2")),
            messages(raw),
        )
    }

    @Test
    fun handlesCRLFAndMultilineData() {
        assertEquals(
            listOf(SSEMessage("message", "a\nb", null), SSEMessage("message", "c", null)),
            messages("data: a\r\ndata: b\r\n\r\ndata:c\r\r"),
        )
    }

    @Test
    fun incompleteMessageIsNotDispatched() {
        assertEquals(emptyList(), messages("data: partial\n"))
    }

    @Test
    fun keepsMultibyteCharacters() {
        assertEquals(listOf(SSEMessage("message", "Café → ok", null)), messages("data: Café → ok\n\n"))
    }

    @Test
    fun decodesRunEvent() {
        val json = """{"seq":3,"type":"tool.call","data":{"id":"t1","name":"bash","input":{"command":"ls"}},"created_at":"2026-10-12T03:36:00.123456789Z"}"""
        val event = CedarJson.decodeFromString(RunEvent.serializer(), json)
        assertEquals(3, event.seq)
        assertEquals("tool.call", event.type)
        assertEquals("ls", event.data["input"]["command"].str)
    }
}

class MarkdownTest {
    @Test
    fun parsesCommonBlocks() {
        val source = """
            # Title

            Some **bold** text
            on two lines.

            ```python
            print("hi")

            x = 1
            ```

            - one
            - two
              continued
            3. three

            > quoted

            | a | b |
            |---|:-:|
            | 1 | 2 |
            | 3 |

            ---
        """.trimIndent()
        assertEquals(
            listOf(
                MarkdownBlock.Heading(1, "Title"),
                MarkdownBlock.Paragraph("Some **bold** text\non two lines."),
                MarkdownBlock.Code("python", "print(\"hi\")\n\nx = 1"),
                MarkdownBlock.ListBlock(false, 0, listOf("one", "two\ncontinued")),
                MarkdownBlock.ListBlock(true, 3, listOf("three")),
                MarkdownBlock.Quote("quoted"),
                MarkdownBlock.Table(listOf("a", "b"), listOf(listOf("1", "2"), listOf("3", ""))),
                MarkdownBlock.Rule,
            ),
            MarkdownBlock.parse(source),
        )
    }

    @Test
    fun unclosedFenceRunsToEnd() {
        assertEquals(listOf(MarkdownBlock.Code("", "let x = 1")), MarkdownBlock.parse("```\nlet x = 1"))
    }

    @Test
    fun boldIsNotAListOrRule() {
        assertEquals(listOf(MarkdownBlock.Paragraph("**note** this")), MarkdownBlock.parse("**note** this"))
    }
}

class ConnectionCodeTest {
    @Test
    fun readsThePairingLink() {
        // As pairing/src/connect.rs writes it: form-encoded, so ':' and '/' are escaped.
        val code = ConnectionCode.parse("cedar://connect?server=https%3A%2F%2Fmy-mac.tail1234.ts.net&token=ab%26c%3Dd")
        assertEquals(ConnectionCode("https://my-mac.tail1234.ts.net", "ab&c=d"), code)
        assertEquals("https://m.t.ts.net:8443", ConnectionCode.parse("cedar://connect?server=https://m.t.ts.net:8443")?.serverURL)
        assertEquals("", ConnectionCode.parse("cedar://connect?server=https://m.t.ts.net")?.accessToken)
        assertEquals("a+b", ConnectionCode.parse("cedar://connect?server=https://m.t.ts.net&token=a%2Bb")?.accessToken)
    }

    @Test
    fun turnsDownOtherCodes() {
        assertNull(ConnectionCode.parse("https://example.com"))
        assertNull(ConnectionCode.parse("cedar://other?server=https://m.t.ts.net"))
        assertNull(ConnectionCode.parse("cedar://connect?token=abc"))
        // The app connects over HTTPS only.
        assertNull(ConnectionCode.parse("cedar://connect?server=http://127.0.0.1:13000&token=abc"))
        assertNull(ConnectionCode.parse("not a url at all %%"))
    }
}

class AttachmentsTest {
    private fun file(name: String, type: String, size: Int) = OutgoingAttachment(name, type, ByteArray(size))

    // The three Office types, written out here and not read from the code under test.
    private val docx = "application/vnd.openxmlformats-officedocument.wordprocessingml.document"
    private val xlsx = "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet"
    private val pptx = "application/vnd.openxmlformats-officedocument.presentationml.presentation"

    // The first bytes of any ZIP archive, which every .docx, .xlsx and .pptx is.
    private val zip = byteArrayOf(0x50, 0x4b, 0x03, 0x04)

    @Test
    fun officeDocumentsGoWithAModelThatCannotReadImages() {
        for ((name, type) in listOf("contract.docx" to docx, "budget.xlsx" to xlsx, "deck.pptx" to pptx)) {
            val document = OutgoingAttachment(name, type, zip)
            assertTrue(!document.isImage, "$name is not an image")
            assertNull(OutgoingAttachment.check(document, emptyList(), imagesAllowed = false), name)
        }
    }

    @Test
    fun anOfficeDocumentWithAPasswordIsRefusedBeforeItIsSent() {
        // How a document with a password starts, and a .doc renamed to .docx: neither is a ZIP archive.
        val locked = byteArrayOf(0xd0.toByte(), 0xcf.toByte(), 0x11, 0xe0.toByte())
        for ((name, type) in listOf("contract.docx" to docx, "budget.xlsx" to xlsx, "deck.pptx" to pptx)) {
            val document = OutgoingAttachment(name, type, locked)
            assertEquals(OutgoingAttachment.Problem.Unreadable(name), OutgoingAttachment.check(document, emptyList(), imagesAllowed = true), name)
            assertEquals(
                "Cedar can't read $name: remove its password if it has one, or save it again as DOCX, XLSX or PPTX",
                OutgoingAttachment.problem(document, emptyList(), imagesAllowed = true),
            )
        }
        // Only an Office document has to be one.
        assertNull(OutgoingAttachment.check(OutgoingAttachment("letter.pdf", "application/pdf", locked), emptyList(), imagesAllowed = true))
    }

    @Test
    fun thePickerOffersDocumentsWithAnyModelAndFilesWithoutATypeOfTheirOwn() {
        for (imagesAllowed in listOf(false, true)) {
            val offered = OutgoingAttachment.pickerTypes(imagesAllowed)
            assertTrue(offered.containsAll(listOf("application/pdf", docx, xlsx, pptx)), "$offered")
            // A downloaded .docx can have only this type; its extension then says what it is.
            assertTrue("application/octet-stream" in offered, "$offered")
            assertEquals(imagesAllowed, offered.any { it.startsWith("image/") }, "$offered")
        }
    }

    @Test
    fun takesWordExcelAndPowerPointFilesAndNoOtherOfficeFormat() {
        for (type in listOf(docx, xlsx, pptx)) assertTrue(OutgoingAttachment.accepts(type), type)
        // The old formats, macros, templates and OpenDocument are turned down in the app, which then names the formats it takes.
        for (type in listOf(
            "application/msword",
            "application/vnd.ms-excel",
            "application/vnd.ms-powerpoint",
            "application/vnd.ms-word.document.macroEnabled.12",
            "application/vnd.openxmlformats-officedocument.wordprocessingml.template",
            "application/vnd.oasis.opendocument.text",
        )) assertTrue(!OutgoingAttachment.accepts(type), type)
    }

    @Test
    fun aChipNamesTheKindOfADocumentAndOnlyAnImageTypeIsAnImage() {
        // As the server reports a sent file back: the bubble draws its chip from this.
        fun sent(type: String) = AttachmentInfo("file", type, 5)
        assertTrue(sent("image/png").isImage)
        assertNull(sent("image/png").kind)
        for ((type, kind) in listOf("application/pdf" to "PDF", docx to "DOCX", xlsx to "XLSX", pptx to "PPTX")) {
            assertTrue(!sent(type).isImage, type)
            assertEquals(kind, sent(type).kind, type)
        }
        // A file the web chat sent, which this app has no name for, is no image either.
        assertTrue(!sent("text/csv").isImage)
        assertNull(sent("text/csv").kind)
        // The file about to be sent says the same.
        assertEquals("DOCX", file("contract.docx", docx, 1).kind)
        assertNull(file("scan.png", "image/png", 1).kind)
    }

    @Test
    fun aFileWhoseAppGivesNoTypeOrOnlyTheGenericOneIsKnownByItsExtension() {
        // Stands in for Android's own table of extensions.
        val platform = mapOf("heic" to "image/heic", "jpg" to "image/jpeg", "txt" to "text/plain", "docx" to "application/zip")::get
        // What the app that holds the file says, the file's name, and the type it goes as.
        val cases = listOf<Triple<String?, String?, String?>>(
            Triple("application/octet-stream", "Contract.DOCX", docx),
            Triple("application/octet-stream", "budget.xlsx", xlsx),
            Triple("application/octet-stream", "deck.final.pptx", pptx),
            Triple("application/octet-stream", "letter.pdf", "application/pdf"),
            Triple("Application/Octet-Stream", "contract.docx", docx),
            Triple(null, "budget.xlsx", xlsx),
            Triple("", "letter.pdf", "application/pdf"),
            // What isn't a document is known by the platform's table, a photo among them.
            Triple("application/octet-stream", "IMG_1.HEIC", "image/heic"),
            Triple("application/octet-stream", "photo.jpg", "image/jpeg"),
            Triple(null, "IMG_1.heic", "image/heic"),
            Triple(null, "notes.txt", "text/plain"),
            // A type the app does give stands, whatever the name says.
            Triple("application/pdf", "contract.docx", "application/pdf"),
            Triple("application/msword", "contract.docx", "application/msword"),
            Triple("IMAGE/PNG", "photo.pdf", "image/png"),
            // Nothing to go by: the generic type stays, to be turned down; with no type at all there is none.
            Triple("application/octet-stream", "archive.bin", "application/octet-stream"),
            Triple("application/octet-stream", "README", "application/octet-stream"),
            Triple("application/octet-stream", null, "application/octet-stream"),
            Triple(null, "archive.bin", null),
            Triple(null, null, null),
        )
        for ((declared, name, expected) in cases) {
            assertEquals(expected, OutgoingAttachment.mediaTypeOf(declared, name, platform), "$declared, $name")
        }
        // What comes out is taken or turned down like any other type.
        assertTrue(OutgoingAttachment.accepts(OutgoingAttachment.mediaTypeOf("application/octet-stream", "contract.docx", platform)))
        assertTrue(!OutgoingAttachment.accepts(OutgoingAttachment.mediaTypeOf("application/octet-stream", "archive.bin", platform)))
    }

    @Test
    fun onlyADocumentOrAnImageIsRead() {
        // An image in a type the server doesn't take is re-encoded, so it is read too.
        for (type in listOf("application/pdf", docx, xlsx, pptx, "image/png", "image/heic")) assertTrue(OutgoingAttachment.canBeSent(type), type)
        for (type in listOf("application/octet-stream", "application/zip", "video/mp4", "application/msword", null)) {
            assertTrue(!OutgoingAttachment.canBeSent(type), "$type")
        }
    }

    @Test
    fun officeDocumentsGoToTheServerAsTheyAre() {
        for ((name, type) in listOf("contract.docx" to docx, "budget.xlsx" to xlsx, "deck.pptx" to pptx)) {
            assertEquals(ChatClient.SendMessage.Upload(name, type, "UEsDBA=="), OutgoingAttachment(name, type, zip).upload, name)
        }
    }

    @Test
    fun typesTheServerTakes() {
        assertTrue(OutgoingAttachment.accepts("application/pdf"))
        assertTrue(OutgoingAttachment.accepts("image/JPEG"))
        assertTrue(!OutgoingAttachment.accepts("image/heic"))
        assertTrue(!OutgoingAttachment.accepts(null))
        assertEquals("IMG_1.jpg", OutgoingAttachment.jpegName("IMG_1.heic"))
        assertEquals("photo.jpg", OutgoingAttachment.jpegName(".heic"))
        assertEquals("scan.jpg", OutgoingAttachment.jpegName("scan"))
        assertTrue(!file("a.pdf", "application/pdf", 1).isImage)
    }

    @Test
    fun limits() {
        val pdf = file("a.pdf", "application/pdf", 10)
        val image = file("a.png", "image/png", 10)
        assertNull(OutgoingAttachment.problem(pdf, emptyList(), imagesAllowed = false))
        assertEquals("a.png: this model takes PDFs and Office documents but not images", OutgoingAttachment.problem(image, emptyList(), imagesAllowed = false))
        assertNull(OutgoingAttachment.problem(image, emptyList(), imagesAllowed = true))

        assertNotNull(OutgoingAttachment.problem(file("e.pdf", "application/pdf", 0), emptyList(), imagesAllowed = true))

        val full = List(OutgoingAttachment.MAX_FILES) { file("p$it.pdf", "application/pdf", 10) }
        assertEquals("At most 10 files per message", OutgoingAttachment.problem(pdf, full, imagesAllowed = true))
        assertEquals(OutgoingAttachment.Problem.TooMany(10), OutgoingAttachment.check(pdf, full, imagesAllowed = true))
        assertEquals(OutgoingAttachment.Problem.ImagesNotAccepted("a.png"), OutgoingAttachment.check(image, emptyList(), imagesAllowed = false))

        val big = file("b.pdf", "application/pdf", OutgoingAttachment.MAX_BYTES)
        assertNull(OutgoingAttachment.problem(big, emptyList(), imagesAllowed = true))
        assertNotNull(OutgoingAttachment.problem(big, listOf(big), imagesAllowed = true))
        assertNotNull(OutgoingAttachment.problem(file("c.pdf", "application/pdf", OutgoingAttachment.MAX_BYTES + 1), emptyList(), true))
    }

    @Test
    fun encodesAttachmentsTheWayTheServerReadsThem() {
        val message = ChatClient.SendMessage("look", attachments = listOf(ChatClient.SendMessage.Upload("a.pdf", "application/pdf", "JVBERg==")))
        val json = CedarJson.encodeToJsonElement(ChatClient.SendMessage.serializer(), message)
        assertNull(json["model"])
        assertEquals(j("""[{"name":"a.pdf","media_type":"application/pdf","data":"JVBERg=="}]"""), json["attachments"])
        val plain = CedarJson.encodeToJsonElement(ChatClient.SendMessage.serializer(), ChatClient.SendMessage("hi"))
        assertNull(plain["attachments"])
        // No plan mode means the server's Settings decide, so none is sent.
        assertNull(plain["plan"])
        val planned = CedarJson.encodeToJsonElement(ChatClient.SendMessage.serializer(), ChatClient.SendMessage("hi", plan = "tool"))
        assertEquals(j("\"tool\""), planned["plan"])
        assertEquals(listOf("", "tool", "auto", "on", "off"), PLAN_MODES.map { it.first })
        // Nor which plans wait for the go-ahead: an older server refuses a field it doesn't know.
        assertNull(plain["plan_confirm"])
        val waited = CedarJson.encodeToJsonElement(ChatClient.SendMessage.serializer(), ChatClient.SendMessage("hi", planConfirm = "always"))
        assertEquals(j("\"always\""), waited["plan_confirm"])
        assertEquals(listOf("", "auto", "always"), PLAN_CONFIRM_MODES.map { it.first })
    }
}
