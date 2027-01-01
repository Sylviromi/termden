@file:OptIn(ExperimentalMaterial3ExpressiveApi::class)

package dev.termden.mobile

import android.content.ClipData
import android.content.ClipboardManager
import android.content.ContentValues
import android.content.Context
import android.content.Intent
import android.os.Build
import android.provider.MediaStore
import android.webkit.MimeTypeMap
import androidx.core.content.FileProvider
import java.io.File
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.aspectRatio
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Share
import androidx.compose.material3.Button
import androidx.compose.material3.CircularWavyProgressIndicator
import androidx.compose.material3.ExperimentalMaterial3ExpressiveApi
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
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
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext

/** Every result set agents showed, newest first. */
@Composable
fun ResultsScreen(model: AppModel) {
    val p = LocalPalette.current
    val sets = model.results
    Column(Modifier.fillMaxSize()) {
        PageBar("Results", { model.goHome() })
        ErrorBanner(model)
        when {
            sets == null -> LoadingScreen()
            sets.isEmpty() -> Text("No results yet. Agents show their work here.", Modifier.padding(18.dp), color = p.subtext, fontSize = 14.sp)
            else -> LazyColumn(Modifier.fillMaxSize(), contentPadding = PaddingValues(start = 14.dp, end = 14.dp, bottom = 24.dp), verticalArrangement = Arrangement.spacedBy(10.dp)) {
                items(sets, key = { it.id }) { set -> ResultCard(model, set) }
            }
        }
    }
}

