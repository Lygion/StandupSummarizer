//! Window app: pick a date range, review the tickets, copy the Discord message.
#![cfg_attr(windows, windows_subsystem = "windows")]

use chrono::{Datelike, Duration, Local, NaiveDate, NaiveTime, Weekday};
use eframe::egui::{
    self, Align, Color32, CornerRadius, FontId, Frame, Layout, Margin, RichText, Stroke, TextEdit,
    TextStyle, Ui, Vec2,
};
use standup_summary::config::Config;
use standup_summary::kanban::Kanban;
use standup_summary::report::{self, Report};
use standup_summary::summary::{Item, Stage};
use standup_summary::timesheet::{self, Timesheet};
use standup_summary::update::{self, Available};
use standup_summary::{ai, config, range, summary};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};

// Palette
const BG: Color32 = Color32::from_rgb(0x16, 0x18, 0x1d);
const PANEL: Color32 = Color32::from_rgb(0x1e, 0x21, 0x28);
const CARD: Color32 = Color32::from_rgb(0x26, 0x2a, 0x33);
const CARD_HOVER: Color32 = Color32::from_rgb(0x2e, 0x33, 0x3e);
const BORDER: Color32 = Color32::from_rgb(0x34, 0x39, 0x45);
const TEXT: Color32 = Color32::from_rgb(0xe6, 0xe8, 0xee);
const MUTED: Color32 = Color32::from_rgb(0x8b, 0x92, 0xa3);
const ACCENT: Color32 = Color32::from_rgb(0x58, 0x65, 0xf2); // Discord blurple
const GREEN: Color32 = Color32::from_rgb(0x3b, 0xa5, 0x5d);
const AMBER: Color32 = Color32::from_rgb(0xf0, 0xb2, 0x32);
const RED: Color32 = Color32::from_rgb(0xed, 0x42, 0x45);
const DISCORD_BG: Color32 = Color32::from_rgb(0x31, 0x33, 0x38);

fn main() -> eframe::Result {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Kanban Tools")
            .with_inner_size([1180.0, 760.0])
            .with_min_inner_size([900.0, 560.0])
            .with_icon(
                eframe::icon_data::from_png_bytes(include_bytes!("../assets/icon.png"))
                    .expect("icon"),
            ),
        ..Default::default()
    };
    eframe::run_native(
        "Kanban Tools",
        options,
        Box::new(|cc| Ok(Box::new(App::new(&cc.egui_ctx)))),
    )
}

enum Msg {
    Connected(Result<Option<(Arc<Kanban>, String)>, String>),
    LoggedIn(Result<(Arc<Kanban>, String), String>),
    Report(Result<Report, String>),
    Timesheet(Result<Timesheet, String>),
    /// Names of every board the user can see.
    Boards(Result<Vec<String>, String>),
    AiDetected(Vec<ai::Backend>, Vec<String>),
    AiResult(Result<String, String>),
    /// Result of an update check (`manual` = the user asked).
    UpdateChecked {
        result: Result<Option<Available>, String>,
        manual: bool,
    },
    UpdateInstalled(Result<(), String>),
}

#[derive(PartialEq, Clone, Copy)]
enum Preset {
    Today,
    Yesterday,
    Days,
    ThisWeek,
    LastWeek,
    Custom,
}

enum Screen {
    Connecting,
    Login,
    Main,
}

struct App {
    rt: tokio::runtime::Runtime,
    tx: Sender<Msg>,
    rx: Receiver<Msg>,
    cfg: Config,
    screen: Screen,
    kb: Option<Arc<Kanban>>,
    user: String,

    // login form
    username: String,
    password: String,
    login_error: Option<String>,
    busy: bool,

    // range
    preset: Preset,
    days: [bool; 7],
    from_date: NaiveDate,
    to_date: NaiveDate,
    use_times: bool,
    from_time: (u32, u32),
    to_time: (u32, u32),

    // options
    boards: Vec<(String, bool)>,
    /// Kanban address as typed on the sign-in screen.
    base_url: String,
    ai_backends: Option<Vec<ai::Backend>>,
    ai_searched: Vec<String>,
    ai_choice: usize,
    ai_busy: bool,
    ai_error: Option<String>,
    ai_note: Option<String>,
    rewritten: Option<String>,
    /// Ticket texts before the AI's sentences were put in, for "Back to ticket titles".
    ai_undo: Option<Vec<(String, String)>>,
    ai_started: Option<std::time::Instant>,
    ai_took: Option<f32>,
    part_copied: Option<(usize, f64)>,

    // timesheet tab
    ts_from: NaiveDate,
    ts_to: NaiveDate,
    ts_use_times: bool,
    ts_from_time: (u32, u32),
    ts_to_time: (u32, u32),
    ts_boards: Vec<(String, bool)>,
    ts: Option<Timesheet>,
    ts_busy: bool,
    ts_error: Option<String>,

    // result
    report: Option<Report>,
    error: Option<String>,
    show_log: bool,
    copied_at: Option<f64>,
    prompt_copied_at: Option<f64>,

    // updates
    /// Path of the running exe as launched (it is renamed during an update).
    exe: Option<std::path::PathBuf>,
    update: Option<Available>,
    show_update: bool,
    update_busy: bool,
    update_checking: bool,
    update_note: Option<(String, f64)>,
    update_error: Option<String>,
    whats_new: Option<String>,
    last_update_check: std::time::Instant,
}

/// How often to look for updates while the app stays open.
const UPDATE_EVERY: std::time::Duration = std::time::Duration::from_secs(60 * 60);

const WEEKDAYS: [Weekday; 7] = [
    Weekday::Mon,
    Weekday::Tue,
    Weekday::Wed,
    Weekday::Thu,
    Weekday::Fri,
    Weekday::Sat,
    Weekday::Sun,
];

impl App {
    fn new(ctx: &egui::Context) -> Self {
        apply_theme(ctx);
        let cfg = Config::load().unwrap_or_default();
        let (tx, rx) = channel();
        let rt = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .worker_threads(2)
            .build()
            .expect("tokio runtime");
        let today = Local::now().date_naive();
        let mut days = [false; 7];
        days[today.weekday().num_days_from_monday() as usize] = true;
        let mut app = Self {
            rt,
            tx,
            rx,
            username: cfg.username.clone().unwrap_or_default(),
            boards: Vec::new(),
            base_url: cfg.base_url.clone(),
            ai_backends: None,
            ai_searched: Vec::new(),
            ai_choice: 0,
            ai_busy: false,
            ai_error: None,
            ai_note: None,
            rewritten: None,
            ai_undo: None,
            ai_started: None,
            ai_took: None,
            part_copied: None,
            cfg,
            screen: Screen::Connecting,
            kb: None,
            user: String::new(),
            password: String::new(),
            login_error: None,
            busy: false,
            preset: Preset::Today,
            days,
            from_date: today,
            to_date: today,
            use_times: false,
            from_time: (9, 0),
            to_time: (18, 0),
            report: None,
            ts_from: range::monday_of(today),
            ts_to: today,
            ts_use_times: false,
            ts_from_time: (8, 0),
            ts_to_time: (18, 0),
            ts_boards: Vec::new(),
            ts: None,
            ts_busy: false,
            ts_error: None,
            error: None,
            show_log: false,
            copied_at: None,
            prompt_copied_at: None,
            exe: std::env::current_exe().ok(),
            update: None,
            show_update: false,
            update_busy: false,
            update_checking: false,
            update_note: None,
            update_error: None,
            whats_new: None,
            last_update_check: std::time::Instant::now(),
        };
        if let Some(exe) = &app.exe {
            update::cleanup(exe);
        }
        // First start of a new version: show what changed since the last one.
        if app.cfg.last_version != update::CURRENT {
            if update::is_newer(update::CURRENT, &app.cfg.last_version) {
                let notes = update::changelog_between(
                    update::CHANGELOG,
                    &app.cfg.last_version,
                    update::CURRENT,
                );
                if !notes.is_empty() {
                    app.whats_new = Some(notes);
                }
                if let Some(exe) = &app.exe {
                    update::sync_installed_version(exe);
                }
            }
            app.cfg.last_version = update::CURRENT.to_string();
            let _ = app.cfg.save();
        }
        app.start_connect(ctx);
        app.detect_ai(ctx);
        if app.cfg.check_for_updates {
            app.check_updates(ctx, false);
        }
        app
    }

    fn start_connect(&mut self, ctx: &egui::Context) {
        let tx = self.tx.clone();
        let base = self.cfg.base_url.clone();
        let ctx = ctx.clone();
        if base.trim().is_empty() {
            // First run: ask for the Kanban address on the sign-in screen.
            let _ = tx.send(Msg::Connected(Ok(None)));
            return;
        }
        self.rt.spawn(async move {
            let res = async {
                match report::connect_with_token(&base).await? {
                    Some(kb) => {
                        let me = kb.me().await?;
                        Ok(Some((Arc::new(kb), me.name)))
                    }
                    None => Ok(None),
                }
            }
            .await
            .map_err(|e: anyhow::Error| format!("{e:#}"));
            let _ = tx.send(Msg::Connected(res));
            ctx.request_repaint();
        });
    }

    fn load_boards(&mut self, ctx: &egui::Context) {
        let Some(kb) = self.kb.clone() else { return };
        self.busy = true;
        let tx = self.tx.clone();
        let ctx = ctx.clone();
        self.rt.spawn(async move {
            let res = kb
                .boards()
                .await
                .map(|b| b.into_iter().map(|b| b.name).collect())
                .map_err(|e| format!("{e:#}"));
            let _ = tx.send(Msg::Boards(res));
            ctx.request_repaint();
        });
    }

    fn save_boards(&mut self) {
        self.cfg.boards = self
            .boards
            .iter()
            .filter(|(_, on)| *on)
            .map(|(n, _)| n.clone())
            .collect();
        let _ = self.cfg.save();
    }

    fn start_login(&mut self, ctx: &egui::Context) {
        self.busy = true;
        self.login_error = None;
        let tx = self.tx.clone();
        let base = config::normalize_base_url(&self.base_url);
        self.base_url = base.clone();
        let (u, p) = (self.username.trim().to_string(), self.password.clone());
        let ctx = ctx.clone();
        self.rt.spawn(async move {
            let res = async {
                let kb = report::login(&base, &u, &p).await?;
                let me = kb.me().await?;
                Ok((Arc::new(kb), me.name))
            }
            .await
            .map_err(|e: anyhow::Error| format!("{e:#}"));
            let _ = tx.send(Msg::LoggedIn(res));
            ctx.request_repaint();
        });
    }

