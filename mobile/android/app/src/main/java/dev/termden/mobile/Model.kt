package dev.termden.mobile

import android.content.Context
import android.graphics.BitmapFactory
import android.net.Uri
import android.provider.OpenableColumns
import android.util.Base64
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.asImageBitmap
import dev.termden.phone.PhoneException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.MainScope
import kotlinx.coroutines.delay
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Semaphore
import kotlinx.coroutines.sync.withPermit
import kotlinx.coroutines.withContext
import org.json.JSONArray
import org.json.JSONObject

data class Harness(
    val id: Long,
    val name: String,
    val kind: String,
    val status: String,
    val tag: String?,
    val unread: Int,
    val title: String?,
    val live: Boolean,
) {
    val exited get() = !live
    // The PC names kinds in kebab-case (`claude-code`, `open-code`).
    val opencode get() = kind == "open-code"
}

data class Workspace(val id: Long, val name: String, val unloaded: Boolean, val agents: List<Harness>)

data class Turn(
    val role: String,
    val text: String,
    val tool: String?,
    val error: Boolean,
    val detail: String?,
    val images: List<String>,
    val queued: Boolean,
)

/** `typed`: picking it only opens a free-text reply, typed after `lines`. */
data class Choice(val label: String, val lines: List<String>, val typed: Boolean = false)
data class Prompt(val question: String, val choices: List<Choice>)
data class ModelOption(val id: String, val label: String, val detail: String?)
data class Models(val current: String?, val options: List<ModelOption>)
/** One plan window; `note` instead says why a plan has none to show. */
data class Limit(val label: String, val percent: Int, val resetsAt: Long? = null, val note: String? = null)
data class ResultItem(val caption: String, val description: String, val name: String, val kind: String)
/** A result set an agent showed the user (the PC's `results`). */
data class ResultSet(val id: Long, val from: String, val title: String, val description: String, val time: String, val items: List<ResultItem>)

/** A message just typed, shown until the polled conversation has it. */
data class Pending(val text: String, val sent: Boolean)

/** A file picked for the next message; `path` is where the PC saved it,
 *  null while it uploads. */
data class Attachment(val name: String, val path: String?)

sealed interface Screen {
    data object Loading : Screen
    data object Pair : Screen
    data object Home : Screen
    data object Settings : Screen
    data object Themes : Screen
    data object Results : Screen
    data class Result(val id: Long) : Screen
    data class Tile(val id: Long) : Screen
}

private fun JSONObject.str(key: String): String? = if (isNull(key)) null else optString(key).ifEmpty { null }

private fun parseState(json: JSONObject): Pair<Long, List<Workspace>> {
    val list = json.getJSONArray("workspaces")
    val workspaces = (0 until list.length()).map { i ->
        val ws = list.getJSONObject(i)
        val hs = ws.getJSONArray("harnesses")
        val agents = (0 until hs.length()).map { hs.getJSONObject(it) }
            // Shells have no chat, so the phone leaves them out.
            .filter { it.optString("kind") != "shell" }
            .map {
                Harness(
                    id = it.getLong("id"),
                    name = it.optString("name"),
                    kind = it.optString("kind"),
                    status = it.optString("status"),
                    tag = it.str("tag"),
                    unread = it.optInt("unread"),
                    title = it.str("agent_title") ?: it.str("title"),
                    live = it.optBoolean("live", true),
                )
            }
        Workspace(ws.getLong("id"), ws.optString("name"), ws.optBoolean("unloaded"), agents)
    }
    return json.optLong("active") to workspaces
}

private fun parseTurns(text: String): List<Turn> {
    val list = JSONArray(text)
    return (0 until list.length()).map { i ->
        val t = list.getJSONObject(i)
        val images = t.optJSONArray("images")
        Turn(
            role = t.optString("role"),
            text = t.optString("text"),
            tool = t.str("tool"),
            error = t.optBoolean("error"),
            detail = t.str("detail"),
            images = if (images == null) emptyList() else (0 until images.length()).map { images.getString(it) },
            queued = t.optBoolean("queued"),
        )
    }
}

