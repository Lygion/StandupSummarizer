//! Timesheet: your tickets that were updated in a date range, grouped by day, with the time
//! of each update, for the calendar view.

use crate::kanban::{Action, Kanban};
use crate::range::Range;
use anyhow::{Result, bail};
use chrono::{DateTime, Local, NaiveDate, Utc};
use serde_json::Value;
use std::collections::BTreeMap;

/// One update to a ticket.
#[derive(Debug, Clone, PartialEq)]
pub struct Event {
    pub at: DateTime<Local>,
    pub what: String,
    /// Done by you (rather than someone else on the ticket).
    pub by_me: bool,
}

/// A stretch of updates to one ticket on one day: a block in the calendar from its first to
/// its last update.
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
    /// Oldest first.
    pub events: Vec<Event>,
}

impl Entry {
    /// "09:05" or "09:05–09:40".
    pub fn time(&self) -> String {
        let f = |t: DateTime<Local>| t.format("%H:%M").to_string();
        let (a, b) = (f(self.start), f(self.end));
        if a == b { a } else { format!("{a}–{b}") }
    }

    /// What happened, without repeats, moves first: "Moved to In Review, Edited".
    pub fn what(&self) -> String {
        let mut v: Vec<&str> = Vec::new();
        for e in &self.events {
            if !v.contains(&e.what.as_str()) {
                v.push(&e.what);
            }
        }
        v.sort_by_key(|w| !w.starts_with("Moved"));
        v.join(", ")
    }
}

#[derive(Debug, Clone, Default)]
pub struct Timesheet {
    /// Every day in the range, oldest first (days with no updates too).
    pub days: Vec<NaiveDate>,
    pub entries: Vec<Entry>,
}

impl Timesheet {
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
        "cardComment" | "commentCard" => format!("Comment: {}", short(s("text"))),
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

/// Group one ticket's actions into one entry per local day. Updates in the first 5 minutes after
/// the ticket was created (the reporter setting it up) don't count.
pub fn entries_for(
    card: (&str, &str, &str, &str, &str),
    created_at: DateTime<Utc>,
    actions: &[Action],
    range: &Range,
    me: &str,
) -> Vec<Entry> {
    let (card_id, title, board, list, url) = card;
    let setup_done = created_at + chrono::Duration::minutes(5);
    let mut by_day: BTreeMap<NaiveDate, Vec<Event>> = BTreeMap::new();
    for a in actions {
        if a.created_at <= setup_done || !range.contains(a.created_at) {
            continue;
        }
        let Some(what) = describe(a) else { continue };
        let at = a.created_at.with_timezone(&Local);
        let by_me = a.user_id.as_deref() == Some(me);
        by_day
            .entry(at.date_naive())
            .or_default()
            .push(Event { at, what, by_me });
    }
    let mut out = Vec::new();
    for (day, mut events) in by_day {
        events.sort_by_key(|e| e.at);
        // Updates less than half an hour apart are one stretch of work; a longer gap starts a
        // new block, so a ticket touched in the morning and again at night isn't one long block.
        let mut sessions: Vec<Vec<Event>> = Vec::new();
        for ev in events {
            match sessions.last_mut() {
                Some(cur)
                    if ev.at - cur.last().unwrap().at
                        <= chrono::Duration::minutes(SESSION_GAP_MIN) =>
                {
                    cur.push(ev)
                }
                _ => sessions.push(vec![ev]),
            }
        }
        for events in sessions {
            out.push(Entry {
                card_id: card_id.into(),
                title: title.into(),
                board: board.into(),
                list: list.into(),
                url: url.into(),
                day,
                start: events.first().unwrap().at,
                end: events.last().unwrap().at,
                events,
            });
        }
    }
    out
}

/// Updates closer together than this are one block in the calendar.
pub const SESSION_GAP_MIN: i64 = 30;

/// Your tickets on `boards` that were updated during `range`, one entry per ticket per day.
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
            .map(|c| Box::pin(kb.actions_since(&c.id, range.start_utc())))
            .collect();
        let histories: Vec<Result<Vec<Action>>> =
            futures::stream::iter(futs).buffered(8).collect().await;
        for (card, actions) in mine.into_iter().zip(histories) {
            let url = kb.card_url(&card.id);
            entries.extend(entries_for(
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

    #[test]
    fn groups_by_day_and_skips_setup() {
        let created = Utc.with_ymd_and_hms(2026, 12, 20, 8, 0, 0).unwrap();
        let day1 = Utc.with_ymd_and_hms(2026, 12, 21, 9, 0, 0).unwrap();
        let day2 = Utc.with_ymd_and_hms(2026, 12, 22, 9, 0, 0).unwrap();
        let actions = vec![
            act(
                "cardMove",
                day2,
                "me",
                serde_json::json!({"listToName": "Done"}),
            ),
            act(
                "cardComment",
                day1 + chrono::Duration::minutes(20),
                "bob",
                serde_json::json!({"text": "fixed  it"}),
            ),
            act(
                "cardCommentCreate",
                day1 + chrono::Duration::minutes(20),
                "bob",
                serde_json::json!({}),
            ),
            act(
                "cardMove",
                day1,
                "me",
                serde_json::json!({"listToName": "In Progress"}),
            ),
            act(
                "cardAttachmentCreate",
                created + chrono::Duration::minutes(1),
                "x",
                serde_json::json!({}),
            ),
            act("cardCreate", created, "x", serde_json::json!({})),
        ];
        let range = Range {
            start: Local.from_utc_datetime(&created.naive_utc()),
            end: Local.from_utc_datetime(&(day2 + chrono::Duration::days(1)).naive_utc()),
        };
        let e = entries_for(
            ("c", "T", "B", "Done", "u"),
            created,
            &actions,
            &range,
            "me",
        );
        let events: usize = e.iter().map(|x| x.events.len()).sum();
        assert_eq!(events, 3);
        let first = e
            .iter()
            .find(|x| x.events.iter().any(|ev| ev.what == "Moved to In Progress"))
            .unwrap();
        assert!(
            first
                .events
                .iter()
                .any(|ev| ev.what == "Comment: fixed it" && !ev.by_me)
        );
        assert!(first.start <= first.end);
        assert_eq!(first.what(), "Moved to In Progress, Comment: fixed it");
        assert!(first.time().contains('–'));
        // A later update after a long gap is a separate block.
        let late = vec![
            act(
                "cardMove",
                day1,
                "me",
                serde_json::json!({"listToName": "A"}),
            ),
            act(
                "cardMove",
                day1 + chrono::Duration::hours(5),
                "me",
                serde_json::json!({"listToName": "B"}),
            ),
        ];
        assert_eq!(
            entries_for(("c", "T", "B", "Done", "u"), created, &late, &range, "me").len(),
            2
        );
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