    fn current_range(&self) -> Result<range::Range, String> {
        let (ft, tt) = if self.use_times {
            (
                NaiveTime::from_hms_opt(self.from_time.0, self.from_time.1, 0),
                NaiveTime::from_hms_opt(self.to_time.0, self.to_time.1, 0),
            )
        } else {
            (None, None)
        };
        range::from_days(self.from_date, self.to_date, ft, tt).map_err(|e| format!("{e:#}"))
    }

    fn start_report(&mut self, ctx: &egui::Context) {
        let Some(kb) = self.kb.clone() else { return };
        let range = match self.current_range() {
            Ok(r) => r,
            Err(e) => {
                self.error = Some(e);
                return;
            }
        };
        let boards: Vec<String> = self
            .boards
            .iter()
            .filter(|(_, on)| *on)
            .map(|(b, _)| b.clone())
            .collect();
        if boards.is_empty() {
            self.error = Some("Pick at least one board.".into());
            return;
        }
        self.busy = true;
        self.error = None;
        self.report = None;
        self.rewritten = None;
        self.ai_undo = None;
        self.ai_error = None;
        self.ai_note = None;
        let opts = report::Options { boards };
        let tx = self.tx.clone();
        let ctx = ctx.clone();
        self.rt.spawn(async move {
            let res = report::build(&kb, &range, &opts)
                .await
                .map_err(|e| format!("{e:#}"));
            let _ = tx.send(Msg::Report(res));
            ctx.request_repaint();
        });
    }

    fn ts_range(&self) -> Result<range::Range, String> {
        let (ft, tt) = if self.ts_use_times {
            (
                NaiveTime::from_hms_opt(self.ts_from_time.0, self.ts_from_time.1, 0),
                NaiveTime::from_hms_opt(self.ts_to_time.0, self.ts_to_time.1, 0),
            )
        } else {
            (None, None)
        };
        range::from_days(self.ts_from, self.ts_to, ft, tt).map_err(|e| format!("{e:#}"))
    }

    fn start_timesheet(&mut self, ctx: &egui::Context) {
        let Some(kb) = self.kb.clone() else { return };
        if self.ts_boards.is_empty() {
            return; // the board list hasn't arrived yet; it starts this when it does
        }
        let range = match self.ts_range() {
            Ok(r) => r,
            Err(e) => return self.ts_error = Some(e),
        };
        let boards: Vec<String> = self
            .ts_boards
            .iter()
            .filter(|(_, on)| *on)
            .map(|(b, _)| b.clone())
            .collect();
        if boards.is_empty() {
            self.ts_error = Some("Pick at least one board.".into());
            return;
        }
        self.ts_busy = true;
        self.ts_error = None;
        let tx = self.tx.clone();
        let ctx = ctx.clone();
        self.rt.spawn(async move {
            let res = timesheet::build(&kb, &range, &boards)
                .await
                .map_err(|e| format!("{e:#}"));
            let _ = tx.send(Msg::Timesheet(res));
            ctx.request_repaint();
        });
    }

