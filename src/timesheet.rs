//! Timesheet: your tickets that were updated in a date range, each placed on the day and time
//! of the update that best shows when it was done, for the calendar view.

use crate::kanban::{Action, Kanban};
use crate::range::Range;
use anyhow::{Result, bail};
use chrono::{DateTime, Local, NaiveDate, Utc};
use serde_json::Value;

/// One update to a ticket.
#[derive(Debug, Clone, PartialEq)]
pub struct Event {
    pub at: DateTime<Local>,
    pub what: String,
    /// Done by you (rather than someone else on the ticket).
    pub by_me: bool,
}

/// A ticket in the calendar, placed at one moment (see `entry_for`).
#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    pub card_id: String,
    pub title: String,
    pub board: String,
    /// Column the ticket is in now.
    pub list: String,
    pub url: String,
    pub day: NaiveDate,
    pub start: DateTime<Local>,
    pub end: DateTime<Local>,
    /// Why it's placed at this time.
    pub basis: Basis,
    /// The update it's placed by, e.g. "Comment: done, added a loading screen".
    pub reason: String,
    /// Every update, whatever the day, oldest first.
    pub events: Vec<Event>,
}

impl Entry {
    /// "09:05" or "09:05–09:40".
    pub fn time(&self) -> String {
        let f = |t: DateTime<Local>| t.format("%H:%M").to_string();
        let (a, b) = (f(self.start), f(self.end));
        if a == b { a } else { format!("{a}–{b}") }
    }

    /// The update the ticket is placed by.
    pub fn what(&self) -> String {
        self.reason.clone()
    }
}

#[derive(Debug, Clone, Default)]
pub struct Timesheet {
    /// Every day in the range, oldest first (days with no updates too).
    pub days: Vec<NaiveDate>,
    pub entries: Vec<Entry>,
}

impl Timesheet {
    /// A day's tickets in calendar order: a Markdown bullet with each title, and
    /// its link indented on the line below.
    pub fn links(&self, day: NaiveDate) -> String {
        let tickets: Vec<String> = self
            .on(day)
            .map(|e| format!("- {}\n  {}", e.title.trim(), e.url))
            .collect();
        tickets.join("\n")
    }

    pub fn on(&self, day: NaiveDate) -> impl Iterator<Item = &Entry> {
        self.entries.iter().filter(move |e| e.day == day)
    }
}

/// Plain-words description of an action, or None for ones not worth showing.
pub fn describe(a: &Action) -> Option<String> {
    let s = |k: &str| {
        a.data
            .get(k)
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string()
    };
    let short = |t: String| {
        let t = t.split_whitespace().collect::<Vec<_>>().join(" ");
        if t.chars().count() > 90 {
            format!("{}…", t.chars().take(90).collect::<String>())
        } else {
            t
        }
    };
    Some(match a.kind.as_str() {
        "cardCreate" | "createCard" => return None,
        // Planka logs a comment twice; keep the one that has the text.
        "cardCommentCreate" => return None,
        "cardMove" | "moveCard" => format!("Moved to {}", s("listToName")),
        "cardComment" | "commentCard" => format!(
            "Comment: {}",
            short(crate::summary::clean_mentions(&s("text")))
        ),
        // Dragging a ticket up or down its column only changes its position.
        "cardUpdate" | "updateCard"
            if a.data.get("cardPosition").is_some()
                && a.data.get("cardPrevName").is_none()
                && a.data.get("cardPrevDescription").is_none()
                && a.data.get("cardDescription").is_none() =>
        {
            return None;
        }
        "cardUpdate" | "updateCard" => {
            if a.data.get("cardPrevName").is_some() {
                "Renamed".into()
            } else {
                "Edited".into()
            }
        }
        "cardLabelAdd" => format!("Label added: {}", s("labelName")),
        "cardLabelRemove" => format!("Label removed: {}", s("labelName")),
        "cardUserAdd" => format!("Assigned {}", s("userName")),
        "cardUserRemove" => format!("Unassigned {}", s("userName")),
        "cardAttachmentCreate" => format!("Attached {}", s("attachmentName")),
        "cardAttachmentDelete" => "Removed an attachment".into(),
        "cardTaskCreate" => format!("Task added: {}", short(s("taskName"))),
        "cardTaskComplete" | "cardTaskUpdate" => "Task updated".into(),
        other => {
            // "cardDueDateUpdate" -> "Due date update"
            let words: String = other
                .trim_start_matches("card")
                .chars()
                .flat_map(|c| {
                    if c.is_uppercase() {
                        vec![' ', c.to_ascii_lowercase()]
                    } else {
                        vec![c]
                    }
                })
                .collect();
            let w = words.trim();
            if w.is_empty() {
                return None;
            }
            let mut c = w.chars();
            c.next()
                .map(|f| f.to_uppercase().collect::<String>() + c.as_str())
                .unwrap_or_default()
        }
    })
}

