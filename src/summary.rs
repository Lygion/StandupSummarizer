//! Classifying tickets and writing the Discord message.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stage {
    InProgress,
    Review,
    Done,
    Blocked,
    Other,
}

/// Map a list (column) name to a stage. Works for "In Progress", "In-Progress", "In Review", ...
pub fn stage_of(list_name: &str) -> Stage {
    let n: String = list_name
        .to_lowercase()
        .chars()
        .filter(|c| c.is_alphanumeric())
        .collect();
    if n.contains("progress") || n == "doing" || n == "wip" {
        Stage::InProgress
    } else if n.contains("review") || n == "qa" || n.contains("testing") {
        Stage::Review
    } else if n.contains("done") || n.contains("complete") || n.contains("closed") {
        Stage::Done
    } else if n.contains("block") {
        Stage::Blocked
    } else {
        Stage::Other
    }
}

#[derive(Debug, Clone)]
pub struct Item {
    pub card_id: String,
    pub board: String,
    pub title: String,
    pub description: String,
    pub comments: Vec<String>,
    pub stage: Stage,
    /// Filled in by the heuristic or by the AI summariser.
    pub summary: String,
    /// Name of the column the card is in.
    pub list: String,
    /// When it was moved / last updated inside the range.
    pub when: Option<chrono::DateTime<chrono::Utc>>,
    /// Whether to put it in the message (the window lets you untick tickets).
    pub include: bool,
    /// Link to the card on the Kanban site.
    pub url: String,
}

/// The part of a description a person wrote: drops bug-reporter metadata, code blocks,
/// markdown markers, links and footers.
pub fn human_text(description: &str) -> String {
    let mut out = Vec::new();
    let mut in_code = false;
    for line in description.lines() {
        let t = line.trim();
        if t.starts_with("```") {
            // A single-line ```...``` block toggles twice.
            if !(t.len() > 3 && t.ends_with("```")) {
                in_code = !in_code;
            }
            continue;
        }
        if in_code {
            continue;
        }
        if t == "---"
            || t.starts_with("- **")
            || t.starts_with("**")
            || t.starts_with("_Report")
            || t.starts_with("Discord:")
            || t.starts_with("http")
        {
            // Metadata section of bug-reporter tickets begins here.
            if t.starts_with("- **") || t == "---" {
                break;
            }
            continue;
        }
        if t.contains("BugItGo") {
            continue;
        }
        if !t.is_empty() {
            out.push(t.trim_start_matches(['-', '*', '#', ' ']).to_string());
        }
    }
    out.join(" ").replace("**", "").replace('`', "")
}

fn first_sentence(text: &str, max: usize) -> String {
    let text = text.trim();
    let end = text
        .char_indices()
        .find(|&(i, c)| {
            matches!(c, '.' | '!' | '?')
                && text[i + c.len_utf8()..].starts_with(|n: char| n.is_whitespace())
        })
        .map(|(i, c)| i + c.len_utf8())
        .unwrap_or(text.len());
    truncate(text[..end].trim(), max)
}

fn truncate(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_string();
    }
    let cut: String = s.chars().take(max).collect();
    let cut = cut.rsplit_once(' ').map(|(a, _)| a).unwrap_or(&cut);
    format!("{}…", cut.trim_end_matches([',', ';', ':']))
}

fn capitalise(s: &str) -> String {
    let mut c = s.chars();
    match c.next() {
        Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
        None => String::new(),
    }
}

/// Offline summary: the ticket title, plus the reporter's own words when the title alone
/// is too vague to stand on its own (e.g. "now what?", "hard locked").
pub fn heuristic_summary(item: &Item) -> String {
    let title = item.title.trim().trim_end_matches('.');
    let words = title.split_whitespace().count();
    let has_prefix = title.contains(':');
    let detail = first_sentence(&human_text(&item.description), 110);
    let vague = words <= 4 && !has_prefix;
    let body = if vague && !detail.is_empty() && !detail.eq_ignore_ascii_case(title) {
        format!("{} ({})", capitalise(title), detail.trim_end_matches('.'))
    } else {
        capitalise(title)
    };
    body
}