    fn timesheet_screen(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        egui::Panel::left("ts_sidebar")
            .resizable(false)
            .exact_size(320.0)
            .frame(Frame::new().fill(PANEL).inner_margin(Margin::same(18)))
            .show(ui, |ui| {
                egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                    ui.set_max_width(ui.available_width());
                    section_title(ui, "Dates");
                    let today = Local::now().date_naive();
                    let monday = range::monday_of(today);
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing = Vec2::new(6.0, 6.0);
                        let month_start = today.with_day(1).unwrap_or(today);
                        for (name, from, to) in [
                            ("Today", today, today),
                            ("This week", monday, today),
                            ("Last week", monday - Duration::days(7), monday - Duration::days(1)),
                            ("This month", month_start, today),
                        ] {
                            if chip(ui, name, self.ts_from == from && self.ts_to == to).clicked() {
                                (self.ts_from, self.ts_to) = (from, to);
                            }
                        }
                    });
                    ui.add_space(14.0);
                    egui::Grid::new("ts_dates").num_columns(2).spacing([10.0, 8.0]).show(ui, |ui| {
                        ui.label(RichText::new("From").color(MUTED));
                        ui.horizontal(|ui| {
                            date_button(ui, "ts_from", &mut self.ts_from);
                            if self.ts_use_times {
                                time_input(ui, "ts_ft", &mut self.ts_from_time);
                            }
                        });
                        ui.end_row();
                        ui.label(RichText::new("To").color(MUTED));
                        ui.horizontal(|ui| {
                            date_button(ui, "ts_to", &mut self.ts_to);
                            if self.ts_use_times {
                                time_input(ui, "ts_tt", &mut self.ts_to_time);
                            }
                        });
                        ui.end_row();
                    });
                    ui.add_space(6.0);
                    toggle_row(ui, &mut self.ts_use_times, "Limit to times of day");
                    match self.ts_range() {
                        Ok(r) => {
                            ui.add_space(6.0);
                            ui.label(RichText::new(r.describe()).small().color(MUTED));
                        }
                        Err(e) => {
                            ui.label(RichText::new(e).small().color(RED));
                        }
                    }

                    ui.add_space(22.0);
                    section_title(ui, "Boards");
                    if self.ts_boards.is_empty() {
                        ui.label(RichText::new("Loading boards…").small().color(MUTED));
                    }
                    let mut changed = false;
                    for (name, on) in &mut self.ts_boards {
                        let before = *on;
                        toggle_row(ui, on, name);
                        changed |= *on != before;
                    }
                    if changed {
                        self.cfg.timesheet_boards =
                            self.ts_boards.iter().filter(|(_, on)| *on).map(|(n, _)| n.clone()).collect();
                        let _ = self.cfg.save();
                    }

                    ui.add_space(22.0);
                    let label = if self.ts_busy { "Loading…" } else { "Show timesheet" };
                    if primary_button(ui, label, !self.ts_busy && self.kb.is_some(), f32::INFINITY).clicked() {
                        self.start_timesheet(&ctx);
                    }
                    if let Some(e) = &self.ts_error {
                        ui.add_space(8.0);
                        ui.label(RichText::new(e).color(RED));
                    }
                    if let Some(t) = &self.ts {
                        ui.add_space(14.0);
                        let tickets: std::collections::HashSet<&str> = t.entries.iter().map(|e| e.card_id.as_str()).collect();
                        let updates: usize = t.entries.iter().map(|e| e.events.len()).sum();
                        ui.label(
                            RichText::new(format!("{} tickets, {updates} updates over {} days", tickets.len(), t.days.len()))
                                .small()
                                .color(MUTED),
                        );
                        ui.label(
                            RichText::new("Each ticket shows once, with all its changes, on the day it moved to In Review. If it never went to review: your comment starting with \"done\", else your latest comment, else its move to Done, else its latest update. Click a ticket to open it.")
                                .small()
                                .color(MUTED),
                        );
                    }
                });
            });
        egui::CentralPanel::default()
            .frame(Frame::new().fill(BG).inner_margin(Margin::same(12)))
            .show(ui, |ui| match &self.ts {
                Some(t) => calendar(ui, t),
                None => {
                    ui.centered_and_justified(|ui| {
                        if self.ts_busy {
                            ui.spinner();
                        } else {
                            ui.label(
                                RichText::new("Pick dates and boards, then Show timesheet.")
                                    .color(MUTED),
                            );
                        }
                    });
                }
            });
    }

    fn detect_ai(&mut self, ctx: &egui::Context) {
        self.ai_backends = None;
        let (claude_path, codex_path) = (self.cfg.claude_path.clone(), self.cfg.codex_path.clone());
        let tx = self.tx.clone();
        let ctx = ctx.clone();
        self.rt.spawn(async move {
            let (found, searched) = ai::detect(&claude_path, &codex_path).await;
            let _ = tx.send(Msg::AiDetected(found, searched));
            ctx.request_repaint();
        });
    }

    fn start_rewrite(&mut self, ctx: &egui::Context) {
        let (Some(report), Some(backends)) = (&self.report, &self.ai_backends) else {
            return;
        };
        let Some(backend) = backends.get(self.ai_choice).cloned() else {
            return;
        };
        // Ask only for one short sentence per ticket; the app adds headings and links itself.
        // That's far less for the AI to write, so the answer comes back much sooner.
        let prompt = report.sentences_prompt(summary::char_limit(self.cfg.nitro));
        let fast = self.cfg.ai_fast;
        self.ai_busy = true;
        self.ai_error = None;
        self.ai_note = None;
        self.ai_started = Some(std::time::Instant::now());
        let tx = self.tx.clone();
        let ctx = ctx.clone();
        self.rt.spawn(async move {
            let res = ai::complete(&backend, &prompt, fast)
                .await
                .map_err(|e| format!("{e:#}"));
            let _ = tx.send(Msg::AiResult(res));
            ctx.request_repaint();
        });
    }

    /// Copy the prompt and open a web chat. Short prompts are also put in the address so they
    /// arrive pre-filled; long ones are pasted with Ctrl+V.
    fn open_web_chat(&mut self, ctx: &egui::Context, base: &str, name: &str, project: &str) {
        let Some(report) = &self.report else { return };
        let prompt = report.ai_prompt(summary::char_limit(self.cfg.nitro));
        ctx.copy_text(prompt.clone());
        let project = project.trim();
        // A project link can't be pre-filled, so it opens the project and you paste.
        let url = if project.starts_with("https://") {
            None
        } else {
            reqwest::Url::parse_with_params(base, &[("q", prompt.as_str())])
                .ok()
                .filter(|u| u.as_str().len() <= 7000)
                .map(|u| u.to_string())
        };
        let base = if project.starts_with("https://") {
            project
        } else {
            base
        };
        let prefilled = url.is_some();
        let target = url.unwrap_or_else(|| base.to_string());
        match open::that_detached(&target) {
            Ok(()) => {
                self.ai_note = Some(if prefilled {
                    format!(
                        "Opened {name} with the prompt filled in (also copied). Press Enter there, then copy its answer."
                    )
                } else {
                    format!(
                        "Opened {name} and copied the prompt. Start a chat, press Ctrl+V and Enter, then copy its answer."
                    )
                })
            }
            Err(e) => self.ai_error = Some(format!("Could not open the browser: {e}")),
        }
    }

    fn update_repo(&self) -> String {
        let r = self.cfg.update_repo.trim();
        if r.is_empty() {
            update::DEFAULT_REPO.to_string()
        } else {
            r.to_string()
        }
    }

    fn check_updates(&mut self, ctx: &egui::Context, manual: bool) {
        if self.update_checking || self.update_busy {
            return;
        }
        self.update_checking = true;
        self.last_update_check = std::time::Instant::now();
        let repo = self.update_repo();
        let tx = self.tx.clone();
        let ctx = ctx.clone();
        self.rt.spawn(async move {
            let result = update::check(&repo).await.map_err(|e| format!("{e:#}"));
            let _ = tx.send(Msg::UpdateChecked { result, manual });
            ctx.request_repaint();
        });
    }

    fn install_update(&mut self, ctx: &egui::Context) {
        let (Some(a), Some(exe)) = (self.update.clone(), self.exe.clone()) else {
            return;
        };
        self.update_busy = true;
        self.update_error = None;
        let tx = self.tx.clone();
        let ctx = ctx.clone();
        self.rt.spawn(async move {
            let res = update::install(&a, &exe)
                .await
                .map_err(|e| format!("{e:#}"));
            let _ = tx.send(Msg::UpdateInstalled(res));
            ctx.request_repaint();
        });
    }

    fn handle_messages(&mut self, ctx: &egui::Context) {
        while let Ok(msg) = self.rx.try_recv() {
            match msg {
                Msg::UpdateChecked { result, manual } => {
                    self.update_checking = false;
                    let now = ctx.input(|i| i.time);
                    match result {
                        Ok(Some(a)) => {
                            if manual {
                                self.show_update = true;
                            }
                            self.update = Some(a);
                        }
                        Ok(None) if manual => {
                            self.update_note = Some((
                                format!("You have the latest version ({}).", update::CURRENT),
                                now,
                            ))
                        }
                        Err(e) if manual => {
                            self.update_note =
                                Some((format!("Couldn't check for updates: {e}"), now))
                        }
                        _ => {}
                    }
                }
                Msg::UpdateInstalled(res) => {
                    self.update_busy = false;
                    match res {
                        Ok(()) => {
                            // Start the new version and close this one.
                            if let Some(exe) = &self.exe {
                                match std::process::Command::new(exe).spawn() {
                                    Ok(_) => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
                                    Err(e) => {
                                        self.update_error = Some(format!(
                                            "Updated, but couldn't restart ({e}). Close and reopen the app."
                                        ))
                                    }
                                }
                            }
                        }
                        Err(e) => self.update_error = Some(e),
                    }
                }
                Msg::AiDetected(found, searched) => {
                    self.ai_searched = searched;
                    self.ai_choice = found
                        .iter()
                        .position(|b| b.id() == self.cfg.ai_backend)
                        .unwrap_or(0);
                    self.ai_backends = Some(found);
                }
                Msg::AiResult(res) => {
                    self.ai_busy = false;
                    self.ai_took = self.ai_started.take().map(|t| t.elapsed().as_secs_f32());
                    match res {
                        Ok(reply) => {
                            if let Some(rep) = &mut self.report {
                                // Undo any earlier AI pass first so "Back" always restores the titles.
                                if let Some(old) = self.ai_undo.take() {
                                    rep.undo_sentences(&old);
                                }
                                let undo = rep.apply_sentences(&reply);
                                if undo.is_empty() {
                                    self.ai_error =
                                        Some("The AI's answer couldn't be read. Try again.".into());
                                } else {
                                    self.rewritten = None;
                                    self.ai_undo = Some(undo);
                                }
                            }
                        }
                        Err(e) => self.ai_error = Some(e),
                    }
                }
                Msg::Connected(Ok(Some((kb, name)))) => {
                    self.kb = Some(kb);
                    self.user = name;
                    self.screen = Screen::Main;
                    self.load_boards(ctx);
                }
                Msg::Connected(Ok(None)) => self.screen = Screen::Login,
                Msg::Connected(Err(e)) => {
                    self.login_error = Some(e);
                    self.screen = Screen::Login;
                }
                Msg::LoggedIn(res) => {
                    self.busy = false;
                    match res {
                        Ok((kb, name)) => {
                            self.password.clear();
                            self.kb = Some(kb);
                            self.user = name;
                            self.cfg.username = Some(self.username.trim().to_string());
                            self.cfg.base_url = self.base_url.clone();
                            let _ = self.cfg.save();
                            self.screen = Screen::Main;
                            self.load_boards(ctx);
                        }
                        Err(e) => self.login_error = Some(e),
                    }
                }
                Msg::Boards(Ok(names)) => {
                    // Saved choice, or every board the first time.
                    let saved = &self.cfg.boards;
                    self.boards = names
                        .into_iter()
                        .map(|n| {
                            let on = saved.is_empty()
                                || saved
                                    .iter()
                                    .any(|s| s.trim().eq_ignore_ascii_case(n.trim()));
                            (n, on)
                        })
                        .collect();
                    if self.cfg.boards.is_empty() {
                        self.save_boards();
                    }
                    self.busy = false;
                    let ts_saved = if self.cfg.timesheet_boards.is_empty() {
                        self.cfg.boards.clone()
                    } else {
                        self.cfg.timesheet_boards.clone()
                    };
                    self.ts_boards = self
                        .boards
                        .iter()
                        .map(|(n, _)| {
                            (
                                n.clone(),
                                ts_saved
                                    .iter()
                                    .any(|s| s.trim().eq_ignore_ascii_case(n.trim())),
                            )
                        })
                        .collect();
                    if self.cfg.tab == "timesheet" {
                        self.start_timesheet(ctx);
                    }
                    self.start_report(ctx);
                }
                Msg::Boards(Err(e)) => {
                    self.busy = false;
                    self.error = Some(format!("Couldn't load the boards: {e}"));
                }
                Msg::Timesheet(res) => {
                    self.ts_busy = false;
                    match res {
                        Ok(t) => self.ts = Some(t),
                        Err(e) => self.ts_error = Some(e),
                    }
                }
                Msg::Report(res) => {
                    self.busy = false;
                    match res {
                        Ok(r) => self.report = Some(r),
                        Err(e) => self.error = Some(e),
                    }
                }
            }
        }
    }

    fn set_preset(&mut self, p: Preset) {
        let today = Local::now().date_naive();
        self.preset = p;
        match p {
            Preset::Today => (self.from_date, self.to_date) = (today, today),
            Preset::Yesterday => {
                let d = today - Duration::days(1);
                (self.from_date, self.to_date) = (d, d);
            }
            Preset::ThisWeek => (self.from_date, self.to_date) = (range::monday_of(today), today),
            Preset::LastWeek => {
                let m = range::monday_of(today) - Duration::days(7);
                (self.from_date, self.to_date) = (m, m + Duration::days(6));
            }
            Preset::Days => self.apply_days(),
            Preset::Custom => {}
        }
    }

    fn apply_days(&mut self) {
        let today = Local::now().date_naive();
        let picked: Vec<usize> = (0..7).filter(|i| self.days[*i]).collect();
        if let (Some(&a), Some(&b)) = (picked.first(), picked.last()) {
            let (f, l) = range::weekday_span(today, WEEKDAYS[a], WEEKDAYS[b]);
            self.from_date = f;
            self.to_date = l;
            // Fill the gaps so the chips show the real span.
            for i in 0..7 {
                self.days[i] = i >= a && i <= b;
            }
        }
    }

    // ---------- screens ----------

    fn login_screen(&mut self, ui: &mut Ui) {
        egui::CentralPanel::default()
            .frame(Frame::new().fill(BG))
            .show(ui, |ui| {
                ui.vertical_centered(|ui| {
                    ui.add_space((ui.available_height() * 0.18).max(20.0));
                    card(ui, |ui| {
                        ui.set_width(360.0);
                        ui.vertical_centered(|ui| {
                            ui.label(RichText::new("📋").size(36.0));
                            ui.label(
                                RichText::new("Kanban Tools")
                                    .size(24.0)
                                    .strong()
                                    .color(TEXT),
                            );
                            ui.label(RichText::new("Sign in to your Kanban board").color(MUTED));
                        });
                        ui.add_space(16.0);
                        field_label(ui, "Kanban address");
                        ui.add(
                            TextEdit::singleline(&mut self.base_url)
                                .hint_text("https://kanban.example.com")
                                .desired_width(f32::INFINITY)
                                .margin(Margin::symmetric(10, 8)),
                        );
                        ui.add_space(8.0);
                        field_label(ui, "Username");
                        ui.add(
                            TextEdit::singleline(&mut self.username)
                                .desired_width(f32::INFINITY)
                                .margin(Margin::symmetric(10, 8)),
                        );
                        ui.add_space(8.0);
                        field_label(ui, "Password");
                        let pw = ui.add(
                            TextEdit::singleline(&mut self.password)
                                .password(true)
                                .desired_width(f32::INFINITY)
                                .margin(Margin::symmetric(10, 8)),
                        );
                        let enter =
                            pw.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                        ui.add_space(14.0);
                        let ready = !self.busy
                            && !self.base_url.trim().is_empty()
                            && !self.username.trim().is_empty()
                            && !self.password.is_empty();
                        let label = if self.busy {
                            "Signing in…"
                        } else {
                            "Sign in"
                        };
                        if primary_button(ui, label, ready, f32::INFINITY).clicked()
                            || (enter && ready)
                        {
                            self.start_login(ui.ctx());
                        }
                        if let Some(e) = &self.login_error {
                            ui.add_space(8.0);
                            ui.label(RichText::new(e).color(RED));
                        }
                        ui.add_space(8.0);
                        ui.label(
                            RichText::new(
                                "Only a login token is saved on this PC, never your password.",
                            )
                            .small()
                            .color(MUTED),
                        );
                    });
                });
            });
    }

    fn sidebar(&mut self, ui: &mut Ui) {
        egui::Panel::left("sidebar")
            .resizable(false)
            .exact_size(320.0)
            .frame(Frame::new().fill(PANEL).inner_margin(Margin::same(18)))
            .show(ui, |ui| {
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        ui.set_max_width(ui.available_width());
                        section_title(ui, "Date range");
                        ui.horizontal_wrapped(|ui| {
                            ui.spacing_mut().item_spacing = Vec2::new(6.0, 6.0);
                            for (p, name) in [
                                (Preset::Today, "Today"),
                                (Preset::Yesterday, "Yesterday"),
                                (Preset::ThisWeek, "This week"),
                                (Preset::LastWeek, "Last week"),
                                (Preset::Custom, "Custom"),
                            ] {
                                if chip(ui, name, self.preset == p).clicked() {
                                    self.set_preset(p);
                                }
                            }
                        });

                        ui.add_space(14.0);
                        field_label(ui, "Or pick days (first to last ticked)");
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing = Vec2::new(3.0, 4.0);
                            ui.spacing_mut().button_padding = Vec2::new(4.0, 4.0);
                            for (i, wd) in WEEKDAYS.iter().enumerate() {
                                let label = &wd.to_string()[..2];
                                let on = self.preset == Preset::Days && self.days[i];
                                if day_chip(ui, label, on).clicked() {
                                    if self.preset != Preset::Days {
                                        self.days = [false; 7];
                                    }
                                    let picked: Vec<usize> =
                                        (0..7).filter(|j| self.days[*j]).collect();
                                    // Clicking an end of the span shrinks it, anything else extends it.
                                    if self.days[i]
                                        && (picked.first() == Some(&i) || picked.last() == Some(&i))
                                    {
                                        self.days[i] = false;
                                    } else if self.days[i] {
                                        // inside the span: make it a single day
                                        self.days = [false; 7];
                                        self.days[i] = true;
                                    } else {
                                        self.days[i] = true;
                                    }
                                    self.preset = Preset::Days;
                                    if self.days.iter().any(|d| *d) {
                                        self.apply_days();
                                    } else {
                                        self.set_preset(Preset::Today);
                                    }
                                }
                            }
                        });

                        ui.add_space(14.0);
                        let mut changed = false;
                        egui::Grid::new("dates")
                            .num_columns(2)
                            .spacing([10.0, 8.0])
                            .show(ui, |ui| {
                                ui.label(RichText::new("From").color(MUTED));
                                ui.horizontal(|ui| {
                                    changed |= date_button(ui, "from", &mut self.from_date);
                                    if self.use_times {
                                        time_input(ui, "ft", &mut self.from_time);
                                    }
                                });
                                ui.end_row();
                                ui.label(RichText::new("To").color(MUTED));
                                ui.horizontal(|ui| {
                                    changed |= date_button(ui, "to", &mut self.to_date);
                                    if self.use_times {
                                        time_input(ui, "tt", &mut self.to_time);
                                    }
                                });
                                ui.end_row();
                            });
                        if changed {
                            self.preset = Preset::Custom;
                        }
                        ui.add_space(6.0);
                        toggle_row(ui, &mut self.use_times, "Limit to times of day");

                        if let Ok(r) = self.current_range() {
                            ui.add_space(6.0);
                            ui.label(RichText::new(r.describe()).small().color(MUTED));
                        }

                        ui.add_space(22.0);
                        section_title(ui, "Boards");
                        if self.boards.is_empty() {
                            ui.label(RichText::new("Loading boards…").small().color(MUTED));
                        }
                        let mut changed = false;
                        for (name, on) in &mut self.boards {
                            let before = *on;
                            toggle_row(ui, on, name);
                            changed |= *on != before;
                        }
                        if changed {
                            self.save_boards();
                        }

                        ui.add_space(22.0);
                        section_title(ui, "Discord");
                        let before = self.cfg.nitro;
                        toggle_row(ui, &mut self.cfg.nitro, "I have Discord Nitro");
                        if self.cfg.nitro != before {
                            let _ = self.cfg.save();
                        }
                        ui.label(
                            RichText::new(format!(
                                "Messages can be up to {} characters.",
                                summary::char_limit(self.cfg.nitro)
                            ))
                            .small()
                            .color(MUTED),
                        );

                        ui.add_space(24.0);
                        let label = if self.busy {
                            "Loading tickets…"
                        } else {
                            "Generate standup"
                        };
                        if primary_button(ui, label, !self.busy, f32::INFINITY).clicked() {
                            self.start_report(ui.ctx());
                        }
                        if self.busy {
                            ui.add_space(8.0);
                            ui.vertical_centered(|ui| ui.spinner());
                        }
                        if let Some(e) = &self.error {
                            ui.add_space(8.0);
                            ui.label(RichText::new(e).color(RED));
                        }
                    });
            });
    }

    fn top_bar(&mut self, ui: &mut Ui) {
        egui::Panel::top("top")
            .frame(
                Frame::new()
                    .fill(PANEL)
                    .inner_margin(Margin::symmetric(18, 12))
                    .stroke(Stroke::new(1.0, BORDER)),
            )
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(update::APP_NAME)
                            .size(18.0)
                            .strong()
                            .color(TEXT),
                    );
                    ui.add_space(10.0);
                    let signed_in = matches!(self.screen, Screen::Main);
                    // Tabs: each tool opens in the space below and uses the app's sign-in.
                    // Click an open tab to close it.
                    for (id, label) in [
                        ("standup", "📋  Standup Summary"),
                        ("timesheet", "🗓  Timesheet Tracker"),
                    ]
                    .into_iter()
                    .filter(|_| signed_in)
                    {
                        let open = self.cfg.tab == id;
                        if tab_button(ui, label, open).clicked() {
                            self.cfg.tab = if open { String::new() } else { id.to_string() };
                            let _ = self.cfg.save();
                            if self.cfg.tab == "timesheet" && self.ts.is_none() && !self.ts_busy {
                                let ctx = ui.ctx().clone();
                                self.start_timesheet(&ctx);
                            }
                        }
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if signed_in {
                            if ui
                                .add(
                                    egui::Button::new(RichText::new("Sign out").color(MUTED))
                                        .frame(false),
                                )
                                .clicked()
                            {
                                self.sign_out();
                            }
                            ui.label(
                                RichText::new(format!("Signed in as {}", self.user)).color(MUTED),
                            );
                            ui.add_space(10.0);
                        }
                        let ver = if self.update_checking {
                            "Checking…".to_string()
                        } else {
                            format!("v{}", update::CURRENT)
                        };
                        if ui
                            .add(
                                egui::Button::new(RichText::new(ver).small().color(MUTED))
                                    .frame(false),
                            )
                            .on_hover_text("Check for updates")
                            .clicked()
                        {
                            let ctx = ui.ctx().clone();
                            self.check_updates(&ctx, true);
                        }
                        if let Some(a) = &self.update {
                            let label = format!("⬆ Update to v{}", a.version);
                            if ui
                                .add(
                                    egui::Button::new(RichText::new(label).color(Color32::WHITE))
                                        .fill(GREEN),
                                )
                                .on_hover_text("See what's new and update")
                                .clicked()
                            {
                                self.show_update = true;
                            }
                        }
                        if let Some((n, t)) = &self.update_note {
                            let now = ui.input(|i| i.time);
                            if now - t < 6.0 {
                                ui.label(RichText::new(n).small().color(MUTED));
                                ui.ctx()
                                    .request_repaint_after(std::time::Duration::from_millis(500));
                            } else {
                                self.update_note = None;
                            }
                        }
                    });
                });
            });
    }

    /// Sign the whole app out, and forget what every tab loaded with that sign-in.
    fn sign_out(&mut self) {
        let _ = config::clear_token();
        self.kb = None;
        self.user.clear();
        self.report = None;
        self.rewritten = None;
        self.ai_undo = None;
        self.boards.clear();
        self.ts = None;
        self.ts_boards.clear();
        self.ts_error = None;
        self.error = None;
        self.screen = Screen::Login;
    }

    /// The app once signed in: the open tab fills the space below the top bar.
    fn main_screen(&mut self, ui: &mut Ui) {
        match self.cfg.tab.as_str() {
            "standup" => {}
            "timesheet" => return self.timesheet_screen(ui),
            _ => {
                egui::CentralPanel::default()
                    .frame(Frame::new().fill(BG))
                    .show(ui, |ui| {
                        ui.centered_and_justified(|ui| {
                            ui.label(RichText::new("Click a tab above to open it.").color(MUTED));
                        });
                    });
                return;
            }
        }
        self.sidebar(ui);

        let message: Option<String> = match (&self.rewritten, &self.report) {
            (Some(r), _) => Some(r.clone()),
            (None, Some(rep)) => Some(rep.render()),
            _ => None,
        };
        let ctx = ui.ctx().clone();

        egui::Panel::right("preview")
            .resizable(true)
            .default_size(420.0)
            .size_range(340.0..=680.0)
            .frame(Frame::new().fill(BG).inner_margin(Margin::same(18)))
            .show(ui, |ui| {
                egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                ui.set_max_width(ui.available_width());
                let now = ui.input(|i| i.time);
                ui.horizontal(|ui| {
                    section_title(ui, if self.rewritten.is_some() || self.ai_undo.is_some() { "Discord preview · AI rewrite" } else { "Discord preview" });
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let recently = self.copied_at.map(|t| now - t < 2.0).unwrap_or(false);
                        let label = if recently { "✔ Copied" } else { "Copy" };
                        if primary_button(ui, label, message.is_some(), 0.0).clicked() {
                            if let Some(m) = &message {
                                ctx.copy_text(m.clone());
                                self.copied_at = Some(now);
                            }
                        }
                        if recently {
                            ctx.request_repaint_after(std::time::Duration::from_millis(500));
                        }
                    });
                });
                ui.add_space(8.0);
                // ---- AI card ----
                Frame::new()
                    .fill(CARD)
                    .stroke(Stroke::new(1.0, BORDER))
                    .corner_radius(CornerRadius::same(10))
                    .inner_margin(Margin::same(14))
                    .show(ui, |ui| {
                        ui.set_min_width(ui.available_width());
                        section_title(ui, "Make it readable with AI");
                        match &self.ai_backends {
                            None => {
                                ui.horizontal(|ui| {
                                    ui.spinner();
                                    ui.label(RichText::new("Looking for Claude, ChatGPT and Ollama on this PC…").small().color(MUTED));
                                });
                            }
                            Some(list) if list.is_empty() => {
                                ui.label(
                                    RichText::new(
                                        "Couldn't find Claude Code, Codex or Ollama on this PC. Use the browser buttons below, \
                                         or press ⟳ after installing one.",
                                    )
                                    .small()
                                    .color(MUTED),
                                );
                                let searched = self.ai_searched.clone();
                                egui::CollapsingHeader::new(RichText::new("Where I looked").small().color(MUTED))
                                    .id_salt("searched")
                                    .show(ui, |ui| {
                                        for d in &searched {
                                            ui.label(RichText::new(d).small().monospace().color(MUTED));
                                        }
                                    });
                            }
                            Some(list) => {
                                let list = list.clone();
                                let mut choice = self.ai_choice.min(list.len() - 1);
                                egui::ComboBox::from_id_salt("ai_backend")
                                    .width(ui.available_width())
                                    .selected_text(list[choice].label())
                                    .show_ui(ui, |ui| {
                                        for (i, b) in list.iter().enumerate() {
                                            ui.selectable_value(&mut choice, i, b.label());
                                        }
                                    });
                                if choice != self.ai_choice {
                                    self.ai_choice = choice;
                                    self.cfg.ai_backend = list[choice].id();
                                    let _ = self.cfg.save();
                                }
                                ui.add_space(4.0);
                                let can = self.report.is_some() && !self.ai_busy;
                                let label = if self.ai_busy { "Rewriting…" } else { "✨ Rewrite with AI" };
                                if primary_button(ui, label, can, f32::INFINITY)
                                    .on_hover_text("Rewrites each bullet using the ticket's title, description and comments. Uses your own subscription or local model, so there's no extra charge.")
                                    .clicked()
                                {
                                    self.start_rewrite(&ctx);
                                }
                                if matches!(list[choice], ai::Backend::Codex(_)) {
                                    let before = self.cfg.ai_fast;
                                    toggle_row(ui, &mut self.cfg.ai_fast, "Faster ChatGPT (uses more of your plan)");
                                    if self.cfg.ai_fast != before {
                                        let _ = self.cfg.save();
                                    }
                                }
                            }
                        }
                        ui.add_space(8.0);
                        ui.label(RichText::new("Or use the website:").small().color(MUTED));
                        ui.horizontal_wrapped(|ui| {
                            let has = self.report.is_some();
                            if secondary_button(ui, "Open in ChatGPT", has).clicked() {
                                let p = self.cfg.chatgpt_project_url.clone();
                                self.open_web_chat(&ctx, "https://chatgpt.com/", "ChatGPT", &p);
                            }
                            if secondary_button(ui, "Open in Claude", has).clicked() {
                                let p = self.cfg.claude_project_url.clone();
                                self.open_web_chat(&ctx, "https://claude.ai/new", "Claude", &p);
                            }
                            let prompt_recent = self.prompt_copied_at.map(|t| now - t < 2.0).unwrap_or(false);
                            if secondary_button(ui, if prompt_recent { "✔ Copied" } else { "Copy prompt" }, has).clicked() {
                                if let Some(r) = &self.report {
                                    ctx.copy_text(r.ai_prompt(summary::char_limit(self.cfg.nitro)));
                                    self.prompt_copied_at = Some(now);
                                }
                            }
                            if prompt_recent {
                                ctx.request_repaint_after(std::time::Duration::from_millis(500));
                            }
                            if ui.add(egui::Button::new(RichText::new("⟳").color(MUTED)).frame(false))
                                .on_hover_text("Look for AI apps again")
                                .clicked()
                            {
                                self.detect_ai(&ctx);
                            }
                        });
                        egui::CollapsingHeader::new(RichText::new("Keep these chats in one project").small().color(MUTED))
                            .id_salt("projects")
                            .show(ui, |ui| {
                                ui.label(
                                    RichText::new(
                                        "Paste the link of a ChatGPT or Claude project and the buttons will open it, so the chats don't clutter your list. \
                                         (The app's own AI rewrites aren't saved to any chat history.)",
                                    )
                                    .small()
                                    .color(MUTED),
                                );
                                let mut changed = false;
                                field_label(ui, "ChatGPT project link");
                                changed |= ui
                                    .add(TextEdit::singleline(&mut self.cfg.chatgpt_project_url)
                                        .hint_text("https://chatgpt.com/g/g-p-…/project")
                                        .desired_width(f32::INFINITY))
                                    .changed();
                                field_label(ui, "Claude project link");
                                changed |= ui
                                    .add(TextEdit::singleline(&mut self.cfg.claude_project_url)
                                        .hint_text("https://claude.ai/project/…")
                                        .desired_width(f32::INFINITY))
                                    .changed();
                                if changed {
                                    let _ = self.cfg.save();
                                }
                            });
                        if let Some(n) = &self.ai_note {
                            ui.add_space(4.0);
                            ui.label(RichText::new(n).small().color(AMBER));
                            ui.horizontal(|ui| {
                                if secondary_button(ui, "Paste the AI's answer here", self.report.is_some())
                                    .on_hover_text("After copying the reply from ChatGPT/Claude, click this to use it as your message")
                                    .clicked()
                                {
                                    if let Ok(t) = arboard::Clipboard::new().and_then(|mut c| c.get_text()) {
                                        let t = ai::extract_message(&t);
                                        if !t.is_empty() && !t.starts_with("Rewrite my daily standup") {
                                            self.rewritten = Some(t);
                                            self.ai_note = None;
                                        }
                                    }
                                }
                            });
                        }
                        if let Some(e) = &self.ai_error {
                            ui.add_space(4.0);
                            ui.label(RichText::new(e).small().color(RED));
                        }
                    });

                ui.add_space(12.0);
                let preview = Frame::new()
                    .fill(DISCORD_BG)
                    .corner_radius(CornerRadius::same(10))
                    .inner_margin(Margin::same(14))
                    .show(ui, |ui| {
                        ui.set_min_width(ui.available_width());
                        if self.ai_busy {
                            ui.horizontal(|ui| {
                                ui.spinner();
                                let secs = self.ai_started.map(|t| t.elapsed().as_secs()).unwrap_or(0);
                                ui.label(RichText::new(format!("The AI is rewriting your standup… {secs}s")).color(MUTED));
                                ui.ctx().request_repaint_after(std::time::Duration::from_millis(500));
                            });
                            ui.add_space(6.0);
                        }
                        match &message {
                            Some(m) => discord_preview(ui, m),
                            None => {
                                ui.label(RichText::new("Generate a standup to see it here.").color(MUTED));
                            }
                        }
                    });
                if let Some(m) = &message {
                    let r = preview.response.rect;
                    let at = egui::pos2(r.right() - 38.0, r.top() + 10.0);
                    let r = egui::Rect::from_min_size(at, Vec2::splat(28.0));
                    copy_button(ui, r, "Copy standup", "Copy the standup message", || m.clone());
                }
                ui.add_space(8.0);
                if let Some(m) = &message {
                    let n = m.chars().count();
                    let limit = summary::char_limit(self.cfg.nitro);
                    let (txt, col) = if n > limit {
                        (format!("{n} / {limit} characters: too long for one message, split into parts below"), AMBER)
                    } else {
                        (format!("{n} / {limit} characters"), MUTED)
                    };
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(txt).small().color(col));
                        if let (true, Some(t)) = (self.ai_undo.is_some(), self.ai_took) {
                            ui.label(RichText::new(format!("· AI took {t:.0}s")).small().color(MUTED));
                        }
                        if self.rewritten.is_some() || self.ai_undo.is_some() {
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if ui.add(egui::Button::new(RichText::new("↺ Back to ticket titles").small().color(MUTED)).frame(false)).clicked() {
                                    self.rewritten = None;
                                    if let (Some(undo), Some(rep)) = (self.ai_undo.take(), &mut self.report) {
                                        rep.undo_sentences(&undo);
                                    }
                                }
                            });
                        }
                    });
                }

                if let Some(m) = &message {
                    let limit = summary::char_limit(self.cfg.nitro);
                    let parts = summary::split_message(m, limit);
                    if parts.len() > 1 {
                        ui.add_space(8.0);
                        Frame::new()
                            .fill(CARD)
                            .stroke(Stroke::new(1.0, AMBER.gamma_multiply(0.6)))
                            .corner_radius(CornerRadius::same(10))
                            .inner_margin(Margin::same(14))
                            .show(ui, |ui| {
                                ui.set_min_width(ui.available_width());
                                section_title(ui, &format!("Too long for one message: send it in {} parts", parts.len()));
                                ui.label(
                                    RichText::new("Paste each part as its own Discord message, in order.")
                                        .small()
                                        .color(MUTED),
                                );
                                ui.add_space(4.0);
                                for (i, p) in parts.iter().enumerate() {
                                    ui.horizontal(|ui| {
                                        let recent = self.part_copied.map(|(j, t)| j == i && now - t < 2.0).unwrap_or(false);
                                        let label = if recent { format!("✔ Part {} copied", i + 1) } else { format!("Copy part {}", i + 1) };
                                        if primary_button(ui, &label, true, 0.0).clicked() {
                                            ctx.copy_text(p.clone());
                                            self.part_copied = Some((i, now));
                                        }
                                        if recent {
                                            ctx.request_repaint_after(std::time::Duration::from_millis(500));
                                        }
                                        let first = p.lines().nth(1).or(p.lines().next()).unwrap_or("").trim().trim_start_matches("- ");
                                        let first: String = first.chars().take(40).collect();
                                        ui.label(RichText::new(format!("{} chars · {first}…", p.chars().count())).small().color(MUTED));
                                    });
                                }
                            });
                    }
                    ui.add_space(8.0);
                    egui::CollapsingHeader::new(RichText::new(if self.rewritten.is_some() { "Edit text" } else { "Raw text" }).color(MUTED))
                        .default_open(false)
                        .show(ui, |ui| {
                            let mut t = m.clone();
                            let r = ui.add(
                                TextEdit::multiline(&mut t)
                                    .font(TextStyle::Monospace)
                                    .desired_width(f32::INFINITY),
                            );
                            if r.changed() {
                                self.rewritten = Some(t);
                            }
                        });
                }
                });
            });

        egui::CentralPanel::default()
            .frame(Frame::new().fill(BG).inner_margin(Margin::same(18)))
            .show(ui, |ui| {
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        ui.set_max_width(ui.available_width());
                        let Some(report) = &mut self.report else {
                            ui.add_space(60.0);
                            ui.vertical_centered(|ui| {
                                if self.busy {
                                    ui.spinner();
                                    ui.label(RichText::new("Reading your tickets…").color(MUTED));
                                } else {
                                    ui.label(
                                        RichText::new("Pick a date range and press Generate.")
                                            .color(MUTED),
                                    );
                                }
                            });
                            return;
                        };
                        ticket_section(
                            ui,
                            "✅  What I accomplished",
                            GREEN,
                            &mut report.accomplished,
                            "Nothing moved to In Review or Done in this range.",
                        );
                        ui.add_space(18.0);
                        ticket_section(
                            ui,
                            "🔨  What I am working on",
                            ACCENT,
                            &mut report.working,
                            "No in-progress tickets were updated in this range.",
                        );
                        ui.add_space(18.0);
                        ticket_section(ui, "⛔  Blockers", RED, &mut report.blockers, "None");
                        ui.add_space(18.0);
                        let n = report.log.len();
                        egui::CollapsingHeader::new(
                            RichText::new(format!("Why these tickets ({n})")).color(MUTED),
                        )
                        .open(Some(self.show_log))
                        .show(ui, |ui| {
                            for l in &report.log {
                                ui.label(RichText::new(l).small().color(MUTED));
                            }
                        })
                        .header_response
                        .clicked()
                        .then(|| self.show_log = !self.show_log);
                    });
            });
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.handle_messages(&ctx);
        self.top_bar(ui);
        match self.screen {
            Screen::Connecting => {
                egui::CentralPanel::default()
                    .frame(Frame::new().fill(BG))
                    .show(ui, |ui| {
                        ui.centered_and_justified(|ui| ui.spinner());
                    });
            }
            Screen::Login => self.login_screen(ui),
            Screen::Main => self.main_screen(ui),
        }
        if self.cfg.check_for_updates
            && self.update.is_none()
            && self.last_update_check.elapsed() > UPDATE_EVERY
        {
            self.check_updates(&ctx, false);
        }
        ctx.request_repaint_after(std::time::Duration::from_secs(60 * 30));
        self.update_dialogs(&ctx);
    }
}

