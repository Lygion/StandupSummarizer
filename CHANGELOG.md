# Changelog

Every release has a section here. The release workflow refuses to publish a
version without one, and the app shows it before and after updating.

## 1.10.7 - 2026-12-28

### Added
- **Copy button on the standup itself.** The Discord preview has a clipboard button in its top right corner that copies the whole message.

## 1.10.6 - 2026-12-28

### Changed
- **Copied Timesheet tickets include their titles.** The clipboard button next to a date now copies a bullet list with each ticket's title and its link on the line below.

## 1.10.5 - 2026-12-28

### Changed
- **Dates are picked with one click.** Clicking a day in the calendar sets the date and closes it, with no Save button. This works on both tabs.

## 1.10.4 - 2026-12-28

### Added
- **Copy a day's ticket links in the Timesheet Tracker.** The clipboard button next to each date copies the links to that day's tickets as a list, ready to paste somewhere else.

## 1.10.3 - 2026-12-28

### Changed
- **Timesheet cards highlight column moves.** Each "Moved to …" change is highlighted in its column's colour: In Review amber, Done green, Blocked red, others blue.

## 1.10.2 - 2026-12-28

### Fixed
- **Timesheet tickets aren't repeated across weeks.** A ticket has one day whichever dates you pick, so it no longer shows again the next week when someone else closes it. Each card lists every change made to the ticket, with its date. Your latest comment now comes before the move to Done when choosing a ticket's day.

## 1.10.1 - 2026-12-28

### Changed
- **Timesheet Tracker shows each ticket once.** The hour rows are gone: each day lists one card per ticket, with every change made to it in the range on that card. A ticket sits on the day it moved to In Review; if it never went to review, the day of your comment starting with "done", then its move to Done, then your latest comment.

## 1.10.0 - 2026-12-28

### Changed
- **The app is now called Kanban Tools.** Standup Summary is its first tab. The window title, Start menu and desktop shortcuts and the name in Settings > Apps change to Kanban Tools after updating. Your settings and sign-in stay as they are.
- **You sign in to Kanban Tools itself**, and every tab uses that sign-in. Sign out, in the top bar, signs out the whole app.

### New
- **Timesheet Tracker tab.** Pick dates (and, if you like, times of day) and boards, then **Show timesheet** to see your tickets that were updated in that range on a daily calendar: one column per day, hours down the side. Each card is a ticket with its times and what changed (updates less than 30 minutes apart share a card). Hover a card to see every update and whether someone else made it; click it to open the ticket.

### Faster
- Tickets load faster in both tabs: the app no longer asks the Kanban twice for each ticket's history.

## 1.9.3 - 2026-12-28

### Changed
- **Standup Summary is now a tab** in the top bar. Click it to open the app in the space below, and click it again to close it. The app remembers whether it was open.

## 1.9.2 - 2026-12-22

### Changed
- **The ticket's status is now the link, at the start of each bullet**, followed by the text: *(In Review)*, *(Done)*, *(In Progress)* or *(Blocked)*. This replaces the LINK at the end.

## 1.9.1 - 2026-12-21

### Changed
- **Sign-in asks for your Kanban address**, so the app works with any Planka-style board. If you've signed in before, your saved address is kept.
- **Boards come from your Kanban.** The Boards list shows every board you can see; switch off the ones you don't want and the choice is remembered.

## 1.9.0 - 2026-12-21

### New
- **Automatic updates.** The app now checks GitHub for a newer version when it opens (and every hour while it's open). When there is one, **Update to vX** appears in the top bar. Click it to see what's new, then **Update and restart**. The download is checked against its SHA-256 before anything is replaced, and the command-line tool is updated too.
- **What's new.** The first time a new version opens, it shows what changed.

## 1.8.0 - 2026-12-21

### Faster
- **AI rewrite is about twice as fast.** The AI writes only one short sentence per ticket; the app adds the headings, tags and links itself, and takes the answer the moment the AI finishes.
- **Tickets load in parallel**, so Generate is quicker.
- **Faster ChatGPT** switch: asks OpenAI for its faster tier. Quicker, but uses up your plan's limits sooner.

### Fixed
- A ChatGPT speed setting that the installed Codex didn't support made every rewrite fall back to the slow way.

## 1.7.0 - 2026-12-21

### New
- **Discord Nitro switch.** Messages can be up to 4000 characters with Nitro and 2000 without. Longer messages are split into parts with a Copy button each.

## 1.6.0 - 2026-12-21

### New
- Finds the Claude and ChatGPT (Codex) apps by itself, including the copies that come with the desktop apps.

## 1.5.0 - 2026-12-21

### New
- **Rewrite with AI** using Claude Code, ChatGPT (Codex) or Ollama that's already on your PC, with no API key and no extra charge. Or open ChatGPT or Claude in the browser with the prompt copied, optionally inside a project so the chats stay in one place.

## 1.1.0 - 2026-12-21

### New
- Windows installer, a LINK after each ticket, and only tickets updated in the chosen days are shown.
