import UIKit
import UniformTypeIdentifiers
import XCTest
@testable import Cedar

final class AttachmentsTests: XCTestCase {
    /// How a ZIP archive starts, which every Office file is.
    private static let archive = Data([0x50, 0x4B, 0x03, 0x04])

    func testKeepsTypesTheServerTakesAndReencodesOthers() throws {
        let pdf = try XCTUnwrap(OutgoingAttachment.make(name: "a.pdf", type: .pdf, data: Data("%PDF".utf8)))
        XCTAssertEqual(pdf.mediaType, "application/pdf")
        XCTAssertFalse(pdf.isImage)

        let png = UIGraphicsImageRenderer(size: CGSize(width: 4, height: 4)).pngData { ctx in
            UIColor.red.setFill()
            ctx.fill(CGRect(x: 0, y: 0, width: 4, height: 4))
        }
        let kept = try XCTUnwrap(OutgoingAttachment.make(name: "dot.png", type: .png, data: png))
        XCTAssertEqual(kept.mediaType, "image/png")
        XCTAssertEqual(kept.data, png)

        // A type the server doesn't take, but an image all the same: sent as JPEG.
        let converted = try XCTUnwrap(OutgoingAttachment.make(name: "dot.tiff", type: .tiff, data: png))
        XCTAssertEqual(converted.mediaType, "image/jpeg")
        XCTAssertEqual(converted.name, "dot.jpg")

        XCTAssertNil(OutgoingAttachment.make(name: "notes.txt", type: .plainText, data: Data("hi".utf8)))
        XCTAssertNil(OutgoingAttachment.make(name: "x", type: nil, data: Data("hi".utf8)))
    }

    func testKeepsWordExcelAndPowerPointFilesAsTheyAre() throws {
        // What the server announces for them, by their extension in Files.
        let formats = [
            ("report.docx", "docx", "application/vnd.openxmlformats-officedocument.wordprocessingml.document"),
            ("budget.xlsx", "xlsx", "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet"),
            ("deck.pptx", "pptx", "application/vnd.openxmlformats-officedocument.presentationml.presentation"),
        ]
        for (name, ext, mediaType) in formats {
            let file = try XCTUnwrap(OutgoingAttachment.make(name: name, type: UTType(filenameExtension: ext), data: Self.archive), name)
            XCTAssertEqual(file.mediaType, mediaType, name)
            XCTAssertEqual(file.name, name)
            XCTAssertEqual(file.data, Self.archive, "\(name) goes as it is, not re-encoded")
        }
    }

    func testCameraPhotoIsScaledDownAsJPEG() throws {
        let format = UIGraphicsImageRendererFormat.default()
        format.scale = 1
        let side = OutgoingAttachment.maxConvertedSide * 2
        let photo = UIGraphicsImageRenderer(size: CGSize(width: side, height: side / 2), format: format).image { ctx in
            UIColor.blue.setFill()
            ctx.fill(CGRect(x: 0, y: 0, width: side, height: side / 2))
        }
        let data = try XCTUnwrap(OutgoingAttachment.jpeg(photo))
        let file = try XCTUnwrap(OutgoingAttachment.make(name: "photo.jpg", type: .jpeg, data: data))
        XCTAssertEqual(file.mediaType, "image/jpeg")
        let size = try XCTUnwrap(UIImage(data: data)).size
        XCTAssertEqual(max(size.width, size.height), OutgoingAttachment.maxConvertedSide)
    }

