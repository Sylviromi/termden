# Changelog

What changed in each release, for people using termden. The release workflow
publishes the section for a tag as its release notes, and the in-app update
popup shows it: write a `## vX.Y.Z` section before tagging (CI refuses tags
without one). Keep it to what users notice, one line each.

## v0.13.6

- Phone: result images load quickly even on slow connections: small thumbnails in the list, a few images at a time, and images that failed load again on their own
- Phone: on the same Wi-Fi as the PC the app connects to it directly, so images, files and chats are much faster at home (Android asks for local network access)
- Phone: making a share link shows what it is doing and how long it has taken instead of just "..."

## v0.13.5

- Phone: with termden's window closed, plan limits answer at once instead of making the phone wait for opencode, which could stall the app
- Phone: a connection that keeps answering late is redialed instead of failing every request with "the PC took too long"
- Phone: a spinner while a result file downloads or opens, and update bars are wavy from start to end

## v0.13.4

- opencode Go limits show again with opencode 2, which keeps its keys in its database instead of auth.json
- Phone: PC updates show as a card with an Update button, like app updates, and update progress is a wavy bar
- Phone: one slow answer from the PC no longer drops the connection; only that request fails, so the app stops reconnecting over and over on slow networks

## v0.13.3

- Phone: share links work from any PC; they no longer need ssh access to the share server (sets up to 90 MiB)
- Phone: result images load as small previews, so opening results no longer drops the connection and shows "Reconnecting"
- Phone: every result file has a download button that saves it to Downloads; Open is only for files that aren't images, and Share sends a link to the whole set
- Results are kept for a week; sets whose files are all gone are dropped (the files themselves are never touched)
- Phone: updating the PC shows a progress card and says termden is restarting instead of "Reconnecting"
- Settings: the background service reads Start with the PC, Off or On, says what each does, and stays on screen when you press it
- opencode Go limits are read from opencode's documented endpoint with your Go key

## v0.13.2

- Run termden in the background: Settings can install a service that keeps your agents and the phone connection going from boot, with the window closed
- opencode Go limits (5 hours, week, month) show with any opencode version, with no opencode tile open, and say why when they can't be read (an expired key, no Go plan)
- Phone: opencode agents show as opencode, not Claude, and interrupting one works
- Phone: plan limits show when they reset, and still show with the PC's window closed
- Share links: every file has a Download button
- Phone: a smaller close button on put-away workspaces

## v0.13.1

- Phone: update termden on the PC from the phone; it installs the latest release and restarts there, and your agents keep running
- Phone: says when the PC runs an older termden than the app, instead of failing one feature at a time
- Phone: leaves the chat of an agent that was closed on the PC, instead of showing "unknown harness"
- Phone: a result file deleted from the PC says so, instead of a raw file error
- opencode agents no longer take termden's instructions to mean they are Claude

## v0.13.0

- Phone: a redesigned app with workspace chips, a Needs you list, a question card you can type into, and all 51 PC themes
- Phone: see the results agents showed you, open or share any of their files, or share a whole set as a link that expires
- Phone: attach photos and documents to a message; they are saved on the PC for the agent
- Phone: agents are told when you write from the phone, so they show you results instead of pointing you at localhost or the PC's screen
- Phone: choices that open a typed reply ask for the text, and the app can follow the PC's theme
- Phone: pick any model of opencode's signed-in providers, from a list that scrolls
- Phone: close a put-away workspace for good; reopening a chat is instant
- Phone: app updates are offered even while the PC can't be reached
- Claude questions that ring no bell (a model switch, folder trust) now mark the agent as needing you, except in the tile you are looking at
- New Claude agents trust their folder, so their first turn never stalls on that prompt
- opencode agents show how full their context is, like Claude's
- The chat no longer loses older messages behind a few huge tool calls

## v0.12.2

- Phone: the chat folds back-to-back thinking and tool calls into one quiet, collapsible card instead of a bubble each
- Phone: a choice with no way to type a reply ("Chat about this", "tell Claude what to do differently") no longer shows as a dead button
- Phone: Claude's and opencode's `/btw` side question now shows its answer with a Close button, instead of staying invisible
- Phone: the chat no longer flickers stale messages in and out when it suddenly changes (e.g. `/clear`)
- Phone: an open question no longer pushes the message box off screen when the keyboard is up

## v0.12.1