@Composable
private fun ResultCard(model: AppModel, set: ResultSet) {
    val p = LocalPalette.current
    Column(Modifier.fillMaxWidth().clip(RoundedCornerShape(16.dp)).background(p.base).clickable { model.openResult(set.id) }.padding(12.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
        Column(Modifier.padding(horizontal = 2.dp)) {
            Text(set.title.ifEmpty { "Results" }, fontSize = 15.sp, fontWeight = FontWeight.SemiBold, maxLines = 2, overflow = TextOverflow.Ellipsis)
            val count = set.items.size
            Text("${set.from}, ${set.time}, $count ${if (count == 1) "file" else "files"}", color = p.subtext, fontSize = 12.5.sp)
        }
        // The first few images as thumbnails.
        val images = set.items.withIndex().filter { it.value.kind == "image" }.take(3)
        if (images.isNotEmpty()) Row(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
            for ((i, _) in images) {
                LaunchedEffect(set.id, i) { while (!model.resultImage(set.id, i, thumb = true)) delay(3000) }
                Box(Modifier.weight(1f).aspectRatio(1f).clip(RoundedCornerShape(10.dp)).background(p.crust)) {
                    (model.resultImages["${set.id}/$i/t"] ?: model.resultImages["${set.id}/$i"])?.let { Image(it, null, Modifier.fillMaxSize(), contentScale = ContentScale.Crop) }
                    if (model.resultGone.containsKey("${set.id}/$i")) Icon(Glyphs.Gallery, "Gone", Modifier.align(Alignment.Center), tint = p.overlay)
                }
            }
            repeat(3 - images.size) { Box(Modifier.weight(1f)) }
        }
    }
}

/** One set: its files, images shown full width, each to download, and Share
 *  for a link to the whole set. */
@Composable
fun ResultScreen(model: AppModel, id: Long) {
    val p = LocalPalette.current
    val set = model.results?.firstOrNull { it.id == id }
    var lightbox by remember { mutableStateOf<String?>(null) }
    var sharing by remember { mutableStateOf(false) }
    // Files being fetched from the PC, by index: "open" or "download".
    var busy by remember { mutableStateOf(mapOf<Int, String>()) }
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    Column(Modifier.fillMaxSize()) {
        PageBar(set?.title?.ifEmpty { "Results" } ?: "Results", { model.openResults() }) {
            if (set != null) IconButton(onClick = { sharing = true }) { Icon(Icons.Default.Share, "Share a link", tint = p.subtext) }
        }
        ErrorBanner(model)
        if (set == null) {
            Text("This result set is gone.", Modifier.padding(18.dp), color = p.subtext)
            return@Column
        }
        LazyColumn(Modifier.fillMaxSize(), contentPadding = PaddingValues(start = 14.dp, end = 14.dp, bottom = 24.dp), verticalArrangement = Arrangement.spacedBy(12.dp)) {
            item {
                Column(Modifier.padding(horizontal = 4.dp)) {
                    Text("${set.from}, ${set.time}", color = p.subtext, fontSize = 13.sp)
                    if (set.description.isNotBlank()) Text(set.description, Modifier.padding(top = 4.dp), fontSize = 14.sp)
                }
            }
            itemsIndexed(set.items) { i, item ->
                val key = "${set.id}/$i"
                Column(Modifier.fillMaxWidth().clip(RoundedCornerShape(16.dp)).background(p.base)) {
                    if (item.kind == "image") {
                        LaunchedEffect(key) { while (!model.resultImage(set.id, i)) delay(3000) }
                        val bitmap = model.resultImages[key] ?: model.resultImages["$key/t"]
                        if (bitmap != null) Image(bitmap, item.caption, Modifier.fillMaxWidth().heightIn(max = 520.dp).background(p.crust).clickable { lightbox = key }, contentScale = ContentScale.Fit)
                        else Box(Modifier.fillMaxWidth().height(180.dp).background(p.crust), contentAlignment = Alignment.Center) {
                            val gone = model.resultGone[key]
                            if (gone != null) Text("Can't show it: $gone", Modifier.padding(16.dp), color = p.overlay, fontSize = 13.sp) else LoadingScreen(Modifier)
                        }
                    }
                    Row(Modifier.padding(start = 14.dp, end = 4.dp, top = 6.dp, bottom = 6.dp), verticalAlignment = Alignment.CenterVertically) {
                        Column(Modifier.weight(1f).padding(vertical = 4.dp)) {
                            Text(item.caption.ifEmpty { item.name }, fontSize = 14.sp, fontWeight = FontWeight.SemiBold)
                            if (item.description.isNotBlank()) Text(item.description, color = p.subtext, fontSize = 13.sp)
                            if (item.kind != "image") Text(item.name, color = p.overlay, fontSize = 12.sp, fontFamily = FontFamily.Monospace)
                        }
                        // One fetch per file at a time; the spinner marks the button that started it.
                        fun fetch(what: String, then: suspend (File) -> Unit) {
                            if (busy.containsKey(i)) return
                            busy = busy + (i to what)
                            scope.launch {
                                try {
                                    model.resultFile(context, set.id, i, item.name)?.let { then(it) }
                                } finally {
                                    busy = busy - i
                                }
                            }
                        }
                        val spinner = @Composable { CircularWavyProgressIndicator(Modifier.size(22.dp), color = p.blue, trackColor = p.surface0) }
                        if (item.kind != "image") TextButton(onClick = { fetch("open") { handOff(context, it, send = false) } }) {
                            if (busy[i] == "open") spinner() else Text("Open")
                        }
                        IconButton(onClick = { fetch("download") { download(context, it) } }) {
                            if (busy[i] == "download") spinner() else Icon(Glyphs.Download, "Download ${item.name}", tint = p.subtext)
                        }
                    }
                }
            }
        }
    }
    if (sharing && set != null) ShareSheet(model, set) { sharing = false }
    lightbox?.let { key -> model.resultImages[key]?.let { Lightbox(it) { lightbox = null } } }
}

/** Opens `file` in the app Android picks for its type, or (`send`) hands it
 *  to the share sheet. */
private fun handOff(context: Context, file: File, send: Boolean) {
    val uri = FileProvider.getUriForFile(context, "${context.packageName}.fileprovider", file)
    val type = MimeTypeMap.getSingleton().getMimeTypeFromExtension(file.extension.lowercase()) ?: "application/octet-stream"
    val intent = if (send) Intent(Intent.ACTION_SEND).setType(type).putExtra(Intent.EXTRA_STREAM, uri)
    else Intent(Intent.ACTION_VIEW).setDataAndType(uri, type)
    intent.addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
    try {
        context.startActivity(Intent.createChooser(intent, file.name))
    } catch (_: android.content.ActivityNotFoundException) {
        android.widget.Toast.makeText(context, "No app here opens ${file.name}", android.widget.Toast.LENGTH_SHORT).show()
    }
}

/** Saves `file` to the phone's Downloads; Android before 10 has no
 *  MediaStore Downloads, so there it goes to the share sheet instead. */
private suspend fun download(context: Context, file: File) {
    if (Build.VERSION.SDK_INT < Build.VERSION_CODES.Q) return handOff(context, file, send = true)
    val type = MimeTypeMap.getSingleton().getMimeTypeFromExtension(file.extension.lowercase()) ?: "application/octet-stream"
    val saved = withContext(Dispatchers.IO) {
        runCatching {
            val values = ContentValues().apply {
                put(MediaStore.Downloads.DISPLAY_NAME, file.name)
                put(MediaStore.Downloads.MIME_TYPE, type)
            }
            val uri = context.contentResolver.insert(MediaStore.Downloads.EXTERNAL_CONTENT_URI, values)!!
            context.contentResolver.openOutputStream(uri)!!.use { out -> file.inputStream().use { it.copyTo(out) } }
        }.isSuccess
    }
    val text = if (saved) "Saved ${file.name} to Downloads" else "Could not save ${file.name}"
    android.widget.Toast.makeText(context, text, android.widget.Toast.LENGTH_SHORT).show()
}

/** How long the link lives, then the link itself, handed to Android's
 *  share sheet. */
@Composable
private fun ShareSheet(model: AppModel, set: ResultSet, onDismiss: () -> Unit) {
    val p = LocalPalette.current
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    // The link being made (its label) while the PC uploads the set.
    var busy by remember { mutableStateOf<String?>(null) }
    var seconds by remember { mutableStateOf(0) }
    var link by remember { mutableStateOf<String?>(null) }
    var error by remember { mutableStateOf("") }
    fun send(url: String) {
        val intent = Intent(Intent.ACTION_SEND).setType("text/plain").putExtra(Intent.EXTRA_TEXT, url).putExtra(Intent.EXTRA_SUBJECT, set.title)
        context.startActivity(Intent.createChooser(intent, "Share ${set.title}"))
    }
    LaunchedEffect(busy) {
        seconds = 0
        while (busy != null) {
            delay(1000)
            seconds++
        }
    }
    Sheet("Share a link", onDismiss) {
        val shown = link
        val making = busy
        if (making != null) {
            Row(horizontalArrangement = Arrangement.spacedBy(14.dp), verticalAlignment = Alignment.CenterVertically) {
                CircularWavyProgressIndicator(Modifier.size(36.dp), color = p.blue, trackColor = p.surface0)
                Column {
                    Text("Making a $making link", fontWeight = FontWeight.SemiBold)
                    Text("Your PC is uploading ${set.items.size} ${if (set.items.size == 1) "file" else "files"} to the share server, ${seconds}s so far. Large sets can take up to 40s.", color = p.subtext, fontSize = 13.sp)
                }
            }
        } else if (shown == null) {
            Text("Anyone with the link can open this set until it expires. Then it is deleted from the server.", color = p.subtext, fontSize = 13.sp)
            for ((label, hours) in listOf("1 hour" to 1, "1 day" to 24, "1 week" to 168)) {
                SheetItem(label) {
                    busy = label
                    error = ""
                    scope.launch {
                        try {
                            val url = model.share(set.id, hours)
                            link = url
                            send(url)
                        } catch (e: AppModel.Failure) {
                            error = e.message ?: "sharing failed"
                        }
                        busy = null
                    }
                }
            }
            if (error.isNotEmpty()) Text(error, color = p.red, fontSize = 13.sp)
        } else {
            Text(shown, Modifier.fillMaxWidth().clip(RoundedCornerShape(10.dp)).background(p.base).padding(12.dp), fontFamily = FontFamily.Monospace, fontSize = 12.sp)
            Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                Button(onClick = {
                    (context.getSystemService(Context.CLIPBOARD_SERVICE) as ClipboardManager).setPrimaryClip(ClipData.newPlainText("link", shown))
                }, Modifier.weight(1f)) { Text("Copy") }
                Button(onClick = { send(shown) }, Modifier.weight(1f)) { Text("Share") }
            }
        }
    }
}