    func testLimits() {
        let pdf = OutgoingAttachment(name: "a.pdf", mediaType: "application/pdf", data: Data(count: 10))
        let image = OutgoingAttachment(name: "a.png", mediaType: "image/png", data: Data(count: 10))
        XCTAssertNil(OutgoingAttachment.problem(adding: pdf, to: [], imagesAllowed: false))
        XCTAssertNotNil(OutgoingAttachment.problem(adding: image, to: [], imagesAllowed: false))
        XCTAssertNil(OutgoingAttachment.problem(adding: image, to: [], imagesAllowed: true))

        let empty = OutgoingAttachment(name: "e.pdf", mediaType: "application/pdf", data: Data())
        XCTAssertNotNil(OutgoingAttachment.problem(adding: empty, to: [], imagesAllowed: true))

        let full = Array(repeating: pdf, count: OutgoingAttachment.maxFiles)
        XCTAssertNotNil(OutgoingAttachment.problem(adding: pdf, to: full, imagesAllowed: true))

        let big = OutgoingAttachment(name: "b.pdf", mediaType: "application/pdf", data: Data(count: OutgoingAttachment.maxBytes))
        XCTAssertNil(OutgoingAttachment.problem(adding: big, to: [], imagesAllowed: true))
        XCTAssertNotNil(OutgoingAttachment.problem(adding: big, to: [big], imagesAllowed: true))
    }

    func testWordExcelAndPowerPointFilesGoWithAModelThatReadsNoImages() {
        let formats = [
            "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
            "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
            "application/vnd.openxmlformats-officedocument.presentationml.presentation",
        ]
        for mediaType in formats {
            let file = OutgoingAttachment(name: "file", mediaType: mediaType, data: Self.archive)
            XCTAssertFalse(file.isImage, mediaType)
            XCTAssertNil(OutgoingAttachment.problem(adding: file, to: [], imagesAllowed: false), mediaType)
        }
    }

    func testAnOfficeFileWithAPasswordIsRefusedBeforeItIsSent() throws {
        // How a document with a password starts, and a .doc renamed to .docx: neither is a ZIP archive.
        let locked = Data([0xD0, 0xCF, 0x11, 0xE0])
        for (name, mediaType) in [
            ("contract.docx", "application/vnd.openxmlformats-officedocument.wordprocessingml.document"),
            ("budget.xlsx", "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet"),
            ("deck.pptx", "application/vnd.openxmlformats-officedocument.presentationml.presentation"),
        ] {
            let file = OutgoingAttachment(name: name, mediaType: mediaType, data: locked)
            let message = try XCTUnwrap(OutgoingAttachment.problem(adding: file, to: [], imagesAllowed: true), name)
            // Whatever the app's language, it names the file and the formats to save it as.
            for word in [name, "DOCX", "XLSX", "PPTX"] {
                XCTAssertTrue(message.contains(word), "\"\(message)\" doesn't name \(word)")
            }
        }
        // Only an Office file has to be one.
        let pdf = OutgoingAttachment(name: "letter.pdf", mediaType: "application/pdf", data: locked)
        XCTAssertNil(OutgoingAttachment.problem(adding: pdf, to: [], imagesAllowed: true))
    }

    @MainActor
    func testAFileInAnotherFormatIsRefusedWithTheFormatsTheAppTakes() async throws {
        // The old Office formats, a file with macros, a template and an OpenDocument text.
        for name in ["old.doc", "old.xls", "old.ppt", "macros.docm", "letter.dotx", "letter.odt"] {
            let type = UTType(filenameExtension: (name as NSString).pathExtension)
            let (files, problem) = await OutgoingAttachment.add([{ (name, type, Data("x".utf8)) }], to: [], imagesAllowed: true)
            XCTAssertTrue(files.isEmpty, name)
            // Whatever the app's language, the formats keep their names.
            let message = try XCTUnwrap(problem, name)
            XCTAssertTrue(message.contains(name), message)
            for format in ["PNG", "JPEG", "GIF", "WebP", "PDF", "DOCX", "XLSX", "PPTX"] {
                XCTAssertTrue(message.contains(format), "\(name): \"\(message)\" doesn't name \(format)")
            }
        }
    }

