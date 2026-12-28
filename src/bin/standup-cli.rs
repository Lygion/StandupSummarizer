//! Command-line version: `standup-cli -r mon-wed`. The window app is `standup-summary`.

use anyhow::{Context, Result, bail};
use chrono::{Duration, Local, NaiveDate, NaiveTime, Weekday};
use clap::Parser;
use dialoguer::{Confirm, Input, MultiSelect, Password, Select, theme::ColorfulTheme};
use standup_summary::kanban::Kanban;
use standup_summary::range::{self, Range};
use standup_summary::{ai, config, report};
use std::io::IsTerminal;

/// Builds a Discord-ready standup message from your Kanban tickets.
#[derive(Parser, Debug)]
#[command(version, about, after_help = RANGE_HELP)]
struct Args {
    /// Date range: today, yesterday, mon, mon-wed, wed-fri, this-week, last-week,
    /// 2026-12-21, 2026-12-21..2026-12-23, "mon 9am..wed 17:00". Asked interactively if left out.
    #[arg(short, long)]
    range: Option<String>,

    /// Start time on the first day (e.g. 09:00 or 9am). Default: start of day.
    #[arg(long, value_name = "TIME")]
    from_time: Option<String>,

    /// End time on the last day (e.g. 17:30 or 5pm). Default: end of day.
    #[arg(long, value_name = "TIME")]
    to_time: Option<String>,

    /// Rewrite the bullets as readable sentences with Claude Code, Codex (ChatGPT) or Ollama,
    /// whichever is installed. Uses your existing subscription / local model, no API key.
    #[arg(long, conflicts_with = "prompt")]
    ai: bool,

    /// Boards to read, comma separated. Default: the boards saved in the config (picked on first run).
    #[arg(long, value_delimiter = ',')]
    boards: Option<Vec<String>>,

    /// Don't copy the message to the clipboard.
    #[arg(long)]
    no_copy: bool,

    /// Print a prompt for Claude/ChatGPT (ticket titles, descriptions and comments) instead of the message.
    #[arg(long)]
    prompt: bool,

    /// You have Discord Nitro (messages up to 4000 characters instead of 2000).
    #[arg(long)]
    nitro: bool,

    /// Show which tickets matched and why.
    #[arg(short, long)]
    verbose: bool,

    /// Forget the saved login and exit.
    #[arg(long)]
    logout: bool,
}

const RANGE_HELP: &str = "Examples:
  standup-cli                          pick the days interactively
  standup-cli -r mon               Monday only (this week's, or last week's if today is earlier)
  standup-cli -r mon-wed           Monday to Wednesday
  standup-cli -r wed-fri --from-time 9am --to-time 5pm
  standup-cli -r \"2026-12-21 09:00..2026-12-23 17:30\"

Login: KANBAN_USERNAME / KANBAN_PASSWORD env vars, or you are asked once and a token is saved.";

#[tokio::main]
async fn main() {
    if let Err(e) = run().await {
        eprintln!("error: {e:#}");
        std::process::exit(1);
    }
}

