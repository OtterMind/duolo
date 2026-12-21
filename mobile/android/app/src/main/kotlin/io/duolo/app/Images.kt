package io.duolo.app

import android.Manifest
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.graphics.ImageDecoder
import android.graphics.Matrix
import android.media.ExifInterface
import android.net.Uri
import android.os.Build
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.PickVisualMediaRequest
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.snap
import androidx.compose.animation.core.tween
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.gestures.calculateCentroidSize
import androidx.compose.foundation.gestures.calculatePan
import androidx.compose.foundation.gestures.calculateZoom
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.pager.HorizontalPager
import androidx.compose.foundation.pager.rememberPagerState
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.produceState
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.input.pointer.positionChanged
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.IntSize
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import androidx.core.content.FileProvider
import io.duolo.app.core.ImageStore
import io.duolo.app.core.MessageImage
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import java.io.ByteArrayOutputStream
import java.io.File
import kotlin.math.abs
import kotlin.math.max
import kotlin.math.min

/**
 * Images going with a message (docs/design/attachments.md): picked from the library or taken, shown above the input, sent
 * with the message. iOS's Images.swift is the same.
 */
object Photos {
    /** The JPEG to send and its size: scaled down to [ImageStore.LONG_SIDE], upright, without where it was taken. */
    fun prepare(context: Context, uri: Uri): Triple<ByteArray, Int, Int>? = runCatching {
        val bitmap = if (Build.VERSION.SDK_INT >= 28) {
            // Turned upright by the decoder.
            ImageDecoder.decodeBitmap(ImageDecoder.createSource(context.contentResolver, uri)) { decoder, info, _ ->
                val scale = min(1.0, ImageStore.LONG_SIDE.toDouble() / max(info.size.width, info.size.height))
                decoder.setTargetSize(max(1, (info.size.width * scale).toInt()), max(1, (info.size.height * scale).toInt()))
                decoder.allocator = ImageDecoder.ALLOCATOR_SOFTWARE
            }
        } else {
            val bounds = BitmapFactory.Options().apply { inJustDecodeBounds = true }
            context.contentResolver.openInputStream(uri)?.use { BitmapFactory.decodeStream(it, null, bounds) }
            var sample = 1
            while (max(bounds.outWidth, bounds.outHeight) / (sample * 2) >= ImageStore.LONG_SIDE) sample *= 2
            val decoded = context.contentResolver.openInputStream(uri)?.use {
                BitmapFactory.decodeStream(it, null, BitmapFactory.Options().apply { inSampleSize = sample })
            } ?: return null
            val scale = min(1.0, ImageStore.LONG_SIDE.toDouble() / max(decoded.width, decoded.height))
            // Turned upright by hand: the EXIF tag that says how is dropped with the rest of the metadata.
            val upright = Matrix().apply {
                postScale(scale.toFloat(), scale.toFloat())
                when (orientation(context, uri)) {
                    ExifInterface.ORIENTATION_FLIP_HORIZONTAL -> postScale(-1f, 1f)
                    ExifInterface.ORIENTATION_ROTATE_180 -> postRotate(180f)
                    ExifInterface.ORIENTATION_FLIP_VERTICAL -> postScale(1f, -1f)
                    ExifInterface.ORIENTATION_TRANSPOSE -> { postRotate(90f); postScale(-1f, 1f) }
                    ExifInterface.ORIENTATION_ROTATE_90 -> postRotate(90f)
                    ExifInterface.ORIENTATION_TRANSVERSE -> { postRotate(-90f); postScale(-1f, 1f) }
                    ExifInterface.ORIENTATION_ROTATE_270 -> postRotate(-90f)
                }
            }
            Bitmap.createBitmap(decoded, 0, 0, decoded.width, decoded.height, upright, true)
        }
        // Only the pixels: no EXIF, GPS or maker notes.
        val out = ByteArrayOutputStream()
        bitmap.compress(Bitmap.CompressFormat.JPEG, ImageStore.QUALITY, out)
        Triple(out.toByteArray(), bitmap.width, bitmap.height)
    }.getOrNull()