    func testTheTextsForAttachingDocumentsAreInGermanFrenchAndSpanish() {
        // French puts a no-break space before the colon.
        let texts: [String: (de: String, es: String, fr: String)] = [
            "Choose Documents": ("Dokumente auswählen", "Elegir documentos", "Choisir des documents"),
            "Attach documents": ("Dokumente anhängen", "Adjuntar documentos", "Joindre des documents"),
            "Attach images or documents": ("Bilder oder Dokumente anhängen", "Adjuntar imágenes o documentos",
                                           "Joindre des images ou des documents"),
            "Add Documents": ("Dokumente hinzufügen", "Añadir documentos", "Ajouter des documents"),
            "%@: this model takes PDFs and Office documents but not images":
                ("%@: Dieses Modell nimmt PDFs und Office-Dokumente an, aber keine Bilder",
                 "%@: este modelo acepta PDF y documentos de Office, pero no imágenes",
                 "%@\u{00A0}: ce modèle accepte les PDF et les documents Office, mais pas les images"),
            "%@: only PNG, JPEG, GIF, WebP, PDF, DOCX, XLSX and PPTX files can be attached":
                ("%@: Nur PNG-, JPEG-, GIF-, WebP-, PDF-, DOCX-, XLSX- und PPTX-Dateien können angehängt werden",
                 "%@: solo se pueden adjuntar archivos PNG, JPEG, GIF, WebP, PDF, DOCX, XLSX y PPTX",
                 "%@\u{00A0}: seuls les fichiers PNG, JPEG, GIF, WebP, PDF, DOCX, XLSX et PPTX peuvent être joints"),
            "Cedar can't read %@: remove its password if it has one, or save it again as DOCX, XLSX or PPTX":
                ("Cedar kann %@ nicht lesen: Entferne das Passwort, falls es eines hat, oder speichere es neu als DOCX, XLSX oder PPTX",
                 "Cedar no puede leer %@: quítale la contraseña si la tiene, o guárdalo de nuevo como DOCX, XLSX o PPTX",
                 "Cedar ne peut pas lire %@\u{00A0}: retirez son mot de passe s'il en a un, ou enregistrez-le à nouveau au format DOCX, XLSX ou PPTX"),
        ]
        for (key, text) in texts {
            XCTAssertEqual(L10n.string(key, in: "de-DE"), text.de, key)
            XCTAssertEqual(L10n.string(key, in: "es-MX"), text.es, key)
            XCTAssertEqual(L10n.string(key, in: "fr-FR"), text.fr, key)
        }
    }

    func testAChipSaysWhatKindOfFileItIs() {
        // From the media type the server reports back for a message already sent, whoever sent it.
        let kinds: [(mediaType: String, kind: AttachmentKind, format: String?)] = [
            ("application/pdf", .pdf, "PDF"),
            ("application/vnd.openxmlformats-officedocument.wordprocessingml.document", .word, "DOCX"),
            ("application/vnd.openxmlformats-officedocument.spreadsheetml.sheet", .excel, "XLSX"),
            ("application/vnd.openxmlformats-officedocument.presentationml.presentation", .powerPoint, "PPTX"),
            ("image/png", .image, nil), ("image/jpeg", .image, nil), ("image/gif", .image, nil), ("image/webp", .image, nil),
            // What the web can send and this app can't: not images either.
            ("text/csv", .other, nil), ("application/json", .other, nil), ("audio/mpeg", .other, nil),
        ]
        for (mediaType, kind, format) in kinds {
            let file = AttachmentInfo(name: "file", mediaType: mediaType, size: 10)
            XCTAssertEqual(file.kind, kind, mediaType)
            XCTAssertEqual(file.kind.formatName, format, mediaType)
        }
    }

    func testTheChipOfAFileToSendGivesItsFormatAndItsSize() {
        let word = OutgoingAttachment(name: "report.docx", mediaType: "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
                                      data: Data(count: 2048))
        XCTAssertEqual(word.detail, "DOCX, " + OutgoingAttachment.format(2048))
        let photo = OutgoingAttachment(name: "a.png", mediaType: "image/png", data: Data(count: 2048))
        XCTAssertEqual(photo.detail, OutgoingAttachment.format(2048))
    }

