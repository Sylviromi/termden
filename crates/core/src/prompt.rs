//! A question or permission prompt waiting on an agent's screen, read off
//! the plain screen text, so a client without a terminal (the phone) can
//! offer its choices as buttons. Each choice carries the control lines that
//! pick it.

use serde::Serialize;

#[derive(Debug, PartialEq, Serialize)]
pub struct Prompt {
    pub question: String,
    pub choices: Vec<Choice>,
}

#[derive(Debug, PartialEq, Serialize)]
pub struct Choice {
    pub label: String,
    /// Control lines for harness `h` that pick it, in order.
    pub lines: Vec<String>,
    /// Picking it only opens a free-text reply: the phone asks for the text
    /// and types it after `lines`.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub typed: bool,
}

/// The prompt on harness `h`'s `screen`, if any. `needs_input`: the agent
/// rang for attention, so something is waiting even when no choices can be
/// read (then Confirm and Cancel stand in). Without it, only choices at the
/// very bottom of the screen count: Claude's model switch and its questions
/// ring no bell, and a numbered list in a reply has the input box below it.
pub fn prompt(h: u32, screen: &str, needs_input: bool) -> Option<Prompt> {
    let numbered = numbered(screen);
    if !numbered.options.is_empty() && (needs_input || numbered.below <= 2) {
        let choices = numbered
            .options
            .into_iter()
            .map(|(n, label)| Choice {
                typed: needs_typed_reply(&label),
                label,
                lines: vec![format!("send {h} {n}")],
            })
            .collect();
        return Some(Prompt {
            question: numbered.question,
            choices,
        });
    }
    if let Some((question, answer)) =
        claude_btw_aside(screen).or_else(|| opencode_btw_aside(screen))
    {
        return Some(Prompt {
            question: format!("/btw {question}\n\n{answer}"),
            choices: vec![Choice {
                label: "Close".into(),
                lines: vec![format!("key {h} escape")],
                typed: false,
            }],
        });
    }
    if let Some((question, labels)) = opencode_permission(screen) {
        let count = labels.len();
        let choices = labels
            .into_iter()
            .enumerate()
            .map(|(i, label)| {
                let keys = [vec!["left"; count], vec!["right"; i], vec!["enter"]].concat();
                Choice {
                    label,
                    lines: vec![format!("key {h} {}", keys.join(" "))],
                    typed: false,
                }
            })
            .collect();
        return Some(Prompt { question, choices });
    }
    needs_input.then(|| {
        let tail: Vec<&str> = screen.lines().filter(|l| !l.trim().is_empty()).collect();
        Prompt {
            question: tail[tail.len().saturating_sub(8)..].join("\n"),
            choices: vec![
                Choice {
                    label: "Confirm".into(),
                    lines: vec![format!("key {h} enter")],
                    typed: false,
                },
                Choice {
                    label: "Cancel".into(),
                    lines: vec![format!("key {h} escape")],
                    typed: false,
                },
            ],
        }
    })
}

/// A choice that does not pick anything by itself but opens a free-text
/// reply ("Chat about this", "No, and tell Claude what to do differently",
/// "Type something").
fn needs_typed_reply(label: &str) -> bool {
    let l = label.to_ascii_lowercase();
    l == "chat about this"
        || l.contains("tell claude")
        || l.contains("tell it")
        || l.contains("what to do differently")
        || l.starts_with("type something")
}

/// Claude's `/btw` side question: an overlay with the question and its
/// answer, dismissed with Esc, never written to the transcript (it answers
/// without touching the conversation), so the screen is the only place a
/// client without a terminal can read it.
fn claude_btw_aside(screen: &str) -> Option<(String, String)> {
    let lines = lines(screen);
    let hint = lines.iter().rposition(|l| l.contains("Esc to close"))?;
    let mut i = hint;
    while i > 0 && lines[i - 1].trim().is_empty() {
        i -= 1;
    }
    let answer_end = i;
    while i > 0 && !lines[i - 1].trim().is_empty() {
        i -= 1;
    }
    let answer = lines[i..answer_end]
        .iter()
        .map(|l| l.trim())
        .collect::<Vec<_>>()
        .join("\n");
    while i > 0 && lines[i - 1].trim().is_empty() {
        i -= 1;
    }
    // The most recent question, closest to the answer; earlier ones (when
    // browsing history) are left out.
    let question = lines[..i]
        .iter()
        .rev()
        .map(|l| l.trim())
        .find(|l| l.starts_with("/btw"))?
        .trim_start_matches("/btw")
        .trim()
        .to_string();
    (!answer.is_empty()).then_some((question, answer))
}