private fun parsePrompt(text: String): Prompt? {
    if (text == "null") return null
    val json = JSONObject(text)
    val choices = json.getJSONArray("choices")
    return Prompt(json.optString("question"), (0 until choices.length()).map {
        val c = choices.getJSONObject(it)
        val lines = c.getJSONArray("lines")
        Choice(c.optString("label"), (0 until lines.length()).map { n -> lines.getString(n) }, c.optBoolean("typed"))
    })
}

/** Everything the screens show, and every action. Each action is a control
 *  line run on the PC (`Phone.call`); the state and the open chat are pushed:
 *  the PC holds `wait-state` and `conversation ... wait` until they change. */
class AppModel(private val app: Termden) {
    private val phone = app.phone
    private val scope: CoroutineScope = MainScope()
    private val prefs = app.getSharedPreferences("termden", Context.MODE_PRIVATE)

    var screen by mutableStateOf<Screen>(Screen.Loading)
    var host by mutableStateOf("termden")
    var palette by mutableStateOf(palette(prefs.getString("theme", null)))
        private set
    var active by mutableStateOf(0L)
    var workspaces by mutableStateOf(listOf<Workspace>())
    /** Whether the first `wait-state` reply has arrived, to tell "still
     *  loading" from "really no workspaces" on the home screen. */
    var stateLoaded by mutableStateOf(false)
    var linkDown by mutableStateOf(false)
    /** An action's error: stays until the screen changes. */
    var error by mutableStateOf("")
    /** The push loops' error: cleared once they get through again. */
    var loopError by mutableStateOf("")
    // Set while the PC runs an older termden than this app: newer features
    // would fail one by one, so say it once, up front.
    var pcOutdated by mutableStateOf("")
    // The PC answers `pc-update` from the release that added `pc-version`
    // on, so a known version means the phone can update it.
    var pcCanUpdate by mutableStateOf(false)
    // Progress of an update started from here: its step (empty when none
    // runs), the download's fraction (null while it can't be measured), and
    // whether the PC is restarting into it, when the link drops on purpose.
    var pcUpdate by mutableStateOf("")
    var pcUpdateProgress by mutableStateOf<Float?>(null)
    var pcRestarting by mutableStateOf(false)
    /** What the header says while the link is down. */
    val linkDownText get() = if (pcRestarting) "Restarting termden on the PC..." else "Reconnecting..."
    var muted by mutableStateOf(setOf<Long>())
    /** The home screen's workspace chip: null for All, AWAY for put away. */
    var homeFilter by mutableStateOf<Long?>(null)
    /** Use the PC's theme (`pc-theme`) instead of the one picked here. */
    var followPc by mutableStateOf(prefs.getBoolean("follow-pc", false))
        private set

    // The open tile.
    var turns by mutableStateOf(listOf<Turn>())
    /** Whether the open tile's first `conversation` reply has arrived, to
     *  tell "still loading" from "really no messages". */
    var chatLoaded by mutableStateOf(false)
    var chatLimit by mutableStateOf(CHAT_TURNS)
    var prompt by mutableStateOf<Prompt?>(null)
    var contextPercent by mutableStateOf<Int?>(null)
    var pending by mutableStateOf<Pending?>(null)
    val images = mutableStateMapOf<String, ImageBitmap>()
    /** Unsent text per tile, kept across leaving and reopening it. */
    val drafts = mutableStateMapOf<Long, String>()
    val attachments = mutableStateMapOf<Long, List<Attachment>>()

    // App updates: a header button next to Settings opens a popup with the
    // notes, an Update button, then a progress bar, like the PC.
    var updateBuild by mutableStateOf<Long?>(null)
    var updateNotes by mutableStateOf("")
    var updateOpen by mutableStateOf(false)
    var updateError by mutableStateOf("")
    var updating by mutableStateOf(false)
    var updateRead by mutableStateOf(0UL)
    var updateTotal by mutableStateOf(0UL)

    private var visible = false
    private var stateJob: Job? = null
    private var chatJob: Job? = null
    private var statsJob: Job? = null
    private var chatEtag = "-"
    private var updateChecked = 0L