    func testEncodesAttachmentsTheWayTheServerReadsThem() throws {
        let message = ChatClient.SendMessage(content: "look", model: nil, reasoning: nil,
                                             attachments: [.init(name: "a.pdf", mediaType: "application/pdf", data: "JVBERg==")])
        let json = try XCTUnwrap(JSONSerialization.jsonObject(with: JSONEncoder().encode(message)) as? [String: Any])
        XCTAssertNil(json["model"])
        let files = try XCTUnwrap(json["attachments"] as? [[String: String]])
        XCTAssertEqual(files, [["name": "a.pdf", "media_type": "application/pdf", "data": "JVBERg=="]])

        let plain = try JSONSerialization.jsonObject(with: JSONEncoder().encode(ChatClient.SendMessage(content: "hi"))) as? [String: Any]
        XCTAssertNil(plain?["attachments"])
        // No plan mode means the server's Settings decide, so none is sent.
        XCTAssertNil(plain?["plan"])
        let planned = try JSONSerialization.jsonObject(with: JSONEncoder().encode(ChatClient.SendMessage(content: "hi", plan: "tool"))) as? [String: Any]
        XCTAssertEqual(planned?["plan"] as? String, "tool")
        XCTAssertEqual(ServerSettings.planModes.map(\.id), ["", "tool", "auto", "on", "off"])
        // Nor which plans wait for the go-ahead: an older server refuses a field it doesn't know.
        XCTAssertNil(plain?["plan_confirm"])
        let waited = try JSONSerialization.jsonObject(with: JSONEncoder().encode(ChatClient.SendMessage(content: "hi", planConfirm: "always"))) as? [String: Any]
        XCTAssertEqual(waited?["plan_confirm"] as? String, "always")
        XCTAssertEqual(ServerSettings.planConfirmModes.map(\.id), ["", "auto", "always"])
    }

    func testTheFilePickerOffersPDFsAndOfficeFilesWhateverTheModelReads() {
        // The system's own names for the three formats.
        let office = ["org.openxmlformats.wordprocessingml.document", "org.openxmlformats.spreadsheetml.sheet",
                      "org.openxmlformats.presentationml.presentation"]
        for imagesAllowed in [false, true] {
            let offered = OutgoingAttachment.pickerTypes(imagesAllowed: imagesAllowed)
            XCTAssertTrue(offered.contains(.pdf), "PDF, images allowed: \(imagesAllowed)")
            for identifier in office {
                XCTAssertTrue(offered.contains { $0.identifier == identifier }, "\(identifier), images allowed: \(imagesAllowed)")
            }
            XCTAssertEqual(offered.contains(.image), imagesAllowed)
        }
    }

    func testEveryKindOfFileHasASymbolTheSystemKnows() {
        for kind in AttachmentKind.allCases {
            XCTAssertNotNil(UIImage(systemName: kind.symbol), "\(kind): \(kind.symbol)")
        }
    }

    // MARK: A server that refuses the message for its file

    private static let word = "application/vnd.openxmlformats-officedocument.wordprocessingml.document"
    /// What a cedar from before Office files answers with, as `clean_attachments` words it.
    private static let oldServerReason = #"file 1 ("report.docx"): only images (PNG, JPEG, GIF, WebP), PDF, CSV and JSON files and audio recordings can be attached"#

    /// A Word file in a folder of its own, as Files hands one over.
    private func pickedReport() throws -> URL {
        let folder = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        addTeardownBlock { try? FileManager.default.removeItem(at: folder) }
        let report = folder.appendingPathComponent("report.docx")
        try Self.archive.write(to: report)
        return report
    }

