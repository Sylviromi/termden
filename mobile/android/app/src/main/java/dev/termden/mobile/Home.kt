@file:OptIn(ExperimentalMaterial3ExpressiveApi::class)

package dev.termden.mobile

import androidx.compose.animation.core.FastOutSlowInEasing
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.tween
import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.GenericShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.KeyboardArrowRight
import androidx.compose.material.icons.filled.Add
import androidx.compose.material.icons.filled.Check
import androidx.compose.material.icons.filled.Close
import androidx.compose.material.icons.filled.Email
import androidx.compose.material.icons.filled.MoreVert
import androidx.compose.material.icons.filled.Notifications
import androidx.compose.material.icons.filled.Settings
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.ExperimentalMaterial3ExpressiveApi
import androidx.compose.material3.LinearWavyProgressIndicator
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.Switch
import androidx.compose.material3.SwitchDefaults
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.rotate
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Rect
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.graphics.lerp
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.window.Popup
import androidx.compose.ui.window.PopupProperties
import kotlin.math.hypot

private val KINDS = listOf("claude" to "Claude", "opencode" to "opencode")

/** Most urgent first: waiting on you, failed, working, idle, exited. */
private fun rank(h: Harness) = when {
    h.exited -> 4
    h.status == "needs-input" -> 0
    h.status == "error" -> 1
    h.status == "working" -> 2
    else -> 3
}

private val Harness.waiting get() = !exited && status == "needs-input"

@Composable
fun HomeScreen(model: AppModel) {
    val p = LocalPalette.current
    var menu by remember { mutableStateOf<Harness?>(null) }
    // Put away (unloaded) or empty workspaces fold into the Put away chip;
    // tapping one there loads it. New workspaces come from the Home agent.
    val shown = model.workspaces.filter { !it.unloaded && (it.agents.isNotEmpty() || it.id == model.active) }
    val away = model.workspaces.filter { it !in shown }
    // A chip whose workspace went away falls back to All.
    val filter = model.homeFilter.takeIf { f -> f == null || (f == AppModel.AWAY && away.isNotEmpty()) || shown.any { it.id == f } }
    var plusOpen by remember { mutableStateOf(false) }
    val reveal by animateFloatAsState(if (plusOpen) 1f else 0f, tween(if (plusOpen) 300 else 220, easing = FastOutSlowInEasing), label = "plus")
    Box(Modifier.fillMaxSize()) {
        Column(Modifier.fillMaxSize()) {
            HomeHeader(model, shown)
            ErrorBanner(model)
            if (!model.stateLoaded) {
                // Offered even while the PC is out of reach.
                if (model.updateBuild != null) Box(Modifier.padding(horizontal = 14.dp)) { UpdateCard(model) }
                LoadingScreen()
                return@Column
            }
            Row(Modifier.fillMaxWidth().padding(start = 14.dp, end = 10.dp, bottom = 6.dp), verticalAlignment = Alignment.CenterVertically) {
                LazyRow(Modifier.weight(1f), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    item { FilterChip("All", filter == null, count = shown.sumOf { it.agents.size }) { model.homeFilter = null } }
                    items(shown, key = { it.id }) { ws ->
                        var chipMenu by remember { mutableStateOf(false) }
                        Box {
                            FilterChip(
                                ws.name, filter == ws.id,
                                count = ws.agents.size.takeIf { filter == ws.id },
                                waiting = filter != ws.id && ws.agents.any { it.waiting },
                                onLongClick = { chipMenu = true },
                            ) { model.homeFilter = ws.id }
                            DropdownMenu(chipMenu, { chipMenu = false }, containerColor = p.surface0) {
                                DropdownMenuItem({ Text("Put away ${ws.name}") }, onClick = { chipMenu = false; model.putAway(ws.id) })
                            }
                        }
                    }
                    if (away.isNotEmpty()) item { FilterChip("Put away", filter == AppModel.AWAY, icon = true) { model.homeFilter = AppModel.AWAY } }
                }
                // The + adds to the chosen workspace; on All each section has its own.
                val ws = shown.firstOrNull { it.id == filter }
                if (ws != null) Box(Modifier.padding(start = 8.dp)) {
                    Box(
                        Modifier.size(36.dp).clip(CircleShape).background(p.blue).clickable { plusOpen = true },
                        contentAlignment = Alignment.Center,
                    ) { Icon(Icons.Default.Add, "Add an agent to ${ws.name}", tint = p.crust) }
                    if (plusOpen || reveal > 0f) AddMenu(ws, reveal, onDismiss = { plusOpen = false }) { kind ->
                        plusOpen = false
                        model.add(kind, ws.id)
                    }
                }
            }
            when (filter) {
                null -> AllAgents(model, shown, onMenu = { menu = it })
                AppModel.AWAY -> PutAway(model, away)
                else -> shown.firstOrNull { it.id == filter }?.let { ws ->
                    LazyColumn(Modifier.fillMaxSize(), contentPadding = PaddingValues(start = 14.dp, end = 14.dp, top = 4.dp, bottom = 24.dp)) {
                        if (ws.agents.isEmpty()) item { Text("No agents yet. The + starts one.", Modifier.padding(6.dp), color = p.subtext, fontSize = 13.sp) }
                        else item { Group(ws.agents.sortedBy(::rank)) { AgentRow(model, it, onMenu = { menu = it }) } }
                    }
                }
            }
        }
        // Dims the screen behind the + menu (the menu itself is a popup).
        if (reveal > 0f) Box(Modifier.fillMaxSize().graphicsLayer { alpha = reveal * 0.35f }.background(Color.Black))
    }
    menu?.let { h -> HarnessMenu(model, h) { menu = null } }
    if (model.updateOpen && model.updateBuild != null) UpdateSheet(model) { model.updateOpen = false }
}

