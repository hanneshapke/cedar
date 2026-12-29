package dev.cedar.core

import java.util.Base64
import java.util.UUID

/**
 * A file picked to go with the next message. PDFs and Word, Excel and PowerPoint files go with any
 * model (cedar saves them in the run's workspace for the agent to read); images only while the model
 * takes them. The limits mirror cedar-chat's (`clean_attachments` in chat/src/api.rs) and
 * iOS/Cedar/Models/Attachments.swift.
 * Re-encoding an image the server doesn't take is the app's job (it needs Android's bitmaps).
 */
class OutgoingAttachment(
    val name: String,
    val mediaType: String,
    val data: ByteArray,
    val id: String = UUID.randomUUID().toString(),
) {
    /** The one kind a model that can't read images refuses: a PDF or an Office document goes with any model. */
    val isImage: Boolean get() = isImageType(mediaType)

    /** What its chip calls the file: PDF, DOCX, XLSX or PPTX; nothing for an image. */
    val kind: String? get() = kindOf(mediaType)

    val info: AttachmentInfo get() = AttachmentInfo(name, mediaType, data.size)

    /** The file as it goes to the server, its bytes in base64. */
    val upload: ChatClient.SendMessage.Upload get() = ChatClient.SendMessage.Upload(name, mediaType, Base64.getEncoder().encodeToString(data))

    override fun equals(other: Any?) = other is OutgoingAttachment && other.id == id
    override fun hashCode() = id.hashCode()

    /** Why a file can't be attached, for the app to word in the user's language. */
    sealed interface Problem {
        /** The model takes documents (PDF, Word, Excel, PowerPoint) but not images. */
        data class ImagesNotAccepted(val name: String) : Problem
        data class Empty(val name: String) : Problem
        data class TooLarge(val name: String, val limit: Long) : Problem
        data class TooMany(val limit: Int) : Problem
        data class TooLargeTogether(val limit: Long) : Problem
        /** An Office document cedar can't open: it has a password, or it is an old `.doc` under a new name. */
        data class Unreadable(val name: String) : Problem
    }

    companion object {
        const val PDF = "application/pdf"
        const val DOCX = "application/vnd.openxmlformats-officedocument.wordprocessingml.document"
        const val XLSX = "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet"
        const val PPTX = "application/vnd.openxmlformats-officedocument.presentationml.presentation"
        val TYPES = listOf("image/png", "image/jpeg", "image/gif", "image/webp", PDF, DOCX, XLSX, PPTX)
        const val MAX_FILES = 10
        const val MAX_BYTES = 20 shl 20
        const val MAX_TOTAL_BYTES = 32 shl 20

        /**
         * Photos that have to be re-encoded (HEIC, for one) are scaled down to this longer side on the
         * way; cedar scales them further to its own setting.
         */
        const val MAX_CONVERTED_SIDE = 4096

        /** The documents that go with any model, by the extension that names them, which in capitals is their kind. */
        private val DOCUMENTS = mapOf("pdf" to PDF, "docx" to DOCX, "xlsx" to XLSX, "pptx" to PPTX)

        private val OFFICE = listOf(DOCX, XLSX, PPTX)

        /** How a ZIP archive starts. */
        private val ZIP = byteArrayOf(0x50, 0x4b, 0x03, 0x04)

        /** What an app says a file is when it can't tell. */
        private const val GENERIC_TYPE = "application/octet-stream"

        /** Whether the server takes `mime` as it is. */
        fun accepts(mime: String?): Boolean = mime != null && mime.lowercase() in TYPES

        /**
         * What the file picker offers: the documents whichever the model, and any image (a HEIC one is
         * re-encoded) while the model takes them. A file with only the generic type can be picked too:
         * its extension says what it is (see [mediaTypeOf]).
         */
        fun pickerTypes(imagesAllowed: Boolean): List<String> =
            DOCUMENTS.values + GENERIC_TYPE + (if (imagesAllowed) listOf("image/*") else emptyList())

        /**
         * The type to send a file as: the one the app that holds it gives, unless that is none or only
         * the generic one (some apps give a Word file as that), when the file's extension says: for a
         * document by the table here, for anything else (a HEIC photo) by [platformType], which is
         * Android's. When neither knows it, what the app gave: the generic type, or `null` for none.
         */
        fun mediaTypeOf(declared: String?, name: String?, platformType: (extension: String) -> String?): String? {
            val type = declared?.trim()?.lowercase()?.ifEmpty { null }
            if (type != null && type != GENERIC_TYPE) return type
            val extension = name?.substringAfterLast('.', "")?.lowercase()?.ifEmpty { null }
            return extension?.let { DOCUMENTS[it] ?: platformType(it)?.lowercase() } ?: type
        }

        /**
         * Whether a file of this type can go with a message, as it is or, an image, re-encoded. Any other
         * is turned down before it is read: the picker offers files of the generic type, of any size.
         */
        fun canBeSent(mime: String?): Boolean = mime != null && (accepts(mime) || isImageType(mime))

        /** Whether a type is an image's. Nothing else is: a PDF, an Office document or a CSV is not. */
        fun isImageType(mediaType: String): Boolean = mediaType.startsWith("image/", ignoreCase = true)

        /** What a chip calls a file of this type: PDF, DOCX, XLSX or PPTX; `null` for an image, or a type this app has no name for. */
        fun kindOf(mediaType: String): String? =
            DOCUMENTS.entries.firstOrNull { it.value == mediaType.lowercase() }?.key?.uppercase()

        /** The JPEG name a re-encoded image goes by: `IMG_1.heic` becomes `IMG_1.jpg`. */
        fun jpegName(name: String): String {
            val dot = name.lastIndexOf('.')
            val base = if (dot > 0) name.substring(0, dot) else if (dot == 0) "" else name
            return (base.ifEmpty { "photo" }) + ".jpg"
        }

        /** Why `file` can't join `existing`, or null when it can. */
        fun check(file: OutgoingAttachment, existing: List<OutgoingAttachment>, imagesAllowed: Boolean): Problem? {
            if (file.isImage && !imagesAllowed) return Problem.ImagesNotAccepted(file.name)
            if (file.data.isEmpty()) return Problem.Empty(file.name)
            if (file.data.size > MAX_BYTES) return Problem.TooLarge(file.name, MAX_BYTES.toLong())
            if (existing.size >= MAX_FILES) return Problem.TooMany(MAX_FILES)
            if (existing.sumOf { it.data.size.toLong() } + file.data.size > MAX_TOTAL_BYTES) {
                return Problem.TooLargeTogether(MAX_TOTAL_BYTES.toLong())
            }
            // An Office document is a ZIP archive. One with a password isn't, nor is a .doc under a new
            // name: cedar refuses both, better said now than once the message is written.
            if (file.mediaType in OFFICE && !file.data.startsWith(ZIP)) return Problem.Unreadable(file.name)
            return null
        }

        private fun ByteArray.startsWith(start: ByteArray) = size >= start.size && start.indices.all { this[it] == start[it] }

        /** [check]'s answer in English. */
        fun problem(file: OutgoingAttachment, existing: List<OutgoingAttachment>, imagesAllowed: Boolean): String? =
            when (val problem = check(file, existing, imagesAllowed)) {
                is Problem.ImagesNotAccepted -> "${problem.name}: this model takes PDFs and Office documents but not images"
                is Problem.Empty -> "${problem.name} is empty"
                is Problem.TooLarge -> "${problem.name} is larger than ${format(problem.limit)}"
                is Problem.TooMany -> "At most ${problem.limit} files per message"
                is Problem.TooLargeTogether -> "The files would add up to more than ${format(problem.limit)}"
                is Problem.Unreadable -> "Cedar can't read ${problem.name}: remove its password if it has one, or save it again as DOCX, XLSX or PPTX"
                null -> null
            }

        /** A size as people read it: "20 MB" (decimal, as Apple's file style counts). */
        fun format(bytes: Long): String = when {
            bytes >= 1_000_000_000 -> "${trim(bytes / 1e9)} GB"
            bytes >= 1_000_000 -> "${trim(bytes / 1e6)} MB"
            bytes >= 1_000 -> "${trim(bytes / 1e3)} KB"
            else -> "$bytes bytes"
        }

        private fun trim(v: Double): String = if (v >= 100 || v == Math.floor(v)) Math.round(v).toString() else CardParse.fixed(v, 1)
    }
}