    @MainActor
    func testAMessageTheServerRefusesForItsFileComesBackWithTheTextAndTheFile() async throws {
        try await StubServer.begin { request in
            request.method == "POST" && request.path == "/api/conversations/c1/messages"
                ? StubServer.failure(400, AttachmentsTests.oldServerReason) : StubServer.notFound
        }
        let report = try pickedReport()
        // A chat holds its app weakly: keep it for as long as the test goes on.
        let app = AppModel()
        defer { withExtendedLifetime(app) {} }
        let chat = ChatModel(app: app, conversationId: "c1")
        await chat.addFiles(at: [report])
        XCTAssertEqual(chat.attachments.map(\.name), ["report.docx"], chat.errorMessage ?? "no message")
        chat.draft = "What changed in section 3?"
        await chat.send()

        // What went out…
        let sent = try XCTUnwrap(StubServer.requests.first { $0.method == "POST" && $0.path == "/api/conversations/c1/messages" })
        let body = try XCTUnwrap(JSONSerialization.jsonObject(with: sent.body) as? [String: Any])
        XCTAssertEqual(body["content"] as? String, "What changed in section 3?")
        XCTAssertEqual(body["attachments"] as? [[String: String]],
                       [["name": "report.docx", "media_type": AttachmentsTests.word, "data": "UEsDBA=="]])
        // …and what the person finds: the server's reason, and what they had written and picked.
        XCTAssertEqual(chat.errorMessage, AttachmentsTests.oldServerReason)
        XCTAssertEqual(chat.draft, "What changed in section 3?")
        XCTAssertEqual(chat.attachments.map(\.name), ["report.docx"])
        XCTAssertTrue(chat.turns.isEmpty)
        XCTAssertNil(chat.pendingPrompt)
    }

    @MainActor
    func testTheFirstMessageOfANewChatKeepsItsTextAndFileWhenTheServerRefusesTheFile() async throws {
        try await StubServer.begin { request in
            switch (request.method, request.path) {
            case ("POST", "/api/conversations"):
                return StubServer.created(#"{"id":"c1","unread":false,"needs_answer":false,"created_at":"2026-12-26T10:00:00Z","updated_at":"2026-12-26T10:00:00Z"}"#)
            case ("POST", "/api/conversations/c1/messages"):
                return StubServer.failure(400, AttachmentsTests.oldServerReason)
            default:
                return StubServer.notFound
            }
        }
        let report = try pickedReport()
        let app = AppModel()
        defer { withExtendedLifetime(app) {} }
        let chat = ChatModel(app: app)
        await chat.addFiles(at: [report])
        chat.draft = "What changed in section 3?"
        await chat.send()

        XCTAssertEqual(chat.errorMessage, AttachmentsTests.oldServerReason)
        XCTAssertEqual(chat.draft, "What changed in section 3?")
        XCTAssertEqual(chat.attachments.map(\.name), ["report.docx"])

        // Sent again without the file, the message goes to the conversation the first try made.
        let file = try XCTUnwrap(chat.attachments.first)
        chat.removeAttachment(file)
        await chat.send()
        XCTAssertEqual(StubServer.requests.filter { $0.method == "POST" && $0.path == "/api/conversations" }.count, 1)
        let messages = StubServer.requests.filter { $0.path == "/api/conversations/c1/messages" }
        XCTAssertEqual(messages.count, 2)
        let again = try XCTUnwrap(JSONSerialization.jsonObject(with: try XCTUnwrap(messages.last).body) as? [String: Any])
        XCTAssertNil(again["attachments"])
    }

    @MainActor
    func testAnAskTheServerRefusesForItsFileThrowsTheServersReason() async throws {
        try await StubServer.begin { request in
            request.method == "POST" && request.path == "/api/asks"
                ? StubServer.failure(400, AttachmentsTests.oldServerReason) : StubServer.notFound
        }
        var draft = AskDraft()
        draft.text = "Summarise this report"
        draft.attachments = [OutgoingAttachment(name: "report.docx", mediaType: AttachmentsTests.word, data: Self.archive)]
        let app = AppModel()
        do {
            try await app.ask(draft)
            XCTFail("the server refused the ask")
        } catch {
            // What the sheet shows, above the draft it keeps.
            XCTAssertEqual(error.localizedDescription, AttachmentsTests.oldServerReason)
        }
        XCTAssertNil(app.selection, "no conversation was opened")
        let sent = try XCTUnwrap(StubServer.requests.first { $0.path == "/api/asks" })
        let body = try XCTUnwrap(JSONSerialization.jsonObject(with: sent.body) as? [String: Any])
        XCTAssertEqual(body["content"] as? String, "Summarise this report")
        XCTAssertEqual((body["attachments"] as? [[String: String]])?.map { $0["media_type"] }, [AttachmentsTests.word])
    }
}

/// cedar-chat as the app's requests meet it in these tests: each request, from anywhere in the
/// process, is noted and answered as the test says, and none leaves the machine. It stays registered
/// for the rest of the run, so that what the app starts after a test (the list it refreshes once a
/// chat has begun) never reaches a real server either.
final class StubServer: URLProtocol {
    struct Request {
        let method: String
        let path: String
        let body: Data
    }
    typealias Answer = (status: Int, body: String)

