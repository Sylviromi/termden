//! Mailboxes: agents message each other through termden instead of typing
//! into each other's prompts. The text is pulled with `termden_read_mail`
//! (MCP) or `termdenctl mail read`; an idle agent only gets a one-line nudge.

use std::time::{Duration, Instant};

use gpui::{Context, Timer};
use termden_core::{HarnessId, HarnessKind, HarnessStatus, Mail, MailKind};

use crate::state::{Mode, TermdenApp};

const KEEP_READ: usize = 100;
/// How long the human must have been quiet before a nudge may be typed.
const HUMAN_QUIET: Duration = Duration::from_secs(5);
/// Longest message typed whole; longer ones are previewed and pulled.
const INLINE_MAX: usize = 500;
/// How long urgent mail may wait for a busy agent's hook before we interrupt.
/// An opencode tile whose plugin pulled this recently gets mail from it, not keystrokes.
pub const PLUGIN_ALIVE: Duration = Duration::from_secs(6);
const URGENT_GRACE: Duration = Duration::from_secs(3);

impl TermdenApp {
    pub fn send_mail(
        &mut self,
        from: Option<HarnessId>,
        to: HarnessId,
        text: String,
        kind: MailKind,
    ) -> &'static str {
        let sender_color = from
            .and_then(|id| self.harness(id))
            .map(|(w, h)| h.color.unwrap_or(w.accent));
        let from = from.and_then(|id| self.harness(id)).map_or_else(
            || "user".to_string(),
            |(_, h)| match h.tag.as_str() {
                "" => h.name.clone(),
                tag => format!("{} [{tag}]", h.name),
            },
        );
        if let Some((workspace, target)) = self.harness(to) {
            let target = (
                target.name.clone(),
                target.color.unwrap_or(workspace.accent),
            );
            let sender = from.split(" [").next().unwrap_or(&from).to_string();
            self.log(
                sender,
                "sent a message".into(),
                sender_color.unwrap_or(usize::MAX),
            );
            if let Some(entry) = self.activity.last_mut() {
                entry.to = Some(target);
                entry.detail = Some(text.clone());
            }
        }
        let id = self.mail.iter().map(|m| m.id).max().unwrap_or(0) + 1;
        self.mail.push(Mail {
            id,
            to,
            from,
            text,
            read: false,
            kind,
        });
        let mut excess = self
            .mail
            .iter()
            .filter(|m| m.read)
            .count()
            .saturating_sub(KEEP_READ);
        self.mail.retain(|m| {
            let drop = m.read && excess > 0;
            excess -= drop as usize;
            !drop
        });
        self.sync_unread();
        self.save();
        let idle = self
            .harness(to)
            .is_some_and(|(_, h)| h.status == HarnessStatus::Idle);
        match (kind, idle) {
            (MailKind::Info, _) => {
                "queued; info mail never wakes the agent, it sees it when it next acts"
            }
            (MailKind::Urgent, false) => {
                "queued; the agent is busy, it gets it at its next step or is interrupted within seconds"
            }
            (_, true) => "queued; the agent is idle, delivery follows within seconds",
            (_, false) => "queued; the agent is busy, it gets it at its next step or when idle",
        }
    }

    /// Unread mail for `id`, marked read.
    pub fn read_mail(&mut self, id: HarnessId) -> Vec<Mail> {
        let mut out = Vec::new();
        for mail in self.mail.iter_mut().filter(|m| m.to == id && !m.read) {
            mail.read = true;
            out.push(mail.clone());
        }
        self.sync_unread();
        self.save();
        out
    }

    /// Unread mail for `id` without marking it read; the receiver confirms
    /// with `ack_mail` once it really has it, so a failed handover loses nothing.
    pub fn peek_mail(&mut self, id: HarnessId) -> Vec<Mail> {
        let mut next = self.mail.iter().map(|m| m.id).max().unwrap_or(0);
        for mail in self.mail.iter_mut().filter(|m| m.id == 0) {
            next += 1;
            mail.id = next;
        }
        self.mail
            .iter()
            .filter(|m| m.to == id && !m.read)
            .cloned()
            .collect()
    }

    pub fn ack_mail(&mut self, id: HarnessId, ids: &[u64]) {
        mark_read(&mut self.mail, id, ids);
        self.sync_unread();
        self.save();
    }

    pub fn sync_unread(&mut self) {
        for workspace in &mut self.workspaces {
            for harness in &mut workspace.harnesses {
                harness.unread = self
                    .mail
                    .iter()
                    .filter(|m| m.to == harness.id && !m.read)
                    .count() as u16;
            }
        }
    }

    /// Type unread mail into agents that are idle (or, for urgent mail, busy
    /// and not reading it through their hook). Shells are skipped (typing there
    /// would run a command).
    pub fn notify_mail(&mut self, cx: &mut Context<Self>) {
        if self.mode != Mode::Live {
            return;
        }
        let ids: Vec<HarnessId> = self
            .workspaces
            .iter()
            .flat_map(|w| &w.harnesses)
            .map(|h| h.id)
            .collect();
        for id in ids {
            let (wake, urgent) = wake_state(&self.mail, id);
            if urgent == 0 {
                self.urgent_since.remove(&id);
            }
            if wake == 0 {
                self.mail_notified.remove(&id);
                continue;
            }
            let Some((_, harness)) = self.harness(id) else {
                continue;
            };
            let (kind, status) = (harness.kind, harness.status);
            let plugin_owns = self
                .mail_plugin
                .get(&id)
                .is_some_and(|seen| seen.elapsed() < PLUGIN_ALIVE);
            if kind == HarnessKind::Shell
                || plugin_owns
                || self.mail_notified.get(&id).is_some_and(|n| *n >= wake)
            {
                continue;
            }
            if status == HarnessStatus::Idle {
                self.deliver_mail(id, cx);
                continue;
            }
            // Busy: Claude's hook hands mail over at its next tool call. Only
            // urgent mail that is still unread after a grace period interrupts.
            // Never while the agent waits on a dialog: Esc would answer it.
            if urgent == 0 || status != HarnessStatus::Working {
                continue;
            }
            let since = *self.urgent_since.entry(id).or_insert_with(Instant::now);
            if since.elapsed() < URGENT_GRACE || !self.can_type(id) {
                continue;
            }
            self.urgent_since.insert(id, Instant::now());
            let presses = if kind == HarnessKind::OpenCode { 2 } else { 1 };
            cx.spawn(async move |this, cx| {
                for _ in 0..presses {
                    let _ = this.update(cx, |this, _| {
                        if let Some(session) = this.sessions.get_mut(&id) {
                            session.inject(&b"\x1b"[..]);
                        }
                    });
                    Timer::after(Duration::from_millis(150)).await;
                }
                Timer::after(Duration::from_millis(300)).await;
                let _ = this.update(cx, |this, cx| this.deliver_mail(id, cx));
            })
            .detach();
        }
    }

    /// Never type over the human. Mail lands in the agent's prompt, so it would
    /// be merged with anything the user is composing there and our Enter would
    /// submit their half-written message. Needs a prompt that is quiet, empty,
    /// and has no unsent draft.
    fn can_type(&self, id: HarnessId) -> bool {
        self.sessions.get(&id).is_some_and(|s| {
            !s.exited
                && s.last_human.elapsed() >= HUMAN_QUIET
                && s.draft == 0
                && s.prompt_is_empty()
        })
    }

    /// Type the unread mail into the prompt and submit it. Mail is marked read
    /// only here, once it is really typed.
    fn deliver_mail(&mut self, id: HarnessId, cx: &mut Context<Self>) {
        if !self.can_type(id) {
            return;
        }
        let Some(text) = compose(&mut self.mail, id) else {
            return;
        };
        self.mail_notified.insert(id, wake_state(&self.mail, id).0);
        self.sync_unread();
        self.save();
        let Some(session) = self.sessions.get_mut(&id) else {
            return;
        };
        session.inject(text.into_bytes());
        let sent = Instant::now();
        // Separate keystroke so TUIs submit instead of treating it as a paste.
        cx.spawn(async move |this, cx| {
            Timer::after(Duration::from_millis(150)).await;
            let _ = this.update(cx, |this, _| {
                let Some(session) = this.sessions.get_mut(&id) else {
                    return;
                };
                // The human started typing in the gap: leave the text for
                // them to see, but do not submit whatever is in the prompt.
                if session.last_human > sent {
                    return;
                }
                session.inject(&b"\r"[..]);
                session.draft = 0;
            });
        })
        .detach();
    }
}