/// Why a ticket sits where it does in the calendar, most important first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Basis {
    /// Moved into an In Review column.
    Review,
    /// Your comment starting with "done" (for tickets never moved to review).
    DoneComment,
    /// Any other comment of yours.
    Comment,
    /// Moved into a Done column.
    Finished,
    /// None of those: the latest update.
    Update,
}

/// The ticket as one entry, placed at (in order of preference) its latest move into In Review,
/// your latest comment starting with "done", your latest comment, its latest move into Done, or
/// else its latest update. None if that isn't in `range`: `actions` is the ticket's whole
/// history, so it has the same place whatever the range. Other updates in the first 5 minutes
/// after the ticket was created (the reporter setting it up) don't count.
pub fn entry_for(
    card: (&str, &str, &str, &str, &str),
    created_at: DateTime<Utc>,
    actions: &[Action],
    range: &Range,
    me: &str,
) -> Option<Entry> {
    let (card_id, title, board, list, url) = card;
    let setup_done = created_at + chrono::Duration::minutes(5);
    let mut events = Vec::new();
    let mut best: Option<(Basis, DateTime<Utc>, String)> = None;
    for a in actions {
        let Some(what) = describe(a) else { continue };
        let by_me = a.user_id.as_deref() == Some(me);
        let basis = match a.kind.as_str() {
            "cardComment" | "commentCard" if by_me => {
                let text = a.data.get("text").and_then(Value::as_str).unwrap_or("");
                if text.trim_start().to_lowercase().starts_with("done") {
                    Basis::DoneComment
                } else {
                    Basis::Comment
                }
            }
            "cardMove" | "moveCard" => {
                let to = a
                    .data
                    .get("listToName")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                match crate::summary::stage_of(to) {
                    crate::summary::Stage::Review => Basis::Review,
                    crate::summary::Stage::Done => Basis::Finished,
                    _ => Basis::Update,
                }
            }
            _ => Basis::Update,
        };
        if basis == Basis::Update && a.created_at <= setup_done {
            continue;
        }
        // Better basis wins; for the same basis, the latest one.
        let better = match &best {
            None => true,
            Some((b, t, _)) => basis < *b || (basis == *b && a.created_at > *t),
        };
        if better {
            best = Some((basis, a.created_at, what.clone()));
        }
        events.push(Event {
            at: a.created_at.with_timezone(&Local),
            what,
            by_me,
        });
    }
    let (basis, at, what) = best.filter(|(_, at, _)| range.contains(*at))?;
    events.sort_by_key(|e| e.at);
    let at = at.with_timezone(&Local);
    Some(Entry {
        card_id: card_id.into(),
        title: title.into(),
        board: board.into(),
        list: list.into(),
        url: url.into(),
        day: at.date_naive(),
        start: at,
        end: at,
        basis,
        reason: what,
        events,
    })
}

