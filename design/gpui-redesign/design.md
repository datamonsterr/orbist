# Orbist on GPUI — redesign

A proposal to redraw every Orbist view for a GPUI build, keeping what the app does and how calm it feels.
The canvas holds the drawings; this page says what each one decides.

- Canvas: https://claude.ai/artifact/E7kKEQiHCndFCCS3WwLz6z
- Canvas source: `design/gpui-redesign/canvas/` (one `.dc.html` file per board, `canvas.json` lays them out)

## Brand

Orbist is the fork's own name and mark, independent of Infinitary.
The mark is the main screen drawn small: a lit core, one orbit tilted −20° whose front arc crosses the core, and one crewmate on it, in cyan only.
The app icon puts it on the void colour in a rounded square; below 32 px the inner ring drops and the strokes thicken.
The menu bar and tray use a one-colour template of the core and its orbit.
The wordmark is "orbist" in Space Grotesk Light, lowercase.

Board: `Brand`.

## What stays

- **Distraction-free.** The default screen is the first mate, its crew and one input. Everything else is one key away and never on screen by default.
- **Hide the machinery.** A person meets the first mate, the crew and a few settings. The redesign removes words before it adds pictures.
- **Cards, not chat.** Results arrive as a stack of cards, one shown at a time, the answer one key away.
- **Keyboard first.** Every view shows the keys for its main actions as keycaps.
- **The brand.** Deep-space void, one ice-cyan accent, ember for heat, lava for failure, Space Grotesk for words, JetBrains Mono for data, hairlines, no emoji, sentence case.

## What changes

1. **State is shown by motion, shape and place, not by words.**
2. **Each crewmate wears its agent's mark**, redrawn as a wireframe so the crew reads as one family.
3. **A crewmate's size is its task's complexity.**
4. **Notes lead with a verdict and a picture**, and keep the reading for whoever opens it.
5. **The app is drawn with GPUI**: gpui 0.3, gpui-component 0.13 and sorcar's ui-kit.

## The crew's state language

| State | Where | Moves | Colour |
| --- | --- | --- | --- |
| Queued | on the ring | dashed ring, slow drift | dim cyan |
| Working | on the ring | comet arc circles the mark (1.4 s), the mark thrums (1.1 s) | ember |
| Asking you | leaves the ring toward the input, dashed line to it | beacon breathes (3.2 s), 6 px forward | cyan accent |
| Failed | drops below the ring, stops | cracks on a diagonal, one faint flicker every 5 s | lava |
| Landed | on the shelf under the first mate | folds in (720 ms), then rests | filled cyan with a tick |

Colour backs each state up but is never the only cue: a still frame (reduced motion) still reads from place and shape.

## Agent marks

Claude, Codex, Antigravity, Cursor, Grok and Pi each get a mark on a 24-unit grid: 1.5 px stroke, round caps, a dot at each tip, and a back copy at 28% offset by 1.1 units for depth.
Marks are one colour and take the state's colour (`gpui::svg().text_color(...)`).
They are drawn after each vendor's mark, not copies of it.

## Size is complexity

| Size | Pod | Means |
| --- | --- | --- |
| S | 24 px | one step, one file |
| M | 32 px | a few steps in one area of one repository |
| L | 44 px | several steps across many files, with tests |
| XL | 58 px | a long plan across repositories or saved data |

The crewmate judges complexity in its own plan (an instruction, not host code) and reports a typed `complexity: 1..=4`; the pod grows over 360 ms when the plan grows.

## Notes

Every note has the same four bands: the head (agent pod, title, task key, verdict chip), the glance (up to four deciding numbers), one figure chosen by the kind of result, and the action bar with the main answer bottom-right on a key.
Detail opens in place (a file's diff, a step's log) and is never shown by default.

Figures: diff map, checks strip, before / after, plan graph, run timeline, metric delta, options compare, evidence map.
Each lights at most one element in accent; ember and lava appear only when something needs the captain.

## The main screen