/** The PC's name, whether the link is up, and the Settings button (with a
 *  dot while an update waits). */
@Composable
private fun HomeHeader(model: AppModel, shown: List<Workspace>) {
    val p = LocalPalette.current
    Row(Modifier.fillMaxWidth().height(64.dp).padding(start = 18.dp, end = 6.dp), verticalAlignment = Alignment.CenterVertically) {
        Column(Modifier.weight(1f)) {
            Text(model.host, fontSize = 21.sp, fontWeight = FontWeight.Bold, maxLines = 1, overflow = TextOverflow.Ellipsis)
            val working = shown.sumOf { ws -> ws.agents.count { !it.exited && it.status == "working" } }
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                Box(Modifier.size(8.dp).clip(CircleShape).background(if (model.linkDown) p.yellow else p.green))
                Text(
                    if (model.linkDown) model.linkDownText else if (working > 0) "Connected, $working working" else "Connected",
                    color = p.subtext, fontSize = 12.5.sp,
                )
            }
        }
        IconButton(onClick = { model.openResults() }) { Icon(Glyphs.Gallery, "Results", tint = p.subtext) }
        Box {
            IconButton(onClick = { model.openSettings() }) { Icon(Icons.Default.Settings, "Settings", tint = p.subtext) }
            if (model.updateBuild != null) Box(Modifier.align(Alignment.TopEnd).padding(top = 9.dp, end = 9.dp).size(8.dp).clip(CircleShape).background(p.green))
        }
    }
}