    /** A left tile's chat, kept so reopening it is instant and only polls for
     *  what changed since, rather than forgetting it and fetching from
     *  scratch every time. */
    private data class ChatCache(val turns: List<Turn>, val etag: String, val limit: Int, val contextPercent: Int?)
    private val chatCache = HashMap<Long, ChatCache>()

    companion object {
        const val CHAT_TURNS = 80
        const val AWAY = -1L
        // Base64 of it stays well under the link's 16 MiB frame.
        const val MAX_UPLOAD = 10 shl 20
        private val LINK_LOST = Regex("^(connection lost|cannot reach the relay|PC offline|PC did not answer)")
    }

    init {
        scope.launch {
            val paired = io { phone.paired() }
            if (paired == null) screen = Screen.Pair
            else {
                host = paired.host
                if (screen == Screen.Loading) screen = Screen.Home
                muted = phone.muted().map { it.toLong() }.toSet()
                startLoops()
                syncPcTheme()
            }
        }
    }

    val tile get() = (screen as? Screen.Tile)?.id

    fun harness(id: Long?) = workspaces.firstNotNullOfOrNull { ws -> ws.agents.firstOrNull { it.id == id } }
    fun workspaceOf(id: Long) = workspaces.firstOrNull { ws -> ws.agents.any { it.id == id } }

    private suspend fun <T> io(block: () -> T): T = withContext(Dispatchers.IO) { block() }

    /** One control line on the PC. A lost link shows in the header (requests
     *  redial on their own); other errors are thrown for the caller. */
    suspend fun call(line: String): String = link { phone.call(line) }

    /** `call` for a reply of raw bytes. */
    suspend fun callBytes(line: String): ByteArray = link { phone.callBytes(line) }

    private suspend fun <T> link(request: () -> T): T = try {
        io(request).also { linkDown = false }
    } catch (e: PhoneException) {
        // A PC without this verb in its phone allowlist runs an older termden.
        val message = (e.message ?: "failed").let {
            if (it.contains("is not available from a phone")) "termden on this PC is too old for this: update it to the newest version" else it
        }
        if (LINK_LOST.containsMatchIn(message)) linkDown = true
        throw Failure(message, LINK_LOST.containsMatchIn(message))
    }

    /** Updates termden on the PC to the latest release and restarts it there
     *  (agents keep running), following along until it answers again. */
    fun updatePc() {
        if (pcUpdate.isNotEmpty()) return
        pcUpdate = "Asking the PC to update"
        pcUpdateProgress = null
        scope.launch {
            try {
                call("pc-update")
            } catch (e: Failure) {
                pcUpdate = ""
                if (!e.linkLost) error = e.message ?: ""
                return@launch
            }
            try {
                followPcUpdate()
            } finally {
                pcUpdate = ""
                pcUpdateProgress = null
                pcRestarting = false
            }
        }
    }

    private suspend fun followPcUpdate() {
        // About ten minutes: the download alone may take a few.
        repeat(300) {
            delay(2000)
            val status = try {
                call("pc-update-status").trim()
            } catch (e: Failure) {
                // The window and the phone link drop for a moment while the
                // PC restarts.
                if (pcRestarting || e.linkLost || e.message?.contains("window is not open") == true) return@repeat
                error = e.message ?: ""
                return
            }
            val words = status.split(' ', limit = 3)
            val tag = words.getOrElse(1) { "" }
            when (words[0]) {
                "checking" -> pcUpdate = "Looking for the latest release"
                "downloading" -> {
                    pcUpdate = "Downloading $tag"
                    pcUpdateProgress = (words.getOrElse(2) { "0" }.toIntOrNull() ?: 0) / 100f
                }
                "installed" -> {
                    pcRestarting = true
                    pcUpdate = "Installed $tag, restarting termden on the PC"
                    pcUpdateProgress = null
                }
                "failed" -> {
                    error = "The PC's update failed: ${words.getOrElse(2) { "unknown error" }}"
                    return
                }
                "unreachable" -> {
                    error = "The PC could not reach GitHub to download the update"
                    return
                }
                // A restarted window has no update on offer: done.
                "up-to-date" -> {
                    checkPcVersion()
                    return
                }
            }
        }
        error = "The PC's update did not finish; check termden on the PC"
    }