impl App {
    fn update_dialogs(&mut self, ctx: &egui::Context) {
        if self.show_update {
            let Some(a) = self.update.clone() else {
                self.show_update = false;
                return;
            };
            let busy = self.update_busy;
            let mut close = false;
            let mut go = false;
            let resp = egui::Modal::new(egui::Id::unique("update")).show(ctx, |ui| {
                ui.set_width(520.0);
                ui.label(
                    RichText::new(format!("Update to v{}", a.version))
                        .size(18.0)
                        .strong()
                        .color(TEXT),
                );
                ui.label(
                    RichText::new(format!(
                        "You have v{}. Here's what changes:",
                        update::CURRENT
                    ))
                    .color(MUTED),
                );
                ui.add_space(8.0);
                egui::ScrollArea::vertical()
                    .max_height(360.0)
                    .show(ui, |ui| markdown(ui, &a.notes));
                ui.add_space(10.0);
                if let Some(e) = &self.update_error {
                    ui.label(RichText::new(e).small().color(RED));
                    ui.add_space(6.0);
                }
                ui.horizontal(|ui| {
                    let label = if busy {
                        "Updating…"
                    } else {
                        "Update and restart"
                    };
                    if primary_button(ui, label, !busy, 180.0).clicked() {
                        go = true;
                    }
                    if busy {
                        ui.spinner();
                    } else if secondary_button(ui, "Later", true).clicked() {
                        close = true;
                    }
                });
            });
            if go {
                self.install_update(ctx);
            }
            if close || (resp.should_close() && !busy) {
                self.show_update = false;
                self.update_error = None;
            }
        }
        if let Some(notes) = self.whats_new.clone() {
            let mut close = false;
            let resp = egui::Modal::new(egui::Id::unique("whats_new")).show(ctx, |ui| {
                ui.set_width(520.0);
                ui.label(
                    RichText::new(format!("What's new in v{}", update::CURRENT))
                        .size(18.0)
                        .strong()
                        .color(TEXT),
                );
                ui.add_space(8.0);
                egui::ScrollArea::vertical()
                    .max_height(400.0)
                    .show(ui, |ui| markdown(ui, &notes));
                ui.add_space(10.0);
                if primary_button(ui, "Got it", true, 120.0).clicked() {
                    close = true;
                }
            });
            if close || resp.should_close() {
                self.whats_new = None;
            }
        }
    }
}

