package dev.termden.mobile

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.grid.GridCells
import androidx.compose.foundation.lazy.grid.GridItemSpan
import androidx.compose.foundation.lazy.grid.LazyVerticalGrid
import androidx.compose.foundation.lazy.grid.items
import androidx.compose.foundation.lazy.grid.rememberLazyGridState
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material.icons.filled.Check
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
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
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp

/** A page's header: back, then its title. */
@Composable
fun PageBar(title: String, onBack: () -> Unit, actions: @Composable () -> Unit = {}) {
    Row(Modifier.fillMaxWidth().height(60.dp).padding(horizontal = 4.dp), verticalAlignment = Alignment.CenterVertically) {
        IconButton(onClick = onBack) { Icon(Icons.AutoMirrored.Filled.ArrowBack, "Back") }
        Text(title, Modifier.weight(1f), fontSize = 19.sp, fontWeight = FontWeight.Bold, maxLines = 1, overflow = TextOverflow.Ellipsis)
        actions()
    }
}

@Composable
private fun Label(text: String) {
    val p = LocalPalette.current
    Text(text.uppercase(), Modifier.padding(start = 4.dp, top = 16.dp, bottom = 6.dp), color = p.subtext, fontSize = 12.sp, fontWeight = FontWeight.Bold, letterSpacing = 0.7.sp)
}

/** Connection, plan usage (the PC window must be open for these), theme,
 *  the app's update, unpairing. */
