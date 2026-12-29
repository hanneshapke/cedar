import Foundation
import PhotosUI
import SwiftUI
import UniformTypeIdentifiers
import UIKit

/// A file picked to go with the next message. PDFs and Word, Excel and PowerPoint files go with
/// any model (cedar saves them in the run's workspace for the agent to read); images only while
/// the model takes them. The limits mirror cedar-chat's (`clean_attachments` in chat/src/api.rs).
struct OutgoingAttachment: Identifiable, Hashable, Sendable {
    let id = UUID()
    let name: String
    let mediaType: String
    let data: Data

    static let types = ["image/png", "image/jpeg", "image/gif", "image/webp", pdf, word, excel, powerPoint]
    static let pdf = "application/pdf"
    static let word = "application/vnd.openxmlformats-officedocument.wordprocessingml.document"
    static let excel = "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet"
    static let powerPoint = "application/vnd.openxmlformats-officedocument.presentationml.presentation"
    static let maxFiles = 10
    static let maxBytes = 20 << 20
    static let maxTotalBytes = 32 << 20
    /// Photos that have to be re-encoded (HEIC, for one) are scaled down to this longer side on
    /// the way; cedar scales them further to its own setting.
    static let maxConvertedSide: CGFloat = 4096

    var kind: AttachmentKind { AttachmentKind(mediaType: mediaType) }
    var isImage: Bool { kind == .image }
    /// What a chip says under the file's name: its format when it is a document, then its size.
    var detail: String {
        [kind.formatName, Self.format(data.count)].compactMap { $0 }.joined(separator: ", ")
    }
    var info: AttachmentInfo { AttachmentInfo(name: name, mediaType: mediaType, size: data.count) }

    /// The file as it goes to the server, its bytes in base64.
    var upload: ChatClient.SendMessage.Upload {
        .init(name: name, mediaType: mediaType, data: data.base64EncodedString())
    }

    /// What the Files picker offers: PDFs and Word, Excel and PowerPoint files whichever the model,
    /// and images while the model takes them.
    static func pickerTypes(imagesAllowed: Bool) -> [UTType] {
        var offered: [UTType] = [.pdf]
        offered += [word, excel, powerPoint].compactMap { UTType(mimeType: $0) }
        if imagesAllowed { offered.append(.image) }
        return offered
    }

    /// The file as it goes to the server, or nil when it is neither a PDF, an Office file nor an
    /// image. Images in a type the server doesn't take (HEIC, TIFF, …) are re-encoded as JPEG.
    static func make(name: String, type: UTType?, data: Data) -> OutgoingAttachment? {
        guard let type else { return nil }
        if let mime = type.preferredMIMEType, types.contains(mime) {
            return OutgoingAttachment(name: name, mediaType: mime, data: data)
        }
        guard type.conforms(to: .image), let image = UIImage(data: data), let jpeg = jpeg(image) else { return nil }
        let base = (name as NSString).deletingPathExtension
        return OutgoingAttachment(name: (base.isEmpty ? "photo" : base) + ".jpg", mediaType: "image/jpeg", data: jpeg)
    }

    /// `image` as a JPEG, at most `maxConvertedSide` on the longer side.
    static func jpeg(_ image: UIImage) -> Data? {
        let side = max(image.size.width, image.size.height)
        guard side > maxConvertedSide else { return image.jpegData(compressionQuality: 0.85) }
        let scale = maxConvertedSide / side
        let size = CGSize(width: (image.size.width * scale).rounded(), height: (image.size.height * scale).rounded())
        let format = UIGraphicsImageRendererFormat.default()
        format.scale = 1
        let resized = UIGraphicsImageRenderer(size: size, format: format).image { _ in
            image.draw(in: CGRect(origin: .zero, size: size))
        }
        return resized.jpegData(compressionQuality: 0.85)
    }

    /// Why `file` can't join `existing`, or nil when it can.
    static func problem(adding file: OutgoingAttachment, to existing: [OutgoingAttachment], imagesAllowed: Bool) -> String? {
        if file.isImage && !imagesAllowed { return L10n.format("%@: this model takes PDFs and Office documents but not images", file.name) }
        if file.data.isEmpty { return L10n.format("%@ is empty", file.name) }
        if file.data.count > maxBytes { return L10n.format("%@ is larger than %@", file.name, format(maxBytes)) }
        if existing.count >= maxFiles { return L10n.format("At most %lld files per message", maxFiles) }
        if existing.reduce(0, { $0 + $1.data.count }) + file.data.count > maxTotalBytes {
            return L10n.format("The files would add up to more than %@", format(maxTotalBytes))
        }
        // An Office file is a ZIP archive. One with a password isn't, nor is a .doc under a new name:
        // cedar refuses both, better said now than once the message is written.
        if file.kind.isOffice && !file.data.starts(with: [0x50, 0x4B, 0x03, 0x04]) {
            return L10n.format("Cedar can't read %@: remove its password if it has one, or save it again as DOCX, XLSX or PPTX", file.name)
        }
        return nil
    }