async fn run() -> Result<()> {
    let args = Args::parse();
    let mut cfg = config::Config::load()?;

    if args.logout {
        config::clear_token()?;
        eprintln!("Logged out.");
        return Ok(());
    }

    let from_time = args
        .from_time
        .as_deref()
        .map(range::parse_time)
        .transpose()?;
    let to_time = args.to_time.as_deref().map(range::parse_time).transpose()?;
    let range = match &args.range {
        Some(spec) => range::parse_range(spec, from_time, to_time)?,
        None => pick_range_interactively(from_time, to_time)?,
    };
    let kb = connect(&mut cfg).await?;
    let board_names = match args.boards.clone() {
        Some(b) => b,
        None if cfg.boards.is_empty() => pick_boards(&kb, &mut cfg).await?,
        None => cfg.boards.clone(),
    };
    eprintln!("Range: {}", range.describe());
    let mut rep = report::build(
        &kb,
        &range,
        &report::Options {
            boards: board_names,
        },
    )
    .await?;
    if args.verbose {
        for l in &rep.log {
            eprintln!("  {l}");
        }
    }
    let limit = standup_summary::summary::char_limit(args.nitro || cfg.nitro);
    let mut message = if args.prompt {
        rep.ai_prompt(limit)
    } else {
        rep.render()
    };
    if args.ai {
        let (found, _) = ai::detect(&cfg.claude_path, &cfg.codex_path).await;
        let backend = found
            .iter()
            .find(|b| b.id() == cfg.ai_backend)
            .or(found.first())
            .context(
                "no AI found: install Claude Code, the Codex CLI or Ollama (or use --prompt)",
            )?;
        eprintln!("Rewriting with {}…", backend.label());
        let started = std::time::Instant::now();
        let reply = ai::complete(backend, &rep.sentences_prompt(limit), cfg.ai_fast).await?;
        if rep.apply_sentences(&reply).is_empty() {
            anyhow::bail!("the AI's answer couldn't be read:\n{reply}");
        }
        eprintln!("AI took {:.1}s", started.elapsed().as_secs_f32());
        message = rep.render();
    }
    if !args.prompt {
        let parts = standup_summary::summary::split_message(&message, limit);
        if parts.len() > 1 {
            eprintln!(
                "(Over {limit} characters, so it's split into {} messages.)",
                parts.len()
            );
            message = parts
                .iter()
                .enumerate()
                .map(|(i, p)| format!("===== Message {} of {} =====\n{p}", i + 1, parts.len()))
                .collect::<Vec<_>>()
                .join("\n\n");
        }
    }
    eprintln!();
    println!("{message}");

    if !args.no_copy {
        match arboard::Clipboard::new().and_then(|mut c| c.set_text(message.clone())) {
            Ok(()) => eprintln!("\n(Copied to clipboard. Paste it into Discord.)"),
            Err(e) => eprintln!("\n(Could not copy to clipboard: {e})"),
        }
    }
    Ok(())
}

/// First run: choose which boards to read (all of them when not interactive) and save the choice.
async fn pick_boards(kb: &Kanban, cfg: &mut config::Config) -> Result<Vec<String>> {
    let names: Vec<String> = kb.boards().await?.into_iter().map(|b| b.name).collect();
    if names.is_empty() {
        bail!("no boards found on {}", cfg.base_url);
    }
    let chosen = if std::io::stdin().is_terminal() {
        let picked = MultiSelect::with_theme(&ColorfulTheme::default())
            .with_prompt("Which boards should the standup read? (space to tick, enter to confirm)")
            .items(&names)
            .defaults(&vec![true; names.len()])
            .interact()?;
        picked
            .into_iter()
            .map(|i| names[i].clone())
            .collect::<Vec<_>>()
    } else {
        names
    };
    if chosen.is_empty() {
        bail!("pick at least one board");
    }
    cfg.boards = chosen.clone();
    cfg.save()?;
    Ok(chosen)
}

async fn connect(cfg: &mut config::Config) -> Result<Kanban> {
    let interactive = std::io::stdin().is_terminal();
    if let Ok(url) = std::env::var("KANBAN_URL") {
        cfg.base_url = config::normalize_base_url(&url);
    }
    if cfg.base_url.trim().is_empty() {
        if !interactive {
            bail!("set KANBAN_URL (your Kanban address) or run interactively");
        }
        let url: String = Input::with_theme(&ColorfulTheme::default())
            .with_prompt("Kanban address (e.g. https://kanban.example.com)")
            .interact_text()?;
        cfg.base_url = config::normalize_base_url(&url);
        cfg.save()?;
    }
    if let Some(kb) = report::connect_with_token(&cfg.base_url).await? {
        return Ok(kb);
    }

    let username = match std::env::var("KANBAN_USERNAME")
        .ok()
        .or(cfg.username.clone())
    {
        Some(u) => u,
        None if interactive => Input::<String>::with_theme(&ColorfulTheme::default())
            .with_prompt("Kanban username")
            .interact_text()?,
        None => bail!("set KANBAN_USERNAME or run interactively"),
    };
    let password = match std::env::var("KANBAN_PASSWORD").ok() {
        Some(p) => p,
        None if interactive => Password::with_theme(&ColorfulTheme::default())
            .with_prompt(format!("Kanban password for {username}"))
            .interact()?,
        None => bail!("set KANBAN_PASSWORD or run interactively"),
    };
    let kb = report::login(&cfg.base_url, &username, &password).await?;
    cfg.username = Some(username);
    cfg.save()?;
    Ok(kb)
}