    /** `a` is an older release than `b`; an empty `a` is older than anything. */
    private fun olderThan(a: String, b: String): Boolean {
        fun parts(v: String) = v.split('.').map { it.takeWhile(Char::isDigit).toIntOrNull() ?: 0 }
        if (a.isEmpty()) return true
        val (x, y) = parts(a) to parts(b)
        for (i in 0 until maxOf(x.size, y.size)) {
            val d = x.getOrElse(i) { 0 } - y.getOrElse(i) { 0 }
            if (d != 0) return d < 0
        }
        return false
    }

    class Failure(message: String, val linkLost: Boolean) : Exception(message)

    /** Runs an action; its error (not a lost link) shows as a banner. */
    fun act(vararg lines: String, then: suspend () -> Unit = {}) {
        scope.launch {
            try {
                for (line in lines) call(line)
                then()
            } catch (e: Failure) {
                if (!e.linkLost) error = e.message ?: ""
            }
        }
    }

    fun setVisible(on: Boolean) {
        visible = on
        phone.setVisible(on)
        // Nothing is fetched while hidden (the Rust watch posts alerts then).
        if (on) {
            startLoops()
            syncPcTheme()
        } else stopLoops()
    }

    private fun startLoops() {
        if (!visible || screen == Screen.Pair || screen == Screen.Loading) return
        stateLoop()
        tile?.let { chatLoop(it) }
        checkPcVersion()
    }

    /** Asked each time the app comes up, so updating the PC clears it. */
    private fun checkPcVersion() {
        scope.launch {
            val pc = try {
                call("pc-version").trim()
            } catch (e: Failure) {
                if (e.linkLost) return@launch
                "" // Older than the verb itself.
            }
            val app = BuildConfig.VERSION_NAME
            pcCanUpdate = pc.isNotEmpty()
            // The release on offer is only known to the PC's own update check
            // (the window must be open to answer); it may be newer than this app.
            val offered = if (pcCanUpdate && pcUpdate.isEmpty()) {
                (try { call("pc-update-status").trim() } catch (_: Failure) { "" }).takeIf { it.startsWith("offered ") }?.removePrefix("offered ")
            } else null
            pcOutdated = when {
                offered != null -> "v$pc to $offered"
                pc.isEmpty() -> "Needs v$app, update it on the PC"
                olderThan(pc, app) -> "v$pc to v$app"
                else -> ""
            }
        }
    }

    private fun stopLoops() {
        stateJob?.cancel()
        chatJob?.cancel()
        statsJob?.cancel()
    }

    private fun stateLoop() {
        stateJob?.cancel()
        stateJob = scope.launch {
            var etag = "-"
            while (isActive) {
                try {
                    val reply = call("wait-state $etag")
                    if (!isActive) return@launch
                    loopError = ""
                    if (reply == "same") continue
                    val cut = reply.indexOf('\n')
                    etag = reply.substring(0, cut)
                    val (a, ws) = parseState(JSONObject(reply.substring(cut + 1)))
                    val before = harness(tile)?.status
                    active = a
                    workspaces = ws
                    stateLoaded = true
                    // Closed on the PC: its chat would only answer "unknown harness".
                    tile?.let { t -> if (harness(t) == null) { goHome(); chatCache.remove(t) } }
                    if (tile != null && harness(tile)?.status != before) refreshPrompt()
                    checkUpdate()
                } catch (e: Failure) {
                    if (!e.linkLost) loopError = e.message ?: ""
                    // Updates come from the update server, not the PC: a fix
                    // for a broken link must still reach the phone.
                    checkUpdate()
                    delay(3000)
                }
            }
        }
    }

