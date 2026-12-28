# Kanban Tools

A desktop app of small tools for your Kanban board, one per tab in the top bar: **Standup Summary** and
**Timesheet Tracker**. You sign in once and every tab uses that sign-in.

## Timesheet Tracker

Pick a date range (optionally limited to times of day) and the boards to read, then press **Show timesheet**. Your
tickets with a day in that range appear on a daily calendar with one column per day. Each ticket shows once, as a
single card listing every change made to it. Its day is when it moved to In Review; if it never went to review, your
comment starting with "done", then your latest comment, then its move to Done, then its latest update. Click a card to open the ticket. The
clipboard button next to a date copies that day's tickets as a bullet list, each title with its link below it.

## Standup Summary

Builds your Discord standup message from a Planka-style Kanban board:

```
- What I accomplished:
  - (Done) Fixed the login button on the settings page
  - (In Review) Added a loading screen to the main menu
- What I am working on:
  - (In Progress) Reworking the inventory screen
- Blockers (if any):
  - None
```

Two programs:

- **`standup-summary.exe`**: the desktop app. Pick a date range on the left, review/edit/untick tickets in the
  middle, see the Discord preview on the right and press **Copy**.
- **`standup-cli.exe`**: the same thing on the command line (`standup-cli -r mon-wed`).

## What goes where

Only tickets **assigned to you** on the boards you switch on under **Boards** (every board, the first time) are read.

| Section | Tickets |
|---|---|
| What I accomplished | Moved into an *In Review* or *Done* column during the range you pick (and still there). |
| What I am working on | In an *In Progress* column **and** updated during the range (moved, edited, commented, assigned, labelled). |
| Blockers | In a *Blocked* column and updated during the range. `None` if there are none. |

Every bullet starts with the ticket's status as a clickable link to the ticket (`[(In Review)](<url>) text`; the `<>`
stops Discord adding a preview for each one). The app shows a character count, since a normal Discord message is limited to 2000 characters.

Creating a ticket doesn't count as an update, and neither does the set-up in its first 5 minutes (e.g. the bug
reporter attaching a screenshot).

Each bullet is the ticket title. When a title is too vague on its own (e.g. "doesn't work"), the first sentence of the
reporter's description is added in brackets. With `--ai`, Claude rewrites each ticket as a proper standup bullet.

## Discord Nitro and long messages

Turn on **I have Discord Nitro** (left side, remembered) if you have Nitro: the limit becomes 4000 characters instead
of 2000. The AI prompt asks for a message under your limit. If the message is still too long, the app splits it into
parts (only between bullets; a section that continues repeats its heading with "(cont.)") and gives each part its
own **Copy part N** button. Command line: `--nitro`.

## Friendlier wording with AI (no extra cost)

The **Make it readable with AI** card rewrites each bullet using the ticket's title, description and comments, e.g.
"Visible pop-in on the first level" + comment "Fixed by adding a loading screen" becomes "Fixed the visible
pop-in on the first level by adding a loading screen". The status links are kept. No API key is used.

The app looks for, in order:

1. **Claude Code** (`claude`), using your Claude subscription
2. **Codex CLI** (`codex`), using your ChatGPT subscription
3. **Ollama**, a free model running on your PC

Pick one in the dropdown and press **✨ Rewrite with AI**. If none is installed, use **Open in ChatGPT** /
**Open in Claude**: the prompt is copied and the website opens; press Ctrl+V and Enter, copy the answer, then press
**Paste the AI's answer here**. **Copy prompt** just copies it. Command line: `standup-cli -r mon --ai` or `--prompt`.

**Speed:** the one-click rewrite asks only for one short sentence per ticket (the app adds the headings and
status links itself) and returns the moment the AI finishes, so it usually takes about 8 to 10 seconds. The new sentences
also show in the ticket list, where you can edit them; **↺ Back to ticket titles** undoes it. With ChatGPT you can turn
on **Faster ChatGPT**, which asks for OpenAI's faster tier; it's a bit quicker but uses up your plan's limits sooner.

