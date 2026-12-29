package dev.termden.mobile

import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.PickVisualMediaRequest
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.animation.core.RepeatMode
import androidx.compose.animation.core.animateFloat
import androidx.compose.animation.core.infiniteRepeatable
import androidx.compose.animation.core.rememberInfiniteTransition
import androidx.compose.animation.core.tween
import androidx.compose.foundation.border
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.height
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.gestures.rememberTransformableState
import androidx.compose.foundation.gestures.transformable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material.icons.automirrored.filled.Send
import androidx.compose.material.icons.filled.Add
import androidx.compose.material.icons.filled.Close
import androidx.compose.material.icons.filled.MoreVert
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.drawWithContent
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.PathEffect
import androidx.compose.ui.graphics.Shape
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.graphics.drawOutline
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.KeyboardCapitalization
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties

/** What the chat lists, newest last: a turn, or 2+ back-to-back steps
 *  (thinking and tool calls between two messages), shown as one card. */
private sealed interface Entry {
    data class One(val turn: Turn) : Entry
    data class Steps(val turns: List<Turn>) : Entry
}

private val Turn.isStep get() = role == "tool" || role == "thinking"

private fun entries(turns: List<Turn>): List<Entry> {
    val out = mutableListOf<Entry>()
    var i = 0
    while (i < turns.size) {
        if (!turns[i].isStep) {
            out += Entry.One(turns[i++])
            continue
        }
        var j = i + 1
        while (j < turns.size && turns[j].isStep) j++
        out += if (j - i > 1) Entry.Steps(turns.subList(i, j)) else Entry.One(turns[i])
        i = j
    }
    return out
}

/** Which folds the user opened, by content: the list is rebuilt on change. */
private fun key(turn: Turn) = "${turn.role}|${turn.tool ?: ""}|${turn.text.take(200)}"

private fun entryKey(entry: Entry) = when (entry) {
    is Entry.One -> key(entry.turn)
    is Entry.Steps -> "steps|" + key(entry.turns.first())
}

@Composable
fun TileScreen(model: AppModel, id: Long) {
    val p = LocalPalette.current
    val h = model.harness(id)
    var menu by remember { mutableStateOf(false) }
    val opened = remember(id) { mutableStateMapOf<String, Boolean>() }
    var lightbox by remember { mutableStateOf<String?>(null) }
    val prompt = model.prompt
    // A choice that only opens a free-text reply gets its field in the
    // question card, which then stands in for the composer.
    val typed = prompt?.choices?.firstOrNull { it.typed }
    Column(Modifier.fillMaxSize()) {
        Bar {
            IconButton(onClick = { model.goHome() }) { Icon(Icons.AutoMirrored.Filled.ArrowBack, "Back") }
            Column(Modifier.weight(1f)) {
                Text(h?.name ?: "#$id", fontSize = 16.5.sp, fontWeight = FontWeight.Bold, maxLines = 1)
                val line = when {
                    h == null -> "Closed"
                    model.linkDown -> "Reconnecting..."
                    h.exited -> "Exited"
                    h.status == "needs-input" -> "Waiting for your answer"
                    else -> listOfNotNull(h.status.replaceFirstChar { it.uppercase() }, h.title).joinToString(", ")
                }
                Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                    Box(Modifier.size(8.dp).clip(CircleShape).background(if (h == null) p.overlay else if (model.linkDown) p.yellow else statusColor(h)))
                    Text(line, color = p.subtext, fontSize = 12.5.sp, maxLines = 1, overflow = TextOverflow.Ellipsis)
                }
            }
            model.contextPercent?.let { ContextRing(it) }
            IconButton(onClick = { menu = true }, enabled = h != null) { Icon(Icons.Default.MoreVert, "Agent menu") }
        }
        ErrorBanner(model)
        Chat(model, h, opened, Modifier.weight(1f)) { lightbox = it }
        if (prompt != null) Ask(model, h, prompt, typed)
        else if (h?.status == "working") Working()
        if (typed == null) Composer(model, id, h, if (prompt != null) "Or type an answer" else "Message ${h?.name ?: ""}".trim())
    }
    if (menu && h != null) HarnessMenu(model, h) { menu = false }
    lightbox?.let { key -> model.images[key]?.let { Lightbox(it) { lightbox = null } } }
}