The window is a GPUI window with a 40 px title bar (app mark, project pill, ⌘K search, task board, Settings) and a 28 px status bar (branch, which computer, one quota meter per signed-in agent).
Both rails start collapsed to icon strips; the right rail shows the crew as agent marks grouped by state, so the rail and the orbit say the same thing.
The stage holds the first mate, its ring of crew, the shelf of landed work and the input.
Clicking a crewmate opens its summary (steps as a track, time, files, tokens, size) with its one main action on ⏎.

Boards: `Main`, `States`, `Marks`.

## Panels

- **One row shape everywhere.** A panel row is one line: the crewmate's mark at 18 px in its state style, the task key in mono, and a title cut short with an ellipsis. A held or checking task adds one small icon (pause, flask), never a word. A row and its crewmate on the orbit read the same.
- **Counts are marks, not words.** Each count sits beside its state mark: a breathing cyan beacon for waiting, a spinning ember arc for working, a slow dashed ring for queued, a tick in a cyan disc for done. The words live only in the accessible label. Done uses the cyan "ok" colour, because the brand has no green.
- **Every panel collapses** from the chevron at its left; collapsed, it keeps only its header with those counts. Search tasks (⇧⌘F) shows in the Tasks header only while the panel is open, with its shortcut in the tooltip; Open task board (⌘B) stays in the top bar, so the header keeps to one line.
- **Activity** keeps its one-line rows on a hairline rail; the captain's own actions take violet.
- **Tasks** groups Waiting on you, Working, Queued and Done · 7d.
- **Batches, Knowledge and Automation** show state as shapes: a step strip for a batch, project tags for a direction, a trigger icon and a mono next-run time for a rule. Their commands sit behind one ⋯ menu.
- **Added panels** carry a status mark, paused and stopped states and a panel log; the "Create your own panel" slot stays a dashed outline.

Boards: `Pan-Rails`, `Pan-Anatomy`, `Pan-Details`.

## Settings

The tab column groups its tabs (You, Work, Connections, Records, and Developer in development builds), each tab with an icon; the chosen tab is the page's one accent.
Every section is one box of rows: an icon, a label, at most one quiet hint, and one control on the right (switch, segmented choice, button, link or value).
Rare and risky rows sit last ("Start over"), and what an organization sets folds into one line at the top.

| Tab | What the redesign decides |
| --- | --- |
| General | Rows grouped into Everyday, Crew, Working files, Claude Code policy (read-only values), Sharing, Version and Start over. |
| Appearance | Size as the real steps (80–150%), the theme as preview tiles, window wash and volume as stepped bars. |
| Keyboard | One command list grouped by Talking, Cards, Tasks and Windows; the chosen row opens Record, Remove, Reset and Where it works in place. |
| Panels | A live miniature of the window above the two rail lists; a panel's state pill cycles Shown, Collapsed, Hidden. |
| Projects | One row per project with its delivery icon and waiting and working dots; Add project opens as six tiles. |
| A project's page | Where changes go as three drawn choices; Rigor as Quick, Default, Careful. |
| Intelligence | Accounts grouped per computer, each a mark, plan, quota bar with a pace tick and one ⋯ menu. |
| Models and routing | The four levels drawn as the crew solids; routing mode Active, Preview, Upstream; limits as inline fields. |
| Runbooks | Built-in runbooks as a tile grid with a switch each; "Make your own" as a dashed tile. |
| Automation | One row per rule: trigger icon, name, project, next run, state; Pause all dims every dot. |
| An automation rule | Setup reads as a sentence (When → What happens → Only if) over a seven-day run strip. |
| Integrations | One row per service with a health dot and an action count; one chevron opens its actions. |
| Secrets | A keyring banner, one row per secret with which crewmate may use it, and history as a small bar figure. |
| Devices | A topology figure above the device rows; each device's actions behind ⋯; add a computer or a phone as tiles. |
| Usage | Three readouts, daily bars, where it went, per-model bars and recent tasks, all following the figure rules. |
| Observe | A two-pane session viewer, only in development and alpha builds. |

Boards: `Set-*`.

## Stage views and functions

