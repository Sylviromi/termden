package dev.termden.mobile

import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.KeyboardArrowRight
import androidx.compose.material.icons.filled.Add
import androidx.compose.material.icons.filled.Check
import androidx.compose.material.icons.filled.Notifications
import androidx.compose.material.icons.filled.Settings
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.ModalBottomSheet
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
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp

@Composable
fun HomeScreen(model: AppModel) {
    val p = LocalPalette.current
    var settings by remember { mutableStateOf(false) }
    var menu by remember { mutableStateOf<Harness?>(null) }
    var awayOpen by remember { mutableStateOf(false) }
    // Put away (unloaded) or empty workspaces fold into one list; tapping one
    // loads it. New workspaces come from the Home agent, not from here.
    val shown = model.workspaces.filter { !it.unloaded && (it.agents.isNotEmpty() || it.id == model.active) }
    val away = model.workspaces.filter { it !in shown }
    Column(Modifier.fillMaxSize()) {
        Bar {
            Text(model.host, Modifier.weight(1f).padding(start = 12.dp), fontSize = 18.sp, fontWeight = FontWeight.SemiBold, maxLines = 1, overflow = TextOverflow.Ellipsis)
            LinkPill(model)
            IconButton(onClick = { settings = true }) { Icon(Icons.Default.Settings, "Settings") }
        }
        ErrorBanner(model)
        if (!model.stateLoaded) LoadingScreen() else
        LazyColumn(Modifier.fillMaxSize(), contentPadding = androidx.compose.foundation.layout.PaddingValues(16.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
            if (model.updateBuild != null) item { UpdateCard(model) }
            for (ws in shown) {
                item(key = "ws${ws.id}") {
                    Row(Modifier.padding(top = 14.dp, bottom = 2.dp), verticalAlignment = Alignment.CenterVertically) {
                        Text(ws.name.uppercase(), Modifier.weight(1f), color = p.subtext, fontSize = 13.sp, fontWeight = FontWeight.SemiBold, letterSpacing = 0.8.sp)
                        if (ws.id == model.active) Text("on screen", color = p.blue, fontSize = 12.sp)
                    }
                }
                if (ws.agents.isEmpty()) item { Text("No agents yet.", color = p.subtext, fontSize = 13.sp) }
                items(ws.agents, key = { "h${it.id}" }) { h -> HarnessRow(model, h, onOpen = { model.openTile(h.id) }, onMenu = { menu = h }) }
                item(key = "add${ws.id}") {
                    Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                        for ((kind, label) in listOf("claude" to "Claude", "opencode" to "opencode")) {
                            Row(
                                Modifier.clip(RoundedCornerShape(12.dp)).border(1.dp, p.surface0, RoundedCornerShape(12.dp))
                                    .clickable { model.add(kind, ws.id) }.padding(horizontal = 12.dp, vertical = 8.dp),
                                verticalAlignment = Alignment.CenterVertically,
                            ) {
                                Icon(Icons.Default.Add, null, Modifier.size(18.dp))
                                Gap(w = 6)
                                Text(label, fontSize = 13.sp)
                            }
                        }
                    }
                }
            }
            if (away.isNotEmpty()) {
                item(key = "away") {
                    Text(
                        "PUT AWAY (${away.size})",
                        Modifier.fillMaxWidth().clickable { awayOpen = !awayOpen }.padding(top = 18.dp, bottom = 6.dp),
                        color = p.subtext, fontSize = 13.sp, fontWeight = FontWeight.SemiBold, letterSpacing = 0.6.sp,
                    )
                }
                if (awayOpen) items(away, key = { "away${it.id}" }) { ws ->
                    Card(onClick = { model.activate(ws.id) }) {
                        Column(Modifier.weight(1f)) {
                            Text(ws.name, fontWeight = FontWeight.SemiBold)
                            Text(if (ws.agents.isEmpty()) "no agents" else "${ws.agents.size} agents, put away", color = p.subtext, fontSize = 13.sp)
                        }
                        Icon(Icons.AutoMirrored.Filled.KeyboardArrowRight, null, tint = p.overlay)
                    }
                }
            }
        }
    }
    if (settings) SettingsSheet(model) { settings = false }
    menu?.let { h -> HarnessMenu(model, h) { menu = null } }
}