/** How full the agent's context is, as a ring with the percentage in it. */
@Composable
private fun ContextRing(percent: Int) {
    val p = LocalPalette.current
    val color = if (percent >= 85) p.red else if (percent >= 70) p.yellow else p.blue
    Box(Modifier.size(34.dp).drawWithContent {
        val stroke = 3.dp.toPx()
        val inset = stroke / 2 + 1.dp.toPx()
        val arc = androidx.compose.ui.geometry.Size(size.width - inset * 2, size.height - inset * 2)
        val at = androidx.compose.ui.geometry.Offset(inset, inset)
        drawArc(p.surface0, 0f, 360f, false, at, arc, style = Stroke(stroke))
        drawArc(color, -90f, 360f * percent.coerceIn(0, 100) / 100f, false, at, arc, style = Stroke(stroke, cap = StrokeCap.Round))
        drawContent()
    }, contentAlignment = Alignment.Center) {
        Text("$percent", color = p.subtext, fontSize = 10.sp, fontWeight = FontWeight.Bold)
    }
}

/** Above the composer while the agent works. */
@Composable
private fun Working() {
    val p = LocalPalette.current
    val pulse = rememberInfiniteTransition(label = "working")
    Row(Modifier.fillMaxWidth().padding(horizontal = 14.dp, vertical = 6.dp), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(3.dp)) {
        for (i in 0..2) {
            val a by pulse.animateFloat(0.25f, 1f, infiniteRepeatable(tween(600, delayMillis = i * 150), RepeatMode.Reverse), label = "dot$i")
            Box(Modifier.size(5.dp).graphicsLayer { alpha = a }.clip(CircleShape).background(p.blue))
        }
        Text("Working", Modifier.padding(start = 7.dp), color = p.blue, fontSize = 13.sp, fontWeight = FontWeight.SemiBold)
    }
}

@Composable
private fun Chat(model: AppModel, h: Harness?, opened: MutableMap<String, Boolean>, modifier: Modifier, onImage: (String) -> Unit) {
    val p = LocalPalette.current
    // A queued prompt (typed while the agent was busy) is pinned to the
    // bottom in the order typed, tracking its real state, rather than
    // stranded wherever it fell chronologically.
    if (!model.chatLoaded) {
        LoadingScreen(modifier.fillMaxWidth())
        return
    }
    val list = entries(model.turns.filter { !it.queued })
    val queued = model.turns.filter { it.queued }
    val listState = rememberLazyListState()
    // Sending pins a fresh Pending instance; jump to the bottom (index 0,
    // reverseLayout) so what was just sent is not left off-screen below.
    LaunchedEffect(model.pending) { if (model.pending != null) listState.animateScrollToItem(0) }
    // Newest first in a reversed list: the chat stays anchored to the bottom,
    // and earlier turns load above without moving what is on screen.
    LazyColumn(modifier.fillMaxWidth(), state = listState, reverseLayout = true, contentPadding = PaddingValues(12.dp), verticalArrangement = Arrangement.spacedBy(12.dp, Alignment.Bottom)) {
        model.pending?.let { pending -> item { UserBubble(pending.text, if (pending.sent) null else Dash.Sending) } }
        items(queued.withIndex().toList().asReversed(), key = { (i, t) -> "queued|$i|${t.text}" }) { (_, t) -> UserBubble(t.text, Dash.Queued) }
        // Keyed by position (in oldest-first order, stable as new turns
        // append) and content, so a shrinking list (e.g. /clear) removes the
        // right rows instead of reusing slots for different turns.
        items(list.withIndex().toList().asReversed(), key = { (i, e) -> "$i|${entryKey(e)}" }) { (_, entry) ->
            when (entry) {
                is Entry.One -> TurnView(model, entry.turn, opened, onImage)
                is Entry.Steps -> {
                    // Keyed by the run's first step, so it stays open as more come in.
                    val base = "steps|" + key(entry.turns.first())
                    StepsCard(entry.turns, { opened["$base|$it"] == true }, { opened["$base|$it"] = opened["$base|$it"] != true }) { Images(model, it, onImage) }
                }
            }
        }
        if (model.turns.isEmpty() && model.pending == null) item { Text("No messages yet.", color = p.subtext, fontSize = 13.sp) }
        if (model.turns.size >= model.chatLimit) item {
            Box(Modifier.fillMaxWidth(), contentAlignment = Alignment.Center) {
                Text(
                    "Load earlier messages",
                    Modifier.clip(RoundedCornerShape(12.dp)).clickable { model.loadEarlier() }.padding(horizontal = 14.dp, vertical = 8.dp),
                    color = p.subtext, fontSize = 13.sp,
                )
            }
        }
    }
}

