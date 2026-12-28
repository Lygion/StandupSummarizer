//! Collecting the tickets for a standup. Shared by the window app and the command-line tool.

use crate::kanban::{Action, BoardData, Card, Kanban};
use crate::range::Range;
use crate::summary::{Item, Stage, heuristic_summary, stage_of};
use anyhow::{Result, bail};
use chrono::{DateTime, Local, Utc};
use serde_json::Value;

#[derive(Debug, Clone, Default)]
pub struct Report {
    pub user: String,
    pub accomplished: Vec<Item>,
    pub working: Vec<Item>,
    pub blockers: Vec<Item>,
    /// Human-readable notes on why each ticket was included.
    pub log: Vec<String>,
}

impl Report {
    pub fn render(&self) -> String {
        crate::summary::render(&self.accomplished, &self.working, &self.blockers)
    }

    /// Included tickets in message order, with their section, for the one-click AI rewrite.
    pub fn included(&self) -> Vec<(&'static str, &Item)> {
        let mut v: Vec<(&'static str, &Item)> = Vec::new();
        v.extend(
            self.accomplished
                .iter()
                .filter(|i| i.include)
                .map(|i| ("accomplished", i)),
        );
        v.extend(
            self.working
                .iter()
                .filter(|i| i.include)
                .map(|i| ("working on", i)),
        );
        v.extend(
            self.blockers
                .iter()
                .filter(|i| i.include)
                .map(|i| ("blocked", i)),
        );
        v
    }

    /// Prompt for the one-click AI rewrite (sentences only; see summary::sentences_prompt).
    pub fn sentences_prompt(&self, limit: usize) -> String {
        crate::summary::sentences_prompt(&self.included(), limit)
    }

    /// Put the AI's sentences into the tickets, in the same order as `included()`.
    /// Returns the previous texts so the change can be undone.
    pub fn apply_sentences(&mut self, reply: &str) -> Vec<(String, String)> {
        let ids: Vec<String> = self
            .included()
            .iter()
            .map(|(_, i)| i.card_id.clone())
            .collect();
        let sentences = crate::summary::parse_sentences(reply, ids.len());
        let mut undo = Vec::new();
        for (id, sentence) in ids.iter().zip(sentences) {
            let Some(sentence) = sentence else { continue };
            for it in self
                .accomplished
                .iter_mut()
                .chain(self.working.iter_mut())
                .chain(self.blockers.iter_mut())
            {
                if &it.card_id == id {
                    undo.push((
                        id.clone(),
                        std::mem::replace(&mut it.summary, sentence.clone()),
                    ));
                }
            }
        }
        undo
    }

    pub fn undo_sentences(&mut self, undo: &[(String, String)]) {
        for it in self
            .accomplished
            .iter_mut()
            .chain(self.working.iter_mut())
            .chain(self.blockers.iter_mut())
        {
            if let Some((_, old)) = undo.iter().find(|(id, _)| id == &it.card_id) {
                it.summary = old.clone();
            }
        }
    }

    /// A prompt to paste into Claude or ChatGPT that rewrites the bullets as readable sentences.
    pub fn ai_prompt(&self, limit: usize) -> String {
        crate::summary::ai_prompt(&self.accomplished, &self.working, &self.blockers, limit)
    }
}

pub struct Options {
    pub boards: Vec<String>,
}

fn fmt_local(t: DateTime<Utc>) -> String {
    t.with_timezone(&Local).format("%a %d %b %H:%M").to_string()
}

/// Build the report: only tickets assigned to you that were updated or moved
/// within `range` are included.
pub async fn build(kb: &Kanban, range: &Range, opts: &Options) -> Result<Report> {
    let me = kb.me().await?;
    let mut report = Report {
        user: me.name.clone(),
        ..Default::default()
    };

    let all_boards = kb.boards().await?;
    let mut boards = Vec::new();
    for name in &opts.boards {
        match all_boards
            .iter()
            .find(|b| b.name.trim().eq_ignore_ascii_case(name.trim()))
        {
            Some(b) => boards.push(b.clone()),
            None => report.log.push(format!(
                "No board named {name:?} (found: {})",
                all_boards
                    .iter()
                    .map(|b| b.name.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            )),
        }
    }
    if boards.is_empty() {
        bail!("none of the boards {:?} were found", opts.boards);
    }

    let mut accomplished: Vec<(DateTime<Utc>, Item)> = Vec::new();
    // Load the boards at the same time rather than one after another.
    let datas = futures::future::try_join_all(boards.iter().map(|b| kb.board(b))).await?;
    for (b, data) in boards.iter().zip(datas) {
        let mut mine = data.cards_for(&me.id);
        mine.sort_by(|a, c| {
            a.position
                .unwrap_or(0.0)
                .partial_cmp(&c.position.unwrap_or(0.0))
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        // A card whose latest change is before the range can't have been touched in it.
        mine.retain(|card| {
            let last_change = [Some(card.created_at), card.updated_at, card.completed_at]
                .into_iter()
                .flatten()
                .max()
                .unwrap();
            stage_of(data.list_name(&card.list_id)) != Stage::Other
                && last_change >= range.start_utc()
        });
        // Whole history of each card (the range checks below filter by time, and the comments,
        // often "fixed by…", are wanted in full for the AI). Up to 8 cards are fetched at once.
        use futures::StreamExt;
        let futs: Vec<_> = mine
            .iter()
            .map(|card| Box::pin(kb.actions_since(&card.id, DateTime::<Utc>::MIN_UTC)))
            .collect();
        let histories: Vec<Result<Vec<crate::kanban::Action>>> =
            futures::stream::iter(futs).buffered(8).collect().await;
        for (card, actions) in mine.into_iter().zip(histories) {
            let actions = actions?;
            let stage = stage_of(data.list_name(&card.list_id));
            let mut item = Item {
                card_id: card.id.clone(),
                board: data.board.name.clone(),
                title: card.name.clone(),
                description: card.description.clone().unwrap_or_default(),
                comments: Kanban::comments(&actions),
                stage,
                summary: String::new(),
                list: data.list_name(&card.list_id).to_string(),
                when: None,
                include: true,
                url: kb.card_url(&card.id),
            };
            match stage {
                Stage::Review | Stage::Done => {
                    if let Some(when) = finished_in_range(&actions, card, &data, range) {
                        report.log.push(format!(
                            "[{}] moved to {} {}: {}",
                            b.name,
                            item.list,
                            fmt_local(when),
                            card.name
                        ));
                        item.when = Some(when);
                        accomplished.push((when, item));
                    }
                }
                Stage::InProgress | Stage::Blocked => {
                    if let Some(when) = touched_in_range(&actions, card, range) {
                        report.log.push(format!(
                            "[{}] {} — last activity {}: {}",
                            b.name,
                            item.list,
                            fmt_local(when),
                            card.name
                        ));
                        item.when = Some(when);
                        if stage == Stage::InProgress {
                            report.working.push(item);
                        } else {
                            report.blockers.push(item);
                        }
                    }
                }
                Stage::Other => {}
            }
        }
    }
    accomplished.sort_by_key(|(t, _)| *t);
    report.accomplished = accomplished.into_iter().map(|(_, i)| i).collect();

    for it in report
        .accomplished
        .iter_mut()
        .chain(report.working.iter_mut())
        .chain(report.blockers.iter_mut())
    {
        it.summary = heuristic_summary(it);
    }

    Ok(report)
}

/// Latest moment inside the range at which the card was updated (moved, edited, commented,
/// assigned, labelled…). Creating a card does not count, and neither does the set-up done
/// in the first few minutes after creation (e.g. the bug reporter attaching its screenshot).
fn touched_in_range(actions: &[Action], card: &Card, range: &Range) -> Option<DateTime<Utc>> {
    let setup_done = card.created_at + chrono::Duration::minutes(5);
    actions
        .iter()
        .filter(|a| a.kind != "cardCreate" && a.kind != "createCard")
        .map(|a| a.created_at)
        .chain(card.updated_at)
        .filter(|t| *t > setup_done && range.contains(*t))
        .max()
}

/// When did this card reach review/done inside the range, if it did?
fn finished_in_range(
    actions: &[Action],
    card: &Card,
    board: &BoardData,
    range: &Range,
) -> Option<DateTime<Utc>> {
    let is_finish_list = |id: Option<&str>, name: Option<&str>| {
        let name = id
            .and_then(|id| board.lists.get(id).map(String::as_str))
            .or(name)
            .unwrap_or("");
        matches!(stage_of(name), Stage::Review | Stage::Done)
    };
    let s = |a: &Action, k: &str| a.data.get(k).and_then(Value::as_str).map(str::to_string);

    let mut hits: Vec<DateTime<Utc>> = actions
        .iter()
        .filter(|a| range.contains(a.created_at))
        .filter(|a| match a.kind.as_str() {
            "cardMove" | "moveCard" => {
                is_finish_list(s(a, "listToId").as_deref(), s(a, "listToName").as_deref())
                    || a.data
                        .get("toList")
                        .map(|l| {
                            is_finish_list(
                                l.get("id").and_then(Value::as_str),
                                l.get("name").and_then(Value::as_str),
                            )
                        })
                        .unwrap_or(false)
            }
            _ => false,
        })
        .map(|a| a.created_at)
        .collect();
    if let Some(c) = card.completed_at.filter(|c| range.contains(*c)) {
        hits.push(c);
    }
    hits.into_iter().min()
}

/// Sign in with a saved token, or with the given username/password.
pub async fn connect_with_token(base_url: &str) -> Result<Option<Kanban>> {
    if let Some(token) = crate::config::load_token() {
        let kb = Kanban::new(base_url, token);
        match kb.me().await {
            Ok(_) => return Ok(Some(kb)),
            Err(e) if e.downcast_ref::<crate::kanban::Unauthorized>().is_some() => {
                crate::config::clear_token()?;
            }
            Err(e) => return Err(e),
        }
    }
    Ok(None)
}

pub async fn login(base_url: &str, username: &str, password: &str) -> Result<Kanban> {
    let token = Kanban::login(base_url, username, password).await?;
    crate::config::save_token(&token)?;
    Ok(Kanban::new(base_url, token))
}