/// Your tickets on `boards` whose place in the calendar is in `range`, one entry per ticket.
pub async fn build(kb: &Kanban, range: &Range, boards: &[String]) -> Result<Timesheet> {
    let me = kb.me().await?;
    let all = kb.boards().await?;
    let picked: Vec<_> = all
        .into_iter()
        .filter(|b| {
            boards
                .iter()
                .any(|n| n.trim().eq_ignore_ascii_case(b.name.trim()))
        })
        .collect();
    if picked.is_empty() {
        bail!("pick at least one board");
    }
    let datas = futures::future::try_join_all(picked.iter().map(|b| kb.board(b))).await?;
    let mut entries = Vec::new();
    for data in &datas {
        let mut mine = data.cards_for(&me.id);
        // A card whose latest change is before the range can't have been updated in it.
        mine.retain(|c| {
            [Some(c.created_at), c.updated_at, c.completed_at]
                .into_iter()
                .flatten()
                .max()
                .unwrap()
                >= range.start_utc()
        });
        use futures::StreamExt;
        let futs: Vec<_> = mine
            .iter()
            .map(|c| Box::pin(kb.actions_since(&c.id, DateTime::<Utc>::MIN_UTC)))
            .collect();
        let histories: Vec<Result<Vec<Action>>> =
            futures::stream::iter(futs).buffered(8).collect().await;
        for (card, actions) in mine.into_iter().zip(histories) {
            let url = kb.card_url(&card.id);
            entries.extend(entry_for(
                (
                    &card.id,
                    &card.name,
                    &data.board.name,
                    data.list_name(&card.list_id),
                    &url,
                ),
                card.created_at,
                &actions?,
                range,
                &me.id,
            ));
        }
    }
    entries.sort_by_key(|e| e.start);
    let mut days = Vec::new();
    let (first, last) = (range.start.date_naive(), range.end.date_naive());
    let mut d = first;
    while d <= last && days.len() < 62 {
        days.push(d);
        d = d.succ_opt().unwrap();
    }
    Ok(Timesheet { days, entries })
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    fn act(kind: &str, at: DateTime<Utc>, user: &str, data: Value) -> Action {
        Action {
            id: "1".into(),
            kind: kind.into(),
            created_at: at,
            user_id: Some(user.into()),
            data,
        }
    }

    fn setup() -> (DateTime<Utc>, DateTime<Utc>, Range) {
        let created = Utc.with_ymd_and_hms(2026, 12, 20, 8, 0, 0).unwrap();
        let day1 = Utc.with_ymd_and_hms(2026, 12, 21, 9, 0, 0).unwrap();
        let range = Range {
            start: Local.from_utc_datetime(&created.naive_utc()),
            end: Local.from_utc_datetime(&(day1 + chrono::Duration::days(3)).naive_utc()),
        };
        (created, day1, range)
    }

    fn place(actions: &[Action]) -> Option<Entry> {
        let (created, _, range) = setup();
        entry_for(("c", "T", "B", "Done", "u"), created, actions, &range, "me")
    }

    #[test]
    fn placed_by_review_then_done_comment_then_comment_then_done() {
        let (created, d, _) = setup();
        let h = chrono::Duration::hours;
        use serde_json::json;
        let mut actions = vec![
            act(
                "cardMove",
                d + h(30),
                "me",
                json!({"listToName": "In-Review"}),
            ),
            act(
                "cardMove",
                d + h(2),
                "me",
                json!({"listToName": "In Progress"}),
            ),
            act(
                "cardComment",
                d + h(3),
                "me",
                json!({"text": "Looked into it"}),
            ),
            act(
                "cardComment",
                d + h(4),
                "bob",
                json!({"text": "done by bob"}),
            ),
            act(
                "cardComment",
                d + h(5),
                "me",
                json!({"text": "  Done: added a loading screen"}),
            ),
            act("cardCommentCreate", d + h(5), "me", json!({})),
            act("cardUpdate", d + h(40), "me", json!({"cardPrevName": "x"})),
            act(
                "cardAttachmentCreate",
                created + chrono::Duration::minutes(1),
                "x",
                json!({}),
            ),
            act("cardCreate", created, "x", json!({})),
        ];
        // 1. The move into review beats everything.
        let e = place(&actions).unwrap();
        assert_eq!(
            (e.basis, e.start),
            (Basis::Review, (d + h(30)).with_timezone(&Local))
        );
        assert_eq!(e.day, e.start.date_naive());
        assert_eq!(
            e.events.len(),
            6,
            "setup and duplicate comment entries are left out"
        );
        assert!(
            e.events
                .iter()
                .any(|ev| ev.what == "Comment: done by bob" && !ev.by_me)
        );
        // 2. Never in review: your own "done" comment (not bob's), even before a move to Done.
        actions.retain(|a| a.data.get("listToName").and_then(Value::as_str) != Some("In-Review"));
        actions.push(act(
            "cardMove",
            d + h(20),
            "me",
            json!({"listToName": "Done"}),
        ));
        let e = place(&actions).unwrap();
        assert_eq!(
            (e.basis, e.start),
            (Basis::DoneComment, (d + h(5)).with_timezone(&Local))
        );
        // 3. No "done" comment: your latest comment, even though it moved to Done later.
        actions.retain(|a| {
            a.data.get("text").and_then(Value::as_str) != Some("  Done: added a loading screen")
        });
        let e = place(&actions).unwrap();
        assert_eq!(
            (e.basis, e.what()),
            (Basis::Comment, "Comment: Looked into it".to_string())
        );
        // 4. No comment of yours: the move into Done.
        actions.retain(|a| !(a.kind == "cardComment" && a.user_id.as_deref() == Some("me")));
        let e = place(&actions).unwrap();
        assert_eq!(
            (e.basis, e.start),
            (Basis::Finished, (d + h(20)).with_timezone(&Local))
        );
        // 5. None of those: the latest update.
        actions.retain(|a| a.data.get("listToName").and_then(Value::as_str) != Some("Done"));
        let e = place(&actions).unwrap();
        assert_eq!((e.basis, e.what()), (Basis::Update, "Renamed".to_string()));
        // Nothing in range: not shown.
        assert!(place(&[act("cardCreate", created, "x", json!({}))]).is_none());
        // In review before the range and closed in it: not shown again.
        assert!(
            place(&[
                act(
                    "cardMove",
                    created - h(24),
                    "me",
                    json!({"listToName": "In Review"})
                ),
                act("cardMove", d, "bob", json!({"listToName": "Done"})),
            ])
            .is_none()
        );
    }

    #[test]
    fn lists_a_days_links() {
        let (_, d, _) = setup();
        let on = |days: i64, title: &str, url: &str| {
            let at = d + chrono::Duration::days(days);
            let to = serde_json::json!({"listToName": "In Review"});
            let mut e = place(&[act("cardMove", at, "me", to)]).unwrap();
            e.title = title.into();
            e.url = url.into();
            e
        };
        let entries = vec![
            on(0, "Fix door ", "https://k/1"),
            on(0, "Add lamp", "https://k/2"),
            on(1, "Move wall", "https://k/3"),
        ];
        let (first, next) = (entries[0].day, entries[2].day);
        let t = Timesheet {
            days: vec![first, next],
            entries,
        };
        assert_eq!(
            t.links(first),
            "- Fix door\n  https://k/1\n- Add lamp\n  https://k/2"
        );
        assert_eq!(t.links(next), "- Move wall\n  https://k/3");
    }

    #[test]
    fn describes() {
        let t = Utc::now();
        assert_eq!(
            describe(&act(
                "cardLabelAdd",
                t,
                "m",
                serde_json::json!({"labelName": "Bug"})
            ))
            .unwrap(),
            "Label added: Bug"
        );
        assert_eq!(
            describe(&act("cardDueDateUpdate", t, "m", serde_json::json!({}))).unwrap(),
            "Due date update"
        );
        assert!(describe(&act("cardCreate", t, "m", serde_json::json!({}))).is_none());
        let reorder = serde_json::json!({"cardPosition": 5, "cardPrevPosition": 4});
        assert!(describe(&act("cardUpdate", t, "m", reorder)).is_none());
    }
}