@OptIn(ExperimentalFoundationApi::class)
@Composable
private fun FilterChip(
    label: String,
    selected: Boolean,
    count: Int? = null,
    waiting: Boolean = false,
    icon: Boolean = false,
    onLongClick: (() -> Unit)? = null,
    onClick: () -> Unit,
) {
    val p = LocalPalette.current
    val fg = if (selected) p.crust else p.subtext
    Row(
        Modifier.clip(RoundedCornerShape(18.dp)).background(if (selected) p.blue else p.base)
            .combinedClickable(onClick = onClick, onLongClick = onLongClick).heightIn(min = 36.dp).padding(horizontal = 14.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        if (icon) Icon(Glyphs.Archive, null, Modifier.size(15.dp), tint = fg)
        Text(label, color = fg, fontSize = 13.5.sp, fontWeight = FontWeight.SemiBold, maxLines = 1)
        count?.let { Text("$it", color = fg.copy(alpha = 0.75f), fontSize = 11.5.sp, fontWeight = FontWeight.SemiBold) }
        if (waiting) Box(Modifier.size(7.dp).clip(CircleShape).background(p.yellow))
    }
}

/** The + menu, grown out of the + itself: a circle spreading from the
 *  button's centre, the + turning into the panel's × as it does. */
@Composable
private fun AddMenu(ws: Workspace, t: Float, onDismiss: () -> Unit, onPick: (String) -> Unit) {
    val p = LocalPalette.current
    val density = LocalDensity.current
    val button = with(density) { 36.dp.toPx() }
    val shape = GenericShape { size, _ ->
        val centre = Offset(size.width - button / 2, button / 2)
        val r = button / 2 + t * hypot(size.width, size.height)
        addOval(Rect(centre, r))
    }
    // Its top-right corner sits on the button's, so the × covers the +.
    Popup(alignment = Alignment.TopEnd, onDismissRequest = onDismiss, properties = PopupProperties(focusable = true)) {
        Column(Modifier.width(220.dp).graphicsLayer { clip = true; this.shape = shape }.clip(RoundedCornerShape(20.dp)).background(p.surface0).padding(bottom = 6.dp)) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                Text(
                    "ADD TO ${ws.name.uppercase()}", Modifier.weight(1f).padding(start = 14.dp).alpha(((t - 0.3f) * 3).coerceIn(0f, 1f)),
                    color = p.overlay, fontSize = 11.5.sp, fontWeight = FontWeight.Bold, letterSpacing = 0.5.sp, maxLines = 1, overflow = TextOverflow.Ellipsis,
                )
                Box(
                    Modifier.size(36.dp).clip(CircleShape).background(lerp(p.blue, p.surface0, t)).clickable(onClick = onDismiss),
                    contentAlignment = Alignment.Center,
                ) { Icon(Icons.Default.Add, "Close", Modifier.rotate(45f * t), tint = lerp(p.crust, p.blue, t)) }
            }
            KINDS.forEachIndexed { i, (kind, label) ->
                val shown = ((t - 0.45f - i * 0.15f) * 3).coerceIn(0f, 1f)
                Row(
                    Modifier.fillMaxWidth().alpha(shown).offset(y = ((1 - shown) * -6).dp).clickable { onPick(kind) }.padding(horizontal = 14.dp, vertical = 9.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(12.dp),
                ) {
                    KindMark(kind, 28)
                    Text(label, fontSize = 14.5.sp, fontWeight = FontWeight.SemiBold)
                }
            }
        }
    }
}

/** All: the update card, what waits on you, then each workspace. */
@Composable
private fun AllAgents(model: AppModel, shown: List<Workspace>, onMenu: (Harness) -> Unit) {
    val p = LocalPalette.current
    val waiting = shown.flatMap { ws -> ws.agents.filter { it.waiting }.map { ws to it } }
    LazyColumn(Modifier.fillMaxSize(), contentPadding = PaddingValues(start = 14.dp, end = 14.dp, top = 4.dp, bottom = 24.dp)) {
        if (model.updateBuild != null) item(key = "update") { UpdateCard(model) }
        if (waiting.isNotEmpty()) {
            item(key = "needs") { SectionLabel("Needs you", waiting.size, p.yellow) }
            items(waiting, key = { "need${it.second.id}" }) { (ws, h) -> NeedsYou(model, ws, h) }
        }
        for (ws in shown) {
            item(key = "ws${ws.id}") {
                var add by remember { mutableStateOf(false) }
                var more by remember { mutableStateOf(false) }
                SectionLabel(ws.name, ws.agents.size) {
                    Box {
                        IconButton(onClick = { add = true }, Modifier.size(32.dp)) { Icon(Icons.Default.Add, "Add an agent to ${ws.name}", Modifier.size(19.dp), tint = p.subtext) }
                        DropdownMenu(add, { add = false }, containerColor = p.surface0) {
                            for ((kind, label) in KINDS) DropdownMenuItem({ Text(label) }, leadingIcon = { KindMark(kind, 24) }, onClick = { add = false; model.add(kind, ws.id) })
                        }
                    }
                    Box {
                        IconButton(onClick = { more = true }, Modifier.size(32.dp)) { Icon(Icons.Default.MoreVert, "${ws.name} menu", Modifier.size(19.dp), tint = p.subtext) }
                        DropdownMenu(more, { more = false }, containerColor = p.surface0) {
                            DropdownMenuItem({ Text("Put away ${ws.name}") }, leadingIcon = { Icon(Glyphs.Archive, null) }, onClick = { more = false; model.putAway(ws.id) })
                        }
                    }
                }
            }
            // Agents waiting on you are already in Needs you, above.
            val rest = ws.agents.filter { !it.waiting }
            item(key = "list${ws.id}") {
                if (ws.agents.isEmpty()) Text("No agents yet.", Modifier.padding(horizontal = 6.dp), color = p.subtext, fontSize = 13.sp)
                else if (rest.isNotEmpty()) Group(rest) { AgentRow(model, it, onMenu = { onMenu(it) }) }
            }
        }
    }
}

