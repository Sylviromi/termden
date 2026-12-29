package dev.termden.mobile

import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.PickVisualMediaRequest
import androidx.activity.result.contract.ActivityResultContracts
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
    Column(Modifier.fillMaxSize()) {
        Bar {
            IconButton(onClick = { model.goHome() }) { Icon(Icons.AutoMirrored.Filled.ArrowBack, "Back") }
            Column(Modifier.weight(1f)) {
                Text(h?.name ?: "#$id", fontSize = 16.sp, fontWeight = FontWeight.SemiBold, maxLines = 1)
                val status = if (h?.exited == true) "exited" else h?.status
                val sub = if (h == null) "closed" else listOfNotNull(status, h.title, model.contextPercent?.let { "$it% context" }).joinToString(", ")
                Text(sub, color = p.subtext, fontSize = 12.sp, maxLines = 1, overflow = TextOverflow.Ellipsis)
            }
            LinkPill(model)
            IconButton(onClick = { menu = true }, enabled = h != null) { Icon(Icons.Default.MoreVert, "Agent menu") }
        }
        ErrorBanner(model)
        Chat(model, h, opened, Modifier.weight(1f)) { lightbox = it }
        model.prompt?.let { Ask(model, it) }
        Composer(model, id, h)
    }
    if (menu && h != null) HarnessMenu(model, h) { menu = false }
    lightbox?.let { key -> model.images[key]?.let { Lightbox(it) { lightbox = null } } }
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
        if (h?.status == "working") item { Text("Working...", color = p.blue, fontSize = 13.sp) }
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
 *  buttons, each typing what picks it. */
@Composable
private fun Ask(model: AppModel, prompt: Prompt) {
    val p = LocalPalette.current
    // Capped and scrollable: with the keyboard up too, the composer below
    // must always keep its spot rather than being pushed off screen.
    Column(
        Modifier.fillMaxWidth().heightIn(max = 280.dp).verticalScroll(rememberScrollState()).background(p.mantle).padding(10.dp),
        verticalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        Text("Waiting for your answer", color = p.yellow, fontSize = 13.sp, fontWeight = FontWeight.SemiBold)
        if (prompt.question.isNotBlank()) Text(
            prompt.question,
            Modifier.fillMaxWidth().heightIn(max = 160.dp).clip(RoundedCornerShape(8.dp)).background(p.base).verticalScroll(rememberScrollState()).padding(8.dp),
            fontFamily = FontFamily.Monospace, fontSize = 12.sp,
        )
        for (choice in prompt.choices) {
            Text(
                choice.label,
                Modifier.fillMaxWidth().heightIn(min = 44.dp).clip(RoundedCornerShape(12.dp)).background(p.surface0).clickable { model.pick(choice) }.padding(horizontal = 14.dp, vertical = 12.dp),
                fontSize = 15.sp,
            )
        }
    }
}

@OptIn(ExperimentalFoundationApi::class)
@Composable
private fun Composer(model: AppModel, id: Long, h: Harness?) {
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
    // One TextStyle for both the field and its placeholder: Text() otherwise
    // keeps the ambient line height when only fontSize is overridden, taller
    // than the field's own, so the empty box (placeholder shown) was taller
    // than the field once it had real text (placeholder gone) in it.
    val textStyle = TextStyle(color = p.text, fontSize = 15.sp)
    Column(Modifier.fillMaxWidth().background(p.mantle).padding(8.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
        for (a in files) Row(Modifier.clip(RoundedCornerShape(12.dp)).background(p.base).padding(start = 12.dp), verticalAlignment = Alignment.CenterVertically) {
            Text(a.name, Modifier.weight(1f, fill = false), fontSize = 13.sp, maxLines = 1, overflow = TextOverflow.Ellipsis)
            if (a.path == null) Text("uploading", Modifier.padding(start = 8.dp), color = p.subtext, fontSize = 12.sp)
            IconButton(onClick = { model.detach(id, a) }, Modifier.size(36.dp)) { Icon(Icons.Default.Close, "Remove ${a.name}", Modifier.size(18.dp)) }
        }
        Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.Bottom, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            Box {
                IconButton(onClick = { attachMenu = true }, Modifier.size(38.dp)) { Icon(Icons.Default.Add, "Attach") }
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
            BasicTextField(
                text, ::setText,
                Modifier.weight(1f).clip(RoundedCornerShape(12.dp)).background(p.base).padding(horizontal = 12.dp, vertical = 10.dp),
                textStyle = textStyle,
                cursorBrush = SolidColor(p.blue),
                maxLines = 6,
                keyboardOptions = KeyboardOptions(capitalization = KeyboardCapitalization.Sentences),
                decorationBox = { field ->
                    // Box, not bare siblings: without it, the empty placeholder's
                    // width could outsize the field's own, widening the box.
                    Box(Modifier.fillMaxWidth()) {
                        if (text.isEmpty()) Text("Message", style = textStyle.copy(color = p.overlay))
                        field()
                    }
                },
            )
            Box {
                Box(
                    // Same height as the text field's single-line box (15sp text + 10dp*2 padding).
                    Modifier.size(38.dp).clip(CircleShape).background(if (stopping) p.red else p.blue)
                        .combinedClickable(
                            onClick = {
                                if (stopping) model.interrupt()
                                else if (sendable) {
                                    model.say(text, interrupt = false)
                                    setText("")
                                }
                            },
                            // Holding Send offers to interrupt the agent first.
                            onLongClick = { if (sendable) menu = true },
                        ),
                    contentAlignment = Alignment.Center,
                ) {
                    if (stopping) Box(Modifier.size(13.dp).clip(RoundedCornerShape(2.dp)).background(p.crust))
                    // The glyph's own drawn shape sits left of its bounding box's
                    // centre; nudge right so it looks centred in the circle.
                    else Icon(Icons.AutoMirrored.Filled.Send, "Send, hold to interrupt", tint = p.crust, modifier = Modifier.size(20.dp).offset(x = 1.dp))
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
