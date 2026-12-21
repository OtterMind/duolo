package io.duolo.app.core

/**
 * What an agent asks, read off the bottom of its terminal when Duolo can't tell (the overview has only its `screen`):
 * the question and its numbered options, for the phone to show and answer with a tap (it presses that number)
 * instead of the whole screen. Rules in mobile/contract/behavior.json (`screenChoices`), the same on iOS.
 */
data class ScreenChoices(
    /** The lines before the options; with no options, the screen's lines. */
    val question: List<String>,
    val options: List<Option>,
    /** What comes after the options (the agent's own hints for its keys). */
    val footer: List<String>,
) {
    /** [key] is the digit to press; [detail] its description, the lines under it; [current]: marked as selected (❯). */
    data class Option(val key: String, val text: String, val detail: List<String>, val current: Boolean)

    companion object {
        fun read(screen: String): ScreenChoices {
            val lines = screen.split("\n").mapNotNull(::unboxed)
            // After the last rule that has options after it: the conversation above it isn't the question.
            var start = 0
            for ((i, line) in lines.withIndex()) {
                if (isRule(line) && lines.drop(i + 1).any { option(it) != null }) start = i + 1
            }
            val part = lines.drop(start)
            val first = part.indexOfFirst { option(it) != null }
            if (first < 0) return ScreenChoices(part.map { it.trim() }.filter { it.isNotEmpty() }, emptyList(), emptyList())
            val question = part.take(first).map { it.trim() }.filter { it.isNotEmpty() }
            val options = mutableListOf<Option>()
            val footer = mutableListOf<String>()
            var column = 0
            var ended = false
            for (line in part.drop(first)) {
                val text = line.trim()
                val found = if (ended) null else option(line)
                when {
                    ended -> if (text.isNotEmpty()) footer += text
                    found != null -> {
                        column = found.column
                        options += Option(found.key, found.text, emptyList(), found.current)
                    }
                    text.isEmpty() -> {}
                    line.takeWhile { it.isWhitespace() }.length > column -> {
                        val last = options.removeAt(options.size - 1)
                        options += last.copy(detail = last.detail + text)
                    }
                    else -> {
                        ended = true
                        footer += text
                    }
                }
            }
            return ScreenChoices(question, options, footer)
        }

        /** A line without a box's sides; null for its top and bottom borders. */
        private fun unboxed(raw: String): String? {
            if (raw.trim().firstOrNull()?.let { it in "╭╰┌└┏┗╔╚" } == true) return null
            var line = raw.trimEnd()
            val lead = line.takeWhile { it.isWhitespace() }
            if (line.getOrNull(lead.length)?.let { it in SIDES } == true) line = lead + " " + line.substring(lead.length + 1)
            line = line.trimEnd()
            if (line.lastOrNull()?.let { it in SIDES } == true) line = line.dropLast(1).trimEnd()
            return line
        }

        /** A box's sides: light, heavy and double. */
        private const val SIDES = "│┃║"

        private fun isRule(line: String): Boolean {
            val text = line.trim()
            return text.length >= 8 && text.all { it in "─━═" }
        }

        private class Found(val column: Int, val key: String, val text: String, val current: Boolean)

        /** `❯ 1. Yes`: the digit's column, the digit, its text, and whether it is marked. */
        private fun option(line: String): Found? {
            var i = 0
            while (i < line.length && line[i].isWhitespace()) i++
            var current = false
            if (i < line.length && line[i] in "❯>›") {
                current = true
                i++
                while (i < line.length && line[i].isWhitespace()) i++
            }
            if (i + 2 >= line.length || line[i] !in '1'..'9' || (line[i + 1] != '.' && line[i + 1] != ')') || !line[i + 2].isWhitespace()) {
                return null
            }
            val text = line.substring(i + 2).trim()
            return if (text.isEmpty()) null else Found(i, line[i].toString(), text, current)
        }
    }
}
