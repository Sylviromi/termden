package dev.termden.mobile

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.List
import androidx.compose.material.icons.filled.Build
import androidx.compose.material.icons.filled.Check
import androidx.compose.material.icons.filled.Edit
import androidx.compose.material.icons.filled.KeyboardArrowDown
import androidx.compose.material.icons.filled.Person
import androidx.compose.material.icons.filled.PlayArrow
import androidx.compose.material.icons.filled.Search
import androidx.compose.material.icons.filled.Share
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.rotate
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp

// The agent's own steps (thinking, tool calls) as quiet cards, so the
// messages stay what stands out. Back-to-back steps share one card.

private val CARD = RoundedCornerShape(12.dp)

/** What a step does: thinking, or a tool's kind by its name. */
private fun kind(turn: Turn): String {
    if (turn.role == "thinking") return "thinking"
    val name = (turn.tool ?: "").lowercase()
    return when {
        name == "bash" || name.contains("shell") || name == "execute" -> "run"
        name in listOf("read", "list", "ls") -> "read"
        name in listOf("grep", "glob") || name.contains("search") -> "search"
        name in listOf("edit", "write", "multiedit", "notebookedit", "patch") -> "edit"
        name.startsWith("web") -> "web"
        name in listOf("task", "agent") -> "agent"
        name.startsWith("todo") -> "todo"
        else -> "other"
    }
}

/** An icon and a tint for a tool's kind. */
@Composable
private fun toolLook(turn: Turn): Pair<ImageVector, Color> {
    val p = LocalPalette.current
    val look = when (kind(turn)) {
        "run" -> Icons.Default.PlayArrow to p.green
        "read" -> Icons.AutoMirrored.Filled.List to p.blue
        "search" -> Icons.Default.Search to p.blue
        "edit" -> Icons.Default.Edit to p.yellow
        "web" -> Icons.Default.Share to p.mauve
        "agent" -> Icons.Default.Person to p.mauve
        "todo" -> Icons.Default.Check to p.green
        else -> Icons.Default.Build to p.overlay
    }
    return if (turn.error) look.first to p.red else look
}

@Composable
private fun ToolIcon(turn: Turn, size: Int) {
    val (icon, tint) = toolLook(turn)
    Box(
        Modifier.size(size.dp).clip(RoundedCornerShape((size / 3.5).dp)).background(tint.copy(alpha = 0.1f)),
        contentAlignment = Alignment.Center,
    ) { Icon(icon, null, Modifier.size((size * 0.6).dp), tint = tint.copy(alpha = 0.7f)) }
}

/** Three soft dots: the thinking mark, drawn rather than an emoji. */
@Composable
private fun ThinkingMark(size: Int) {
    val p = LocalPalette.current
    // In the same tinted square as a tool's icon.
    Row(
        Modifier.size(size.dp).clip(RoundedCornerShape((size / 3.5).dp)).background(p.mauve.copy(alpha = 0.1f)),
        horizontalArrangement = Arrangement.spacedBy(2.dp, Alignment.CenterHorizontally),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        for (a in listOf(0.8f, 0.55f, 0.3f)) Box(Modifier.size((size / 6).dp).clip(CircleShape).background(p.mauve.copy(alpha = a)))
    }
}

@Composable
private fun StepIcon(turn: Turn, size: Int) = if (turn.role == "thinking") ThinkingMark(size) else ToolIcon(turn, size)

@Composable
private fun Chevron(open: Boolean) {
    val p = LocalPalette.current
    Icon(Icons.Default.KeyboardArrowDown, if (open) "Close" else "Open", Modifier.size(18.dp).rotate(if (open) 180f else 0f), tint = p.overlay)
}

@Composable
private fun Detail(text: String) {
    val p = LocalPalette.current
    Text(
        text,
        Modifier.fillMaxWidth().heightIn(max = 300.dp).clip(RoundedCornerShape(8.dp)).background(p.crust).verticalScroll(rememberScrollState()).padding(8.dp),
        fontFamily = FontFamily.Monospace, fontSize = 11.sp, lineHeight = 16.sp, color = p.text,
    )
}

/** A step's own content, once opened: a tool's input and output, or the
 *  whole reasoning. */
@Composable
private fun StepDetail(turn: Turn) {
    if (turn.role == "thinking") Box(Modifier.padding(start = 2.dp)) { Markdown(turn.text, fontSize = 13) }
    else turn.detail?.let { Detail(it) }
}

private fun preview(text: String) = text.lines().map { it.trim() }.filter { it.isNotEmpty() }.joinToString(" ")

@Composable
private fun cardModifier(): Modifier {
    val p = LocalPalette.current
    return Modifier.widthIn(max = 300.dp).clip(CARD).background(p.base.copy(alpha = 0.45f))
}