@Composable
private fun SectionLabel(text: String, count: Int, color: Color = LocalPalette.current.subtext, actions: @Composable () -> Unit = {}) {
    val p = LocalPalette.current
    Row(Modifier.fillMaxWidth().padding(start = 4.dp, top = 14.dp, bottom = 6.dp).heightIn(min = 32.dp), verticalAlignment = Alignment.CenterVertically) {
        Text(text.uppercase(), color = color, fontSize = 12.sp, fontWeight = FontWeight.Bold, letterSpacing = 0.7.sp)
        Text("$count", Modifier.padding(start = 8.dp), color = p.overlay, fontSize = 12.sp, fontWeight = FontWeight.SemiBold)
        Spacer(Modifier.weight(1f))
        actions()
    }
}

@Composable
private fun UpdateCard(model: AppModel) {
    UpdateRow("Update ready", "Build ${model.updateBuild}", Modifier.padding(top = 4.dp)) { model.updateOpen = true }
}

/** A ready update, of the app or the PC: what it is, and an Update pill;
 *  without `onUpdate` it can only be updated on the PC itself. */
@Composable
fun UpdateRow(title: String, sub: String, modifier: Modifier = Modifier, onUpdate: (() -> Unit)?) {
    val p = LocalPalette.current
    Row(
        modifier.fillMaxWidth().clip(RoundedCornerShape(16.dp)).background(p.green.copy(alpha = 0.08f))
            .border(1.dp, p.green.copy(alpha = 0.25f), RoundedCornerShape(16.dp))
            .then(if (onUpdate != null) Modifier.clickable(onClick = onUpdate) else Modifier)
            .padding(start = 14.dp, end = 10.dp, top = 10.dp, bottom = 10.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        Icon(Glyphs.Download, null, tint = p.green)
        Column(Modifier.weight(1f)) {
            Text(title, fontSize = 14.sp, fontWeight = FontWeight.SemiBold)
            Text(sub, color = p.subtext, fontSize = 12.5.sp, maxLines = 1, overflow = TextOverflow.Ellipsis)
        }
        if (onUpdate != null) Pill("Update", p.green, onUpdate)
    }
}

@Composable
private fun Pill(text: String, color: Color, onClick: () -> Unit) {
    val p = LocalPalette.current
    Text(
        text, Modifier.clip(RoundedCornerShape(20.dp)).background(color).clickable(onClick = onClick).padding(horizontal = 16.dp, vertical = 8.dp),
        color = p.crust, fontSize = 13.5.sp, fontWeight = FontWeight.Bold,
    )
}

@Composable
private fun NeedsYou(model: AppModel, ws: Workspace, h: Harness) {
    val p = LocalPalette.current
    Row(
        Modifier.fillMaxWidth().padding(bottom = 8.dp).clip(RoundedCornerShape(16.dp)).background(p.yellow.copy(alpha = 0.08f))
            .border(1.dp, p.yellow.copy(alpha = 0.25f), RoundedCornerShape(16.dp)).clickable { model.openTile(h.id) }
            .padding(start = 14.dp, end = 10.dp, top = 10.dp, bottom = 10.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        Avatar(h)
        Column(Modifier.weight(1f)) {
            NameLine(h)
            Text("${ws.name}: ${h.title ?: "waiting for your answer"}", color = p.subtext, fontSize = 13.sp, maxLines = 1, overflow = TextOverflow.Ellipsis)
        }
        Pill("Answer", p.yellow) { model.openTile(h.id) }
    }
}

/** Rows in one rounded box, with hairlines between them. */
@Composable
private fun Group(agents: List<Harness>, row: @Composable (Harness) -> Unit) {
    val p = LocalPalette.current
    Column(Modifier.fillMaxWidth().clip(RoundedCornerShape(16.dp)).background(p.base)) {
        agents.forEachIndexed { i, h ->
            if (i > 0) Box(Modifier.fillMaxWidth().height(1.dp).background(p.surface0.copy(alpha = 0.55f)))
            row(h)
        }
    }
}

@OptIn(ExperimentalFoundationApi::class)
@Composable
private fun AgentRow(model: AppModel, h: Harness, onMenu: () -> Unit) {
    val p = LocalPalette.current
    Row(
        Modifier.fillMaxWidth().heightIn(min = 62.dp).combinedClickable(onClick = { model.openTile(h.id) }, onLongClick = onMenu)
            .padding(start = 14.dp, end = 8.dp, top = 10.dp, bottom = 10.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        Row(Modifier.weight(1f).alpha(if (h.exited) 0.6f else 1f), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(12.dp)) {
            Avatar(h)
            Column(Modifier.weight(1f)) {
                NameLine(h)
                val line = when {
                    h.exited -> "Exited"
                    h.waiting -> "Waiting for your answer"
                    else -> h.title ?: h.status.replaceFirstChar { it.uppercase() }
                }
                Text(line, color = if (h.waiting) p.yellow else p.subtext, fontSize = 13.sp, maxLines = 1, overflow = TextOverflow.Ellipsis)
            }
        }
        if (h.unread > 0) Row(
            Modifier.clip(RoundedCornerShape(10.dp)).background(p.yellow).padding(start = 5.dp, end = 7.dp, top = 1.dp, bottom = 1.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(3.dp),
        ) {
            Icon(Icons.Default.Email, "Mail", Modifier.size(14.dp), tint = p.crust)
            Text("${h.unread}", color = p.crust, fontSize = 11.5.sp, fontWeight = FontWeight.Bold)
        }
        if (h.id in model.muted) Icon(Glyphs.Muted, "Muted", Modifier.size(18.dp), tint = p.overlay)
        if (h.exited) IconButton(onClick = { model.restart(h.id) }, Modifier.size(36.dp)) { Icon(Glyphs.Replay, "Start again", Modifier.size(20.dp), tint = p.blue) }
    }
}

@Composable
private fun NameLine(h: Harness, size: Int = 15) {
    Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(7.dp)) {
        Text(h.name, Modifier.weight(1f, fill = false), fontSize = size.sp, fontWeight = FontWeight.SemiBold, maxLines = 1, overflow = TextOverflow.Ellipsis)
        h.tag?.let { Tag(it) }
    }
}

@Composable
fun Tag(text: String) {
    val p = LocalPalette.current
    Text(
        text, Modifier.clip(RoundedCornerShape(9.dp)).background(p.mauve.copy(alpha = 0.12f)).padding(horizontal = 7.dp, vertical = 1.dp),
        color = p.mauve, fontSize = 10.5.sp, fontWeight = FontWeight.Bold, maxLines = 1,
    )
}

/** C or O for the harness, tinted by status, with a status dot. */
@Composable
fun Avatar(h: Harness, size: Int = 36) {
    val p = LocalPalette.current
    val color = statusColor(h)
    Box(Modifier.size(size.dp)) {
        Box(
            Modifier.fillMaxSize().clip(RoundedCornerShape((size * 0.3).dp)).background(if (h.exited) p.surface0 else color.copy(alpha = 0.14f)),
            contentAlignment = Alignment.Center,
        ) { Text(if (h.opencode) "O" else "C", color = if (h.exited) p.overlay else color, fontSize = (size * 0.4).sp, fontWeight = FontWeight.Bold) }
        Box(Modifier.align(Alignment.BottomEnd).offset(3.dp, 3.dp).size(12.dp).clip(CircleShape).background(p.base).padding(2.5.dp).clip(CircleShape).background(color))
    }
}

/** The mark for a harness kind before it runs: C in blue, O in green. */
@Composable
private fun KindMark(kind: String, size: Int) {
    val p = LocalPalette.current
    val color = if (kind == "opencode") p.green else p.blue
    Box(Modifier.size(size.dp).clip(RoundedCornerShape((size * 0.3).dp)).background(color.copy(alpha = 0.14f)), contentAlignment = Alignment.Center) {
        Text(if (kind == "opencode") "O" else "C", color = color, fontSize = (size * 0.42).sp, fontWeight = FontWeight.Bold)
    }
}

@Composable
private fun PutAway(model: AppModel, away: List<Workspace>) {
    val p = LocalPalette.current
    var closing by remember { mutableStateOf<Workspace?>(null) }
    LazyColumn(Modifier.fillMaxSize(), contentPadding = PaddingValues(start = 14.dp, end = 14.dp, top = 4.dp, bottom = 24.dp)) {
        item { Text("Put away workspaces keep their agents. Tap one to load it again.", Modifier.padding(start = 4.dp, bottom = 10.dp), color = p.subtext, fontSize = 13.sp) }
        item {
            Column(Modifier.fillMaxWidth().clip(RoundedCornerShape(16.dp)).background(p.base)) {
                away.forEachIndexed { i, ws ->
                    if (i > 0) Box(Modifier.fillMaxWidth().height(1.dp).background(p.surface0.copy(alpha = 0.55f)))
                    Row(
                        Modifier.fillMaxWidth().clickable { model.activate(ws.id); model.homeFilter = ws.id }.heightIn(min = 60.dp).padding(horizontal = 14.dp),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(12.dp),
                    ) {
                        Icon(Glyphs.Archive, null, tint = p.subtext)
                        Column(Modifier.weight(1f)) {
                            Text(ws.name, fontWeight = FontWeight.SemiBold)
                            Text(if (ws.agents.isEmpty()) "No agents" else "${ws.agents.size} agents", color = p.subtext, fontSize = 13.sp)
                        }
                        Text("Load", color = p.blue, fontSize = 13.5.sp, fontWeight = FontWeight.SemiBold)
                        // Smaller than an IconButton's 48dp box, which left a wide gap at the row's end.
                        Box(Modifier.size(32.dp).clip(CircleShape).clickable { closing = ws }, contentAlignment = Alignment.Center) {
                            Icon(Icons.Default.Close, "Close ${ws.name} for good", Modifier.size(18.dp), tint = p.subtext)
                        }
                    }
                }
            }
        }
    }
    closing?.let { ws ->
        AlertDialog(
            onDismissRequest = { closing = null },
            title = { Text("Close ${ws.name}?") },
            text = { Text("Every agent in it ends for good. This cannot be undone.") },
            confirmButton = { TextButton(onClick = { model.closeWorkspace(ws.id); closing = null }) { Text("Close", color = p.red) } },
            dismissButton = { TextButton(onClick = { closing = null }) { Text("Cancel") } },
            containerColor = p.mantle,
        )
    }
}

/** The update popup: notes, then an Update button, then a progress bar,
 *  like the PC's header-button popup (`crates/app/src/update.rs`). Android's
 *  own installer takes over once the APK is downloaded. */
@Composable
fun UpdateSheet(model: AppModel, onDismiss: () -> Unit) {
    val p = LocalPalette.current
    val context = LocalContext.current
    val build = model.updateBuild
    Sheet("Update available", onDismiss) {
        Text("termden phone, build $build", color = p.subtext, fontSize = 12.sp)
        val lines = model.updateNotes.lines().map { it.trim() }.filter { it.isNotEmpty() }
        Column(
            Modifier.fillMaxWidth().heightIn(max = 240.dp).verticalScroll(rememberScrollState()).padding(vertical = 4.dp),
            verticalArrangement = Arrangement.spacedBy(6.dp),
        ) {
            if (lines.isEmpty()) Text("A new version of the app is ready.", color = p.subtext, fontSize = 13.sp)
            for (line in lines) {
                val item = line.removePrefix("- ").removePrefix("* ")
                if (item != line) Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    Text("•", color = p.green)
                    Text(item, Modifier.weight(1f), fontSize = 13.sp)
                } else Text(line, fontSize = 13.sp, fontWeight = FontWeight.SemiBold)
            }
        }
        if (model.updating) {
            val fraction = if (model.updateTotal > 0UL) model.updateRead.toFloat() / model.updateTotal.toFloat() else 0f
            LinearWavyProgressIndicator(
                progress = { fraction },
                modifier = Modifier.fillMaxWidth(),
                color = p.green, trackColor = p.surface0,
                // The default flattens the wave below 10% and above 95%.
                amplitude = { 1f },
            )
            val mb = { n: ULong -> "%.1f".format(n.toDouble() / (1024 * 1024)) }
            Text(
                if (model.updateTotal > 0UL) "${mb(model.updateRead)} / ${mb(model.updateTotal)} MB" else "${mb(model.updateRead)} MB",
                color = p.overlay, fontSize = 11.sp,
            )
        } else {
            if (model.updateError.isNotEmpty()) Text("Update failed: ${model.updateError}. Try again?", color = p.red, fontSize = 12.sp)
            Button(onClick = { model.installUpdate(context) }, modifier = Modifier.fillMaxWidth()) { Text(if (model.updateError.isNotEmpty()) "Try again" else "Update") }
        }
    }
}

/** One option in a menu sheet. */
@Composable
fun SheetItem(label: String, selected: Boolean = false, color: Color = Color.Unspecified, onClick: () -> Unit) {
    val p = LocalPalette.current
    Row(
        Modifier.fillMaxWidth().clip(RoundedCornerShape(12.dp)).background(p.base).clickable(onClick = onClick).heightIn(min = 52.dp).padding(horizontal = 16.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Text(label, Modifier.weight(1f), fontWeight = FontWeight.SemiBold, color = color)
        if (selected) Icon(Icons.Default.Check, "Current", tint = p.blue)
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun Sheet(title: String, onDismiss: () -> Unit, content: @Composable () -> Unit) {
    val p = LocalPalette.current
    ModalBottomSheet(onDismissRequest = onDismiss, containerColor = p.mantle) {
        Column(Modifier.padding(start = 16.dp, end = 16.dp, bottom = 24.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
            if (title.isNotEmpty()) Text(title, Modifier.padding(bottom = 4.dp), fontSize = 16.sp, fontWeight = FontWeight.SemiBold)
            content()
        }
    }
}

/** A row in a settings-style group: an icon, a label, and what is on the right. */
@Composable
fun GroupItem(label: String, icon: ImageVector?, color: Color = Color.Unspecified, sub: String? = null, onClick: (() -> Unit)? = null, trailing: @Composable () -> Unit = {}) {
    val p = LocalPalette.current
    Row(
        Modifier.fillMaxWidth().then(if (onClick != null) Modifier.clickable(onClick = onClick) else Modifier).heightIn(min = 52.dp).padding(horizontal = 14.dp, vertical = 8.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(14.dp),
    ) {
        icon?.let { Icon(it, null, tint = if (color == Color.Unspecified) p.subtext else color) }
        Column(Modifier.weight(1f)) {
            Text(label, fontSize = 15.sp, fontWeight = FontWeight.SemiBold, color = color)
            sub?.let { Text(it, color = p.subtext, fontSize = 13.sp, maxLines = 1, overflow = TextOverflow.Ellipsis) }
        }
        trailing()
    }
}

/** Rounded group of GroupItems, hairlines between. */
@Composable
fun Grouped(vararg rows: (@Composable () -> Unit)?) {
    val p = LocalPalette.current
    Column(Modifier.fillMaxWidth().clip(RoundedCornerShape(16.dp)).background(p.base)) {
        rows.filterNotNull().forEachIndexed { i, row ->
            if (i > 0) Box(Modifier.fillMaxWidth().height(1.dp).background(p.surface0.copy(alpha = 0.55f)))
            row()
        }
    }
}

@Composable
fun Value(text: String) {
    val p = LocalPalette.current
    Row(verticalAlignment = Alignment.CenterVertically) {
        Text(text, color = p.subtext, fontSize = 13.5.sp, maxLines = 1)
        Icon(Icons.AutoMirrored.Filled.KeyboardArrowRight, null, Modifier.size(18.dp), tint = p.overlay)
    }
}

/** A tile's menu (a long press on its row, or the tile's header button):
 *  who it is, its model and notifications, then put away and close. */
@Composable
fun HarnessMenu(model: AppModel, h: Harness, onDismiss: () -> Unit) {
    val p = LocalPalette.current
    var models by remember { mutableStateOf(false) }
    var confirmClose by remember { mutableStateOf(false) }
    var current by remember { mutableStateOf<String?>(null) }
    LaunchedEffect(h.id) {
        current = try { model.models(h.id).current } catch (e: AppModel.Failure) { null }
    }
    if (models) {
        ModelMenu(model, h, onDismiss)
        return
    }
    val ws = model.workspaceOf(h.id)
    Sheet("", onDismiss) {
        Row(Modifier.padding(bottom = 8.dp), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(12.dp)) {
            Avatar(h, 44)
            Column(Modifier.weight(1f)) {
                NameLine(h, 17)
                val kind = if (h.opencode) "opencode" else "Claude"
                val state = if (h.exited) "exited" else h.status
                Text(listOfNotNull("$kind${ws?.let { " in ${it.name}" } ?: ""}", state, model.contextPercent?.takeIf { model.tile == h.id }?.let { "$it% context" }).joinToString(", "), color = p.subtext, fontSize = 13.sp)
            }
        }
        Grouped(
            { GroupItem("Model", Glyphs.Chip, onClick = { models = true }) { Value(current?.substringBefore(" (") ?: "") } },
            {
                val on = h.id !in model.muted
                GroupItem("Notifications", Icons.Default.Notifications, onClick = { model.toggleMute(h.id) }) {
                    Switch(on, { model.toggleMute(h.id) }, colors = SwitchDefaults.colors(checkedTrackColor = p.blue, checkedThumbColor = p.crust, uncheckedTrackColor = p.surface1, uncheckedThumbColor = p.subtext, uncheckedBorderColor = p.surface1))
                }
            },
        )
        Grouped(
            if (h.exited) ({ GroupItem("Start again", Glyphs.Replay, onClick = { onDismiss(); model.restart(h.id) }) }) else null,
            ws?.let { w -> { GroupItem("Put away ${w.name}", Glyphs.Archive, onClick = { onDismiss(); model.putAway(w.id) }) { Text("${w.agents.size} agents", color = p.subtext, fontSize = 13.5.sp) } } },
            { GroupItem("Close ${h.name}", Icons.Default.Close, color = p.red, onClick = { confirmClose = true }) },
        )
    }
    if (confirmClose) {
        AlertDialog(
            onDismissRequest = { confirmClose = false },
            title = { Text("Close ${h.name}?") },
            text = { Text("Its terminal and what runs in it end.") },
            confirmButton = { TextButton(onClick = { confirmClose = false; onDismiss(); model.close(h.id) }) { Text("Close", color = p.red) } },
            dismissButton = { TextButton(onClick = { confirmClose = false }) { Text("Cancel") } },
            containerColor = p.mantle,
        )
    }
}

/** The models the PC offers for this tile; picking one types the switch into
 *  the agent (only while it is idle). */
@Composable
fun ModelMenu(model: AppModel, h: Harness, onDismiss: () -> Unit) {
    val p = LocalPalette.current
    var models by remember { mutableStateOf<Models?>(null) }
    var error by remember { mutableStateOf("") }
    LaunchedEffect(h.id) {
        try {
            models = model.models(h.id)
        } catch (e: AppModel.Failure) {
            error = e.message ?: ""
        }
    }
    Sheet("${h.name}: model", onDismiss) {
        val m = models
        when {
            error.isNotEmpty() -> Text(error, color = p.red)
            m == null -> Text("Loading...", color = p.subtext)
            m.options.isEmpty() -> Text("No other models known.", color = p.subtext)
            // The real catalogue runs to the hundreds (opencode's own
            // providers), unlike the handful Claude or a recent-models
            // fallback offers: let it scroll instead of overflowing the sheet.
            else -> Column(Modifier.heightIn(max = 420.dp).verticalScroll(rememberScrollState())) {
                for (o in m.options) {
                    val current = m.current == o.label || m.current?.startsWith("${o.label} ") == true
                    SheetItem(o.detail?.let { "${o.label} ($it)" } ?: o.label, selected = current) {
                        onDismiss()
                        model.switchModel(h.id, o.id)
                    }
                }
            }
        }
    }
}