/** A dashed outline following `shape`, for a bubble that has not sent yet. */
private fun Modifier.dashedBorder(color: Color, width: Dp, shape: Shape, on: Float, off: Float) = drawWithContent {
    drawContent()
    val outline = shape.createOutline(size, layoutDirection, this)
    drawOutline(outline, color = color, style = Stroke(width.toPx(), pathEffect = PathEffect.dashPathEffect(floatArrayOf(on, off))))
}

/** Not sent yet (tight blue dashes), or queued behind a busy agent (wider,
 *  dimmer dashes) — no label text, so the bubble does not resize as either
 *  state resolves into a real message. */
private enum class Dash { Sending, Queued }

@Composable
private fun UserBubble(text: String, dash: Dash? = null) {
    val p = LocalPalette.current
    val shape = RoundedCornerShape(16.dp, 16.dp, 6.dp, 16.dp)
    Box(Modifier.fillMaxWidth(), contentAlignment = Alignment.CenterEnd) {
        Column(
            Modifier.widthIn(max = 320.dp).clip(shape)
                .then(
                    when (dash) {
                        Dash.Sending -> Modifier.dashedBorder(p.blue, 1.5.dp, shape, 4f, 4f)
                        Dash.Queued -> Modifier.dashedBorder(p.subtext, 1.5.dp, shape, 8f, 6f)
                        null -> Modifier.background(p.surface0)
                    },
                )
                .padding(horizontal = 13.dp, vertical = 10.dp),
            horizontalAlignment = Alignment.End,
        ) {
            Text(text, fontSize = 15.sp)
        }
    }
}

@Composable
private fun TurnView(model: AppModel, turn: Turn, opened: MutableMap<String, Boolean>, onImage: (String) -> Unit) {
    val p = LocalPalette.current
    val k = key(turn)
    when (turn.role) {
        "user" -> Column(horizontalAlignment = Alignment.End, modifier = Modifier.fillMaxWidth()) {
            UserBubble(turn.text)
            Images(model, turn, onImage)
        }
        "thinking" -> ThinkingBubble(turn, opened[k] == true) { opened[k] = opened[k] != true }
        "tool" -> ToolBubble(turn, opened[k] == true, { opened[k] = opened[k] != true }) { Images(model, turn, onImage) }
        else -> {
            // A long answer shows its first lines; "Show more" opens the rest.
            var overflow by remember(k) { mutableStateOf(false) }
            val expanded = opened[k] == true
            Column(Modifier.fillMaxWidth().clip(RoundedCornerShape(16.dp, 16.dp, 16.dp, 6.dp)).background(p.base).padding(horizontal = 13.dp, vertical = 10.dp)) {
                AnswerPreview(turn.text, expanded) { overflow = it }
                if (overflow && !expanded) {
                    Text("Show more", Modifier.clickable { opened[k] = true }.padding(top = 2.dp), color = p.blue, fontSize = 12.sp, fontWeight = FontWeight.SemiBold)
                }
                Images(model, turn, onImage)
            }
        }
    }
}

/** The answer in full once `expanded`; otherwise just its first block
 *  (paragraph, heading, list or code), capped to four lines or items, with
 *  the rest reported as cut. A flat pixel cutoff across the whole rendered
 *  markdown landed mid-line as often as not, since headings, lists and code
 *  each have their own line height; a block never does, and `Text`'s own
 *  `maxLines` always breaks on a whole line within one. */
@Composable
private fun AnswerPreview(text: String, expanded: Boolean, onOverflow: (Boolean) -> Unit) {
    val parsed = remember(text) { blocks(text) }
    if (expanded) {
        Markdown(text)
        return
    }
    var cut = parsed.size > 1
    when (val first = parsed.firstOrNull()) {
        null -> onOverflow(cut)
        is Block.Para -> Text(
            inline(first.text), fontSize = 15.sp, lineHeight = (15 * 1.45).sp, maxLines = 4,
            overflow = TextOverflow.Ellipsis,
            onTextLayout = { onOverflow(cut || it.hasVisualOverflow) },
        )
        is Block.Heading -> Text(
            inline(first.text), fontSize = 15.sp, fontWeight = FontWeight.SemiBold, maxLines = 4,
            overflow = TextOverflow.Ellipsis,
            onTextLayout = { onOverflow(cut || it.hasVisualOverflow) },
        )
        is Block.Code -> {
            val lines = first.text.lines()
            CodeBlock(lines.take(4).joinToString("\n"))
            onOverflow(cut || lines.size > 4)
        }
        is Block.Items -> {
            Column(verticalArrangement = Arrangement.spacedBy(2.dp)) {
                for (item in first.items.take(4)) Row {
                    Text("•", Modifier.padding(start = 4.dp, end = 8.dp), fontSize = 15.sp)
                    Text(inline(item), fontSize = 15.sp, maxLines = 1, overflow = TextOverflow.Ellipsis)
                }
            }
            onOverflow(cut || first.items.size > 4)
        }
    }
}

