package dev.cedar.cedar.ui

import android.Manifest
import android.content.ActivityNotFoundException
import android.content.Context
import android.content.pm.PackageManager
import android.graphics.BitmapFactory
import android.net.Uri
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.PickVisualMediaRequest
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.Image
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.Cancel
import androidx.compose.material.icons.outlined.Description
import androidx.compose.material.icons.outlined.Folder
import androidx.compose.material.icons.outlined.Image
import androidx.compose.material.icons.outlined.PhotoCamera
import androidx.compose.material.icons.outlined.PhotoLibrary
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.core.content.ContextCompat
import androidx.core.content.FileProvider
import dev.cedar.cedar.R
import dev.cedar.core.OutgoingAttachment
import java.io.File
import java.text.SimpleDateFormat
import java.util.Date
import java.util.Locale
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext

/**
 * The ways to pick something to attach: the camera and the photo library (for a model that takes
 * images) and documents (PDF, Word, Excel, PowerPoint) or images from the files. The chat's
 * composer and the ask sheet share them.
 * [onPicked] gets what was picked, and a `done` to call once it is read (the camera's photo is
 * deleted then); [onError] says what went wrong in the user's language.
 */
class AttachPickers internal constructor(
    val hasCamera: Boolean,
    private val camera: () -> Unit,
    private val photos: () -> Unit,
    private val files: (Boolean) -> Unit,
) {
    fun takePhoto() = camera()
    fun choosePhotos() = photos()
    fun chooseFiles(imagesAllowed: Boolean) = files(imagesAllowed)

    /** The menu's items: the camera and photos only for a model that takes images; documents for any. */
    @Composable
    fun MenuItems(imagesAllowed: Boolean, close: () -> Unit) {
        if (imagesAllowed && hasCamera) {
            DropdownMenuItem(
                text = { Text(stringResource(R.string.take_photo)) },
                leadingIcon = { Icon(Icons.Outlined.PhotoCamera, null) },
                onClick = {
                    close()
                    takePhoto()
                },
            )
        }
        if (imagesAllowed) {
            DropdownMenuItem(
                text = { Text(stringResource(R.string.photos)) },
                leadingIcon = { Icon(Icons.Outlined.PhotoLibrary, null) },
                onClick = {
                    close()
                    choosePhotos()
                },
            )
        }
        DropdownMenuItem(
            text = { Text(stringResource(if (imagesAllowed) R.string.choose_files else R.string.choose_documents)) },
            leadingIcon = { Icon(Icons.Outlined.Folder, null) },
            onClick = {
                close()
                chooseFiles(imagesAllowed)
            },
        )
    }
}

@Composable
fun rememberAttachPickers(onPicked: (List<Uri>, done: () -> Unit) -> Unit, onError: (String) -> Unit): AttachPickers {
    val context = LocalContext.current
    val photos = rememberLauncherForActivityResult(ActivityResultContracts.PickMultipleVisualMedia(OutgoingAttachment.MAX_FILES)) { uris ->
        onPicked(uris) {}
    }
    val files = rememberLauncherForActivityResult(ActivityResultContracts.OpenMultipleDocuments()) { uris ->
        onPicked(uris) {}
    }
    // The camera app writes the photo into a cache file of ours, which is deleted once it is read.
    var shot by rememberSaveable { mutableStateOf<String?>(null) }
    val camera = rememberLauncherForActivityResult(ActivityResultContracts.TakePicture()) { taken ->
        val file = shot?.let { File(it) } ?: return@rememberLauncherForActivityResult
        shot = null
        if (taken) {
            onPicked(listOf(FileProvider.getUriForFile(context, "${context.packageName}.files", file))) { file.delete() }
        } else {
            file.delete()
        }
    }
    fun takePhoto() {
        val dir = File(context.cacheDir, "shared/camera").apply { mkdirs() }
        val file = File(dir, "photo-${SimpleDateFormat("yyyyMMdd-HHmmss", Locale.US).format(Date())}.jpg")
        shot = file.path
        try {
            camera.launch(FileProvider.getUriForFile(context, "${context.packageName}.files", file))
        } catch (_: ActivityNotFoundException) {
            shot = null
            onError(context.getString(R.string.no_camera_app))
        }
    }
    // The manifest declares CAMERA (for the QR scanner), and an app that declares it may only start
    // the camera app once it has been granted.
    val cameraPermission = rememberLauncherForActivityResult(ActivityResultContracts.RequestPermission()) { granted ->
        if (granted) takePhoto() else onError(context.getString(R.string.camera_permission_needed))
    }
    val hasCamera = remember { context.packageManager.hasSystemFeature(PackageManager.FEATURE_CAMERA_ANY) }
    return AttachPickers(
        hasCamera = hasCamera,
        camera = {
            if (ContextCompat.checkSelfPermission(context, Manifest.permission.CAMERA) == PackageManager.PERMISSION_GRANTED) {
                takePhoto()
            } else {
                cameraPermission.launch(Manifest.permission.CAMERA)
            }
        },
        photos = { photos.launch(PickVisualMediaRequest(ActivityResultContracts.PickVisualMedia.ImageOnly)) },
        files = { imagesAllowed -> files.launch(OutgoingAttachment.pickerTypes(imagesAllowed).toTypedArray()) },
    )
}

