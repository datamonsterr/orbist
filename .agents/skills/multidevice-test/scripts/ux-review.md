# Desktop UI/UX Review Checklist (Agent Judgment)

Compare desktop snapshots/screenshots from `J12` (`state/rounds/<ts>/evidence/`)
and live service interactions against `design/gpui-redesign/design.md` and
`docs/product.md` (`I02`, `N01`).

Log friction as `"kind": "ux"` entries in `round.json` -> `"findings"` (include
screenshot paths in `evidence`).

## Checklist

- [ ] **Main screen at rest (`design/gpui-redesign/design.md` § The main screen)**:
  - 40 px title bar (app mark, pinned Global tab, project tabs, add project, search, task board, Settings) and 28 px status bar (branch, computer, quota meters).
  - Both rails start collapsed to icon strips; stage shows active first mate, ring of crew, shelf of landed work, and one composer.
  - No extra chrome, no emoji, sentence case, deep-space void + single ice-cyan accent.
- [ ] **State language & reduced motion (§ The crew's state language)**:
  - Queued, Working (ember), Asking you (cyan beacon), Failed (lava diagonal), Landed (shelf with cyan tick) are distinguishable by place and shape alone without relying solely on colour or motion.
- [ ] **Notes & cards (§ Notes)**:
  - Four bands: head (agent pod, title, task key, verdict chip), glance (<= 4 numbers), one figure, action bar with main action bottom-right on a keycap.
  - Detail (diff, step log) stays collapsed until explicitly opened.
- [ ] **Panels & keyboard (§ Panels, I02)**:
  - One-line panel rows; counts shown as marks, not words; keycaps visible for main actions.
  - Keyboard navigation opens/dismisses card stack, search, Settings, task detail and restores focus on return.
  - `Ctrl+Tab` cycles Global and project tabs in MRU order without losing drafts.
- [ ] **Friction audit (file as `ux` issues)**:
  - Unclear or jargon-heavy error messages.
  - Dead ends (no obvious next action or recovery button).
  - Excess steps for common actions (pairing, account switch, device revoke).
  - Silent waits (no state cue when connecting, syncing, or failing over).
