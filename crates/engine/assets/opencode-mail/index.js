// termden mail for opencode: pulls this tile's mailbox from termden's control
// socket and hands it to the live session through the plugin API, so mail
// arrives at a step boundary (or interrupts) instead of being typed into the
// prompt. Mail is acknowledged only after the session accepted it. Fails
// open: with no socket or no session nothing happens and termden falls back to
// typing the mail.
import net from "node:net"

const socket = process.env.TERMDEN_CONTROL_SOCKET
const me = process.env.TERMDEN_HARNESS
const POLL_MS = 1500
const RETRY_MS = 10000
const TERMINAL = ["session.execution.succeeded", "session.execution.failed", "session.execution.interrupted"]

function request(line) {
  return new Promise((resolve, reject) => {
    const conn = net.createConnection(socket)
    let out = ""
    conn.setEncoding("utf8")
    conn.setTimeout(3000, () => conn.destroy(new Error("timeout")))
    conn.on("data", (chunk) => (out += chunk))
    conn.on("end", () => resolve(out.trim()))
    conn.on("error", reject)
    conn.write(line + "\n")
  })
}

const format = (mail) =>
  mail
    .map((m) => `📬 from ${m.from}${m.kind === "urgent" ? " (URGENT)" : ""}:\n${m.text}`)
    .join("\n\n")

export default {
  id: "termden-mail",
  async setup(ctx) {
    if (!socket || !me) return
    const children = new Set()
    const running = new Set()
    // Permission ids currently awaiting an answer: opencode keeps the
    // session "running" while its own TUI prompt blocks on the user, so
    // without this, termden never sees it as anything but busy.
    const waiting = new Set()
    const controller = new AbortController()
    let active = ""
    let reported = ""
    let pausedUntil = 0
    let pulling = false

    const report = () => {
      const state = waiting.size ? "needs-input" : running.size ? "busy" : "idle"
      if (state === reported) return
      reported = state
      request(`mail-status ${me} ${state}`).catch(() => (reported = ""))
    }

    // Mail goes to the session the user last worked in: created, prompted or
    // running. Child sessions (task tool) never become the target.
    // shortcut: opening an older session without prompting it is invisible to
    // plugins (`session.viewed` fires when leaving); upgrade when a "now
    // viewing" event exists.
    void (async () => {
      try {
        for await (const event of ctx.event.subscribe({
          types: [
            "session.created",
            "session.inbox.enqueued",
            "session.execution.started",
            "permission.updated",
            "permission.replied",
            ...TERMINAL,
          ],
          signal: controller.signal,
        })) {
          const data = event.data || {}
          const id = String(data.sessionID || "")
          if (!id) continue
          if (event.type === "session.created" && data.parentID) children.add(id)
          if (children.has(id)) continue
          if (event.type === "permission.updated") waiting.add(data.id)
          else if (event.type === "permission.replied") waiting.delete(data.permissionID)
          else if (event.type === "session.execution.started") running.add(id)
          else if (TERMINAL.includes(event.type)) running.delete(id)
          if (!TERMINAL.includes(event.type)) active = id
          report()
        }
      } catch {}
    })()

    async function pull() {
      // Not while a permission prompt is up: steering text in then could
      // land in that prompt instead of the chat.
      if (!active || pulling || waiting.size || Date.now() < pausedUntil) return
      pulling = true
      try {
        const mail = JSON.parse((await request(`mail-pull ${me}`)) || "[]")
        if (!mail.length) return
        try {
          if (mail.some((m) => m.kind === "urgent")) {
            await ctx.session.interrupt({ sessionID: active, resume: false })
          }
          await ctx.session.prompt({
            sessionID: active,
            text: format(mail),
            delivery: "steer",
            ...(mail.some((m) => m.kind !== "info") ? {} : { resume: false }),
          })
        } catch {
          // Not acknowledged: the mail stays unread and is offered again.
          pausedUntil = Date.now() + RETRY_MS
          return
        }
        await request(`mail-ack ${me} ${mail.map((m) => m.id).join(",")}`)
      } catch {
        // termden unreachable
      } finally {
        pulling = false
      }
    }

    // While the user writes from the phone, termden's note that they are away
    // from the PC (no localhost, no screen) goes into the system prompt, out
    // of the transcript. Checked at each prompt; mail we deliver is skipped.
    let phoneNote = ""
    try {
      void ctx.session.hook("prompt", async (event) => {
        if (String(event.prompt?.text ?? "").startsWith("📬")) return
        phoneNote = await request(`phone-note ${me}`).catch(() => "")
      })
      void ctx.session.hook("context", (event) => {
        if (phoneNote && Array.isArray(event.system)) event.system.push({ type: "text", text: phoneNote })
      })
    } catch {}

    const timer = setInterval(pull, POLL_MS)
    return () => {
      clearInterval(timer)
      controller.abort()
    }
  },
}
