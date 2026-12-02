package io.duolo.app.core

/**
 * Agent 的话分成的块：段落、标题、列表项、代码块、表格。只认常见的格式，其余当段落原样显示。
 * 规则和 iOS 一致，样例在 mobile/contract/behavior.json 的 `markdown`。
 */
sealed interface MarkdownBlock {
    data class Paragraph(val text: String) : MarkdownBlock
    data class Heading(val text: String) : MarkdownBlock
    data class Item(val text: String, val marker: String) : MarkdownBlock
    data class Code(val text: String) : MarkdownBlock
    data class Table(val table: MarkdownTable) : MarkdownBlock
}

/** 表格（GitHub 的写法）：表头、每列的对齐、各行。每行的格数和表头一样（少的补空、多的去掉）。 */
data class MarkdownTable(val header: List<String>, val alignments: List<Alignment>, val rows: List<List<String>>) {
    enum class Alignment { None, Left, Center, Right }
}

object MarkdownBlocks {
    private val headingLine = Regex("""#{1,6}\s+(.*)""")
    private val itemLine = Regex("""([-*+]|\d+[.)])\s+(.*)""")
    private val delimiterCell = Regex(""":?-+:?""")

    fun parse(markdown: String): List<MarkdownBlock> {
        val blocks = mutableListOf<MarkdownBlock>()
        val paragraph = mutableListOf<String>()
        var code: MutableList<String>? = null
        var table: MarkdownTable? = null
        val rows = mutableListOf<List<String>>()
        fun flush() {
            if (paragraph.isNotEmpty()) blocks += MarkdownBlock.Paragraph(paragraph.joinToString("\n"))
            paragraph.clear()
            table?.let { blocks += MarkdownBlock.Table(it.copy(rows = rows.toList())) }
            table = null
            rows.clear()
        }
        for (line in markdown.lines()) {
            val trimmed = line.trim()
            val lines = code
            if (lines != null && !trimmed.startsWith("```")) {
                lines += line
                continue
            }
            // 表格里的行：带 `|` 的都算，别的行结束表格。
            val open = table
            if (open != null) {
                if (!trimmed.startsWith("```") && '|' in trimmed) {
                    rows += fitted(cells(trimmed), open.header.size)
                    continue
                }
                flush()
            }
            val alignments = delimiter(trimmed)
            val last = paragraph.lastOrNull()
            when {
                trimmed.startsWith("```") -> if (lines != null) {
                    blocks += MarkdownBlock.Code(lines.joinToString("\n"))
                    code = null
                } else {
                    flush()
                    code = mutableListOf()
                }
                trimmed.isEmpty() -> flush()
                alignments != null && last != null && '|' in last && cells(last).size == alignments.size -> {
                    // 分隔行（`| --- | :-: |`）：上一行是表头。
                    paragraph.removeAt(paragraph.lastIndex)
                    flush()
                    table = MarkdownTable(cells(last), alignments, emptyList())
                }
                headingLine.matches(trimmed) -> {
                    flush()
                    blocks += MarkdownBlock.Heading(headingLine.matchEntire(trimmed)!!.groupValues[1])
                }
                itemLine.matches(trimmed) -> {
                    flush()
                    val (marker, text) = itemLine.matchEntire(trimmed)!!.destructured
                    blocks += MarkdownBlock.Item(text, if (marker[0].isDigit()) marker else "•")
                }
                else -> paragraph += trimmed
            }
        }
        code?.let { blocks += MarkdownBlock.Code(it.joinToString("\n")) }
        flush()
        return blocks
    }

    /** 一行表格的各格：两头的 `|` 可有可无，`\|` 是格子里的竖线。 */
    internal fun cells(line: String): List<String> {
        var body = line
        if (body.startsWith("|")) body = body.substring(1)
        if (body.endsWith("|") && !body.endsWith("\\|")) body = body.dropLast(1)
        val cells = mutableListOf<String>()
        val cell = StringBuilder()
        var escaped = false
        for (c in body) {
            when {
                escaped -> {
                    if (c == '|') cell.append('|') else cell.append('\\').append(c)
                    escaped = false
                }
                c == '\\' -> escaped = true
                c == '|' -> {
                    cells += cell.toString().trim()
                    cell.clear()
                }
                else -> cell.append(c)
            }
        }
        if (escaped) cell.append('\\')
        cells += cell.toString().trim()
        return cells
    }

    /** 表头下面的分隔行：每格是 `---`，两头可以带 `:` 表示对齐。不是分隔行时为空。 */
    internal fun delimiter(line: String): List<MarkdownTable.Alignment>? {
        if ('|' !in line) return null
        return cells(line).map { cell ->
            if (!delimiterCell.matches(cell)) return null
            when (cell.startsWith(":") to cell.endsWith(":")) {
                true to true -> MarkdownTable.Alignment.Center
                true to false -> MarkdownTable.Alignment.Left
                false to true -> MarkdownTable.Alignment.Right
                else -> MarkdownTable.Alignment.None
            }
        }
    }

    private fun fitted(cells: List<String>, count: Int) = (cells + List(maxOf(0, count - cells.size)) { "" }).take(count)
}