**Keeping chats tidy:** the one-click rewrites (Claude Code / Codex / Ollama) aren't saved to any chat history, and
they always run in the same folder (`%LOCALAPPDATA%\Standup Summary\ai`). For the website buttons, open
**Keep these chats in one project** and paste a ChatGPT or Claude project link; the buttons then open that project
(the prompt is on your clipboard, since project links can't be pre-filled).

Tip: write a short "fixed by…" comment on tickets so the summary can say how you fixed them.

## Install

Run `KanbanTools-Setup.exe` from the latest release. It installs for your user only (no admin prompt) into
`%LOCALAPPDATA%\Programs\Kanban Tools`, adds a Start menu entry and, if you leave it ticked, a desktop shortcut.
Uninstall from Windows Settings > Apps. Your login and settings in `%APPDATA%\standup-summary` are kept.

## Run it

Desktop app: double-click `standup-summary.exe`, sign in once, then pick Today / Yesterday / This week / Last week,
tick weekdays (We + Fr = Wednesday to Friday), or set exact dates with the calendar and an optional time of day.

Command line: run `standup-cli.exe` from a terminal. With no options you get a menu:

1. Today / Yesterday / **Pick days of the week** (tick Mon only, Mon–Wed, Wed–Fri…) / This week / Last week / Custom dates and times
2. Optionally limit to times of day (e.g. 09:00 on the first day to 18:00 on the last)

Or pass the range directly:

```
standup-cli -r mon
standup-cli -r mon-wed
standup-cli -r wed-fri --from-time 9am --to-time 5pm
standup-cli -r "2026-12-21 09:00..2026-12-23 17:30"
standup-cli -r yesterday -v          # -v lists which tickets matched and when
```

Weekday names mean the most recent ones: on a Monday, `wed-fri` is last week's Wednesday to Friday.

## Login

The first run asks for your Kanban address, username and password, then saves only a login token (not the password) in
`%APPDATA%\standup-summary\token`. `standup-cli --logout` (or Sign out in the app) deletes it. You can also set `KANBAN_USERNAME` and
`KANBAN_PASSWORD` (and `KANBAN_URL` for the address) environment variables instead. The command line asks which
boards to read the first time.

## Settings

`%APPDATA%\standup-summary\config.toml` is created on first run:

```toml
base_url = "https://your-kanban.example.com"
username = "your-name"
boards = ["Board one", "Board two"]
nitro = false               # true = 4000-character Discord messages
ai_fast = false             # true = ask ChatGPT for its faster tier
check_for_updates = true    # look for a new version when the app opens
update_repo = ""            # empty = Lygion/StandupSummarizer
```

## Updates and releases

* The app asks GitHub for the latest **published** release when it opens (in the
  background; it never delays startup) and every hour while open. If it's newer,
  the top bar shows **Update to vX**. Clicking it shows what changes, with
  *Update and restart* / *Later*. The new `standup-summary.exe` (and
  `standup-cli.exe`) is downloaded, checked against its SHA-256, swapped in and the
  app restarts. A checksum mismatch installs nothing. Click the version number in
  the top bar to check by hand.
* The first time a new version opens it shows **What's new**.
* Nothing reaches anyone from `main`. A release is published only when the owner
  approves a version: bump `version` in `Cargo.toml` (and `installer/installer.nsi`),
  add its section to [CHANGELOG.md](CHANGELOG.md) (`## 1.10.0 - date`), commit to
  `main`, then GitHub → **Actions** → **Release** → **Run workflow** (or push a
  `v1.10.0` tag). The workflow refuses to publish without a CHANGELOG section, and
  publishes the installer, both exes and their `.sha256` files.

## Build from source

To rebuild the installer, install NSIS and run `makensis installer\installer.nsi` after building; it writes
`dist\KanbanTools-Setup-<version>.exe`.


Needs Rust 1.94.1 or later (`rustup update`).

```
cargo build --release
target\release\standup-summary.exe   # desktop app
target\release\standup-cli.exe       # command line
```