/// Just enough Markdown for CHANGELOG.md: headings, bullets and **bold**.
fn markdown(ui: &mut Ui, md: &str) {
    for line in md.lines() {
        let t = line.trim_end();
        if t.trim().is_empty() {
            ui.add_space(4.0);
        } else if let Some(h) = t.strip_prefix("## ") {
            ui.add_space(4.0);
            ui.label(
                RichText::new(format!("Version {}", h.trim()))
                    .strong()
                    .size(15.0)
                    .color(TEXT),
            );
        } else if let Some(h) = t.strip_prefix("### ") {
            ui.label(RichText::new(h.trim()).strong().color(ACCENT));
        } else {
            let indent = t.len() - t.trim_start().len();
            let body = t.trim_start();
            let (bullet, body) = match body.strip_prefix("- ").or_else(|| body.strip_prefix("* ")) {
                Some(b) => (true, b),
                None => (false, body),
            };
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = 0.0;
                ui.add_space(indent as f32 * 6.0);
                if bullet {
                    ui.label(RichText::new("•  ").color(MUTED));
                }
                for (i, part) in body.split("**").enumerate() {
                    if part.is_empty() {
                        continue;
                    }
                    let rt = RichText::new(part).color(TEXT);
                    ui.label(if i % 2 == 1 { rt.strong() } else { rt });
                }
            });
        }
    }
}