| View | What the redesign decides |
| --- | --- |
| First run | The app's own question and three drawn choices; the sign-in step beside it with agent-mark chips. |
| Stage greeting | The four starters as icon tiles; "Move my projects over" under a hairline. |
| Input, last turn, notices | Every state of the input and every notice strip drawn at real size; recording as Abandon, waveform, Accept, Submit. |
| Command search | One grouped list (commands, cards, settings, tasks) with keys; a refused command stays visible with its reason. |
| Top bar | Each popover drawn open: project focus, first mate switcher, update, reduced motion, key reminder, next keys. |
| Task board | Each tile is the crewmate's pod (size = complexity, ring = state) with key, title and one word; Waiting on you sits on top. |
| Task record | Tabs with number keys; Info as a grid of icon-and-number facts and the plan as a step track; Timeline as lanes on one clock. |
| Task browser | One chrome row; the crewmate's mark is its pointer; Take control turns it violet. |
| Knowledge browser | The graph as wire dots with one lit node; the inspector beside it. |
| Stack, list, conversation | One card shape in three views behind one switch; the card tools in one row. |
| File and picture viewer | A full-window overlay with zoom controls and a filmstrip. |

Boards: `Stg-*`.

## Cards and notes

One card shape for everything; the chip is derived (Decision, Note, Attention, Ended, Task, Past).
Each kind keeps the four bands and changes only what its band holds:

- **Decision** puts its choices on ⌘1–4; a **working preview** makes its figure playable.
- **Note** has one button; **Ended** and **Past** keep the shape with inert buttons and the choice marked.
- **Attention** cards (sign-in, allowance, error, stalled) each draw one figure of what is wrong and put the fix on ⏎.
- **Merge** carries the answer in its title, a risk radar and three columns (Why, What changed, Before / After); the after-merge strips sit under it, ember first.
- **Plan** draws its parts as a plan graph with "Starts after…" labels.
- **Required action, setup, secrets ask, consent** lead with the consequence and why only the captain can act, then the instructions, then the keys.
- **Question stepper, welcome, what's new, panel card** keep their pages and steppers with one illustration each.

Boards: `Crd-*`, `Notes`, `Viz`.

## Built on GPUI

| Piece | Built with |
| --- | --- |
| Window chrome | `gpui_component::TitleBar`, `StatusBar` |
| First mate, orbit, pods | `gpui::canvas` with `PathBuilder`; one `Animation::new(..).repeat_synced()` clock capped with `with_max_fps(30)`, paused while a card is up |
| Agent marks | `gpui::svg()` tinted with `text_color` |
| Crew summary | `gpui_component::HoverCard`, `Kbd` |
| The input | `sorcar_ui_kit::TextInput` |
| Diff rows | `sorcar_ui::views::diff::DiffView`, `gpui_component::Collapsible` |
| Run timeline | `gpui_component::Stepper` |
| Options | `gpui_component::RadioGroup` |
| Figures | `gpui_component::chart::{LineChart, BarChart}`, `canvas` for the rest |
| Theme | Orbist's tokens added to `sorcar_ui_kit::theme::Palette`; no view names a colour |

Under reduced motion every animation takes a zero duration; state still reads from place and shape.

## Open decisions

These change recorded decisions, so each needs the captain before any build:

1. **The move to GPUI.** Orbist is an Electron app (`docs/architecture.md`); drawing it with GPUI is an architecture decision.
2. **Crewmate shape and size.** `Crewmate.prompt.md` makes the solid the model level and says the level is "never a hue, a label, a mark, a size". This design uses the agent's mark for the shape and size for complexity, and moves the level into the summary.
3. **The phones.** The center crew animation changes on desktop, iOS and Android in the same change.
4. **Agent marks.** The marks are drawn after each vendor's mark; shipping the vendors' own marks needs their brand terms.
5. **The first mate's character.** In the app the first mate is still the tesseract Orbist inherited from Infinitary. The mark proposes the core-and-orbit instead; whether the first mate itself becomes the lit core is a separate choice.
6. **A design in the repository.** This folder is a proposal for review; once decided, its rules move into the `orbist-design` skill and the folder goes.

## The canvas source

Each `.dc.html` file is one board in the canvas's Design Component format; `canvas.json` lays the boards out on five pages (Overview, Settings, Panels, Stage views, Cards and notes).
The files render inside the canvas editor, which serves the `support.js` they load; open the canvas link above to see and play them.