/// opencode's own `/btw`: the question sits on its own line, ending in
/// `esc` (no box, unlike Claude's), the answer below it, up to the
/// "copy response" hint. Same idea, never written to its session either.
fn opencode_btw_aside(screen: &str) -> Option<(String, String)> {
    let lines = lines(screen);
    let q = lines.iter().position(|l| {
        let t = l.trim();
        t.starts_with("/btw") && t.rsplit(char::is_whitespace).next() == Some("esc")
    })?;
    let question = lines[q]
        .trim()
        .trim_end_matches("esc")
        .trim()
        .trim_start_matches("/btw")
        .trim()
        .to_string();
    let end = lines[q + 1..]
        .iter()
        .position(|l| l.trim_end().ends_with("copy response c"))
        .map(|i| q + 1 + i)?;
    let answer = lines[q + 1..end]
        .iter()
        .map(|l| l.trim())
        .filter(|l| !l.is_empty())
        .collect::<Vec<_>>()
        .join("\n");
    (!answer.is_empty()).then_some((question, answer))
}

/// Screen lines without box sides.
fn lines(screen: &str) -> Vec<String> {
    screen
        .lines()
        .map(|l| {
            l.chars()
                .filter(|c| !"│┃║╭╮╰╯".contains(*c))
                .collect::<String>()
                .trim_end()
                .to_string()
        })
        .collect()
}

fn is_rule(line: &str) -> bool {
    let t = line.trim();
    t.chars().count() >= 3 && t.chars().all(|c| "─━═▔▁-".contains(c))
}

/// `❯ 1. Yes` as ("1", "Yes").
fn option(line: &str) -> Option<(String, String)> {
    let mut rest = line.trim_start();
    if let Some(after) = rest.strip_prefix(['❯', '›', '>']) {
        rest = after.trim_start();
    }
    let digits = rest.chars().take_while(char::is_ascii_digit).count();
    if !(1..=2).contains(&digits) {
        return None;
    }
    let (n, rest) = rest.split_at(digits);
    let rest = rest.strip_prefix(['.', ')'])?;
    if !rest.starts_with(char::is_whitespace) {
        return None;
    }
    let mut label = rest.trim();
    let cut = label.len().saturating_sub(5);
    if label
        .get(cut..)
        .is_some_and(|end| end.eq_ignore_ascii_case("(esc)"))
    {
        label = label[..cut].trim_end();
    }
    (!label.is_empty()).then(|| (n.to_string(), label.to_string()))
}

struct Numbered {
    options: Vec<(String, String)>,
    question: String,
    /// Non-empty lines under the choices.
    below: usize,
}

/// The numbered choices nearest the bottom, and the lines asking them.
/// Claude numbers its choices, for its questions and its permission prompts
/// alike; typing the number picks one.
fn numbered(screen: &str) -> Numbered {
    let lines = lines(screen);
    let (mut first, mut last) = (None, None);
    let mut options = Vec::new();
    for (i, line) in lines.iter().enumerate().rev() {
        if let Some(found) = option(line) {
            last.get_or_insert(i);
            first = Some(i);
            options.insert(0, found);
        } else if last.is_some()
            && !line.trim().is_empty()
            && !line.starts_with("   ")
            && !is_rule(line)
        {
            // An unindented line ends the list; indented ones are option
            // details, and rules may split it (Claude's "Chat about this").
            break;
        }
    }
    // The question: the lines above the choices, up to the rule over them.
    let above = &lines[..first.unwrap_or(0)];
    let top = above.iter().rposition(|l| is_rule(l)).map_or(0, |i| i + 1);
    let asked: Vec<&str> = above[top..]
        .iter()
        .map(|l| l.trim())
        .filter(|l| !l.is_empty())
        .collect();
    let question = asked[asked.len().saturating_sub(6)..].join("\n");
    let below = last.map_or(0, |last| {
        lines[last + 1..]
            .iter()
            .filter(|l| !l.trim().is_empty())
            .count()
    });
    Numbered {
        options,
        question,
        below,
    }
}