@Composable
private fun Images(model: AppModel, turn: Turn, onImage: (String) -> Unit) {
    val p = LocalPalette.current
    for (k in turn.images) {
        LaunchedEffect(k) { model.image(k) }
        val bitmap = model.images[k]
        if (bitmap != null) Image(
            bitmap, "Image",
            Modifier.padding(top = 8.dp).heightIn(max = 360.dp).clip(RoundedCornerShape(8.dp)).background(p.crust).clickable { onImage(k) },
            contentScale = ContentScale.Fit,
        )
    }
}

/** A question or permission prompt waiting on the agent: its choices as
 *  numbered buttons, each typing what picks it, and for a choice that only
 *  opens a free-text reply, a field in the card that answers with it. */
@Composable
private fun Ask(model: AppModel, h: Harness?, prompt: Prompt, typed: Choice?) {
    val p = LocalPalette.current
    val name = h?.name ?: "The agent"
    var text by remember(prompt) { mutableStateOf("") }
    val picks = prompt.choices.filter { !it.typed }
    // Capped and scrollable: with the keyboard up too, the field must keep
    // its spot rather than being pushed off screen.
    Column(
        Modifier.padding(start = 10.dp, end = 10.dp, bottom = if (typed != null) 10.dp else 0.dp).fillMaxWidth().clip(RoundedCornerShape(20.dp)).background(p.base)
            .border(1.dp, p.yellow.copy(alpha = 0.35f), RoundedCornerShape(20.dp)).padding(12.dp),
        verticalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        Column(Modifier.heightIn(max = 320.dp).verticalScroll(rememberScrollState()), verticalArrangement = Arrangement.spacedBy(8.dp)) {
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                Icon(Glyphs.Help, null, Modifier.size(18.dp), tint = p.yellow)
                Text("$name asks", color = p.yellow, fontSize = 12.5.sp, fontWeight = FontWeight.Bold)
            }
            if (prompt.question.isNotBlank()) Text(
                prompt.question,
                Modifier.fillMaxWidth().heightIn(max = 160.dp).clip(RoundedCornerShape(8.dp)).background(p.crust).verticalScroll(rememberScrollState()).padding(horizontal = 10.dp, vertical = 8.dp),
                fontFamily = FontFamily.Monospace, fontSize = 12.sp,
            )
            picks.forEachIndexed { i, choice ->
                // The first choice is what Enter would pick on the PC.
                val first = i == 0
                Row(
                    Modifier.fillMaxWidth().heightIn(min = 46.dp).graphicsLayer { alpha = if (text.isNotBlank()) 0.4f else 1f }.clip(RoundedCornerShape(14.dp))
                        .background(if (first) p.yellow else p.surface0).clickable { model.pick(choice) }.padding(horizontal = 12.dp, vertical = 10.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(10.dp),
                ) {
                    Box(Modifier.size(22.dp).clip(CircleShape).background(if (first) p.crust.copy(alpha = 0.12f) else p.surface1), contentAlignment = Alignment.Center) {
                        Text("${i + 1}", color = if (first) p.crust else p.text, fontSize = 12.sp, fontWeight = FontWeight.Bold)
                    }
                    Text(choice.label, color = if (first) p.crust else p.text, fontSize = 14.5.sp, fontWeight = FontWeight.SemiBold)
                }
            }
        }
        if (typed != null) {
            val label = typed.label.lowercase()
            val hint = when {
                label.contains("tell") || label.contains("differently") -> "or say no, with what to do instead"
                label.contains("chat") -> "or reply to $name"
                else -> "or answer in your own words"
            }
            Row(Modifier.padding(top = 2.dp), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                Box(Modifier.weight(1f).height(1.dp).background(p.surface1))
                Text(hint, color = p.subtext, fontSize = 12.sp, fontWeight = FontWeight.SemiBold)
                Box(Modifier.weight(1f).height(1.dp).background(p.surface1))
            }
            val placeholder = if (label.contains("tell") || label.contains("differently")) "Tell $name what to do" else "Type an answer"
            Field(text, { text = it }, placeholder, Modifier.fillMaxWidth().clip(RoundedCornerShape(22.dp)).background(p.crust)
                .border(1.5.dp, if (text.isNotBlank()) p.yellow else p.surface1, RoundedCornerShape(22.dp)).padding(4.dp)) {
                SendButton(if (text.isNotBlank()) p.yellow else p.surface0, if (text.isNotBlank()) p.crust else p.overlay) {
                    if (text.isNotBlank()) {
                        model.answer(typed, text)
                        text = ""
                    }
                }
            }
        }
    }
}

