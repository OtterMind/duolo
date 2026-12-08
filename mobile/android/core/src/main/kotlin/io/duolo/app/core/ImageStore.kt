package io.duolo.app.core

import java.io.File
import java.security.MessageDigest
import java.util.Base64

/**
 * The images this phone sent to one computer, kept to show in the chat and to upload while the message waits to go
 * (docs/design/attachments.md). One file each, named by the image's id; a folder per computer, deleted with it when
 * unpaired. iOS's ImageStore.swift is the same; scaling a photo down is the app's (it needs Android's bitmaps): this
 * takes the JPEG ready to send.
 */
class ImageStore(val directory: File, private val limit: Long = LIMIT) {
    init {
        directory.mkdirs()
    }

    /** Where [image] is kept: in this folder only, whatever its id says. */
    fun location(image: MessageImage): File? =
        image.fileName?.let { File(directory, it) }?.takeIf { it.canonicalFile.parentFile == directory.canonicalFile }

    /** The file of [image], when this phone has it. */
    fun file(image: MessageImage): File? = location(image)?.takeIf { it.isFile }?.also {
        // Looked at: kept longer when the folder gets too big.
        it.setLastModified(System.currentTimeMillis())
    }

    /** Keeps a JPEG ready to send and returns it with a new key. Making room never takes out those in [keeping] (messages
     *  waiting to go). */
    @Synchronized
    fun add(jpeg: ByteArray, width: Int, height: Int, keeping: Set<String> = emptySet()): MessageImage? {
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
            prune(keeping)
            image
        }.getOrNull()
    }

    /** The image itself, for sealing onto the server. */
    fun data(image: MessageImage): ByteArray? = file(image)?.let { runCatching { it.readBytes() }.getOrNull() }

    /** Takes one out (removed from the message before it went). */
    fun remove(image: MessageImage) {
        location(image)?.delete()
    }

    /** Everything, when the computer is unpaired: the photos sent to it go with it. */
    fun delete() {
        directory.deleteRecursively()
    }

    private fun prune(keeping: Set<String>) {
        val files = directory.listFiles()?.sortedBy { it.lastModified() } ?: return
        var total = files.sumOf { it.length() }
        val recent = System.currentTimeMillis() - DRAFT_AGE_MS
        for (file in files.filter { it.lastModified() < recent && it.nameWithoutExtension !in keeping }) {
            if (total <= limit) break
            total -= file.length()
            file.delete()
        }
    }

    companion object {
        /** Over this, the images looked at least recently go first; never one still waiting to go. */
        const val LIMIT = 200L * 1024 * 1024
        /** Images added this recently aren't taken out to make room: they may be in the message being written. */
        const val DRAFT_AGE_MS = 3600L * 1000
        /** The long side of an image sent: agents scale bigger ones down anyway. */
        const val LONG_SIDE = 2048
        const val QUALITY = 80

        /** The folder of a computer's images: its id when that is a plain name, otherwise a hash of it. */
        fun folderName(computer: String?): String = when {
            computer == null -> "none"
            computer.length in 1..64 && computer.all { it in 'a'..'z' || it in 'A'..'Z' || it in '0'..'9' || it == '-' || it == '_' } -> computer
            else -> MessageDigest.getInstance("SHA-256").digest(computer.toByteArray()).joinToString("") { "%02x".format(it) }
        }

        /** 16 random bytes, base64url: a name nobody else has (`Image::valid_id`). */
        fun newId(): String = Base64.getUrlEncoder().withoutPadding().encodeToString(ImageSeal.newKey().copyOf(16))
    }
}
