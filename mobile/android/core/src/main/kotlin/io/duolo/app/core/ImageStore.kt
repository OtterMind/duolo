package io.duolo.app.core

import java.io.File
import java.security.MessageDigest
import java.util.Base64

/**
 * The images this phone sent, kept to show in the chat and to upload while the message waits to go
 * (docs/design/attachments.md). One file each, named by the image's id. iOS's ImageStore.swift is the same; scaling a
 * photo down is the app's (it needs Android's bitmaps): this takes the JPEG ready to send.
 */
class ImageStore(val directory: File) {
    init {
        directory.mkdirs()
    }

    /** The file of [image], when this phone has it. */
    fun file(image: MessageImage): File? = File(directory, "${image.id}.${image.fileExtension}").takeIf { it.isFile }?.also {
        // Looked at: kept longer when the folder gets too big.
        it.setLastModified(System.currentTimeMillis())
    }

    /** Keeps a JPEG ready to send and returns it with a new key. */
    @Synchronized
    fun add(jpeg: ByteArray, width: Int, height: Int): MessageImage? {
        val image = MessageImage(
            id = newId(),
            mime = "image/jpeg",
            width = width,
            height = height,
            bytes = jpeg.size.toLong(),
            sha256 = MessageDigest.getInstance("SHA-256").digest(jpeg).joinToString("") { "%02x".format(it) },
            key = Base64.getEncoder().encodeToString(ImageSeal.newKey()),
        )
        val partial = File(directory, "${image.id}.partial")
        return runCatching {
            partial.writeBytes(jpeg)
            check(partial.renameTo(File(directory, "${image.id}.jpg")))
            prune()
            image
        }.getOrNull()
    }

    /** The image itself, for sealing onto the server. */
    fun data(image: MessageImage): ByteArray? = file(image)?.let { runCatching { it.readBytes() }.getOrNull() }

    /** Takes one out (removed from the message before it went). */
    fun remove(image: MessageImage) {
        File(directory, "${image.id}.${image.fileExtension}").delete()
    }

    /** Everything, when signing out. */
    fun clear() {
        directory.listFiles()?.forEach { it.delete() }
    }

    private fun prune() {
        val files = directory.listFiles()?.sortedBy { it.lastModified() } ?: return
        var total = files.sumOf { it.length() }
        for (file in files) {
            if (total <= LIMIT) break
            total -= file.length()
            file.delete()
        }
    }

    companion object {
        /** Over this, the images looked at least recently go first. */
        const val LIMIT = 200L * 1024 * 1024
        /** The long side of an image sent: agents scale bigger ones down anyway. */
        const val LONG_SIDE = 2048
        const val QUALITY = 80

        /** 16 random bytes, base64url: a name nobody else has (`Image::valid_id`). */
        fun newId(): String = Base64.getUrlEncoder().withoutPadding().encodeToString(ImageSeal.newKey().copyOf(16))
    }
}