/// The ticket's column, shown as the link at the start of each bullet: "(In Review)".
pub fn status_label(stage: Stage) -> &'static str {
    match stage {
        Stage::Review => "(In Review)",
        Stage::Done => "(Done)",
        Stage::InProgress => "(In Progress)",
        Stage::Blocked => "(Blocked)",
        Stage::Other => "(Link)",
    }
}

/// One bullet: "[(In Review)](<url>) text". The <...> around the URL stops Discord from
/// adding a preview embed for every ticket.
pub fn bullet(it: &Item) -> String {
    let text = it.summary.split_whitespace().collect::<Vec<_>>().join(" ");
    if it.url.is_empty() {
        text
    } else {
        format!("[{}](<{}>) {}", status_label(it.stage), it.url, text)
    }
}

pub fn render(accomplished: &[Item], working: &[Item], blockers: &[Item]) -> String {
    let mut s = String::new();
    let section = |s: &mut String, header: &str, items: &[Item], empty: &str| {
        s.push_str(&format!("- {header}\n"));
        let items: Vec<&Item> = items.iter().filter(|i| i.include).collect();
        if items.is_empty() {
            s.push_str(&format!("  - {empty}\n"));
        }
        for it in items {
            s.push_str(&format!("  - {}\n", bullet(it)));
        }
    };
    section(
        &mut s,
        "What I accomplished:",
        accomplished,
        "Nothing moved to review/done in this range",
    );
    section(
        &mut s,
        "What I am working on:",
        working,
        "Nothing in progress was updated in this range",
    );
    section(&mut s, "Blockers (if any):", blockers, "None");
    s.trim_end().to_string()
}

