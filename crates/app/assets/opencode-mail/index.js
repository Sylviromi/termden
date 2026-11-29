// termden mail for opencode: pulls this tile's mailbox from termden's control
// socket and hands it to the live session through the plugin API, so mail
// arrives at a step boundary (or interrupts) instead of being typed into the
// prompt. Fails open: with no socket or no session nothing happens and termden
// falls back to typing the mail.
import net from "node:net"

const socket = process.env.TERMDEN_CONTROL_SOCKET
const me = process.env.TERMDEN_HARNESS
const POLL_MS = 1500
const RETRY_MS = 10000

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
    const controller = new AbortController()
    let active = ""
    let pausedUntil = 0
    let pulling = false

    void (async () => {
      try {
        for await (const event of ctx.event.subscribe({
          types: ["session.created"],
          signal: controller.signal,
        })) {
          const data = event.data || {}
          const id = String(data.sessionID || "")
          if (!id) continue
          if (data.parentID) children.add(id)
          else active = id
        }
      } catch {}
    })()

    // The TUI's session is the one the user prompts; child sessions (task
    // tool) never become the mail target.
    void ctx.session.hook("prompt", (event) => {
      const id = String(event.sessionID || "")
      if (id && !children.has(id)) active = id
    })

    async function pull() {
      if (!active || pulling || Date.now() < pausedUntil) return
      pulling = true
      let mail = []
      try {
        mail = JSON.parse((await request(`mail-pull ${me}`)) || "[]")
      } catch {
        pulling = false
        return
      }
      try {
        if (mail.length) {
          if (mail.some((m) => m.kind === "urgent")) {
            await ctx.session.interrupt({ sessionID: active, resume: false })
          }
          const wake = mail.some((m) => m.kind !== "info")
          await ctx.session.prompt({
            sessionID: active,
            text: format(mail),
            delivery: "steer",
            ...(wake ? {} : { resume: false }),
          })
        }
      } catch {
        pausedUntil = Date.now() + RETRY_MS
        for (const m of mail) {
          const body = { from: "0", to: me, text: `(from ${m.from}) ${m.text}`, kind: m.kind }
          await request(`mail-send ${JSON.stringify(body)}`).catch(() => {})
        }
      }
      pulling = false
    }

    const timer = setInterval(pull, POLL_MS)
    return () => {
      clearInterval(timer)
      controller.abort()
    }
  },
}