/**
 * Reads picked files and adds the ones that fit to [existing]: the files then, and the first reason
 * one didn't fit, in the user's language.
 */
suspend fun readAttachments(
    context: Context,
    uris: List<Uri>,
    existing: List<OutgoingAttachment>,
    imagesAllowed: Boolean,
): Pair<List<OutgoingAttachment>, String?> {
    var files = existing
    val problems = mutableListOf<String>()
    for ((index, uri) in uris.withIndex()) {
        // Reading and re-encoding a photo takes a moment; keep it off the main thread.
        val read = withContext(Dispatchers.IO) { runCatching { Attachments.read(context, uri, index, uris.size) } }
        if (read.isFailure) {
            problems += read.exceptionOrNull()?.message ?: context.getString(R.string.file_unreadable)
            continue
        }
        val file = read.getOrNull()
        if (file == null) {
            val name = withContext(Dispatchers.IO) { runCatching { Attachments.name(context, uri) }.getOrNull() }
            problems += context.getString(R.string.file_type_unsupported, name ?: context.getString(R.string.a_file))
            continue
        }
        val problem = OutgoingAttachment.check(file, files, imagesAllowed)
        if (problem != null) {
            problems += context.attachmentProblem(problem)
            continue
        }
        files = files + file
    }
    return files to problems.firstOrNull()
}

/** A file picked to go along, with a thumbnail for images and a remove button. */
@Composable
fun AttachmentChip(file: OutgoingAttachment, remove: () -> Unit) {
    val context = LocalContext.current
    var thumbnail by remember(file.id) { mutableStateOf<ImageBitmap?>(null) }
    LaunchedEffect(file.id) {
        if (file.isImage) {
            thumbnail = withContext(Dispatchers.Default) {
                val options = BitmapFactory.Options().apply { inSampleSize = 8 }
                BitmapFactory.decodeByteArray(file.data, 0, file.data.size, options)?.asImageBitmap()
            }
        }
    }
    Row(
        Modifier.surfaceCard().padding(4.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        val image = thumbnail
        if (image != null) {
            Image(image, null, Modifier.size(28.dp).clip(RoundedCornerShape(ChipRadius)), contentScale = ContentScale.Crop)
        } else {
            Icon(if (file.isImage) Icons.Outlined.Image else Icons.Outlined.Description, null, Modifier.size(28.dp).padding(4.dp), tint = CedarColors.secondaryText)
        }
        Spacer(Modifier.size(6.dp))
        Column(Modifier.widthIn(max = 140.dp)) {
            Text(file.name, style = MaterialTheme.typography.labelMedium, maxLines = 1, overflow = TextOverflow.Ellipsis)
            // A document says what it is (DOCX, XLSX, PPTX, PDF) before its size; an image shows itself.
            Text(
                listOfNotNull(file.kind, context.fileSize(file.data.size.toLong())).joinToString(" · "),
                style = MaterialTheme.typography.labelSmall,
                color = CedarColors.secondaryText,
            )
        }
        IconButton(onClick = remove, modifier = Modifier.size(28.dp)) {
            Icon(Icons.Outlined.Cancel, stringResource(R.string.remove_file, file.name), tint = CedarColors.secondaryText)
        }
    }
}
