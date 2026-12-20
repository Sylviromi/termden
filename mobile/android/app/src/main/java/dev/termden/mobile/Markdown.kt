package dev.termden.mobile

import androidx.compose.foundation.background
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.LinkAnnotation
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.TextLinkStyles
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextDecoration
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp

/** One block of the Markdown agents write. */
sealed interface Block {
    data class Para(val text: String) : Block
    data class Heading(val text: String) : Block
    data class Items(val items: List<String>) : Block
    data class Code(val text: String) : Block
}

private val HEADING = Regex("^#{1,6}\\s+(.*)")
private val ITEM = Regex("^\\s*(?:[-*]|\\d+[.)])\\s+(.*)")

/** Fenced code, headings, lists and paragraphs; the rest is plain text. */
fun blocks(text: String): List<Block> {
    val out = mutableListOf<Block>()
    var code: StringBuilder? = null
    var items: MutableList<String>? = null
    var para: StringBuilder? = null
    fun close() {
        items?.let { out += Block.Items(it) }
        para?.let { out += Block.Para(it.toString()) }
        items = null
        para = null
    }
    for (line in text.split("\n")) {
        if (line.trimStart().startsWith("```")) {
            if (code != null) {
                out += Block.Code(code.toString())
                code = null
            } else {
                close()
                code = StringBuilder()
            }
            continue
        }
        val open = code
        if (open != null) {
            if (open.isNotEmpty()) open.append('\n')
            open.append(line)
            continue
        }
        val heading = HEADING.find(line)
        val item = ITEM.find(line)
        when {
            line.isBlank() -> close()
            heading != null -> {
                close()
                out += Block.Heading(heading.groupValues[1])
            }
            item != null -> {
                para?.let { out += Block.Para(it.toString()) }
                para = null
                (items ?: mutableListOf<String>().also { items = it }).add(item.groupValues[1])
            }
            else -> {
                items?.let { out += Block.Items(it) }
                items = null
                (para?.append(' ') ?: StringBuilder().also { para = it }).append(line.trim())
            }
        }
    }
    code?.let { out.add(Block.Code(it.toString())) }
    close()
    return out
}

private val INLINE = Regex("`[^`]+`|\\*\\*[^*]+\\*\\*|https?://[^\\s`]+")

/** `code`, **bold** and bare links inside a line. */
@Composable
fun inline(text: String): AnnotatedString {
    val p = LocalPalette.current
    return remember(text, p) {
        buildAnnotatedString {
            var at = 0
            for (m in INLINE.findAll(text)) {
                append(text.substring(at, m.range.first))
                val v = m.value
                when {
                    v.startsWith("`") -> withStyle(SpanStyle(fontFamily = FontFamily.Monospace, fontSize = 13.sp, background = p.surface0)) { append(v.substring(1, v.length - 1)) }
                    v.startsWith("**") -> withStyle(SpanStyle(fontWeight = FontWeight.SemiBold)) { append(v.substring(2, v.length - 2)) }
                    else -> {
                        // Trailing punctuation is usually sentence, not URL.
                        val url = v.trimEnd('.', ',', ';', ':', '!', '?', ')')
                        val start = length
                        append(url)
                        addLink(LinkAnnotation.Url(url, TextLinkStyles(SpanStyle(color = p.blue, textDecoration = TextDecoration.Underline))), start, length)
                        append(v.substring(url.length))
                    }
                }
                at = m.range.last + 1
            }
            append(text.substring(at))
        }
    }
}

@Composable
fun CodeBlock(text: String) {
    val p = LocalPalette.current
    Text(
        text,
        Modifier.fillMaxWidth().clip(RoundedCornerShape(8.dp)).background(p.crust).horizontalScroll(rememberScrollState()).padding(10.dp),
        fontFamily = FontFamily.Monospace, fontSize = 12.sp, lineHeight = 17.sp, softWrap = false,
    )
}

@Composable
fun Markdown(text: String, fontSize: Int = 15) {
    val parsed = remember(text) { blocks(text) }
    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
        for (block in parsed) when (block) {
            is Block.Para -> Text(inline(block.text), fontSize = fontSize.sp, lineHeight = (fontSize * 1.45).sp)
            is Block.Heading -> Text(inline(block.text), fontSize = fontSize.sp, fontWeight = FontWeight.SemiBold)
            is Block.Code -> CodeBlock(block.text)
            is Block.Items -> Column(verticalArrangement = Arrangement.spacedBy(2.dp)) {
                for (item in block.items) Row {
                    Text("•", Modifier.padding(start = 4.dp, end = 8.dp), fontSize = fontSize.sp)
                    Text(inline(item), fontSize = fontSize.sp, lineHeight = (fontSize * 1.45).sp)
                }
            }
        }
    }
}
