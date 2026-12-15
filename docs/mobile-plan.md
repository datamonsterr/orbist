# Mobile work away from the desk

The phone should answer three questions quickly. What needs me? What happened in this project? Can I leave a request here without sending it twice? Keep the [native workspace](mobile.md) and the [phone grant](adr/0007-phone-wire-and-trust.md). The coordinator stays in charge of execution.

## Source comparison

Source review against Orbist `af73274` and its [Infinitary inventory](infinitary-coverage.md). These are source observations, not device results.

| Mobile journey | Reference | Orbist baseline and decision |
| --- | --- | --- |
| Find a past exchange | [GOAT 2 conversation find](https://github.com/goat-si/goat/tree/a577131011d3105ca2d8063fe3b2497cd123938b/apps/mobile/src/features/conversation-find) and [T3 Code thread matches](https://github.com/pingdotgg/t3code/blob/20a25f27097fd328270ea3b7a845a707da7b8166/apps/mobile/src/features/threads/useThreadListSearchMatches.ts) | Tasks has search. Conversation already requests pages by project, but the coordinator ignores the cursor and project. Scope and page the data first, then search loaded rounds on device. |
| Resume writing in the right place | [Orca owner-specific drafts](https://github.com/stablyai/orca/blob/1d8240fcc7794a2521809afab18ed146152e0ae7/mobile/src/drafts/durable-draft-rows.ts) and [question drafts](https://github.com/stablyai/orca/blob/1d8240fcc7794a2521809afab18ed146152e0ae7/mobile/src/bots/items/bot-item-ask-card-drafts.ts) | The workspace keeps a composer across tabs. Keep separate text, photos and edit state for each computer and project. A late response must target its original draft. |
| Unblock the crew | [GOAT 2 decision inbox](https://github.com/goat-si/goat/tree/a577131011d3105ca2d8063fe3b2497cd123938b/apps/mobile/src/features/decisions) | Cards already opens a card on Home. Make it reachable before the first message, prioritize unanswered requests, retain the project filter and open the exact update. No bulk actions. Recording a decision does not authorize an effect. |
| Work through a dropout | [GOAT 2 sealed outbox](https://github.com/goat-si/goat/blob/a577131011d3105ca2d8063fe3b2497cd123938b/apps/mobile/src/persistence/encrypted-offline-store.ts) and [T3 Code queue controls](https://github.com/pingdotgg/t3code/blob/20a25f27097fd328270ea3b7a845a707da7b8166/apps/mobile/src/features/threads/threadQueueControlPresentation.ts) | Native intent tracking handles a lost reply. Rust already accepts keyed asks. Add explicit offline text queueing for a trusted coordinator, inspect pending work, retry the same request or discard locally. Never infer consent from a draft. |
| Check progress and intervene | [GOAT 2 board](https://github.com/goat-si/goat/tree/a577131011d3105ca2d8063fe3b2497cd123938b/apps/mobile/src/features/board) and [Orca tasks](https://github.com/stablyai/orca/tree/1d8240fcc7794a2521809afab18ed146152e0ae7/mobile/src/tasks) | Both clients already have records, steer and stop. Supply missing coordinator reads and state, expose only valid controls and keep a reason for unavailable actions. |
| Review files, run commands or administer hosts | [T3 Code review](https://github.com/pingdotgg/t3code/tree/20a25f27097fd328270ea3b7a845a707da7b8166/apps/mobile/src/features/review), [Orca terminal](https://github.com/stablyai/orca/tree/1d8240fcc7794a2521809afab18ed146152e0ae7/mobile/src/terminal) and [GOAT 2 fleet](https://github.com/goat-si/goat/tree/a577131011d3105ca2d8063fe3b2497cd123938b/apps/mobile/src/features/fleet) | Pairing, photos, task files, notes, alerts and computer selection already have native surfaces. Live diffs need grant-filtered artifacts and revision IDs. Terminal, worktree, account and machine writes exceed the phone role. Keep them out of the phone adapter. |

## Dependencies and acceptance

| Step | Needs | Observable result |
| --- | --- | --- |
| A. Canvas and design review | Source comparison | Review compact and landscape states against the design guide and both native workspaces. Resolve blocking findings before code. |
| B. Coordinator and sample | A | Reuse protocol 16. A paired client pages tied timestamps without omissions, gets the right project and task state and sees supported capabilities. Legacy and sample clients remain usable. |
| C. Workspace and Conversation | A, B for live verification | Switch All projects → A → B → A. Drafts and photos return only to their owner. Find earlier text, clear the search, open a waiting card and handle its removal. |
| D. Pending text | B, C | Disconnect after pairing. Queue once, reconnect twice and observe one task in the original project. Changing home or losing access never forwards it. An ordinary draft stays unsent. |
| E. Task progress | B | Search, open a task, inspect current progress, steer or stop active work, and continue eligible work. Read-only and unsupported actions send nothing. |
| F. Integrated review | C, D, E | Run native scenarios and host tests, review the rendered flows and code, then record platform evidence and remaining journeys in [acceptance](acceptance.md). |

## Engine handoff

Keep the native `inf:` channels at the boundary. GOAT 2 has different identities and wire contracts. Its [board](https://github.com/goat-si/goat/blob/a577131011d3105ca2d8063fe3b2497cd123938b/crates/goat2-contracts/src/board.rs) scopes order to an epoch and derives authorship from the caller. Its [decision](https://github.com/goat-si/goat/blob/a577131011d3105ca2d8063fe3b2497cd123938b/crates/goat2-contracts/src/decision.rs) separates pending provider requests from durable decisions. Use stable task and revision IDs from the coordinator, re-read after authority changes and reject stale replies. Do not copy a GOAT session or trust a client-supplied author.

The current coordinator can project task titles, run notes and visible activity. A complete conversation needs durable turns with a project, stable ID, time, author, reply and deletion or withdrawal state. [Indexed history](https://github.com/goat-si/goat/blob/a577131011d3105ca2d8063fe3b2497cd123938b/crates/goat2-contracts/src/thread_search.rs) needs an explicit scope, bounded results and a way to distinguish incomplete indexing from no matches. Keep local search honest about loaded data.

Once a host owns an ask, editing, holding or reordering it requires a [queue revision](https://github.com/goat-si/goat/blob/a577131011d3105ca2d8063fe3b2497cd123938b/crates/goat2-contracts/src/queue.rs) and conflict handling. Removing a local entry cannot cancel remote work. Offline schedules, decisions and cross-authority replay need the [N10](product.md#n10) grant, expiry, revision and receipt checks on the live native path. Background alerts still require a deployed relay and OS credentials.