- Phone: pairing scans with a QR scanner built into the app; it asks for the camera itself and no longer needs a Google Play services download
- Phone: a connection error clears itself once the app gets through again, and "termden on the PC is too old" only shows when it is

## v0.12.0

- Phone: the app is now native (Kotlin and Compose) instead of a web page; it updates over the old one and keeps its pairing
- Phone: workspaces and chats update the moment something changes, instead of every few seconds, and requests no longer wait behind each other
- Phone: switch an agent's model from its menu; start an exited agent again
- Phone: messages can have several lines; "Load earlier messages" shows more of a long chat
- Phone: questions and permission prompts are read by termden on the PC, including Claude's model-switch confirmation, which rang no bell
- Phone: a "Reconnecting" pill replaces error banners while the link redials
- Phone: chat only; the terminal view and shell tiles are gone from the phone
- Phone: alerts for your mail kept coming only until the activity feed held 200 entries; they now keep coming
- Phone: theme picker, settings popup with plan limits, image viewer, interrupt-and-send, and fixes to opencode's permission prompt and the update download progress
- Phone: needs this termden version or newer on the PC

## v0.11.2

- Phone: the chat shows opencode's replies, thinking and tool calls again (opencode 2.4 stores them differently); its scripted tool calls show their first line instead of raw JSON

## v0.11.1

- Phone: when an agent asks you something or wants permission, the chat shows its choices as buttons; tap one to answer
- Phone: close an agent from its tile (with a confirm)
- Phone: workspaces you put away are listed folded at the bottom of the home screen; tap one to load it. New workspaces come from your Home agent
- Phone: the key bar (Esc, Ctrl C, Tab, arrows) is gone; the Terminal tab stays for a look at what is happening

## v0.11.0

- termden now runs a background service that owns your workspaces, agents and messages, so everything keeps going with the window closed: agents still message each other and you, and the phone app still shows chats, sends messages and gets notifications. Reopen the window and it is all there. Agents were already kept alive by tmux; now the rest is too
- The update restarts that service by itself; nothing to run by hand
- Phone: hold Send for "Interrupt and send", which stops the agent's current turn first
- Phone: a message you send while Claude is working shows as "Queued" until Claude reads it, like in the terminal
- Phone: the opencode chat follows the session the tile is really using

## v0.10.1

- The phone chat shows what the agent thought (tap "Thinking") and what each tool call sent and got back (tap the call), plus images: screenshots a tool returned and pictures pasted into a prompt
- Restarting termden after an update now also restarts the phone server, so it never keeps running old code
- The phone chat no longer ends with a stray "null"
- The phone app icon fits round launcher masks
- `~/.local/state/termden/remote.log` lists what each phone did (typed text by length only), for when something from the phone does not arrive

## v0.10.0