/** The message box: text, with optional buttons before and after it, in
 *  one rounded field. */
@Composable
private fun Field(text: String, onChange: (String) -> Unit, placeholder: String, modifier: Modifier, leading: @Composable () -> Unit = {}, trailing: @Composable () -> Unit) {
    val p = LocalPalette.current
    // One TextStyle for both the field and its placeholder: Text() otherwise
    // keeps the ambient line height when only fontSize is overridden, taller
    // than the field's own, so the empty box (placeholder shown) was taller
    // than the field once it had real text (placeholder gone) in it.
    val textStyle = TextStyle(color = p.text, fontSize = 15.sp)
    Row(modifier, verticalAlignment = Alignment.Bottom, horizontalArrangement = Arrangement.spacedBy(4.dp)) {
        leading()
        BasicTextField(
            text, onChange,
            Modifier.weight(1f).padding(start = 8.dp, top = 10.dp, bottom = 10.dp),
            textStyle = textStyle,
            cursorBrush = SolidColor(p.blue),
            maxLines = 6,
            keyboardOptions = KeyboardOptions(capitalization = KeyboardCapitalization.Sentences),
            decorationBox = { field ->
                // Box, not bare siblings: without it, the empty placeholder's
                // width could outsize the field's own, widening the box.
                Box(Modifier.fillMaxWidth()) {
                    if (text.isEmpty()) Text(placeholder, style = textStyle.copy(color = p.overlay), maxLines = 1, overflow = TextOverflow.Ellipsis)
                    field()
                }
            },
        )
        trailing()
    }
}

@Composable
private fun SendButton(bg: Color, fg: Color, stop: Boolean = false, onLongClick: (() -> Unit)? = null, onClick: () -> Unit) = SendBox(bg, onClick, onLongClick) {
    if (stop) Box(Modifier.size(13.dp).clip(RoundedCornerShape(2.dp)).background(fg))
    // The glyph's own drawn shape sits left of its bounding box's centre;
    // nudge right so it looks centred in the circle.
    else Icon(Icons.AutoMirrored.Filled.Send, if (onLongClick != null) "Send, hold to interrupt" else "Send", tint = fg, modifier = Modifier.size(19.dp).offset(x = 1.dp))
}

@OptIn(ExperimentalFoundationApi::class)
@Composable
private fun SendBox(bg: Color, onClick: () -> Unit, onLongClick: (() -> Unit)?, content: @Composable () -> Unit) {
    // Same height as the field's single line (15sp text + 10dp*2 padding).
    Box(
        Modifier.size(40.dp).clip(CircleShape).background(bg).combinedClickable(onClick = onClick, onLongClick = onLongClick),
        contentAlignment = Alignment.Center,
    ) { content() }
}