/// (unread mail that may wake the agent, how many of those are urgent).
fn wake_state(mail: &[Mail], to: HarnessId) -> (u16, u16) {
    let wake = mail
        .iter()
        .filter(|m| m.to == to && !m.read && m.kind != MailKind::Info);
    let urgent = wake.clone().filter(|m| m.kind == MailKind::Urgent).count();
    (wake.count() as u16, urgent as u16)
}

fn mark_read(mail: &mut [Mail], to: HarnessId, ids: &[u64]) {
    for m in mail
        .iter_mut()
        .filter(|m| m.to == to && ids.contains(&m.id))
    {
        m.read = true;
    }
}

fn one_line(text: &str) -> String {
    let text: String = text
        .chars()
        .map(|c| if c.is_whitespace() { ' ' } else { c })
        .filter(|c| !c.is_control())
        .collect();
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// One typed line carrying the unread mail itself, so the agent needs no
/// `termden_read_mail` round trip. Short messages are marked read; long ones
/// are only previewed. None when nothing there may wake the agent (info mail
/// rides along with a wake-up but never causes one).
fn compose(mail: &mut [Mail], to: HarnessId) -> Option<String> {
    if wake_state(mail, to).0 == 0 {
        return None;
    }
    let mut parts = Vec::new();
    for m in mail.iter_mut().filter(|m| m.to == to && !m.read) {
        let text = one_line(&m.text);
        let from = one_line(&m.from);
        let urgent = if m.kind == MailKind::Urgent {
            " (URGENT)"
        } else {
            ""
        };
        if text.chars().count() <= INLINE_MAX {
            m.read = true;
            parts.push(format!("📬 from {from}{urgent}: {text}"));
        } else {
            let preview: String = text.chars().take(60).collect();
            parts.push(format!(
                "📬 from {from}{urgent}: {preview}… [long: call termden_read_mail]"
            ));
        }
    }
    Some(parts.join(" "))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn m(to: HarnessId, text: &str, kind: MailKind) -> Mail {
        Mail {
            id: 0,
            to,
            from: "user".into(),
            text: text.into(),
            read: false,
            kind,
        }
    }

    #[test]
    fn compose_inlines_short_mail_and_previews_long() {
        let to = HarnessId::new(7);
        let long = "x".repeat(INLINE_MAX + 1);
        let mut mail = vec![
            m(to, "line\none\x1b[2J", MailKind::Ask),
            m(to, &long, MailKind::Urgent),
        ];
        assert_eq!(
            compose(&mut mail, to),
            Some(format!(
                "📬 from user: line one[2J 📬 from user (URGENT): {}… [long: call termden_read_mail]",
                "x".repeat(60)
            ))
        );
        assert!(mail[0].read && !mail[1].read);
    }

    #[test]
    fn info_mail_rides_along_but_never_wakes() {
        let to = HarnessId::new(7);
        let mut mail = vec![m(to, "fyi", MailKind::Info)];
        assert_eq!(compose(&mut mail, to), None);
        assert!(!mail[0].read);
        mail.push(m(to, "do it", MailKind::Ask));
        assert_eq!(
            compose(&mut mail, to).as_deref(),
            Some("📬 from user: fyi 📬 from user: do it")
        );
    }

    #[test]
    fn wake_state_ignores_info_and_read_mail() {
        let to = HarnessId::new(7);
        let mut read = m(to, "old", MailKind::Urgent);
        read.read = true;
        let mail = vec![
            m(to, "fyi", MailKind::Info),
            m(to, "go", MailKind::Ask),
            m(to, "stop", MailKind::Urgent),
            read,
            m(HarnessId::new(8), "other", MailKind::Urgent),
        ];
        assert_eq!(wake_state(&mail, to), (2, 1));
    }

    #[test]
    fn ack_marks_only_the_named_mail_of_that_harness() {
        let (a, b) = (HarnessId::new(1), HarnessId::new(2));
        let mut mail = vec![
            m(a, "x", MailKind::Ask),
            m(a, "y", MailKind::Ask),
            m(b, "z", MailKind::Ask),
        ];
        for (i, mail) in mail.iter_mut().enumerate() {
            mail.id = i as u64 + 1;
        }
        mark_read(&mut mail, a, &[2, 3]);
        let read: Vec<bool> = mail.iter().map(|m| m.read).collect();
        assert_eq!(read, [false, true, false]);
    }

    #[test]
    fn kind_parse_rejects_unknown() {
        assert_eq!(MailKind::parse("urgent"), Some(MailKind::Urgent));
        assert_eq!(MailKind::parse("loud"), None);
    }
}