- New: an Android app to follow and drive your agents from anywhere. Pair it once by scanning the QR code from `termdenctl remote pair`; after that termden keeps a background server running so the phone reconnects on its own. Traffic is end-to-end encrypted ([tether](https://github.com/Sylviromi/tether)); the relay in between keeps no state and cannot read it
- On the phone, agent tiles read as a chat (messages, replies, one line per tool call, and the agent's question when it waits for you); every tile also has the full terminal in colour, with keys and typing
- Phone notifications while the app is open, also in the background: an agent needs input, finished, failed, or messaged you
- Agents can message you directly (`termden_send_mail` to `user`): it shows in the activity feed and on your phone
- The phone app updates itself from the release server

## v0.9.0

- Better agent-to-agent messages: they carry their full text (no more "you have mail" followed by a lookup), and a sender can mark one `info` (never wakes anyone), `ask` (default) or `urgent` (stop, cancel: interrupts a busy agent)
- Claude agents receive mail between tool calls, mid-turn, through a hook; opencode agents get it through a small per-tile plugin that steers or interrupts the live session. Mail is only marked read once it was really handed over
- opencode tiles now show their real working/idle state instead of a guess from screen activity
- The results viewer opens images in a page with zoom, pan and arrow keys; images on the stable link load again

## v0.8.2

- Much faster redraws while Claude works: its spinner and tree glyphs (`✻ ⎿ ⏵`) are drawn from a bundled symbol font instead of a search through every installed font on each frame

## v0.8.1

- Faster start: the shell PATH lookup now runs while the window comes up, so the first tiles attach without waiting for it
- No more repeated "needs your input" notifications for agents that were already waiting when termden started

## v0.8.0

- With Rhodon's `rhodon-mcp` installed, claude and opencode agents get a project memory: a `rhodon` tool set pinned to their workspace folder (they cannot name or reach other projects), a `compact` tool to tidy it, and a line in their prompt to use it

## v0.7.0

- New agents get a unique name and pronouns from termden itself, so it no longer depends on the agent calling a tool; `/clear` keeps them. The `termden_set_name` and `termden_set_pronouns` tools are gone (`termdenctl rename` and `termdenctl pronouns` remain for you)

## v0.6.0

- Results links are stable: `…/r/` always shows the newest result an agent shared and reloads itself when it changes, so you keep one tab open; older sets move to History (`…/r/all/`)
- opencode tiles show a prompt-cache timer: "cache Nm left" in the last ten minutes, then "cache cold · /new saves ~Nk". The lifetime is measured per model from your own history instead of guessed
- Workspaces with no agents (only shells) that nobody has touched for 30 minutes unload themselves; their sessions keep running
- Less lag with many agents: output from tiles you cannot see no longer redraws the window, and redraws from terminal output are capped at about 30 per second
- The opencode Go limits and a tile's usage no longer vanish from Stats when a read of opencode's data fails for a moment

## v0.5.0

- "Check now" in Settings (and `termdenctl update check`) looks for a new release right away instead of waiting for the next poll; when one is found the button becomes "Update"
- Right-clicking an agent in the sidebar opens its own menu with Close, instead of the workspace's menu
- Right-click menus fade and slide in and out

## v0.4.0

- Activity is now a screen: a resizable tile in the canvas you can drag, zoom and close, shaped like a group chat. Messages between agents are collapsed bubbles you click to read, and shared results carry an "open results" link; app and workspace notices are left out
- Stats is a tile too, opened per workspace beside the focused tile instead of a fixed strip on the right
- A Home workspace with its own agent, a right-click menu on workspaces, and workspaces you can put away (unload) without stopping their agents
- `termdenctl activity on|off`

## v0.3.0

- New Sidebar setting: Pinned (as before) or Auto-hide, which hides the sidebar until you move the pointer to the left screen edge and slides it out over the tiles
- Desktop notification when an agent needs input or shares results, with the termden icon, grouped under its desktop entry
- Agents keep the same color across restarts
- A divider between the ACTIVITY and STATS toggles

## v0.2.0

- The activity feed collapses: ACTIVITY and STATS toggles now sit in the sidebar footer (the "working / harnesses" tally is gone), and the choice is remembered
- Rounded outer window corners under GNOME (square when maximized, snapped or fullscreen)
- Removing a workspace takes a second click within 3 seconds instead of an inline confirm row
- New workspaces start empty instead of with a shell tile
- Agents no longer get `termden_ask_user_choice`: they use their own question tool, and `termden_show_results` still shows images and files in your browser
- The activity feed says "shared N results" without listing the titles

## v0.1.7

- 51 colour themes, dark and light: click the theme in Settings to open a searchable panel of all of them
- Agents can show you what they made (images, screenshots, videos, files) as a gallery in your browser
- termden never restarts on its own any more: new builds and agents only offer a Restart in the sidebar
- Updates now appear as a button next to Settings, with what's new, a progress bar, and a restart you confirm
- F11 toggles fullscreen
- Smooth scrolling in the activity feed and the theme list
- The activity feed no longer jumps to the bottom while you are reading older entries
- Fixed: collapsed workspaces showed an arrow pointing the wrong way; empty workspaces lacked spacing

## v0.1.6

- Window buttons now show on maximized windows under GNOME
- `termdenctl state` reports title bar details, to help with bug reports

## v0.1.5

- Smaller download: release binaries are stripped

## v0.1.4

- Fonts and icons are built in: termden no longer crashes on machines that lack them
- New Title bar setting (Auto, System, None); on desktops that draw no title bar, termden adds its own minimize, maximize and close buttons and resizable edges

## v0.1.3

- `cargo binstall termden` installs the prebuilt binary without compiling
- Building from source explains which system packages are missing

## v0.1.2

- `termdenctl` now ships inside the `termden` package

## v0.1.1

- Much lower CPU use while idle

## v0.1.0

- First release
