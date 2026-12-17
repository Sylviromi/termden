package dev.termden.mobile

import android.graphics.Color as AndroidColor
import androidx.activity.ComponentActivity
import androidx.activity.SystemBarStyle
import androidx.activity.compose.BackHandler
import androidx.activity.compose.LocalActivity
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.enableEdgeToEdge
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawingPadding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Button
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.KeyboardCapitalization
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import com.journeyapps.barcodescanner.ScanContract
import com.journeyapps.barcodescanner.ScanOptions
import kotlinx.coroutines.launch

@Composable
fun App(model: AppModel) {
    val p = model.palette
    val activity = LocalActivity.current as? ComponentActivity
    LaunchedEffect(p.light) {
        val bars = if (p.light) SystemBarStyle.light(AndroidColor.TRANSPARENT, AndroidColor.TRANSPARENT) else SystemBarStyle.dark(AndroidColor.TRANSPARENT)
        activity?.enableEdgeToEdge(bars, bars)
    }
    TermdenTheme(p) {
        Box(Modifier.fillMaxSize().background(p.crust).safeDrawingPadding()) {
            when (val screen = model.screen) {
                Screen.Loading -> LoadingScreen()
                Screen.Pair -> PairScreen(model)
                Screen.Home -> HomeScreen(model)
                is Screen.Tile -> {
                    BackHandler { model.goHome() }
                    TileScreen(model, screen.id)
                }
            }
        }
    }
}

/** A centered spinner, for a screen or pane with nothing to show yet. */
@Composable
fun LoadingScreen(modifier: Modifier = Modifier.fillMaxSize()) {
    val p = LocalPalette.current
    Box(modifier, contentAlignment = Alignment.Center) {
        CircularProgressIndicator(color = p.blue)
    }
}

/** A header bar: the screen's title on the left, its buttons on the right. */
@Composable
fun Bar(content: @Composable () -> Unit) {
    val p = LocalPalette.current
    Row(
        Modifier.fillMaxWidth().background(p.mantle).height(56.dp).padding(horizontal = 4.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) { content() }
}

/** Nothing while the link is up, a pill while it redials. */
@Composable
fun LinkPill(model: AppModel) {
    val p = LocalPalette.current
    if (model.linkDown) {
        Text(
            "Reconnecting",
            Modifier.padding(horizontal = 6.dp).clip(CircleShape).background(p.yellow).padding(horizontal = 10.dp, vertical = 2.dp),
            color = p.crust, fontSize = 12.sp, fontWeight = FontWeight.SemiBold,
        )
    }
}

@Composable
fun ErrorBanner(model: AppModel) {
    val p = LocalPalette.current
    val error = model.error.ifEmpty { model.loopError }
    if (error.isNotEmpty()) {
        Text(
            error,
            Modifier.fillMaxWidth().background(p.mantle).padding(horizontal = 16.dp, vertical = 8.dp),
            color = p.red, fontSize = 13.sp,
        )
    }
}

@Composable
fun PairScreen(model: AppModel) {
    val p = LocalPalette.current
    val scope = rememberCoroutineScope()
    var text by remember { mutableStateOf("") }
    var name by remember { mutableStateOf("phone") }
    var error by remember { mutableStateOf("") }
    var busy by remember { mutableStateOf(false) }
    fun pair(code: String) {
        busy = true
        error = ""
        scope.launch {
            error = model.pair(code, name) ?: ""
            busy = false
        }
    }
    // The scanner asks for the camera itself; cancelling returns no contents.
    val scanner = rememberLauncherForActivityResult(ScanContract()) { result ->
        result.contents?.let {
            text = it
            pair(it)
        }
    }
    Column {
        Bar { Text("termden", Modifier.padding(start = 12.dp), fontSize = 18.sp, fontWeight = FontWeight.SemiBold) }
        Column(Modifier.verticalScroll(rememberScrollState()).padding(16.dp), verticalArrangement = Arrangement.spacedBy(14.dp)) {
            Text("Control the agents on your PC from this phone.", fontSize = 17.sp)
            Text(
                "1. On the PC, run termdenctl remote pair.\n2. Scan the code it shows. The PC stays reachable from then on, whenever termden runs.",
                color = p.subtext,
            )
            Button(
                onClick = {
                    error = ""
                    scanner.launch(
                        ScanOptions()
                            .setDesiredBarcodeFormats(ScanOptions.QR_CODE)
                            .setPrompt("Point the camera at the pairing code")
                            .setBeepEnabled(false)
                            .setOrientationLocked(false),
                    )
                },
                enabled = !busy,
                modifier = Modifier.fillMaxWidth().height(48.dp),
            ) { Text("Scan pairing code", fontWeight = FontWeight.SemiBold) }
            OutlinedTextField(
                text, { text = it }, Modifier.fillMaxWidth(),
                label = { Text("Or paste the pairing text") },
                textStyle = androidx.compose.ui.text.TextStyle(fontFamily = FontFamily.Monospace, fontSize = 12.sp),
                minLines = 3,
                keyboardOptions = KeyboardOptions(capitalization = KeyboardCapitalization.None, autoCorrectEnabled = false),
            )
            OutlinedTextField(name, { name = it }, Modifier.fillMaxWidth(), label = { Text("Name for this phone") }, singleLine = true)
            Button(onClick = { pair(text) }, enabled = !busy && text.isNotBlank(), modifier = Modifier.fillMaxWidth().height(48.dp)) {
                Text(if (busy) "Pairing..." else "Pair")
            }
            if (error.isNotEmpty()) Text(error, color = p.red)
        }
    }
}

/** Status colours, as on the PC. */
@Composable
fun statusColor(h: Harness): Color {
    val p = LocalPalette.current
    return when {
        h.exited -> p.overlay
        h.status == "working" -> p.blue
        h.status == "needs-input" -> p.yellow
        h.status == "error" -> p.red
        h.status == "idle" -> p.green
        else -> p.overlay
    }
}

@Composable
fun Dot(color: Color) {
    Box(Modifier.size(10.dp).clip(CircleShape).background(color))
}

@Composable
fun Chip(text: String, fg: Color, bg: Color) {
    Text(
        text,
        Modifier.clip(RoundedCornerShape(50)).background(bg).padding(horizontal = 8.dp, vertical = 1.dp),
        color = fg, fontSize = 11.sp, fontWeight = FontWeight.SemiBold,
    )
}

@Composable
fun Gap(w: Int = 0, h: Int = 0) = Spacer(Modifier.width(w.dp).height(h.dp))