    private fun chatLoop(id: Long) {
        chatJob?.cancel()
        chatJob = scope.launch {
            while (isActive && tile == id) {
                try {
                    val reply = call("conversation $id $chatLimit $chatEtag wait")
                    if (!isActive || tile != id) return@launch
                    loopError = ""
                    chatLoaded = true
                    if (reply != "same") {
                        val cut = reply.indexOf('\n')
                        chatEtag = reply.substring(0, cut)
                        turns = parseTurns(reply.substring(cut + 1))
                        pending?.let { p -> if (turns.any { it.role == "user" && it.text == p.text }) pending = null }
                        refreshPrompt()
                    }
                } catch (e: Failure) {
                    if (!e.linkLost) loopError = e.message ?: ""
                    delay(2000)
                }
            }
        }
        statsJob?.cancel()
        statsJob = scope.launch {
            while (isActive && tile == id) {
                contextPercent = try {
                    agentContext(JSONObject(call("stats")), id)
                } catch (e: Exception) {
                    null
                }
                delay(10_000)
            }
        }
    }

    // Context used: the figure the PC's own stats pane shows (now computed
    // for opencode too, from the model's real context window); null while
    // the PC window is closed or the agent is untracked.
    private fun agentContext(stats: JSONObject, id: Long): Int? {
        val wss = stats.optJSONArray("workspaces") ?: return null
        for (i in 0 until wss.length()) {
            val agents = wss.getJSONObject(i).optJSONArray("agents") ?: continue
            for (n in 0 until agents.length()) {
                val a = agents.getJSONObject(n)
                if (a.optLong("id") == id && !a.isNull("context_percent")) return Math.round(a.getDouble("context_percent")).toInt()
            }
        }
        return null
    }

    /** The question or permission prompt waiting on the open tile, read by
     *  the PC (`prompt`). Asked again after anything that may bring one up. */
    fun refreshPrompt(after: Long = 0) {
        val id = tile ?: return
        scope.launch {
            delay(after)
            try {
                val found = parsePrompt(call("prompt $id"))
                if (tile == id) prompt = found
            } catch (e: Failure) {
                if (!e.linkLost) error = e.message ?: ""
            }
        }
    }

    fun pick(choice: Choice) = act(*choice.lines.toTypedArray()) { refreshPrompt(400) }

    /** A typed choice: pick it, then type the reply into what it opened. */
    fun answer(choice: Choice, text: String) = act(*choice.lines.toTypedArray()) {
        delay(400)
        say(text, interrupt = false)
    }

    fun openTile(id: Long) {
        stashChat()
        val cached = chatCache[id]
        if (cached != null) {
            chatEtag = cached.etag
            turns = cached.turns
            chatLoaded = true
            chatLimit = cached.limit
            contextPercent = cached.contextPercent
        } else {
            chatEtag = "-"
            turns = emptyList()
            chatLoaded = false
            chatLimit = CHAT_TURNS
            contextPercent = null
        }
        prompt = null
        pending = null
        error = ""
        screen = Screen.Tile(id)
        if (visible) chatLoop(id)
        refreshPrompt()
    }

    /** Remembers the open tile's chat under its own id, for `openTile`. */
    private fun stashChat() {
        val id = tile ?: return
        chatCache[id] = ChatCache(turns, chatEtag, chatLimit, contextPercent)
    }

    fun goHome() {
        stashChat()
        chatJob?.cancel()
        statsJob?.cancel()
        error = ""
        screen = Screen.Home
    }

    fun openSettings() {
        error = ""
        screen = Screen.Settings
    }

    fun openThemes() {
        screen = Screen.Themes
    }

    // Results agents showed the user, viewed and shared from here.

    var results by mutableStateOf<List<ResultSet>?>(null)
    val resultImages = mutableStateMapOf<String, ImageBitmap>()
    /** Images the PC could not send (deleted since, or too big). */
    val resultGone = mutableStateMapOf<String, String>()

    fun openResults() {
        error = ""
        screen = Screen.Results
        scope.launch {
            try {
                val list = JSONArray(call("results"))
                results = (0 until list.length()).map { i ->
                    val s = list.getJSONObject(i)
                    val items = s.getJSONArray("items")
                    ResultSet(
                        s.getLong("id"), s.optString("from"), s.optString("title"), s.optString("description"), s.optString("time"),
                        (0 until items.length()).map { n ->
                            val it = items.getJSONObject(n)
                            ResultItem(it.optString("caption"), it.optString("description"), it.optString("name"), it.optString("kind"))
                        },
                    )
                }
            } catch (e: Failure) {
                if (!e.linkLost) error = e.message ?: ""
            }
        }
    }