@Composable
private fun Composer(model: AppModel, id: Long, h: Harness?, placeholder: String) {
    val p = LocalPalette.current
    // Kept in the model, not just here, so leaving the tile and coming back
    // does not drop what was typed but not sent.
    var text by remember(id) { mutableStateOf(model.drafts[id] ?: "") }
    fun setText(it: String) {
        text = it
        if (it.isEmpty()) model.drafts.remove(id) else model.drafts[id] = it
    }
    var menu by remember { mutableStateOf(false) }
    var attachMenu by remember { mutableStateOf(false) }
    val files = model.attachments[id].orEmpty()
    val uploading = files.any { it.path == null }
    val sendable = (text.isNotBlank() || files.isNotEmpty()) && !uploading
    val photo = rememberLauncherForActivityResult(ActivityResultContracts.PickVisualMedia()) { it?.let(model::attach) }
    val document = rememberLauncherForActivityResult(ActivityResultContracts.OpenDocument()) { it?.let(model::attach) }
    // With nothing typed, the button stops a working agent instead.
    val stopping = text.isBlank() && files.isEmpty() && h?.status == "working"
    Column(Modifier.fillMaxWidth().padding(start = 10.dp, end = 10.dp, top = 6.dp, bottom = 10.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
        if (files.isNotEmpty()) Row(Modifier.horizontalScroll(rememberScrollState()), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            for (a in files) Row(Modifier.clip(RoundedCornerShape(12.dp)).background(p.base).padding(start = 10.dp), verticalAlignment = Alignment.CenterVertically) {
                Icon(Glyphs.Attach, null, Modifier.size(16.dp), tint = p.subtext)
                Text(a.name, Modifier.padding(start = 6.dp).widthIn(max = 180.dp), fontSize = 12.5.sp, maxLines = 1, overflow = TextOverflow.Ellipsis)
                if (a.path == null) Text("uploading", Modifier.padding(start = 6.dp), color = p.subtext, fontSize = 11.5.sp)
                IconButton(onClick = { model.detach(id, a) }, Modifier.size(34.dp)) { Icon(Icons.Default.Close, "Remove ${a.name}", Modifier.size(16.dp), tint = p.overlay) }
            }
        }
        Field(text, ::setText, placeholder, Modifier.fillMaxWidth().clip(RoundedCornerShape(24.dp)).background(p.base).padding(4.dp), leading = {
            Box {
                IconButton(onClick = { attachMenu = true }, Modifier.size(40.dp)) { Icon(Glyphs.Attach, "Attach", tint = p.subtext) }
                DropdownMenu(attachMenu, { attachMenu = false }, containerColor = p.surface0) {
                    DropdownMenuItem({ Text("Photo") }, onClick = {
                        attachMenu = false
                        photo.launch(PickVisualMediaRequest(ActivityResultContracts.PickVisualMedia.ImageOnly))
                    })
                    DropdownMenuItem({ Text("Document") }, onClick = {
                        attachMenu = false
                        document.launch(arrayOf("*/*"))
                    })
                }
            }
        }) {
            Box {
                SendButton(
                    if (stopping) p.red else if (sendable) p.blue else p.surface0,
                    if (stopping || sendable) p.crust else p.overlay,
                    stop = stopping,
                    // Holding Send offers to interrupt the agent first.
                    onLongClick = { if (sendable) menu = true },
                ) {
                    if (stopping) model.interrupt()
                    else if (sendable) {
                        model.say(text, interrupt = false)
                        setText("")
                    }
                }
                DropdownMenu(menu, { menu = false }, containerColor = p.surface0) {
                    DropdownMenuItem({ Text("Interrupt and send", fontWeight = FontWeight.SemiBold) }, onClick = {
                        menu = false
                        model.say(text, interrupt = true)
                        setText("")
                    })
                }
            }
        }
    }
}

/** An image full screen: pinch to zoom, drag to pan, tap to close. */
@Composable
private fun Lightbox(bitmap: androidx.compose.ui.graphics.ImageBitmap, onClose: () -> Unit) {
    var scale by remember { mutableStateOf(1f) }
    var offset by remember { mutableStateOf(androidx.compose.ui.geometry.Offset.Zero) }
    val state = rememberTransformableState { zoom, pan, _ ->
        scale = (scale * zoom).coerceIn(1f, 6f)
        offset = if (scale > 1f) offset + pan else androidx.compose.ui.geometry.Offset.Zero
    }
    Dialog(onClose, DialogProperties(usePlatformDefaultWidth = false)) {
        Box(
            Modifier.fillMaxSize().background(androidx.compose.ui.graphics.Color.Black.copy(alpha = 0.92f))
                .pointerInput(Unit) { detectTapGestures(onTap = { onClose() }, onDoubleTap = { scale = 1f; offset = androidx.compose.ui.geometry.Offset.Zero }) }
                .transformable(state),
            contentAlignment = Alignment.Center,
        ) {
            Image(
                bitmap, "Image",
                Modifier.fillMaxWidth().graphicsLayer(scaleX = scale, scaleY = scale, translationX = offset.x, translationY = offset.y),
                contentScale = ContentScale.Fit,
            )
        }
    }
}