    private fun orientation(context: Context, uri: Uri): Int =
        context.contentResolver.openInputStream(uri)?.use {
            ExifInterface(it).getAttributeInt(ExifInterface.TAG_ORIENTATION, ExifInterface.ORIENTATION_NORMAL)
        } ?: ExifInterface.ORIENTATION_NORMAL

    /** A content URI for a file of the app's, to hand to the camera or to share. */
    fun uri(context: Context, file: File): Uri = FileProvider.getUriForFile(context, "${context.packageName}.files", file)
}

/** The button left of the input: pick from the library or take a photo. */
@Composable
fun ImageButton(images: List<MessageImage>, add: (MessageImage) -> Unit) {
    val t = LocalModel.current.t
    val picker = rememberImagePicker(images, add)
    var menu by remember { mutableStateOf(false) }
    Box {
        IconButton(R.drawable.ic_image, t("chat.addImage"), Modifier.size(48.dp, 52.dp), tint = palette.muted, enabled = picker.room > 0) { menu = true }
        DropdownMenu(menu, { menu = false }, containerColor = palette.raised) {
            DropdownMenuItem({ Label(t("mobile.image.library")) }, {
                menu = false
                picker.library()
            }, leadingIcon = { Icon(R.drawable.ic_image) })
            if (picker.hasCamera) {
                DropdownMenuItem({ Label(t("mobile.image.camera")) }, {
                    menu = false
                    picker.camera()
                }, leadingIcon = { Icon(R.drawable.ic_camera) })
            }
        }
    }
}

/** Picks photos ([library]) or takes one ([camera]) for a message; [room] is how many more may go. Used by the image button
 *  and by the apps button (Duolo Bot's, a task's), where the photos come first. */
class ImagePicker(val room: Int, val hasCamera: Boolean, val library: () -> Unit, val camera: () -> Unit)

@Composable
fun rememberImagePicker(images: List<MessageImage>, add: (MessageImage) -> Unit): ImagePicker {
    val model = LocalModel.current
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    var shot by rememberSaveable { mutableStateOf<String?>(null) }
    val room = MessageImage.MAX - images.size - model.preparingImages
    fun take(uris: List<Uri>) = scope.launch {
        val taken = uris.take(max(room, 0))
        // Their places are kept, and the message waits, until they are ready; all given back however it ends (the
        // screen left halfway).
        model.preparingImages += taken.size
        var left = taken.size
        // Those already in the message aren't taken out to make room.
        val draft = images.map { it.id }.toMutableSet()
        try {
            for (uri in taken) {
                model.addImage(uri, draft)?.let {
                    draft += it.id
                    add(it)
                }
                left -= 1
                model.preparingImages -= 1
            }
        } finally {
            model.preparingImages -= left
        }
    }
    val pick = rememberLauncherForActivityResult(ActivityResultContracts.PickMultipleVisualMedia(MessageImage.MAX)) { take(it) }
    val camera = rememberLauncherForActivityResult(ActivityResultContracts.TakePicture()) { taken ->
        val file = shot?.let(::File)
        shot = null
        if (taken && file != null) scope.launch {
            take(listOf(Uri.fromFile(file))).join()
            file.delete()
        }
    }
    fun shoot() {
        val file = File(File(context.cacheDir, "camera").apply { mkdirs() }, "${System.currentTimeMillis()}.jpg")
        shot = file.path
        camera.launch(Photos.uri(context, file))
    }
    val allow = capturePermission(Manifest.permission.CAMERA) { shoot() }
    return ImagePicker(
        room, context.packageManager.hasSystemFeature(PackageManager.FEATURE_CAMERA_ANY),
        library = { pick.launch(PickVisualMediaRequest(ActivityResultContracts.PickVisualMedia.ImageOnly)) },
        camera = allow,
    )
}