@Composable
fun SettingsScreen(model: AppModel) {
    val p = LocalPalette.current
    var confirmUnpair by remember { mutableStateOf(false) }
    var limits by remember { mutableStateOf(listOf<Limit>()) }
    LaunchedEffect(Unit) { limits = model.planLimits() }
    Column(Modifier.fillMaxSize()) {
        PageBar("Settings", { model.goHome() })
        Column(Modifier.verticalScroll(rememberScrollState()).padding(start = 14.dp, end = 14.dp, bottom = 24.dp)) {
            Label("Connection")
            Grouped({
                GroupItem(model.host, Glyphs.Monitor, sub = if (model.linkDown) model.linkDownText else "Connected") {}
            })
            if (limits.isNotEmpty()) {
                Label("Plan usage")
                Column(Modifier.fillMaxWidth().clip(RoundedCornerShape(16.dp)).background(p.base)) {
                    limits.forEachIndexed { i, l ->
                        if (i > 0) Box(Modifier.fillMaxWidth().height(1.dp).background(p.surface0.copy(alpha = 0.55f)))
                        if (l.note != null) Column(Modifier.padding(horizontal = 14.dp, vertical = 12.dp)) {
                            Text(l.label, fontSize = 14.sp, fontWeight = FontWeight.SemiBold)
                            Text(l.note, Modifier.padding(top = 4.dp), color = p.yellow, fontSize = 13.sp)
                        } else Column(Modifier.padding(horizontal = 14.dp, vertical = 12.dp)) {
                            // A window that rolled over since the PC last heard starts empty, as on the PC.
                            val now = System.currentTimeMillis() / 1000
                            val past = l.resetsAt != null && l.resetsAt <= now
                            val percent = if (past) 0 else l.percent
                            Row {
                                Text(l.label, Modifier.weight(1f), fontSize = 14.sp, fontWeight = FontWeight.SemiBold, maxLines = 1, overflow = TextOverflow.Ellipsis)
                                Text("$percent%", color = p.subtext, fontSize = 13.sp)
                            }
                            l.resetsAt?.let { Text(if (past) "reset" else resetText(it, now), color = p.subtext, fontSize = 12.sp) }
                            Box(Modifier.padding(top = 8.dp).fillMaxWidth().height(6.dp).clip(CircleShape).background(p.surface0)) {
                                val color = when {
                                    percent >= 90 -> p.red
                                    percent >= 70 -> p.yellow
                                    else -> p.blue
                                }
                                Box(Modifier.fillMaxWidth(percent.coerceIn(0, 100) / 100f).fillMaxHeight().clip(CircleShape).background(color))
                            }
                        }
                    }
                }
            }
            Label("Appearance")
            Grouped({
                Row(
                    Modifier.fillMaxWidth().clickable { model.openThemes() }.padding(horizontal = 14.dp, vertical = 14.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(14.dp),
                ) {
                    Row(horizontalArrangement = Arrangement.spacedBy(3.dp)) {
                        for (c in listOf(p.crust, p.mauve, p.blue)) Box(Modifier.size(12.dp).clip(CircleShape).background(c).border(1.dp, p.surface1, CircleShape))
                    }
                    Text("Theme", Modifier.weight(1f), fontSize = 15.sp, fontWeight = FontWeight.SemiBold)
                    Value(if (model.followPc) "Same as the PC" else p.name)
                }
            })
            Label("App")
            Grouped(
                model.updateBuild?.let { b -> { GroupItem("Update to build $b", Glyphs.Download, color = p.green, onClick = { model.updateOpen = true }) } },
                { GroupItem("Unpair this phone", Glyphs.Unlink, color = p.red, onClick = { confirmUnpair = true }) },
            )
        }
    }
    if (model.updateOpen && model.updateBuild != null) UpdateSheet(model) { model.updateOpen = false }
    if (confirmUnpair) {
        AlertDialog(
            onDismissRequest = { confirmUnpair = false },
            title = { Text("Unpair this phone?") },
            text = { Text("You will need a new pairing code from the PC.") },
            confirmButton = { TextButton(onClick = { confirmUnpair = false; model.unpair() }) { Text("Unpair", color = p.red) } },
            dismissButton = { TextButton(onClick = { confirmUnpair = false }) { Text("Cancel") } },
            containerColor = p.mantle,
        )
    }
}

/** Every theme the PC has, as small previews of a chat in it. */
@Composable
fun ThemesScreen(model: AppModel) {
    val p = LocalPalette.current
    var dark by remember { mutableStateOf(!p.light) }
    val list = PALETTES.filter { it.light != dark }
    val grid = rememberLazyGridState()
    // Open on the current theme rather than the top of the list.
    LaunchedEffect(dark) { list.indexOfFirst { it.id == p.id }.takeIf { it >= 0 }?.let { grid.scrollToItem(it) } }
    Column(Modifier.fillMaxSize()) {
        PageBar("Theme", { model.openSettings() })
        Column(Modifier.padding(horizontal = 14.dp)) {
            Grouped({
                GroupItem("Same as the PC", Glyphs.Monitor, sub = if (model.followPc) "Follows the theme picked on the PC" else "Off, using your pick below", onClick = { model.followPcTheme(!model.followPc) }) {
                    Switch(model.followPc, { model.followPcTheme(it) }, colors = SwitchDefaults.colors(checkedTrackColor = p.blue, checkedThumbColor = p.crust, uncheckedTrackColor = p.surface1, uncheckedThumbColor = p.subtext, uncheckedBorderColor = p.surface1))
                }
            })
            Row(Modifier.padding(vertical = 12.dp).fillMaxWidth().clip(RoundedCornerShape(14.dp)).background(p.base).padding(4.dp), horizontalArrangement = Arrangement.spacedBy(4.dp)) {
                for ((label, value) in listOf("Dark" to true, "Light" to false)) {
                    Text(
                        label,
                        Modifier.weight(1f).clip(RoundedCornerShape(10.dp)).background(if (dark == value) p.surface0 else Color.Transparent).clickable { dark = value }.padding(8.dp),
                        color = if (dark == value) p.text else p.subtext, fontSize = 14.sp, fontWeight = FontWeight.SemiBold, textAlign = androidx.compose.ui.text.style.TextAlign.Center,
                    )
                }
            }
        }
        LazyVerticalGrid(
            GridCells.Fixed(2), Modifier.fillMaxSize(), grid,
            contentPadding = PaddingValues(start = 14.dp, end = 14.dp, bottom = 24.dp),
            horizontalArrangement = Arrangement.spacedBy(10.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            items(list, key = { it.id }) { theme -> ThemeCard(theme, selected = !model.followPc && theme.id == p.id) { model.setTheme(theme) } }
            item(span = { GridItemSpan(2) }) { Spacer(Modifier.height(4.dp)) }
        }
    }
}

/** A theme as a tiny chat: header, a sent bubble, an answer, a question
 *  with its choices, and the four status colours. */
@Composable
private fun ThemeCard(t: Palette, selected: Boolean, onClick: () -> Unit) {
    val shape = RoundedCornerShape(14.dp)
    Column(Modifier.clickable(onClick = onClick), verticalArrangement = Arrangement.spacedBy(6.dp)) {
        Box(Modifier.fillMaxWidth().height(104.dp).clip(shape).background(t.crust).border(2.dp, if (selected) t.blue else Color.Transparent, shape).padding(8.dp)) {
            Column(Modifier.fillMaxSize(), verticalArrangement = Arrangement.spacedBy(5.dp)) {
                Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(4.dp)) {
                    Box(Modifier.size(6.dp).clip(CircleShape).background(t.yellow))
                    Box(Modifier.width(34.dp).height(5.dp).clip(CircleShape).background(t.text))
                    Spacer(Modifier.weight(1f))
                    for (c in listOf(t.blue, t.green, t.red, t.mauve)) Box(Modifier.size(6.dp).clip(CircleShape).background(c))
                }
                Box(Modifier.align(Alignment.End).fillMaxWidth(0.58f).height(16.dp).clip(RoundedCornerShape(8.dp, 8.dp, 3.dp, 8.dp)).background(t.surface0))
                Box(Modifier.fillMaxWidth(0.88f).height(4.dp).clip(CircleShape).background(t.subtext))
                Box(Modifier.fillMaxWidth(0.64f).height(4.dp).clip(CircleShape).background(t.subtext))
                Spacer(Modifier.weight(1f))
                Row(
                    Modifier.fillMaxWidth().height(20.dp).clip(RoundedCornerShape(7.dp)).border(1.dp, t.yellow, RoundedCornerShape(7.dp)).padding(horizontal = 5.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(4.dp),
                ) {
                    Box(Modifier.weight(1f).height(9.dp).clip(CircleShape).background(t.yellow))
                    Box(Modifier.weight(1f).height(9.dp).clip(CircleShape).background(t.surface0))
                }
            }
        }
        val p = LocalPalette.current
        Row(Modifier.padding(start = 2.dp), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(5.dp)) {
            if (selected) Icon(Icons.Default.Check, "Current", Modifier.size(16.dp), tint = p.blue)
            Text(t.name, color = if (selected) p.text else p.subtext, fontSize = 12.5.sp, fontWeight = FontWeight.SemiBold, maxLines = 1, overflow = TextOverflow.Ellipsis)
        }
    }
}

/** "resets in 2h 10m" within a day, else "resets Mon 14:00", as on the PC. */
private fun resetText(at: Long, now: Long): String {
    val left = at - now
    if (left < 86_400) {
        val h = left / 3600
        val m = left % 3600 / 60
        return "resets in " + if (h > 0) "${h}h ${m}m" else "${maxOf(m, 1)}m"
    }
    val time = java.time.Instant.ofEpochSecond(at).atZone(java.time.ZoneId.systemDefault())
    return "resets " + time.format(java.time.format.DateTimeFormatter.ofPattern("EEE HH:mm"))
}