/// `line` without each phrase (ASCII case-insensitive, any whitespace
/// between its words).
fn strip_phrases(line: &str, phrases: &[&[&str]]) -> String {
    let mut out = line.to_string();
    for words in phrases {
        while let Some(range) = find_phrase(&out, words) {
            out.replace_range(range, "");
        }
    }
    out.trim().to_string()
}

fn find_phrase(line: &str, words: &[&str]) -> Option<std::ops::Range<usize>> {
    let lower = line.to_ascii_lowercase();
    let mut from = 0;
    while let Some(at) = lower[from..].find(words[0]).map(|i| i + from) {
        let mut end = at + words[0].len();
        let whole = words[1..].iter().all(|word| {
            let gap = lower[end..].len() - lower[end..].trim_start().len();
            let hit = lower[end + gap..].starts_with(word);
            if hit {
                end += gap + word.len();
            }
            hit
        });
        if whole {
            return Some(at..end);
        }
        from = at + words[0].len();
    }
    None
}

/// opencode's permission prompt: no numbers, a row of button-like labels
/// ("Allow once   Always allow   Reject") picked with Left/Right and Enter,
/// found by opencode's own hints at the end of that row. Which label is
/// highlighted is not visible in plain text, so a pick first goes all the
/// way left (it clamps, it does not wrap), then right to the one wanted.
fn opencode_permission(screen: &str) -> Option<(String, Vec<String>)> {
    let lines = lines(screen);
    let hint_row = lines.iter().position(|l| {
        let lower = l.trim().to_ascii_lowercase();
        lower.contains("select")
            && find_phrase(&lower, &["enter", "confirm"]).is_some_and(|r| r.end == lower.len())
    })?;
    let strip = |l: &str| {
        strip_phrases(
            l,
            &[
                &["ctrl+f", "fullscreen"],
                &["⇆", "select"],
                &["enter", "confirm"],
            ],
        )
    };
    // A narrow tile wraps the hints onto their own line below the labels.
    let mut label_row = hint_row;
    let mut rest = strip(&lines[hint_row]);
    if rest.is_empty() {
        label_row = lines[..hint_row]
            .iter()
            .rposition(|l| !l.trim().is_empty())?;
        rest = lines[label_row].trim().to_string();
    }
    let labels: Vec<String> = rest
        .split("  ")
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from)
        .collect();
    if labels.len() < 2 {
        return None;
    }
    let mut question = Vec::new();
    let mut gap = 0;
    for line in lines[..label_row].iter().rev() {
        if question.len() == 4 {
            break;
        }
        if line.trim().is_empty() {
            // One blank line separates "Permission required" from the
            // command; two mean the box above it ended.
            gap += 1;
            if !question.is_empty() && gap > 1 {
                break;
            }
            continue;
        }
        gap = 0;
        question.insert(0, line.trim().to_string());
    }
    Some((question.join("\n"), labels))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn labels(p: &Prompt) -> Vec<&str> {
        p.choices.iter().map(|c| c.label.as_str()).collect()
    }

    #[test]
    fn claude_permission_prompt_in_a_box() {
        let screen = "╭──────────────────────────────╮
│ Bash command                 │
│                              │
│   cargo build -p termden     │
│                              │
│ Do you want to proceed?      │
│ ❯ 1. Yes                     │
│   2. Yes, and don't ask again │
│   3. No, and tell Claude what to do differently (esc) │
╰──────────────────────────────╯";
        let p = prompt(7, screen, true).unwrap();
        assert_eq!(
            labels(&p),
            [
                "Yes",
                "Yes, and don't ask again",
                "No, and tell Claude what to do differently"
            ]
        );
        assert!(p.choices[2].typed && !p.choices[1].typed);
        assert_eq!(
            p.question,
            "Bash command\ncargo build -p termden\nDo you want to proceed?"
        );
        assert_eq!(p.choices[1].lines, ["send 7 2"]);
    }

    #[test]
    fn claude_question_with_details_and_a_rule_inside_the_list() {
        let screen = "● earlier output, 1. not an option
────────────────────────
 ☐ Approach

Which approach?

❯ 1. Fast
     Quick but rough
  2. Careful
     Slow
────────────────────────
  3. Chat about this
Enter to select · Esc to cancel";
        let p = prompt(1, screen, false).unwrap();
        assert_eq!(labels(&p), ["Fast", "Careful", "Chat about this"]);
        assert!(p.choices[2].typed);
        assert_eq!(p.question, "☐ Approach\nWhich approach?");
    }

    #[test]
    fn btw_side_question_is_a_dismiss_only_prompt() {
        let screen = "● ok\n\n  Skipped: no task to check anything against.\n\n\n\n\
▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔\n\n\
    /btw how is this going\n\n\
      Nothing's running in the background.\n\n\
    ↑/↓ to scroll · c to copy · f to fork · Esc to close";
        let p = prompt(122, screen, false).unwrap();
        assert_eq!(labels(&p), ["Close"]);
        assert_eq!(p.choices[0].lines, ["key 122 escape"]);
        assert_eq!(
            p.question,
            "/btw how is this going\n\nNothing's running in the background."
        );
    }

    #[test]
    fn btw_side_question_history_keeps_only_the_latest() {
        let screen = "\
▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔\n\n\
    /btw how is this going\n\
    /btw one more time, is this a test\n\n\
      Yes, this looks like a test.\n\n\
  ⇧←/→ to browse · c to copy · f to fork · x to clear history · Esc to close";
        let p = prompt(1, screen, false).unwrap();
        assert_eq!(
            p.question,
            "/btw one more time, is this a test\n\nYes, this looks like a test."
        );
    }

    #[test]
    fn opencode_btw_side_question_is_a_dismiss_only_prompt() {
        let screen = "     ok\n\n\
     Build · DeepSeek V4.1 Flash 1214 · 8.4s · 100.0 tok/s\n\n\n\
    /btw  how is this going                                                        esc\n\n\n\
    Going fine — just getting started. So far I've set my agent tag (assistant) and\n\
    replied \"ok\"; no project work has happened yet.\n\n\n\
                                                                       copy response c";
        let p = prompt(124, screen, false).unwrap();
        assert_eq!(labels(&p), ["Close"]);
        assert_eq!(p.choices[0].lines, ["key 124 escape"]);
        assert_eq!(
            p.question,
            "/btw how is this going\n\nGoing fine — just getting started. So far I've set my agent tag (assistant) and\nreplied \"ok\"; no project work has happened yet."
        );
    }

    #[test]
    fn model_switch_rings_no_bell_but_sits_at_the_bottom() {
        let screen = "● OK\n✻ Sautéed for 7s\n▔▔▔▔▔▔▔▔▔▔▔▔\n   Switch model?\n\n   ❯ 1. Yes, switch to Haiku 4.5\n     2. No, go back";
        let p = prompt(3, screen, false).unwrap();
        assert_eq!(labels(&p), ["Yes, switch to Haiku 4.5", "No, go back"]);
        assert_eq!(p.question, "Switch model?");
    }

    #[test]
    fn a_numbered_list_in_a_reply_is_not_a_prompt() {
        let screen = "● Two ways:\n  1. Fast\n  2. Careful\n────\n❯ \n────\n  /mnt/Projects/termden\n  ⏵⏵ auto mode on";
        assert_eq!(prompt(1, screen, false), None);
        // Unless the agent rang: then they are the best guess.
        assert_eq!(
            labels(&prompt(1, screen, true).unwrap()),
            ["Fast", "Careful"]
        );
    }

    #[test]
    fn needs_input_without_choices_offers_confirm_and_cancel() {
        let p = prompt(4, "Allow this?\n(y/n)", true).unwrap();
        assert_eq!(labels(&p), ["Confirm", "Cancel"]);
        assert_eq!(p.question, "Allow this?\n(y/n)");
        assert_eq!(prompt(4, "just output", false), None);
    }

    #[test]
    fn opencode_permission_with_hints_on_the_labels_line() {
        let screen = "┃ Permission required\n┃\n┃ $ rm -rf build\n\n┃ Allow once   Always allow   Reject        ⇆ select  enter confirm";
        let p = prompt(2, screen, true).unwrap();
        assert_eq!(labels(&p), ["Allow once", "Always allow", "Reject"]);
        assert_eq!(p.choices[1].lines, ["key 2 left left left right enter"]);
        assert_eq!(p.question, "Permission required\n$ rm -rf build");
    }

    #[test]
    fn opencode_permission_with_hints_wrapped_below() {
        let screen = "Permission required\n\nAllow once  Reject\n\n⇆ select  enter confirm";
        let p = prompt(2, screen, false).unwrap();
        assert_eq!(labels(&p), ["Allow once", "Reject"]);
        assert_eq!(p.question, "Permission required");
    }
}