// ---------- widgets ----------

fn apply_theme(ctx: &egui::Context) {
    let mut visuals = egui::Visuals::dark();
    visuals.panel_fill = PANEL;
    visuals.window_fill = PANEL;
    visuals.extreme_bg_color = Color32::from_rgb(0x12, 0x14, 0x18);
    visuals.faint_bg_color = CARD;
    visuals.override_text_color = Some(TEXT);
    visuals.selection.bg_fill = ACCENT;
    visuals.selection.stroke = Stroke::new(1.0, Color32::WHITE);
    visuals.hyperlink_color = ACCENT;
    let r = CornerRadius::same(8);
    for w in [
        &mut visuals.widgets.noninteractive,
        &mut visuals.widgets.inactive,
        &mut visuals.widgets.hovered,
        &mut visuals.widgets.active,
        &mut visuals.widgets.open,
    ] {
        w.corner_radius = r;
    }
    visuals.widgets.inactive.weak_bg_fill = CARD;
    visuals.widgets.inactive.bg_fill = CARD;
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0, BORDER);
    visuals.widgets.hovered.weak_bg_fill = CARD_HOVER;
    visuals.widgets.hovered.bg_fill = CARD_HOVER;
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0, ACCENT);
    visuals.widgets.active.weak_bg_fill = ACCENT;
    visuals.widgets.active.bg_fill = ACCENT;
    visuals.window_corner_radius = CornerRadius::same(12);
    ctx.set_visuals(visuals);

    ctx.global_style_mut(|style| {
        style.spacing.item_spacing = Vec2::new(8.0, 8.0);
        style.spacing.button_padding = Vec2::new(12.0, 6.0);
        style.spacing.interact_size.y = 30.0;
        style
            .text_styles
            .insert(TextStyle::Body, FontId::proportional(15.0));
        style
            .text_styles
            .insert(TextStyle::Button, FontId::proportional(15.0));
        style
            .text_styles
            .insert(TextStyle::Small, FontId::proportional(12.5));
        style
            .text_styles
            .insert(TextStyle::Monospace, FontId::monospace(13.5));
        style
            .text_styles
            .insert(TextStyle::Heading, FontId::proportional(20.0));
    });
}

fn card<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    Frame::new()
        .fill(CARD)
        .stroke(Stroke::new(1.0, BORDER))
        .corner_radius(CornerRadius::same(12))
        .inner_margin(Margin::same(20))
        .show(ui, add)
        .inner
}

fn section_title(ui: &mut Ui, text: &str) {
    ui.label(
        RichText::new(text.to_uppercase())
            .small()
            .strong()
            .color(MUTED),
    );
    ui.add_space(4.0);
}

fn field_label(ui: &mut Ui, text: &str) {
    ui.label(RichText::new(text).small().color(MUTED));
}

/// A tab in the top bar: filled with an accent underline when open.
fn tab_button(ui: &mut Ui, text: &str, selected: bool) -> egui::Response {
    let rt = RichText::new(text)
        .size(16.0)
        .strong()
        .color(if selected { TEXT } else { MUTED });
    let resp = ui
        .add(
            egui::Button::new(rt)
                .fill(if selected { CARD } else { Color32::TRANSPARENT })
                .stroke(Stroke::new(
                    1.0,
                    if selected {
                        BORDER
                    } else {
                        Color32::TRANSPARENT
                    },
                ))
                .corner_radius(CornerRadius::same(8))
                .min_size(Vec2::new(0.0, 34.0)),
        )
        .on_hover_text(if selected { "Close" } else { "Open" });
    if selected {
        let r = resp.rect;
        ui.painter().line_segment(
            [
                egui::pos2(r.left() + 10.0, r.bottom() - 1.0),
                egui::pos2(r.right() - 10.0, r.bottom() - 1.0),
            ],
            Stroke::new(2.5, ACCENT),
        );
    }
    resp
}

fn primary_button(ui: &mut Ui, text: &str, enabled: bool, width: f32) -> egui::Response {
    let btn = egui::Button::new(RichText::new(text).strong().color(Color32::WHITE))
        .fill(if enabled { ACCENT } else { CARD_HOVER })
        .corner_radius(CornerRadius::same(8))
        .min_size(Vec2::new(
            if width.is_finite() {
                width
            } else {
                ui.available_width()
            },
            36.0,
        ));
    ui.add_enabled(enabled, btn)
}

fn secondary_button(ui: &mut Ui, text: &str, enabled: bool) -> egui::Response {
    ui.add_enabled(
        enabled,
        egui::Button::new(RichText::new(text).color(TEXT))
            .fill(PANEL)
            .stroke(Stroke::new(1.0, BORDER))
            .corner_radius(CornerRadius::same(8)),
    )
}

fn chip(ui: &mut Ui, text: &str, selected: bool) -> egui::Response {
    let (fill, stroke, color) = if selected {
        (ACCENT, ACCENT, Color32::WHITE)
    } else {
        (CARD, BORDER, TEXT)
    };
    ui.add(
        egui::Button::new(RichText::new(text).color(color))
            .fill(fill)
            .stroke(Stroke::new(1.0, stroke))
            .corner_radius(CornerRadius::same(16)),
    )
}

fn day_chip(ui: &mut Ui, text: &str, selected: bool) -> egui::Response {
    let (fill, color) = if selected {
        (ACCENT, Color32::WHITE)
    } else {
        (CARD, TEXT)
    };
    ui.add(
        egui::Button::new(RichText::new(text).color(color))
            .fill(fill)
            .stroke(Stroke::new(1.0, if selected { ACCENT } else { BORDER }))
            .corner_radius(CornerRadius::same(8))
            .min_size(Vec2::new(36.0, 32.0))
            .small(),
    )
}