/// "[@Ben](#mention-123)" -> "@Ben"
pub fn clean_mentions(s: &str) -> String {
    let mut out = String::new();
    let mut rest = s;
    while let Some(i) = rest.find("[@") {
        out.push_str(&rest[..i]);
        let after = &rest[i + 1..];
        match after
            .find("](#mention-")
            .and_then(|j| after[j..].find(')').map(|k| (j, j + k)))
        {
            Some((j, end)) => {
                out.push_str(&after[..j]);
                rest = &after[end + 1..];
            }
            None => {
                out.push('[');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

/// Build a prompt for Claude/ChatGPT: the current Discord message plus each ticket's title,
/// description and comments, asking for human-friendly bullets in the same format.
pub fn ai_prompt(
    accomplished: &[Item],
    working: &[Item],
    blockers: &[Item],
    limit: usize,
) -> String {
    let mut p = String::new();
    p.push_str(
        "Rewrite my daily standup for Discord. Below is the current message, followed by the details of every \
ticket in it (title, description and comments).\n\n\
Rewrite each bullet as one short, human-friendly sentence that says what was done or is being done, using the \
comments to explain how it was fixed. Example: title \"Visible pop-in on the first level\" with the comment \
\"Fixed by adding a loading screen\" becomes \"Fixed the visible pop-in on the first level by adding a loading screen\".\n\n\
Rules:\n\
- Keep exactly the same structure, sections and order as the current message, one bullet per ticket.\n\
- \"What I accomplished\" bullets are in the past tense (Fixed…, Added…, Reworked…). \"What I am working on\" bullets are \
in the present continuous (Fixing…, Adding…). Leave \"Blockers\" as None if it says None.\n\
- Keep the [(status)](<…>) link at the start of each bullet exactly as it is, followed by the sentence.\n\
- Only use facts from the ticket details. If a ticket has no comment saying how it was fixed, just describe the \
problem in plain words (e.g. \"Looked into the save button not responding\"). Don't invent fixes.\n\
- Keep the names of levels, areas and features as written. Fix spelling and capitalisation.\n\
- The whole message MUST be under {LIMIT} characters including the links (count them). If it would be longer, \
make the bullets shorter rather than dropping tickets.\n\
- Reply with only the finished message inside one code block, so I can copy and paste it into Discord.\n\
- Everything you need is in this message: don't run commands, read files or search, just write the answer.\n\n",
    );
    let mut p = p.replace("{LIMIT}", &limit.to_string());
    p.push_str("CURRENT MESSAGE:\n```\n");
    p.push_str(&render(accomplished, working, blockers));
    p.push_str("\n```\n\nTICKET DETAILS:\n");

    let mut n = 0;
    for (section, items) in [
        ("What I accomplished", accomplished),
        ("What I am working on", working),
        ("Blockers", blockers),
    ] {
        for it in items.iter().filter(|i| i.include) {
            n += 1;
            p.push_str(&format!("\n{n}. [{section}] {}\n", it.title.trim()));
            p.push_str(&format!("   Status: {} ({})\n", it.list, it.board));
            let desc = human_text(&it.description);
            if !desc.is_empty() {
                p.push_str(&format!("   Description: {}\n", truncate(&desc, 600)));
            }
            // Oldest first reads like a story.
            let comments: Vec<&String> = it.comments.iter().rev().collect();
            if !comments.is_empty() {
                p.push_str("   Comments:\n");
                for c in comments.iter().rev().take(10).rev() {
                    let c = clean_mentions(c)
                        .split_whitespace()
                        .collect::<Vec<_>>()
                        .join(" ");
                    p.push_str(&format!("   - {}\n", truncate(&c, 400)));
                }
            }
            if !it.url.is_empty() {
                p.push_str(&format!("   Link: {}\n", it.url));
            }
        }
    }
    p
}

/// The fast prompt used by the one-click "Rewrite with AI": only one sentence per ticket comes
/// back, numbered, and the app puts the headings, (In Review) status links back itself.
/// Shorter answer = much faster (the links alone were a third of the reply), and the AI can't
/// break a link.
pub fn sentences_prompt(items: &[(&'static str, &Item)], limit: usize) -> String {
    // Room per bullet once the headings, tags and links are accounted for.
    let fixed: usize = 80
        + items
            .iter()
            .map(|(_, it)| 6 + status_label(it.stage).len() + it.url.len() + 8)
            .sum::<usize>();
    let per = (limit.saturating_sub(fixed) / items.len().max(1)).clamp(40, 160);

    let mut p = format!(
        "Rewrite each ticket below as one short, human-friendly standup sentence for Discord, using the ticket's \
title, description and comments (the comments usually say how it was fixed).\n\
- Section \"accomplished\": past tense saying what was done and how, e.g. title \"Visible pop-in on the first level\" + \
comment \"Fixed by adding a loading screen\" -> \"Fixed the visible pop-in on the first level by adding a loading screen\".\n\
- Section \"working on\" or \"blocked\": present continuous (\"Fixing…\", \"Adding…\").\n\
- Only use facts from the ticket. If no comment says how it was fixed, describe the problem plainly; don't invent fixes.\n\
- Keep level/area/feature names, fix spelling. At most {per} characters per sentence.\n\
- No links, no status tags, no headings, no markdown.\n\
- Everything you need is here: don't run commands, read files or search.\n\
Reply with exactly {} lines in the form \"<number>. <sentence>\" and nothing else.\n\nTICKETS:\n",
        items.len()
    );
    for (n, (section, it)) in items.iter().enumerate() {
        p.push_str(&format!("\n{}. [{section}] {}\n", n + 1, it.title.trim()));
        let desc = human_text(&it.description);
        if !desc.is_empty() {
            p.push_str(&format!("   Description: {}\n", truncate(&desc, 400)));
        }
        for c in it.comments.iter().take(6).rev() {
            let c = clean_mentions(c)
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ");
            p.push_str(&format!("   Comment: {}\n", truncate(&c, 300)));
        }
    }
    p
}

/// Read "1. sentence" lines back. Missing numbers are None (the app keeps the old text).
pub fn parse_sentences(reply: &str, n: usize) -> Vec<Option<String>> {
    let mut out = vec![None; n];
    for line in reply.lines() {
        let t = line.trim().trim_start_matches(['-', '*', ' ']);
        let digits: String = t.chars().take_while(|c| c.is_ascii_digit()).collect();
        let Ok(num) = digits.parse::<usize>() else {
            continue;
        };
        let rest = t[digits.len()..].trim_start_matches(['.', ')', ':']).trim();
        // Strip anything the model added that the app adds itself.
        let rest = rest.split(" [LINK]").next().unwrap_or(rest);
        // A copied "[(In Review)](<url>) " at the start.
        let rest = match rest.strip_prefix("[(").and_then(|r| r.split_once(">) ")) {
            Some((_, after)) => after,
            None => rest,
        };
        let rest = rest
            .replace("*(in review)*", "")
            .replace("(in review)", "")
            .replace("(In Review)", "");
        let rest = rest.trim().trim_end_matches('.').trim().to_string();
        if num >= 1 && num <= n && !rest.is_empty() {
            out[num - 1] = Some(rest);
        }
    }
    out
}

/// Discord's message length limit.
pub fn char_limit(nitro: bool) -> usize {
    if nitro { 4000 } else { 2000 }
}

/// Split a message that's too long into parts that each fit, breaking only between lines
/// (never mid-bullet). A section that continues in the next part repeats its heading.
pub fn split_message(msg: &str, limit: usize) -> Vec<String> {
    if msg.chars().count() <= limit {
        return vec![msg.to_string()];
    }
    let mut parts: Vec<String> = Vec::new();
    let mut cur = String::new();
    let mut header: Option<String> = None;
    for line in msg.lines() {
        let is_header = !line.starts_with(' ') && line.trim_start().starts_with('-');
        let needed = cur.chars().count() + line.chars().count() + 1;
        if !cur.is_empty() && needed > limit {
            parts.push(cur.trim_end().to_string());
            cur = String::new();
            if !is_header {
                if let Some(h) = &header {
                    cur.push_str(&format!("{} (cont.)\n", h.trim_end_matches(':').trim_end()));
                    cur.push_str(":\n");
                    cur = cur.replace(" (cont.)\n:\n", " (cont.):\n");
                }
            }
        }
        if is_header {
            header = Some(line.to_string());
        }
        cur.push_str(line);
        cur.push('\n');
    }
    if !cur.trim().is_empty() {
        parts.push(cur.trim_end().to_string());
    }
    parts
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mentions() {
        assert_eq!(
            clean_mentions("[@Ben](#mention-160) Can you"),
            "@Ben Can you"
        );
    }

    #[test]
    fn sentences() {
        let r =
            "1. Fixed the pop in.\n2) [(In Review)](<x>) Adding gameplay\nnoise\n7. out of range";
        assert_eq!(
            parse_sentences(r, 3),
            vec![
                Some("Fixed the pop in".into()),
                Some("Adding gameplay".into()),
                None
            ]
        );
    }

    #[test]
    fn splitting() {
        let msg = "- A:\n  - one one one\n  - two two two\n- B:\n  - three";
        assert_eq!(split_message(msg, 1000), vec![msg.to_string()]);
        let parts = split_message(msg, 30);
        assert!(parts.iter().all(|p| p.chars().count() <= 30), "{parts:?}");
        assert_eq!(parts[0], "- A:\n  - one one one");
        assert_eq!(parts[1], "- A (cont.):\n  - two two two");
        assert_eq!(parts[2], "- B:\n  - three");
    }

    #[test]
    fn stages() {
        assert_eq!(stage_of("In Progress"), Stage::InProgress);
        assert_eq!(stage_of("In-Progress"), Stage::InProgress);
        assert_eq!(stage_of("In-Review"), Stage::Review);
        assert_eq!(stage_of("Done"), Stage::Done);
        assert_eq!(stage_of("Blocked"), Stage::Blocked);
        assert_eq!(stage_of("Open"), Stage::Other);
    }

    #[test]
    fn bug_report_text() {
        let d = "after pressing the switch, nothing happened?\n\n- **Type:** Error / Bug Report\n- **Map:** 01_Start\n\n**Location**\n```BugItGo 1 2 3```";
        assert_eq!(
            human_text(d),
            "after pressing the switch, nothing happened?"
        );
    }

    #[test]
    fn vague_titles_get_detail() {
        let it = Item {
            card_id: "1".into(),
            board: "b".into(),
            title: "now what?".into(),
            description: "after pressing the switch, nothing happened?\n\n- **Type:** Bug".into(),
            comments: vec![],
            stage: Stage::Review,
            summary: String::new(),
            list: String::new(),
            when: None,
            include: true,
            url: String::new(),
        };
        assert_eq!(
            heuristic_summary(&it),
            "Now what? (after pressing the switch, nothing happened?)"
        );
    }
}