/** A tool call on its own. */
@Composable
fun ToolBubble(turn: Turn, open: Boolean, onToggle: () -> Unit, extra: @Composable () -> Unit = {}) {
    val p = LocalPalette.current
    val canOpen = turn.detail != null
    Column(cardModifier().then(if (canOpen) Modifier.clickable(onClick = onToggle) else Modifier).padding(8.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            ToolIcon(turn, 22)
            Column(Modifier.weight(1f, fill = false)) {
                Text(turn.tool ?: "tool", fontSize = 12.sp, fontWeight = FontWeight.Medium, color = if (turn.error) p.red else p.overlay)
                Text(turn.text, color = p.overlay, fontSize = 11.sp, fontFamily = FontFamily.Monospace, maxLines = 1, overflow = TextOverflow.Ellipsis)
            }
            if (turn.error) Text("failed", color = p.red, fontSize = 11.sp, fontWeight = FontWeight.SemiBold)
            if (canOpen) Chevron(open)
        }
        if (open) StepDetail(turn)
        extra()
    }
}

/** The model's reasoning on its own: its first lines, all of it when opened. */
@Composable
fun ThinkingBubble(turn: Turn, open: Boolean, onToggle: () -> Unit) {
    val p = LocalPalette.current
    Column(
        Modifier.widthIn(max = 300.dp).clip(CARD).background(p.base.copy(alpha = 0.45f)).clickable(onClick = onToggle).padding(horizontal = 10.dp, vertical = 7.dp),
        verticalArrangement = Arrangement.spacedBy(4.dp),
    ) {
        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
            ThinkingMark(18)
            Text("Thinking", Modifier.weight(1f, fill = false), color = p.overlay, fontSize = 11.sp, fontWeight = FontWeight.SemiBold, letterSpacing = 0.3.sp)
            Chevron(open)
        }
        if (open) StepDetail(turn)
        else Text(preview(turn.text), color = p.subtext.copy(alpha = 0.85f), fontSize = 12.sp, fontStyle = FontStyle.Italic, maxLines = 2, overflow = TextOverflow.Ellipsis, lineHeight = 17.sp)
    }
}

/** Back-to-back steps (thinking and tool calls between two messages) as one
 *  card: closed, their icons and a count; opened, a short row each, and a
 *  row opens to its own content. `isOpen`/`toggle` take a key: the card's
 *  is "run", a row's its index. */
@Composable
fun StepsCard(steps: List<Turn>, isOpen: (String) -> Boolean, toggle: (String) -> Unit, extra: @Composable (Turn) -> Unit) {
    val p = LocalPalette.current
    val tools = steps.filter { it.role == "tool" }
    val thought = steps.any { it.role == "thinking" }
    val failed = tools.count { it.error }
    val title = listOfNotNull(
        "Thinking".takeIf { thought },
        when (tools.size) { 0 -> null; 1 -> "1 tool call"; else -> "${tools.size} tool calls" },
    ).joinToString(", ")
    val open = isOpen("run")
    Column(cardModifier().padding(8.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
        Row(Modifier.clickable { toggle("run") }, verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            // One icon per kind of step, in the order they came.
            val kinds = steps.distinctBy { kind(it) }.take(4)
            Row(horizontalArrangement = Arrangement.spacedBy(3.dp)) { for (k in kinds) StepIcon(k, 20) }
            Column(Modifier.weight(1f, fill = false)) {
                Text(title, fontSize = 12.sp, fontWeight = FontWeight.Medium, color = p.overlay)
                if (tools.isNotEmpty()) Text(tools.mapNotNull { it.tool }.distinct().joinToString(", "), color = p.overlay, fontSize = 11.sp, maxLines = 1, overflow = TextOverflow.Ellipsis)
            }
            if (failed > 0) Text("$failed failed", color = p.red, fontSize = 11.sp, fontWeight = FontWeight.SemiBold)
            Chevron(open)
        }
        if (open) {
            Box(Modifier.fillMaxWidth().height(1.dp).background(p.surface0.copy(alpha = 0.4f)))
            steps.forEachIndexed { i, step ->
                val key = "$i"
                val canOpen = step.role == "thinking" || step.detail != null
                Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
                    Row(
                        Modifier.then(if (canOpen) Modifier.clickable { toggle(key) } else Modifier).padding(vertical = 3.dp),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                    ) {
                        StepIcon(step, 18)
                        if (step.role == "thinking") {
                            Text("Thinking", color = p.overlay, fontSize = 12.sp, fontWeight = FontWeight.Medium)
                            Text(preview(step.text), Modifier.weight(1f, fill = false), color = p.overlay, fontSize = 12.sp, fontStyle = FontStyle.Italic, maxLines = 1, overflow = TextOverflow.Ellipsis)
                        } else {
                            Text(step.tool ?: "tool", color = if (step.error) p.red else p.overlay, fontSize = 12.sp, fontWeight = FontWeight.Medium)
                            Text(step.text, Modifier.weight(1f, fill = false), color = p.overlay, fontSize = 11.sp, fontFamily = FontFamily.Monospace, maxLines = 1, overflow = TextOverflow.Ellipsis)
                        }
                    }
                    if (isOpen(key)) StepDetail(step)
                    extra(step)
                }
            }
        }
    }
}