fn toggle_row(ui: &mut Ui, on: &mut bool, label: &str) {
    ui.horizontal(|ui| {
        toggle(ui, on);
        if ui
            .add(egui::Label::new(label).sense(egui::Sense::click()))
            .clicked()
        {
            *on = !*on;
        }
    });
}

/// iOS-style switch.
fn toggle(ui: &mut Ui, on: &mut bool) -> egui::Response {
    let size = Vec2::new(36.0, 20.0);
    let (rect, mut resp) = ui.allocate_exact_size(size, egui::Sense::click());
    if resp.clicked() {
        *on = !*on;
        resp.mark_changed();
    }
    let t = ui.ctx().animate_bool(resp.id, *on);
    let bg = if *on { ACCENT } else { BORDER };
    let painter = ui.painter();
    painter.rect_filled(rect, CornerRadius::same(10), bg);
    let x = egui::lerp(rect.left() + 10.0..=rect.right() - 10.0, t);
    painter.circle_filled(egui::pos2(x, rect.center().y), 7.0, Color32::WHITE);
    resp
}

/// Shows a date; click it for a calendar. Picking a day sets the date and closes the calendar.
fn date_button(ui: &mut Ui, id: &str, date: &mut NaiveDate) -> bool {
    let id = ui.make_persistent_id(id);
    let button = ui.button(format!("{} 📆", date.format("%Y-%m-%d")));
    if button.clicked() {
        // Always open on the chosen date's month.
        ui.data_mut(|d| d.insert_temp(id, *date));
    }
    let mut picked = None;
    egui::Popup::from_toggle_button_response(&button)
        .id(id.with("calendar"))
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .show(|ui| {
            let mut month = ui.data(|d| d.get_temp(id)).unwrap_or(*date);
            picked = month_calendar(ui, &mut month, *date);
            ui.data_mut(|d| d.insert_temp(id, month));
            if picked.is_some() {
                ui.close();
            }
        });
    let changed = picked.is_some_and(|d| d != *date);
    if let Some(d) = picked {
        *date = d;
    }
    changed
}

/// One month of days with arrows to change month or year. Returns the day that was clicked.
fn month_calendar(ui: &mut Ui, month: &mut NaiveDate, selected: NaiveDate) -> Option<NaiveDate> {
    const DAY: Vec2 = Vec2::new(36.0, 28.0);
    const GAP: f32 = 3.0;
    let width = DAY.x * 7.0 + GAP * 6.0;
    let today = Local::now().date_naive();
    ui.spacing_mut().item_spacing = Vec2::splat(GAP);
    ui.spacing_mut().button_padding = Vec2::ZERO;

    let mut step = 0;
    ui.horizontal(|ui| {
        let arrow = |ui: &mut Ui, text: &str, tip: &str| {
            ui.add_sized(DAY, egui::Button::new(text))
                .on_hover_text(tip)
                .clicked()
        };
        if arrow(ui, "<<", "Previous year") {
            step = -12;
        }
        if arrow(ui, "<", "Previous month") {
            step = -1;
        }
        let name = RichText::new(month.format("%B %Y").to_string()).strong();
        ui.add_sized(
            Vec2::new(width - 4.0 * (DAY.x + GAP), DAY.y),
            egui::Label::new(name.color(TEXT)).selectable(false),
        );
        if arrow(ui, ">", "Next month") {
            step = 1;
        }
        if arrow(ui, ">>", "Next year") {
            step = 12;
        }
    });
    ui.horizontal(|ui| {
        for name in ["Mo", "Tu", "We", "Th", "Fr", "Sa", "Su"] {
            let text = RichText::new(name).small().color(MUTED);
            ui.add_sized(
                Vec2::new(DAY.x, 18.0),
                egui::Label::new(text).selectable(false),
            );
        }
    });

    let mut picked = None;
    // Always six weeks, so the calendar keeps its size from month to month.
    let first = month
        .with_day(1)
        .unwrap_or(*month)
        .week(Weekday::Mon)
        .first_day();
    for week in 0..6 {
        ui.horizontal(|ui| {
            for day in 0..7 {
                let d = first + Duration::days(week * 7 + day);
                let color = if d == selected {
                    Color32::WHITE
                } else if d.month() != month.month() {
                    MUTED.gamma_multiply(0.6)
                } else if day >= 5 {
                    MUTED
                } else {
                    TEXT
                };
                let mut button = egui::Button::new(RichText::new(d.day().to_string()).color(color))
                    .corner_radius(CornerRadius::same(6));
                if d == selected {
                    button = button.fill(ACCENT);
                }
                if d == today {
                    button = button.stroke(Stroke::new(1.5, ACCENT));
                }
                if ui.add_sized(DAY, button).clicked() {
                    picked = Some(d);
                }
            }
        });
    }

    let months = chrono::Months::new(i32::abs(step) as u32);
    let moved = if step < 0 {
        month.checked_sub_months(months)
    } else {
        month.checked_add_months(months)
    };
    *month = moved.unwrap_or(*month);
    picked
}

fn time_input(ui: &mut Ui, id: &str, t: &mut (u32, u32)) {
    ui.push_id(id, |ui| {
        ui.spacing_mut().item_spacing.x = 2.0;
        ui.add(
            egui::DragValue::new(&mut t.0)
                .range(0..=23)
                .custom_formatter(|v, _| format!("{:02}", v as u32)),
        );
        ui.label(":");
        ui.add(
            egui::DragValue::new(&mut t.1)
                .range(0..=59)
                .speed(0.5)
                .custom_formatter(|v, _| format!("{:02}", v as u32)),
        );
    });
}

/// Colour for a board, so blocks from the same board match.
fn board_color(name: &str) -> Color32 {
    const COLORS: [Color32; 6] = [
        Color32::from_rgb(0x58, 0x65, 0xf2),
        Color32::from_rgb(0x3b, 0xa5, 0x5d),
        Color32::from_rgb(0xe6, 0x7e, 0x22),
        Color32::from_rgb(0xeb, 0x45, 0x9e),
        Color32::from_rgb(0x1a, 0xbc, 0x9c),
        Color32::from_rgb(0x9b, 0x59, 0xb6),
    ];
    let h = name
        .bytes()
        .fold(0u32, |h, b| h.wrapping_mul(31).wrapping_add(b as u32));
    COLORS[h as usize % COLORS.len()]
}

/// Daily calendar: one column per day with a card per ticket, on the day it was sent to review
/// (or finished), listing every change made to it. Day names stay at the top
/// while scrolling; columns are at least `MIN_COLUMN` wide and scroll sideways after that.
fn calendar(ui: &mut Ui, t: &Timesheet) {
    const HEAD_H: f32 = 48.0;
    const MIN_COLUMN: f32 = 190.0;
    const GAP: f32 = 6.0;
    if t.entries.is_empty() {
        ui.label(
            RichText::new("None of your tickets on these boards have a day in this range.")
                .color(MUTED),
        );
        return;
    }
    let col_w = ((ui.available_width() - 14.0) / t.days.len() as f32).max(MIN_COLUMN);
    let text = |s: String, size: f32, color: Color32, rows: usize| {
        let mut job =
            egui::text::LayoutJob::simple(s, FontId::proportional(size), color, col_w - 28.0);
        job.wrap.max_rows = rows;
        ui.painter().layout_job(job)
    };
    type Text = Arc<egui::Galley>;
    let height = |c: &(&timesheet::Entry, Text, Text)| c.1.size().y + c.2.size().y + 18.0;
    // Each day's cards: entry, title, and its changes one per line ("21 Dec 09:05  Moved to Done").
    let days: Vec<Vec<(&timesheet::Entry, Text, Text)>> = t
        .days
        .iter()
        .map(|day| {
            t.on(*day)
                .map(|e| {
                    (
                        e,
                        text(e.title.trim().to_string(), 14.0, TEXT, 2),
                        changes_text(ui, e, col_w - 28.0),
                    )
                })
                .collect()
        })
        .collect();
    let tallest = days
        .iter()
        .map(|c| c.iter().map(|c| height(c) + GAP).sum::<f32>())
        .fold(0.0, f32::max);
    let size = Vec2::new(col_w * t.days.len() as f32, HEAD_H + GAP + tallest);

    egui::ScrollArea::both()
        .auto_shrink([false, false])
        .show(ui, |ui| {
            let (area, _) = ui.allocate_exact_size(size, egui::Sense::hover());
            let view = ui.clip_rect();
            let p = ui.painter().clone();
            let x = |i: usize| area.left() + col_w * i as f32;
            let line = Stroke::new(1.0, BORDER.gamma_multiply(0.7));
            let today = Local::now().date_naive();
            // Where cards can be seen: not under the day names.
            let open = egui::Rect::from_min_max(view.min + Vec2::new(0.0, HEAD_H), view.max);

            for i in 1..t.days.len() {
                p.vline(x(i), area.y_range().union(view.y_range()), line);
            }
            for (i, cell) in days.iter().enumerate() {
                let mut top = area.top() + HEAD_H + GAP;
                for card in cell {
                    let r = egui::Rect::from_min_size(
                        egui::pos2(x(i) + 5.0, top),
                        Vec2::new(col_w - 10.0, height(card)),
                    );
                    top += r.height() + GAP;
                    if r.intersects(open) {
                        timesheet_card(ui, &p, r, r.intersect(open), card.0, &card.1, &card.2);
                    }
                }
            }

            // Day names, on top of whatever has scrolled under them.
            let head = egui::Rect::from_min_size(view.min, Vec2::new(view.width(), HEAD_H));
            p.rect_filled(head, CornerRadius::ZERO, BG);
            let names = p.with_clip_rect(head);
            for (i, (day, cell)) in t.days.iter().zip(&days).enumerate() {
                let count = match cell.len() {
                    0 => "No tickets".to_string(),
                    1 => "1 ticket".to_string(),
                    k => format!("{k} tickets"),
                };
                let date = day.format("%a %d %b").to_string();
                let color = if *day == today { ACCENT } else { TEXT };
                for (dy, s, size, color) in [(6.0, date, 14.0, color), (25.0, count, 11.5, MUTED)] {
                    names.text(
                        egui::pos2(x(i) + 10.0, head.top() + dy),
                        egui::Align2::LEFT_TOP,
                        s,
                        FontId::proportional(size),
                        color,
                    );
                }
                if !cell.is_empty() {
                    let at = egui::pos2(x(i) + col_w - 38.0, head.top() + 10.0);
                    let r = egui::Rect::from_min_size(at, Vec2::splat(28.0));
                    let name = format!("Copy tickets for {}", day.format("%a %d %b"));
                    let hint = "Copy the titles and links of this day's tickets";
                    copy_button(ui, r, &name, hint, || t.links(*day));
                }
            }
            p.hline(view.x_range(), head.bottom(), line);
        });
}