/** The images waiting to go, each with a button to take it out. */
@Composable
fun DraftImages(images: List<MessageImage>, remove: (MessageImage) -> Unit) {
    val model = LocalModel.current
    Row(
        Modifier.fillMaxWidth().horizontalScroll(rememberScrollState()).padding(start = 16.dp, end = 16.dp, top = 14.dp),
        Arrangement.spacedBy(10.dp),
    ) {
        repeat(model.preparingImages) {
            Box(Modifier.size(56.dp).clip(RoundedCornerShape(10.dp)).background(palette.raised), Alignment.Center) {
                CircularProgressIndicator(Modifier.size(20.dp), color = palette.muted, strokeWidth = 2.dp)
            }
        }
        for (image in images) {
            Box {
                Thumbnail(image, 56.dp)
                Box(
                    Modifier.align(Alignment.TopEnd).offset(8.dp, (-8).dp).size(32.dp).clip(CircleShape)
                        .clickable(role = Role.Button) {
                            remove(image)
                            model.images.remove(image)
                        }.semantics { contentDescription = model.t("chat.removeImage") },
                    Alignment.Center,
                ) {
                    Box(Modifier.size(20.dp).clip(CircleShape).background(Color.Black.copy(alpha = 0.6f)), Alignment.Center) {
                        Icon(R.drawable.ic_x, size = 10.dp, tint = Color.White)
                    }
                }
            }
        }
    }
}

/** The images sent with a message, above its text; one opens full screen. */
@Composable
fun MessageImages(images: List<MessageImage>, modifier: Modifier = Modifier) {
    var open by remember { mutableStateOf<MessageImage?>(null) }
    // Up to three a row: all nine of a message fit on a phone, each to open.
    Column(modifier.fillMaxWidth().padding(start = 48.dp), Arrangement.spacedBy(6.dp), Alignment.End) {
        for (row in images.chunked(3)) {
            Row(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                for (image in row) {
                    Box(Modifier.clip(RoundedCornerShape(10.dp)).clickable(role = Role.Button) { open = image }) {
                        Thumbnail(image, if (images.size == 1) 160.dp else 88.dp)
                    }
                }
            }
        }
    }
    open?.let { picked -> ImageViewer(images, images.indexOf(picked).coerceAtLeast(0)) { open = null } }
}

/** A square of the image; a placeholder for one this phone doesn't have (sent from the computer). */
@Composable
fun Thumbnail(image: MessageImage, side: Dp) {
    val model = LocalModel.current
    val picture by produceState<ImageBitmap?>(null, image.id) { value = withContext(Dispatchers.IO) { model.imageFile(image)?.let { decode(it, 512) } } }
    Box(
        Modifier.size(side).clip(RoundedCornerShape(10.dp)).border(1.dp, palette.line, RoundedCornerShape(10.dp)).background(palette.raised)
            .semantics { contentDescription = model.t("chat.image") },
        Alignment.Center,
    ) {
        picture?.let { Image(it, null, Modifier.fillMaxSize(), contentScale = ContentScale.Crop) } ?: Icon(R.drawable.ic_image, size = 22.dp, tint = palette.dim)
    }
}

/** Max pan offset along each axis so a fitted, scaled image never drifts past the viewport edges. */
private fun panBounds(imageWidth: Float, imageHeight: Float, viewport: IntSize, scale: Float): Offset {
    if (imageWidth <= 0f || imageHeight <= 0f || viewport.width <= 0 || viewport.height <= 0) return Offset.Zero
    val vpW = viewport.width.toFloat()
    val vpH = viewport.height.toFloat()
    val fit = min(vpW / imageWidth, vpH / imageHeight)
    val fittedW = imageWidth * fit
    val fittedH = imageHeight * fit
    return Offset(
        max(0f, (fittedW * scale - vpW) / 2f),
        max(0f, (fittedH * scale - vpH) / 2f),
    )
}

