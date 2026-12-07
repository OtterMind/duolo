package io.duolo.app.core

import kotlinx.serialization.Serializable

/**
 * The files a task changed against where it branched off, uncommitted changes and new files included
 * ([PhoneMessage.Changes], crates/duolo-core/src/wire.rs `ChangesOverview`). Same as iOS's Changes.swift.
 */
@Serializable
data class ChangesOverview(
    /** Where it's counted from and to; passed back to read a file's diff. */
    val from: String,
    val to: String,
    val files: List<FileChangeOverview> = emptyList(),
    /** Files changed but not listed (too many for one message). */
    val more: Int = 0,
    val uncommitted: Boolean = false,
    /** Commits on the task's branch since it branched off. */
    val commits: Int = 0,
)

@Serializable
data class FileChangeOverview(
    /** From the repository's root, with `/`. */
    val path: String,
    /** The path before it was renamed. */
    val oldPath: String? = null,
    /** `added`, `modified`, `deleted` or `renamed`. */
    val kind: String = "modified",
    val insertions: Int = 0,
    val deletions: Int = 0,
    val binary: Boolean = false,
) {
    /** The file's name, and the folder it's in (empty at the root). */
    val name: String get() = path.substringAfterLast('/')
    val folder: String get() = path.substringBeforeLast('/', "")
}

/** One file's diff ([PhoneMessage.FileDiff]). */
@Serializable
data class FileDiffOverview(
    val hunks: List<HunkOverview> = emptyList(),
    val binary: Boolean = false,
    /** The file is too big to diff. */
    val tooLarge: Boolean = false,
    /** Lines past what was sent are left out. */
    val truncated: Boolean = false,
)

@Serializable
data class HunkOverview(
    /** What git shows after the `@@` (the function it's in), maybe empty. */
    val section: String = "",
    val oldStart: Int = 0,
    val newStart: Int = 0,
    val lines: List<DiffLineOverview> = emptyList(),
)

@Serializable
data class DiffLineOverview(
    /** `context`, `added` or `deleted`. */
    val kind: String = "context",
    /** The line's number in the old file and in the new one; null on the side it isn't on. */
    val old: Int? = null,
    val new: Int? = null,
    val text: String = "",
)