/// A ticket's changes, one per line ("21 Dec 09:05  Moved to Done"), with each move to another
/// column highlighted in that column's colour.
fn changes_text(ui: &Ui, e: &timesheet::Entry, width: f32) -> Arc<egui::Galley> {
    let font = FontId::proportional(12.0);
    let plain = egui::TextFormat::simple(font.clone(), MUTED);
    let mut job = egui::text::LayoutJob::default();
    job.wrap.max_width = width;
    for (i, ev) in e.events.iter().enumerate() {
        let nl = if i == 0 { "" } else { "\n" };
        job.append(
            &format!("{nl}{}  ", ev.at.format("%d %b %H:%M")),
            0.0,
            plain.clone(),
        );
        let format = match ev.what.strip_prefix("Moved to ") {
            Some(list) => {
                let color = match summary::stage_of(list) {
                    Stage::Review => AMBER,
                    Stage::Done => GREEN,
                    Stage::Blocked => RED,
                    _ => ACCENT,
                };
                egui::TextFormat {
                    background: color.gamma_multiply(0.22),
                    ..egui::TextFormat::simple(font.clone(), color)
                }
            }
            None => plain.clone(),
        };
        job.append(&ev.what, 0.0, format);
    }
    ui.painter().layout_job(job)
}

/// A 📋 button at `r` that copies `text()`. Shows a tick for a moment afterwards.
fn copy_button(ui: &mut Ui, r: egui::Rect, name: &str, hint: &str, text: impl FnOnce() -> String) {
    let id = ui.scope_id().with(("copy", name));
    let now = ui.input(|i| i.time);
    let copied = ui
        .data(|d| d.get_temp::<f64>(id))
        .is_some_and(|at| now - at < 2.0);
    let icon = if copied { "✔" } else { "📋" };
    let button = egui::Button::new(RichText::new(icon).size(14.0).color(TEXT))
        .fill(CARD)
        .corner_radius(CornerRadius::same(6));
    // In a child so that it can sit on top of something without moving what comes next.
    let resp = ui
        .new_child(egui::UiBuilder::new().max_rect(r))
        .put(r, button);
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, name));
    if resp.clicked() {
        ui.copy_text(text());
        ui.data_mut(|d| d.insert_temp(id, now));
        ui.request_repaint_after(std::time::Duration::from_secs(2));
    }
    resp.on_hover_text(if copied { "Copied" } else { hint });
}

/// One ticket in the calendar. `hit` is the part of `r` that can be seen and clicked.
fn timesheet_card(
    ui: &Ui,
    p: &egui::Painter,
    r: egui::Rect,
    hit: egui::Rect,
    e: &timesheet::Entry,
    title: &Arc<egui::Galley>,
    detail: &Arc<egui::Galley>,
) {
    let id = ui.scope_id().with(("ts", &e.card_id));
    let resp = ui
        .interact(hit, id, egui::Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    resp.widget_info(|| {
        let name = format!("Ticket {}", e.title.trim());
        egui::WidgetInfo::labeled(egui::Role::Link, true, name)
    });
    let (fill, edge) = if resp.hovered() {
        (CARD_HOVER, ACCENT)
    } else {
        (CARD, BORDER)
    };
    let edge = Stroke::new(1.0, edge);
    p.rect(
        r,
        CornerRadius::same(7),
        fill,
        edge,
        egui::StrokeKind::Inside,
    );
    let bar = Vec2::new(3.0, r.height() - 14.0);
    p.rect_filled(
        egui::Rect::from_min_size(r.min + Vec2::new(5.0, 7.0), bar),
        CornerRadius::same(2),
        board_color(&e.board),
    );
    let at = r.min + Vec2::new(14.0, 7.0);
    p.galley(at, title.clone(), TEXT);
    p.galley(
        at + Vec2::new(0.0, title.size().y + 2.0),
        detail.clone(),
        MUTED,
    );
    let resp = resp.on_hover_ui(|ui| {
        ui.set_max_width(360.0);
        ui.label(RichText::new(&e.title).strong().color(TEXT));
        ui.label(
            RichText::new(format!("{} · now in {}", e.board, e.list))
                .small()
                .color(MUTED),
        );
        ui.add_space(4.0);
        for ev in &e.events {
            let who = if ev.by_me { "" } else { " (someone else)" };
            ui.label(
                RichText::new(format!("{}  {}{who}", ev.at.format("%d %b %H:%M"), ev.what)).small(),
            );
        }
        ui.label(
            RichText::new("Click to open the ticket")
                .small()
                .color(MUTED),
        );
    });
    if resp.clicked() {
        let _ = open::that_detached(&e.url);
    }
}

fn ticket_section(ui: &mut Ui, title: &str, color: Color32, items: &mut [Item], empty: &str) {
    ui.horizontal(|ui| {
        ui.label(RichText::new(title).size(17.0).strong().color(TEXT));
        let n = items.iter().filter(|i| i.include).count();
        Frame::new()
            .fill(color.gamma_multiply(0.25))
            .corner_radius(CornerRadius::same(10))
            .inner_margin(Margin::symmetric(8, 2))
            .show(ui, |ui| {
                ui.label(RichText::new(n.to_string()).small().strong().color(color))
            });
    });
    ui.add_space(6.0);
    if items.is_empty() {
        Frame::new()
            .fill(CARD)
            .corner_radius(CornerRadius::same(10))
            .inner_margin(Margin::same(14))
            .show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.label(RichText::new(empty).color(MUTED));
            });
        return;
    }
    for it in items.iter_mut() {
        let id = it.card_id.clone();
        ui.push_id(id, |ui| ticket_row(ui, it, color));
        ui.add_space(6.0);
    }
}

fn ticket_row(ui: &mut Ui, it: &mut Item, color: Color32) {
    let fill = if it.include { CARD } else { PANEL };
    Frame::new()
        .fill(fill)
        .stroke(Stroke::new(1.0, BORDER))
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin::symmetric(12, 10))
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.horizontal(|ui| {
                // colour stripe
                let (r, _) = ui.allocate_exact_size(Vec2::new(4.0, 40.0), egui::Sense::hover());
                ui.painter().rect_filled(
                    r,
                    CornerRadius::same(2),
                    if it.include { color } else { BORDER },
                );
                ui.checkbox(&mut it.include, "")
                    .on_hover_text("Include in the message");
                ui.vertical(|ui| {
                    ui.set_max_width(ui.available_width());
                    ui.add_enabled(
                        it.include,
                        TextEdit::multiline(&mut it.summary)
                            .desired_rows(1)
                            .desired_width(f32::INFINITY)
                            .frame(egui::Frame::NONE)
                            .font(TextStyle::Body),
                    )
                    .on_hover_text("Click to edit the wording");
                    let when = it
                        .when
                        .map(|t| {
                            t.with_timezone(&Local)
                                .format("%a %d %b, %H:%M")
                                .to_string()
                        })
                        .unwrap_or_default();
                    let status = match it.stage {
                        Stage::Review => RichText::new(&it.list).small().color(AMBER),
                        Stage::Done => RichText::new(&it.list).small().color(GREEN),
                        Stage::Blocked => RichText::new(&it.list).small().color(RED),
                        _ => RichText::new(&it.list).small().color(ACCENT),
                    };
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;
                        ui.label(status);
                        ui.label(RichText::new("·").small().color(MUTED));
                        ui.label(RichText::new(&it.board).small().color(MUTED));
                        if !when.is_empty() {
                            ui.label(RichText::new("·").small().color(MUTED));
                            ui.label(RichText::new(when).small().color(MUTED));
                        }
                        if !it
                            .summary
                            .trim()
                            .eq_ignore_ascii_case(it.title.trim().trim_end_matches('.'))
                        {
                            ui.label(RichText::new("·").small().color(MUTED));
                            ui.label(
                                RichText::new(format!("“{}”", it.title))
                                    .small()
                                    .italics()
                                    .color(MUTED),
                            );
                        }
                    });
                });
            });
        });
}

/// Rough rendering of the Discord message: bullets, indentation and *italics*.
fn discord_preview(ui: &mut Ui, message: &str) {
    ui.spacing_mut().item_spacing.y = 4.0;
    let body = Color32::from_rgb(0xdb, 0xde, 0xe1);
    for line in message.lines() {
        let indent = line.len() - line.trim_start().len();
        let text = line.trim_start().trim_start_matches("- ");
        let header = indent == 0;
        // "[(In Review)](<url>) text": the status is the link, the text follows.
        let (label, url, text) = match text.strip_prefix('[').and_then(|r| r.split_once("](<")) {
            Some((label, rest)) => match rest.split_once(">)") {
                Some((url, after)) => (
                    Some(label.to_string()),
                    Some(url.to_string()),
                    after.trim_start(),
                ),
                None => (None, None, text),
            },
            None => (None, None, text),
        };
        let mut job = egui::text::LayoutJob::default();
        for (i, part) in text.split('*').enumerate() {
            if part.is_empty() {
                continue;
            }
            let italic = i % 2 == 1;
            job.append(
                part,
                0.0,
                egui::TextFormat {
                    font_id: FontId::proportional(15.0),
                    color: if italic { MUTED } else { body },
                    italics: italic,
                    ..Default::default()
                },
            );
        }
        if header {
            ui.add_space(4.0);
        }
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            ui.add_space(if header { 0.0 } else { 18.0 });
            ui.label(RichText::new(if header { "•" } else { "◦" }).color(MUTED));
            ui.vertical(|ui| {
                ui.set_max_width(ui.available_width());
                if header {
                    ui.label(RichText::new(text).strong().color(Color32::WHITE));
                } else if let (Some(url), Some(label)) = (&url, &label) {
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;
                        ui.hyperlink_to(
                            RichText::new(label)
                                .size(15.0)
                                .color(Color32::from_rgb(0x00, 0xa8, 0xfc)),
                            url,
                        );
                        ui.add(egui::Label::new(job).wrap());
                    });
                } else {
                    ui.add(egui::Label::new(job).wrap());
                }
            });
        });
    }
}