fn pick_range_interactively(
    from_time: Option<NaiveTime>,
    to_time: Option<NaiveTime>,
) -> Result<Range> {
    if !std::io::stdin().is_terminal() {
        bail!("no --range given (see --help for examples)");
    }
    let theme = ColorfulTheme::default();
    let today = Local::now().date_naive();
    let options = [
        "Today",
        "Yesterday",
        "Pick days of the week (e.g. Mon only, Mon–Wed, Wed–Fri)",
        "This week so far",
        "Last week",
        "Custom dates and times",
    ];
    let choice = Select::with_theme(&theme)
        .with_prompt("Which days should the standup cover?")
        .items(&options)
        .default(2)
        .interact()?;

    let (first, last, mut ft, mut tt): (
        NaiveDate,
        NaiveDate,
        Option<NaiveTime>,
        Option<NaiveTime>,
    ) = match choice {
        0 => (today, today, from_time, to_time),
        1 => {
            let d = today - Duration::days(1);
            (d, d, from_time, to_time)
        }
        2 => {
            let days = [
                Weekday::Mon,
                Weekday::Tue,
                Weekday::Wed,
                Weekday::Thu,
                Weekday::Fri,
                Weekday::Sat,
                Weekday::Sun,
            ];
            let labels: Vec<String> = days
                .iter()
                .map(|d| {
                    let date = range::last_occurrence(today, *d);
                    format!("{} {}", d, date.format("%d %b"))
                })
                .collect();
            let picked = loop {
                let p = MultiSelect::with_theme(&theme)
                        .with_prompt("Select the days (space to tick, enter to confirm). The range runs from the first to the last ticked day")
                        .items(&labels)
                        .interact()?;
                if !p.is_empty() {
                    break p;
                }
                eprintln!("Tick at least one day.");
            };
            let a = days[*picked.first().unwrap()];
            let b = days[*picked.last().unwrap()];
            // Use the most recent run of those weekdays that ends today or earlier.
            let (f, l) = range::weekday_span(today, a, b);
            (f, l, from_time, to_time)
        }
        3 => (range::monday_of(today), today, from_time, to_time),
        4 => {
            let m = range::monday_of(today) - Duration::days(7);
            (m, m + Duration::days(6), from_time, to_time)
        }
        _ => {
            let read_point =
                |prompt: &str, default: String| -> Result<(NaiveDate, Option<NaiveTime>)> {
                    let s: String = Input::with_theme(&theme)
                        .with_prompt(prompt)
                        .default(default)
                        .interact_text()?;
                    let r = range::parse_range(&s, None, None)?;
                    let t = r.start.time();
                    Ok((r.start.date_naive(), (t != range::DAY_START).then_some(t)))
                };
            let (f, t1) = read_point(
                "Start (YYYY-MM-DD [HH:MM], or a weekday)",
                today.format("%Y-%m-%d").to_string(),
            )?;
            let (l, t2) = read_point(
                "End (YYYY-MM-DD [HH:MM], or a weekday)",
                today.format("%Y-%m-%d").to_string(),
            )?;
            (f, l, t1.or(from_time), t2.or(to_time))
        }
    };

    if ft.is_none() && tt.is_none() && choice != 5 {
        let limit = Confirm::with_theme(&theme)
            .with_prompt("Limit to specific times of day? (otherwise whole days)")
            .default(false)
            .interact()?;
        if limit {
            let ask = |p: &str, d: &str| -> Result<NaiveTime> {
                let s: String = Input::with_theme(&theme)
                    .with_prompt(p)
                    .default(d.to_string())
                    .validate_with(|s: &String| {
                        range::parse_time(s).map(|_| ()).map_err(|e| e.to_string())
                    })
                    .interact_text()?;
                range::parse_time(&s)
            };
            ft = Some(ask(
                &format!("Start time on {}", first.format("%a %d %b")),
                "09:00",
            )?);
            tt = Some(ask(
                &format!("End time on {}", last.format("%a %d %b")),
                "18:00",
            )?);
        }
    }
    range::from_days(first, last, ft, tt).context("invalid range")
}