/** A row on the home screen: tap opens it, a long press offers its menu. */
@OptIn(ExperimentalFoundationApi::class)
@Composable
fun Card(onClick: () -> Unit, onLongClick: (() -> Unit)? = null, content: @Composable androidx.compose.foundation.layout.RowScope.() -> Unit) {
    val p = LocalPalette.current
    Row(
        Modifier.fillMaxWidth().heightIn(min = 64.dp).clip(RoundedCornerShape(12.dp)).background(p.base)
            .combinedClickable(onClick = onClick, onLongClick = onLongClick).padding(start = 14.dp, end = 8.dp, top = 10.dp, bottom = 10.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(12.dp),
        content = content,
    )
}

@Composable
fun HarnessRow(model: AppModel, h: Harness, onOpen: () -> Unit, onMenu: () -> Unit) {
    val p = LocalPalette.current
    Card(onClick = onOpen, onLongClick = onMenu) {
        Dot(statusColor(h))
        Column(Modifier.weight(1f)) {
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                Text(h.name, fontWeight = FontWeight.SemiBold)
                h.tag?.let { Chip(it, p.mauve, p.surface0) }
                if (h.unread > 0) Chip("${h.unread} mail", p.crust, p.yellow)
                if (h.id in model.muted) Text("muted", color = p.overlay, fontSize = 11.sp)
            }
            Text(if (h.exited) "exited" else h.title ?: h.status, color = p.subtext, fontSize = 13.sp, maxLines = 1, overflow = TextOverflow.Ellipsis)
        }
        Icon(Icons.AutoMirrored.Filled.KeyboardArrowRight, null, tint = p.overlay)
    }
}

@Composable
fun UpdateCard(model: AppModel) {
    val p = LocalPalette.current
    val context = LocalContext.current
    Row(
        Modifier.fillMaxWidth().clip(RoundedCornerShape(12.dp)).background(p.base).border(1.dp, p.surface0, RoundedCornerShape(12.dp)).padding(start = 14.dp, end = 10.dp, top = 10.dp, bottom = 10.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        Text(model.updateText, Modifier.weight(1f), fontSize = 13.sp)
        Button(onClick = { model.installUpdate(context) }, enabled = !model.updating) { Text("Install") }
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
            Text(title, Modifier.padding(bottom = 4.dp), fontSize = 16.sp, fontWeight = FontWeight.SemiBold)
            content()
        }
    }
}

/** A tile's menu (a long press on its row, or the tile's header button):
 *  model, starting it again (only once it exited), muting, put away, close. */
@Composable
fun HarnessMenu(model: AppModel, h: Harness, onDismiss: () -> Unit) {
    val p = LocalPalette.current
    var models by remember { mutableStateOf(false) }
    var confirmClose by remember { mutableStateOf(false) }
    if (models) {
        ModelMenu(model, h, onDismiss)
        return
    }
    Sheet(h.name, onDismiss) {
        SheetItem("Model") { models = true }
        if (h.exited) SheetItem("Start again") { onDismiss(); model.restart(h.id) }
        SheetItem(if (h.id in model.muted) "Unmute notifications" else "Mute notifications") { model.toggleMute(h.id); onDismiss() }
        model.workspaceOf(h.id)?.let { ws -> SheetItem("Put away workspace") { onDismiss(); model.putAway(ws.id) } }
        SheetItem("Close", color = p.red) { confirmClose = true }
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
            else -> for (o in m.options) {
                val current = m.current == o.label || m.current?.startsWith("${o.label} ") == true
                SheetItem(o.detail?.let { "${o.label} ($it)" } ?: o.label, selected = current) {
                    onDismiss()
                    model.switchModel(h.id, o.id)
                }
            }
        }
    }
}

/** Plan limits (the PC window must be open for these), theme, unpair. */
@Composable
fun SettingsSheet(model: AppModel, onDismiss: () -> Unit) {
    val p = LocalPalette.current
    var themes by remember { mutableStateOf(false) }
    var confirmUnpair by remember { mutableStateOf(false) }
    var limits by remember { mutableStateOf(listOf<String>()) }
    LaunchedEffect(Unit) { limits = model.planLimits() }
    if (themes) {
        Sheet("Theme", onDismiss) {
            for (theme in PALETTES) {
                Row(
                    Modifier.fillMaxWidth().clip(RoundedCornerShape(12.dp)).background(p.base)
                        .then(if (theme.id == p.id) Modifier.border(2.dp, p.blue, RoundedCornerShape(12.dp)) else Modifier)
                        .clickable { model.setTheme(theme); onDismiss() }.padding(10.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(12.dp),
                ) {
                    Row(Modifier.size(56.dp, 28.dp).clip(RoundedCornerShape(8.dp))) {
                        for (c in listOf(theme.base, theme.blue, theme.green, theme.red)) Box(Modifier.weight(1f).fillMaxSize().background(c))
                    }
                    Text(theme.name, fontWeight = FontWeight.SemiBold)
                }
            }
        }
        return
    }
    Sheet("Settings", onDismiss) {
        for (line in limits) Text(line, color = p.subtext, fontSize = 13.sp)
        SheetItem("Theme") { themes = true }
        SheetItem("Unpair this phone", color = p.red) { confirmUnpair = true }
    }
    if (confirmUnpair) {
        AlertDialog(
            onDismissRequest = { confirmUnpair = false },
            title = { Text("Unpair this phone?") },
            text = { Text("You will need a new pairing code from the PC.") },
            confirmButton = { TextButton(onClick = { confirmUnpair = false; onDismiss(); model.unpair() }) { Text("Unpair", color = p.red) } },
            dismissButton = { TextButton(onClick = { confirmUnpair = false }) { Text("Cancel") } },
            containerColor = p.mantle,
        )
    }
}