    static func format(_ bytes: Int) -> String {
        Int64(bytes).formatted(.byteCount(style: .file).locale(L10n.locale))
    }
}

/// What a file sent with a message is, as its chip shows it. Only an image type is an image.
enum AttachmentKind: CaseIterable, Equatable, Sendable {
    case image, pdf, word, excel, powerPoint
    /// A file the server reports that this app can't send (a table or a recording from the web).
    case other

    init(mediaType: String) {
        switch mediaType {
        case OutgoingAttachment.pdf: self = .pdf
        case OutgoingAttachment.word: self = .word
        case OutgoingAttachment.excel: self = .excel
        case OutgoingAttachment.powerPoint: self = .powerPoint
        default: self = mediaType.hasPrefix("image/") ? .image : .other
        }
    }

    var isOffice: Bool { [.word, .excel, .powerPoint].contains(self) }

    /// The name of its format, for a document's chip; an image shows itself.
    var formatName: String? {
        switch self {
        case .pdf: "PDF"
        case .word: "DOCX"
        case .excel: "XLSX"
        case .powerPoint: "PPTX"
        case .image, .other: nil
        }
    }

    /// The SF Symbol its chip draws.
    var symbol: String {
        switch self {
        case .image: "photo"
        case .pdf: "doc.richtext"
        case .word: "doc.text"
        case .excel: "tablecells"
        case .powerPoint: "rectangle.stack"
        case .other: "doc"
        }
    }
}

extension AttachmentInfo {
    var kind: AttachmentKind { AttachmentKind(mediaType: mediaType) }
}

// MARK: Reading picked files

/// Reading what was picked (the photo library, the camera, Files) into attachments, for the chat's
/// composer and the ask's sheet alike.
@MainActor
extension OutgoingAttachment {
    /// Reads one picked file: its name, type and bytes, or nil when there's nothing to read.
    typealias Reader = () async throws -> (name: String, type: UTType?, data: Data)?

    /// Photos picked from the library.
    static func readers(photos items: [PhotosPickerItem]) -> [Reader] {
        items.enumerated().map { index, item -> Reader in
            {
                guard let data = try await item.loadTransferable(type: Data.self) else { return nil }
                let type = item.supportedContentTypes.first { $0.conforms(to: .image) } ?? .image
                let ext = type.preferredFilenameExtension ?? "jpg"
                return (items.count == 1 ? "photo.\(ext)" : "photo-\(index + 1).\(ext)", type, data)
            }
        }
    }

    /// A photo just taken with the camera, as a JPEG, named apart from the photos in `existing`.
    static func reader(camera image: UIImage, besides existing: [OutgoingAttachment]) -> Reader {
        // Photos taken one after another need names of their own.
        var name = "photo.jpg"
        var number = 2
        while existing.contains(where: { $0.name == name }) {
            name = "photo-\(number).jpg"
            number += 1
        }
        return { [name] in
            // Encoding a photo takes a moment; keep it off the main thread.
            guard let data = await Task.detached(operation: { OutgoingAttachment.jpeg(image) }).value else { return nil }
            return (name, .jpeg, data)
        }
    }

    /// Files picked in the Files app.
    static func readers(files urls: [URL]) -> [Reader] {
        urls.map { url -> Reader in
            {
                let scoped = url.startAccessingSecurityScopedResource()
                defer { if scoped { url.stopAccessingSecurityScopedResource() } }
                let data = try Data(contentsOf: url)
                return (url.lastPathComponent, UTType(filenameExtension: url.pathExtension), data)
            }
        }
    }

    /// Reads each file and adds the ones that fit to `existing`: the files then, and the first
    /// reason one didn't fit.
    static func add(_ readers: [Reader], to existing: [OutgoingAttachment],
                    imagesAllowed: Bool) async -> (files: [OutgoingAttachment], problem: String?) {
        var files = existing
        var problems: [String] = []
        for read in readers {
            do {
                guard let picked = try await read() else {
                    problems.append(L10n.string("A picked file could not be read"))
                    continue
                }
                let (name, type, data) = picked
                // Re-encoding a photo takes a moment; keep it off the main thread.
                let file = await Task.detached { OutgoingAttachment.make(name: name, type: type, data: data) }.value
                guard let file else {
                    problems.append(L10n.format("%@: only PNG, JPEG, GIF, WebP, PDF, DOCX, XLSX and PPTX files can be attached", name))
                    continue
                }
                if let reason = Self.problem(adding: file, to: files, imagesAllowed: imagesAllowed) {
                    problems.append(reason)
                    continue
                }
                files.append(file)
            } catch {
                problems.append(error.localizedDescription)
            }
        }
        return (files, problems.first)
    }
}
