# Changelog

## Unreleased

### Crew

#### Features

- **Recover interrupted work** — Review runs that stopped unexpectedly and choose how to continue. Checkpoint restores are protected.

### Desktop

#### Features

- **Import an existing agent-home** — Preview files, profiles, tools and exclusions in Settings → Projects before copying to a new folder.
- **Dictate requests on the desktop** — Connect an OpenAI-compatible transcription endpoint and speak your request.
- **Switch first mates and motion from the toolbar** — Open the first-mate switcher, motion controls and shortcut help by mouse or keyboard. Pause all in the tray pauses automation until you resume it.

### Devices

#### Features

- **Choose settings for each computer** — Pick a computer in Settings to manage its agent limits, preset, worker routing, MCP access, login references, project tool prompts and health diagnostics. Offline edits wait for that computer to reconnect. Panels stays local to this desktop.
- **Run heavy jobs without overloading a computer** — Start, follow and stop one heavy command from Settings → Devices. Orbist holds it while the processor is busy.
- **Pair a worker with a one-time code** — Add a headless computer on your network with a one-time code or a terminal QR code.

#### Fixes

- **Move projects from every workspace** — Moving your home to another computer now includes projects from every workspace, not only the open one.

### Cloud

#### Features

- **See why sign-in or a cloud provider is unavailable** — Disabled GitHub and Google sign-in and unconnected providers now state the reason and link to Setup steps. Skip always works.

### Installation

#### Improvements

- **Check release downloads** — Source releases include SHA-256 checksums. Installers explain how to build the libraries while desktop binaries are pending.
- **Choose stable or nightly when installing** — The install command asks which channel you want. Pass a channel to skip the question.

### Mobile

#### Features

- **Explore a sample on iOS and Android** — Choose Look around a sample on the join screen to browse tasks and answer cards locally without pairing a computer.
- **Pair your phone with a Unix computer** — Scan the one-time pairing code and confirm the computer. Exchange messages with a person at the terminal, answer questions and annotate notes. Revoke access from the terminal.
- **Get new-card alerts while connected** — Opt in on iOS or Android for alerts that keep card contents private. Background push is unavailable.
- **Pick up a project on your phone** — Filter the workspace by project. Your draft stays with that project while you switch. Search the conversation you’ve loaded, read earlier rounds and open waiting questions on Home.
- **Queue a request while offline** — On a supported coordinator, choose Queue to send text when your phone reconnects to the same computer. Photos stay in your draft. If delivery is uncertain, retry the same request from Conversation.

#### Improvements

- **Read and reply on smaller screens** — The composer, cards and note controls adapt to narrow screens and landscape on iOS and Android.
- **Follow work from the task record** — Search for a task and open its record. On a supported coordinator, steer or stop running work and continue an interrupted task.

### Projects

#### Features

- **Review and merge finished work from a card** — Merge cards show committed work ready for review, along with delivery progress and holds.

### Releases

#### Features

- **Read release notes from one shared ledger** — The changelog, documentation, store notes and update manifest now share the same entries.

#### Improvements

- **See why an update failed** — Orbist explains a failed check, restart or rollback and returns to the previous version if a new one is unhealthy. What’s changed stays available after you dismiss it.

### Routing

#### Features

- **Sign in to provider accounts from Settings** — Run the sign-in on the host computer, see quota freshness and choose where each account is used.
- **Connect a custom API endpoint** — Use a compatible endpoint with a key stored in the device vault.

### Security

#### Features

- **Review and revoke Always grants** — See the approval policy that applies and revoke grants you no longer want.

### Settings

#### Features

- **Use the desktop app in twelve languages** — Choose English, Español, Tiếng Việt, 简体中文, 繁體中文, 日本語, 한국어, Français, Deutsch, Português (Brasil), Русский or العربية in Settings → Appearance. Arabic text displays, but the layout stays left to right.
- **Change everyday choices in General** — Start Orbist at login on Linux and macOS, choose notifications and decide how long to keep the working files of closed tasks. Files are kept forever unless you change it.

#### Improvements

- **Keep your keyboard shortcuts** — Changed and removed shortcuts now survive a restart.