    private static let lock = NSLock()
    private static var registered = false
    private static var script: (Request) -> Answer = { _ in StubServer.notFound }
    private static var seen: [Request] = []

    static let notFound: Answer = (404, #"{"error":{"code":"not_found","message":"no such route"}}"#)

    static func created(_ json: String) -> Answer { (201, json) }

    /// A refusal as cedar-chat words it: `{"error": {"code", "message"}}`.
    static func failure(_ status: Int, _ message: String) -> Answer {
        let body = try? JSONSerialization.data(withJSONObject: ["error": ["code": "bad_request", "message": message]])
        return (status, body.flatMap { String(data: $0, encoding: .utf8) } ?? "{}")
    }

    /// Starts a test: the stub answers as `answer` says, and nothing has been seen yet. Stops the
    /// test when the stub isn't in the way of the shared session, before anything could go out.
    static func begin(_ answer: @escaping (Request) -> Answer) async throws {
        lock.withLock {
            if !registered {
                URLProtocol.registerClass(StubServer.self)
                registered = true
            }
            script = answer
        }
        do {
            _ = try await URLSession.shared.data(from: URL(string: "http://stub.invalid/")!)
        } catch {
            XCTFail("the stub doesn't answer on the shared session: \(error)")
            throw error
        }
        lock.withLock { seen = [] }
    }

    static var requests: [Request] { lock.withLock { seen } }

    override class func canInit(with request: URLRequest) -> Bool {
        request.url?.scheme == "http" || request.url?.scheme == "https"
    }

    override class func canonicalRequest(for request: URLRequest) -> URLRequest { request }

    override func startLoading() {
        let sent = Request(method: request.httpMethod ?? "GET", path: request.url?.path ?? "", body: Self.body(of: request))
        let answer = Self.lock.withLock { () -> (Request) -> Answer in
            Self.seen.append(sent)
            return Self.script
        }
        let (status, json) = answer(sent)
        let response = HTTPURLResponse(url: request.url!, statusCode: status, httpVersion: "HTTP/1.1",
                                       headerFields: ["Content-Type": "application/json"])!
        client?.urlProtocol(self, didReceive: response, cacheStoragePolicy: .notAllowed)
        client?.urlProtocol(self, didLoad: Data(json.utf8))
        client?.urlProtocolDidFinishLoading(self)
    }

    override func stopLoading() {}

    /// A request's body, which URLSession hands over as a stream.
    private static func body(of request: URLRequest) -> Data {
        if let body = request.httpBody { return body }
        guard let stream = request.httpBodyStream else { return Data() }
        stream.open()
        defer { stream.close() }
        var data = Data()
        var buffer = [UInt8](repeating: 0, count: 16 * 1024)
        while stream.hasBytesAvailable {
            let count = stream.read(&buffer, maxLength: buffer.count)
            if count <= 0 { break }
            data.append(buffer, count: count)
        }
        return data
    }
}