    fun openResult(id: Long) {
        error = ""
        screen = Screen.Result(id)
    }

    /** One image of a set, fetched from the PC once: a thumbnail for the
     *  list of sets (`thumb`), else a preview shrunk to fit the phone.
     *  Call it from the composable showing it: leaving the screen cancels
     *  the fetches still queued. False when the link dropped: try again. */
    suspend fun resultImage(id: Long, index: Int, thumb: Boolean = false): Boolean {
        val key = if (thumb) "$id/$index/t" else "$id/$index"
        if (resultImages.containsKey(key) || resultGone.containsKey("$id/$index")) return true
        // All replies share one link: a screen full of images asked at once
        // queued behind each other past the reply timeout, and the link
        // dropped, so a few at a time, in the order they are shown.
        return resultSlots.withPermit {
            try {
                val bytes = resultBytes(id, index, if (thumb) "thumb" else "preview")
                val bitmap = io { BitmapFactory.decodeByteArray(bytes, 0, bytes.size) }
                if (bitmap != null) resultImages[key] = bitmap.asImageBitmap() else resultGone["$id/$index"] = "not an image the phone can show"
                true
            } catch (e: Failure) {
                val retry = e.linkLost || e.message?.contains("took too long") == true
                if (!retry) resultGone["$id/$index"] = e.message ?: "unavailable"
                !retry
            }
        }
    }

    /** A file of a set as raw bytes: `thumb`, `preview` or `full`. PCs before
     *  v0.13.6 only send base64, with no thumbnails. */
    private suspend fun resultBytes(id: Long, index: Int, size: String): ByteArray = try {
        callBytes("result-bytes $id $index $size")
    } catch (e: Failure) {
        if (e.message?.contains("too old") != true) throw e
        Base64.decode(call(if (size == "full") "result-file $id $index" else "result-file $id $index preview"), Base64.DEFAULT)
    }

    private val resultSlots = Semaphore(2)

    /** One file of a set, downloaded to the cache for another app to open;
     *  null (with the error shown) if the PC refused it. */
    suspend fun resultFile(context: Context, id: Long, index: Int, name: String): java.io.File? = try {
        val file = java.io.File(context.cacheDir, "results/$id-$index/${java.io.File(name).name}")
        if (!file.exists()) {
            val bytes = resultBytes(id, index, "full")
            io { file.parentFile!!.mkdirs(); file.writeBytes(bytes) }
        }
        file
    } catch (e: Failure) {
        if (!e.linkLost) error = e.message ?: ""
        null
    }

    /** A link to the set on the share server that dies after `hours`. */
    // `wait`: the copy to the server may take longer than a plain reply.
    suspend fun share(id: Long, hours: Int): String = call("share $id $hours wait").trim()

    fun loadEarlier() {
        val id = tile ?: return
        chatLimit += CHAT_TURNS
        chatEtag = "-"
        chatLoop(id)
    }

    fun openTapped(harness: Long) {
        if (screen != Screen.Pair && tile != harness) openTile(harness)
    }

    // Pairing

    suspend fun pair(text: String, name: String): String? = try {
        val paired = io { phone.pair(text, name) }
        host = paired.host
        screen = Screen.Home
        startLoops()
        null
    } catch (e: PhoneException) {
        e.message
    }

    fun unpair() {
        stopLoops()
        scope.launch {
            io { phone.forget() }
            workspaces = emptyList()
            screen = Screen.Pair
        }
    }

    // Home and the agent menu

    fun add(kind: String, ws: Long) {
        scope.launch {
            try {
                openTile(call("add $kind $ws").trim().toLong())
            } catch (e: Failure) {
                if (!e.linkLost) error = e.message ?: ""
            }
        }
    }

    fun activate(ws: Long) = act("activate $ws")
    fun putAway(ws: Long) = act("unload $ws")

    // Closes the workspace for good: every agent in it ends, like `close`.
    fun closeWorkspace(ws: Long) {
        workspaces.firstOrNull { it.id == ws }?.agents?.forEach { chatCache.remove(it.id) }
        if (workspaceOf(ws)?.agents?.any { it.id == tile } == true) goHome()
        act("remove-workspace $ws")
    }