/** Full-screen image viewer: swipe between images, pinch or double-tap to zoom, pan while zoomed, swipe down to close. */
@Composable
fun ImageViewer(images: List<MessageImage>, initial: Int = 0, close: () -> Unit) {
    val model = LocalModel.current
    val t = model.t
    val context = LocalContext.current
    val pager = rememberPagerState(initialPage = initial.coerceIn(0, (images.size - 1).coerceAtLeast(0))) { images.size }
    var zoom by remember { mutableFloatStateOf(1f) }
    var pan by remember { mutableStateOf(Offset.Zero) }
    var dismissY by remember { mutableFloatStateOf(0f) }
    var draggingDismiss by remember { mutableStateOf(false) }
    val shownDismissY by animateFloatAsState(dismissY, if (draggingDismiss) snap() else tween(220), label = "imageDismissY")
    var viewport by remember { mutableStateOf(IntSize.Zero) }
    val dismissThreshold = with(LocalDensity.current) { 110.dp.toPx() }
    val touchSlop = with(LocalDensity.current) { 10.dp.toPx() }
    LaunchedEffect(pager.currentPage) {
        zoom = 1f
        pan = Offset.Zero
        draggingDismiss = false
        dismissY = 0f
    }
    val current = images.getOrNull(pager.currentPage)
    val currentFile = remember(current?.id) { current?.let(model::imageFile) }
    val backdropAlpha = (1f - abs(shownDismissY) / 900f).coerceIn(0.2f, 1f)
    Dialog(close, DialogProperties(usePlatformDefaultWidth = false, decorFitsSystemWindows = false)) {
        Box(Modifier.fillMaxSize().background(Color.Black.copy(alpha = backdropAlpha)).onSizeChanged { viewport = it }) {
            HorizontalPager(
                pager,
                Modifier.fillMaxSize(),
                userScrollEnabled = zoom <= 1f && dismissY == 0f,
            ) { page ->
                val image = images[page]
                val file = remember(image.id) { model.imageFile(image) }
                val picture by produceState<ImageBitmap?>(null, image.id) { value = withContext(Dispatchers.IO) { file?.let { decode(it, 4096) } } }
                val active = page == pager.currentPage
                Box(Modifier.fillMaxSize(), Alignment.Center) {
                    val shown = picture
                    if (shown != null) {
                        val renderBounds = panBounds(shown.width.toFloat(), shown.height.toFloat(), viewport, zoom)
                        val clampedPan = Offset(
                            pan.x.coerceIn(-renderBounds.x, renderBounds.x),
                            pan.y.coerceIn(-renderBounds.y, renderBounds.y),
                        )
                        // Keep stored pan aligned with the new viewport bounds after split-screen or orientation resizes.
                        LaunchedEffect(active, viewport, shown.width, shown.height) {
                            if (active && pan != clampedPan) pan = clampedPan
                        }
                        Image(
                            shown, t("chat.image"),
                            // Gestures before the layer that scales and moves the image, so drags are read in screen
                            // pixels: after it they'd shrink by the zoom and the image would lag behind the finger.
                            Modifier.fillMaxSize()
                                .pointerInput(page, shown.width, shown.height) {
                                    awaitEachGesture {
                                        awaitFirstDown(requireUnconsumed = false)
                                        var pinched = false
                                        var draggingDown = false
                                        var draggingPan = false
                                        var totalDrag = Offset.Zero
                                        while (true) {
                                            val event = awaitPointerEvent()
                                            val pressed = event.changes.count { it.pressed }
                                            if (pressed == 0) break
                                            val zoomChange = event.calculateZoom()
                                            val panChange = event.calculatePan()
                                            val centroidSize = event.calculateCentroidSize(useCurrent = false)
                                            if (pressed >= 2 && centroidSize > 0f) {
                                                pinched = true
                                                val nextZoom = (zoom * zoomChange).coerceIn(1f, 5f)
                                                zoom = nextZoom
                                                val bounds = panBounds(shown.width.toFloat(), shown.height.toFloat(), viewport, nextZoom)
                                                pan = Offset(
                                                    (pan.x + panChange.x).coerceIn(-bounds.x, bounds.x),
                                                    (pan.y + panChange.y).coerceIn(-bounds.y, bounds.y),
                                                )
                                                dismissY = 0f
                                                draggingDown = false
                                                draggingDismiss = false
                                                event.changes.forEach { if (it.positionChanged()) it.consume() }
                                            } else if (zoom > 1f) {
                                                totalDrag += panChange
                                                if (!draggingPan && totalDrag.getDistance() > touchSlop) draggingPan = true
                                                if (draggingPan) {
                                                    val bounds = panBounds(shown.width.toFloat(), shown.height.toFloat(), viewport, zoom)
                                                    pan = Offset(
                                                        (pan.x + panChange.x).coerceIn(-bounds.x, bounds.x),
                                                        (pan.y + panChange.y).coerceIn(-bounds.y, bounds.y),
                                                    )
                                                    event.changes.forEach { if (it.positionChanged()) it.consume() }
                                                }
                                            } else {
                                                // At 1x zoom, only claim downward drags to dismiss; leave horizontal drags to HorizontalPager.
                                                totalDrag += panChange
                                                if (!draggingDown && totalDrag.y > touchSlop && abs(totalDrag.y) > abs(totalDrag.x) * 1.3f) {
                                                    draggingDown = true
                                                    draggingDismiss = true
                                                }
                                                if (draggingDown) {
                                                    dismissY = (dismissY + panChange.y).coerceAtLeast(0f)
                                                    event.changes.forEach { if (it.positionChanged()) it.consume() }
                                                }
                                            }
                                        }
                                        // Snap back to 1x only after fingers lift so small per-frame pinch increments can accumulate.
                                        if (pinched && zoom <= 1.01f) {
                                            zoom = 1f
                                            pan = Offset.Zero
                                        }
                                        if (draggingDown) {
                                            draggingDismiss = false
                                            if (dismissY > dismissThreshold) close() else dismissY = 0f
                                        }
                                    }
                                }
                                .pointerInput(page) {
                                    detectTapGestures(onDoubleTap = {
                                        if (zoom > 1f) {
                                            zoom = 1f
                                            pan = Offset.Zero
                                        } else {
                                            zoom = 2.5f
                                        }
                                    })
                                }
                                // The pull down to close moves the image here too, after the gestures: on the pager it'd
                                // move them along with the image and the image would follow the finger at half speed.
                                .graphicsLayer {
                                    scaleX = if (active) zoom else 1f
                                    scaleY = if (active) zoom else 1f
                                    translationX = if (active) clampedPan.x else 0f
                                    translationY = if (active) clampedPan.y + shownDismissY else 0f
                                },
                            contentScale = ContentScale.Fit,
                        )
                    } else if (file == null) {
                        Label(t("mobile.image.onComputer"), Modifier.align(Alignment.Center).padding(32.dp), size = 15.sp, color = Color.White.copy(alpha = 0.7f))
                    }
                }
            }
            Row(
                Modifier.fillMaxWidth().statusBarsPadding().padding(horizontal = 4.dp),
                Arrangement.SpaceBetween, Alignment.CenterVertically,
            ) {
                IconButton(R.drawable.ic_x, t("mobile.done"), tint = Color.White, onClick = close)
                if (images.size > 1) {
                    Label("${pager.currentPage + 1} / ${images.size}", size = 15.sp, weight = FontWeight.Medium, color = Color.White)
                }
                if (current != null && currentFile != null) {
                    IconButton(R.drawable.ic_link, t("mobile.image.share"), tint = Color.White) {
                        val share = Intent(Intent.ACTION_SEND).setType(current.mime).putExtra(Intent.EXTRA_STREAM, Photos.uri(context, currentFile))
                            .addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
                        context.startActivity(Intent.createChooser(share, null))
                    }
                } else {
                    Box(Modifier.size(48.dp))
                }
            }
        }
    }
}

/** An image file shrunk to about [side] on its long side, to show without holding the whole photo. */
private fun decode(file: File, side: Int): ImageBitmap? = runCatching {
    val bounds = BitmapFactory.Options().apply { inJustDecodeBounds = true }
    BitmapFactory.decodeFile(file.path, bounds)
    var sample = 1
    while (max(bounds.outWidth, bounds.outHeight) / (sample * 2) >= side) sample *= 2
    BitmapFactory.decodeFile(file.path, BitmapFactory.Options().apply { inSampleSize = sample })?.asImageBitmap()
}.getOrNull()
