//! Minimal client for the Planka (and Planka-based) Kanban REST API.

use anyhow::{Context, Result, bail};
use chrono::{DateTime, Utc};
use reqwest::{Client, StatusCode};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::HashMap;

pub struct Kanban {
    http: Client,
    base: String,
    token: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Board {
    pub id: String,
    pub name: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct List {
    pub id: String,
    pub name: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Card {
    pub id: String,
    pub name: String,
    pub description: Option<String>,
    pub list_id: String,
    pub created_at: DateTime<Utc>,
    pub updated_at: Option<DateTime<Utc>>,
    pub completed_at: Option<DateTime<Utc>>,
    #[serde(default)]
    pub position: Option<f64>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CardMembership {
    card_id: String,
    user_id: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Action {
    pub id: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub created_at: DateTime<Utc>,
    /// Who did it.
    #[serde(default)]
    pub user_id: Option<String>,
    #[serde(default)]
    pub data: Value,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Me {
    pub id: String,
    pub name: String,
}

pub struct BoardData {
    pub board: Board,
    pub lists: HashMap<String, String>,
    pub cards: Vec<Card>,
    memberships: Vec<CardMembership>,
}

impl BoardData {
    /// Cards on this board that `user_id` is a member of (assigned to).
    pub fn cards_for(&self, user_id: &str) -> Vec<&Card> {
        self.cards
            .iter()
            .filter(|c| {
                self.memberships
                    .iter()
                    .any(|m| m.card_id == c.id && m.user_id == user_id)
            })
            .collect()
    }

    pub fn list_name(&self, list_id: &str) -> &str {
        self.lists.get(list_id).map(String::as_str).unwrap_or("")
    }
}

/// Error raised when the saved token is no longer accepted.
#[derive(Debug)]
pub struct Unauthorized;
impl std::fmt::Display for Unauthorized {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "the Kanban session has expired or is invalid")
    }
}
impl std::error::Error for Unauthorized {}

impl Kanban {
    pub fn new(base: &str, token: String) -> Self {
        Self {
            http: Client::new(),
            base: base.trim_end_matches('/').to_string(),
            token,
        }
    }

    /// Web address of a card.
    pub fn card_url(&self, card_id: &str) -> String {
        format!("{}/cards/{card_id}", self.base)
    }

    /// Exchange a username/password for an access token.
    pub async fn login(base: &str, username: &str, password: &str) -> Result<String> {
        let url = format!("{}/api/access-tokens", base.trim_end_matches('/'));
        let resp = Client::new()
            .post(&url)
            .json(&json!({ "emailOrUsername": username, "password": password }))
            .send()
            .await
            .context("could not reach the Kanban server")?;
        let status = resp.status();
        let body: Value = resp.json().await.unwrap_or(Value::Null);
        if !status.is_success() {
            let msg = body
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or("unknown error");
            bail!("login failed ({status}): {msg}");
        }
        body.get("item")
            .and_then(Value::as_str)
            .map(str::to_string)
            .context("login response did not contain a token")
    }

    async fn get(&self, path: &str, query: &[(&str, &str)]) -> Result<Value> {
        let resp = self
            .http
            .get(format!("{}/api{}", self.base, path))
            .bearer_auth(&self.token)
            .query(query)
            .send()
            .await
            .with_context(|| format!("request to {path} failed"))?;
        if resp.status() == StatusCode::UNAUTHORIZED {
            return Err(Unauthorized.into());
        }
        let resp = resp
            .error_for_status()
            .with_context(|| format!("request to {path} failed"))?;
        Ok(resp.json().await?)
    }

    pub async fn me(&self) -> Result<Me> {
        let v = self.get("/users/me", &[]).await?;
        Ok(serde_json::from_value(v["item"].clone())?)
    }

    pub async fn boards(&self) -> Result<Vec<Board>> {
        let v = self.get("/projects", &[]).await?;
        Ok(serde_json::from_value(v["included"]["boards"].clone())?)
    }

    pub async fn board(&self, board: &Board) -> Result<BoardData> {
        let v = self.get(&format!("/boards/{}", board.id), &[]).await?;
        let inc = &v["included"];
        let lists: Vec<List> = serde_json::from_value(inc["lists"].clone())?;
        let cards: Vec<Card> = serde_json::from_value(inc["cards"].clone())?;
        let memberships: Vec<CardMembership> =
            serde_json::from_value(inc["cardMemberships"].clone())?;
        Ok(BoardData {
            board: board.clone(),
            lists: lists
                .into_iter()
                .map(|l| (l.id, l.name.unwrap_or_default()))
                .collect(),
            cards,
            memberships,
        })
    }

    /// A card's activity, newest first, stopping once actions are older than `since`.
    pub async fn actions_since(&self, card_id: &str, since: DateTime<Utc>) -> Result<Vec<Action>> {
        let mut out: Vec<Action> = Vec::new();
        let mut before: Option<String> = None;
        loop {
            let q: Vec<(&str, &str)> = match &before {
                Some(id) => vec![("beforeId", id.as_str())],
                None => vec![],
            };
            let v = self.get(&format!("/cards/{card_id}/actions"), &q).await?;
            let page: Vec<Action> = serde_json::from_value(v["items"].clone())?;
            if page.is_empty() {
                break;
            }
            // Nothing comes before a card's creation, so there's no need to ask for more.
            let reached_end = page
                .last()
                .map(|a| a.created_at < since || a.kind == "cardCreate" || a.kind == "createCard")
                .unwrap_or(true);
            before = page.last().map(|a| a.id.clone());
            out.extend(page);
            if reached_end {
                break;
            }
        }
        Ok(out)
    }

    /// Comment texts on a card (newest first), used as extra context for summaries.
    pub fn comments(actions: &[Action]) -> Vec<String> {
        actions
            .iter()
            .filter(|a| a.kind == "commentCard" || a.kind == "cardComment")
            .filter_map(|a| {
                let text = a.data.get("text").and_then(Value::as_str)?;
                Some(match a.data.get("userName").and_then(Value::as_str) {
                    Some(who) => format!("{who}: {text}"),
                    None => text.to_string(),
                })
            })
            .collect()
    }
}