    // A restart starts a new session; the old chat no longer applies.
    fun restart(id: Long) {
        chatCache.remove(id)
        act("restart $id")
    }

    // Closing ends the agent for good (its tmux session is killed).
    fun close(id: Long) {
        if (tile == id) goHome()
        chatCache.remove(id)
        act("close $id")
    }

    fun toggleMute(id: Long) {
        val on = id !in muted
        phone.setMuted(id.toULong(), on)
        muted = phone.muted().map { it.toLong() }.toSet()
    }

    suspend fun models(id: Long): Models {
        val json = JSONObject(call("models $id"))
        val options = json.getJSONArray("options")
        return Models(json.str("current"), (0 until options.length()).map {
            val o = options.getJSONObject(it)
            ModelOption(o.getString("id"), o.optString("label"), o.str("detail"))
        })
    }

    // Claude asks to confirm a switch mid-conversation, without a bell.
    fun switchModel(id: Long, model: String) = act("model $id $model") { refreshPrompt(800) }

    suspend fun planLimits(): List<Limit> = try {
        val plans = JSONObject(call("stats")).optJSONArray("plans") ?: JSONArray()
        (0 until plans.length()).flatMap { i ->
            val plan = plans.getJSONObject(i)
            val limits = plan.optJSONArray("limits") ?: JSONArray()
            val windows = (0 until limits.length()).map {
                val l = limits.getJSONObject(it)
                val resets = if (l.isNull("resets_at")) null else l.optLong("resets_at")
                Limit("${plan.optString("name")}, ${l.optString("label")}", Math.round(l.optDouble("used_percent")).toInt(), resets)
            }
            val note = if (plan.isNull("note")) "" else plan.optString("note")
            if (note.isNotEmpty()) windows + Limit(plan.optString("name"), 0, note = note) else windows
        }
    } catch (e: Exception) {
        emptyList()
    }

    fun setTheme(p: Palette) {
        palette = p
        followPc = false
        prefs.edit().putString("theme", p.id).putBoolean("follow-pc", false).apply()
    }

    fun followPcTheme(on: Boolean) {
        followPc = on
        prefs.edit().putBoolean("follow-pc", on).apply()
        if (on) syncPcTheme() else palette = palette(prefs.getString("theme", null))
    }

    /** Take the PC's theme while following it. A PC too old for `pc-theme`
     *  (or offline) leaves the current one. */
    private fun syncPcTheme() {
        if (!followPc) return
        scope.launch {
            try {
                val id = call("pc-theme").trim()
                if (followPc && PALETTES.any { it.id == id }) palette = palette(id)
            } catch (e: Failure) {
            }
        }
    }

    // Typing

    /** Lines of a message are joined with ctrl-j, a newline inside the prompt
     *  for Claude and opencode alike (Enter would send it). `interrupt`: Esc
     *  first (twice for opencode, like urgent mail), only while it works,
     *  since Esc would answer a waiting dialog. */
    fun say(text: String, interrupt: Boolean) {
        val id = tile ?: return
        val h = harness(id)
        val stops = if (interrupt && h?.status == "working") (if (h.opencode) 2 else 1) else 0
        // The agent can't see the phone's files: each is saved on the PC
        // (`upload`) and its path goes in the message for the agent to read.
        val files = attachments.remove(id).orEmpty()
        val clean = (text.replace("\r", "").trim() + files.joinToString("") { "\n\n[Attached: ${it.path}]" }).trim()
        if (clean.isNotEmpty()) pending = Pending(clean, false)
        scope.launch {
            try {
                repeat(stops) {
                    call("key $id escape")
                    delay(150)
                }
                if (stops > 0) delay(300)
                clean.split("\n").forEachIndexed { i, line ->
                    if (i > 0) call("key $id ctrl-j")
                    if (line.isNotEmpty()) call("send $id $line")
                }
                call("key $id enter")
                val mine = pending
                if (mine != null && mine.text == clean) {
                    pending = mine.copy(sent = true)
                    // In case the PC never reports this exact text back.
                    delay(2000)
                    if (pending?.text == clean) pending = null
                }
            } catch (e: Failure) {
                pending = null
                if (!e.linkLost) error = e.message ?: ""
            }
        }
    }

    /** Upload a picked file to the PC for the open tile's next message. */
    fun attach(uri: Uri) {
        val id = tile ?: return
        val resolver = app.contentResolver
        scope.launch {
            var a: Attachment? = null
            try {
                val (name, size) = io {
                    resolver.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME, OpenableColumns.SIZE), null, null, null)?.use {
                        if (it.moveToFirst()) it.getString(0) to (if (it.isNull(1)) -1L else it.getLong(1)) else null
                    }
                } ?: ("attachment" to -1L)
                if (size > MAX_UPLOAD) throw Failure("$name is over ${MAX_UPLOAD shr 20} MiB", false)
                val added = Attachment(name, null)
                a = added
                attachments[id] = attachments[id].orEmpty() + added
                val bytes = io { resolver.openInputStream(uri)?.use { it.readBytes() } } ?: throw Failure("cannot read $name", false)
                if (bytes.size > MAX_UPLOAD) throw Failure("$name is over ${MAX_UPLOAD shr 20} MiB", false)
                val b64 = { b: ByteArray -> Base64.encodeToString(b, Base64.NO_WRAP) }
                val path = call("upload $id ${b64(name.toByteArray())} ${io { b64(bytes) }}").trim()
                // By identity: removed meanwhile (its X), it stays removed.
                attachments[id]?.let { list -> attachments[id] = list.map { if (it === added) added.copy(path = path) else it } }
            } catch (e: Exception) {
                attachments[id]?.let { list -> attachments[id] = list.filter { it !== a } }
                if (e !is Failure || !e.linkLost) error = e.message ?: "attach failed"
            }
        }
    }

    fun detach(id: Long, a: Attachment) {
        attachments[id] = attachments[id].orEmpty().filter { it !== a }
    }

    /** Stop the agent: Esc only, no Enter (that could answer a dialog). */
    fun interrupt() {
        val h = harness(tile) ?: return
        if (h.status != "working") return
        val presses = if (h.opencode) 2 else 1
        scope.launch {
            try {
                repeat(presses) {
                    call("key ${h.id} escape")
                    delay(150)
                }
            } catch (e: Failure) {
                if (!e.linkLost) error = e.message ?: ""
            }
        }
    }

    /** An image of the chat by key, fetched from the PC once. */
    fun image(key: String) {
        val id = tile ?: return
        if (images.containsKey(key) || !fetching.add(key)) return
        scope.launch {
            try {
                val url = call("image $id $key")
                val bytes = Base64.decode(url.substringAfter(','), Base64.DEFAULT)
                val bitmap = io { BitmapFactory.decodeByteArray(bytes, 0, bytes.size) }
                if (bitmap != null) images[key] = bitmap.asImageBitmap()
            } catch (e: Exception) {
                fetching.remove(key)
            }
        }
    }

    private val fetching = mutableSetOf<String>()

    // Updates: new builds come from the update server (see Phone.downloadUpdate).

    private fun checkUpdate() {
        if (System.currentTimeMillis() - updateChecked < 60_000) return
        updateChecked = System.currentTimeMillis()
        scope.launch {
            try {
                val offer = io { phone.updateAvailable() }
                updateBuild = offer?.build?.toLong()
                updateNotes = offer?.notes ?: ""
            } catch (e: PhoneException) {
                // Offline: try again in 15 s rather than on every redial.
                updateChecked = System.currentTimeMillis() - 45_000
            }
        }
    }

    fun installUpdate(context: Context) {
        if (updating) return
        updating = true
        updateError = ""
        updateRead = 0UL
        updateTotal = 0UL
        val progress = scope.launch {
            while (isActive) {
                delay(400)
                val p = phone.downloadProgress()
                updateRead = p.read
                updateTotal = p.total
            }
        }
        scope.launch {
            try {
                val path = io { phone.downloadUpdate() }
                progress.cancel()
                install(context, path)
                updateOpen = false
            } catch (e: PhoneException) {
                progress.cancel()
                updateError = e.message ?: "failed"
            } finally {
                updating = false
            }
        }
    }
}
