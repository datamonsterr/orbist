# card-machine-setup

Verdict: fail
Score: 55
Majors: 3
Desktop tree: `74bf055e02a284a03d15cac90a95b71d6515d61f`

1. Whole frame, first state: expected the "Add a computer" frame with the Lumen target and pairing phrase, Template and Role rows, and a keycapped "Pair and set up" (board Crd-MachineSetup; design.md Machines and agent settings). Actual: absent. The capture shows only the session record page. Major.
2. Session card header: expected an agent icon, "ENV-12 · First Mate → Environment agent" in mono, and an Attention badge for the blocker (board; "only a blocker brings the card forward"). Actual: no icon and no Attention badge. ENV-12 sits on its own line and First Mate → Environment agent is a page subtitle. The blocker state is signalled only by the cyan segment and label. Major.
3. Card footer: expected "View record" next to "Show sign-in steps" (board). Actual: only "Show sign-in steps". Major.
4. Step track: expected a solid track for done steps, a dashed cyan active segment and a dotted pending segment so state is readable without colour (board; design.md state cues). Actual: all segments are solid. The active one differs only by cyan colour. Done steps carry a check and the pending Verify step is the same grey. Minor, and borderline major.
5. Body copy: expected "Sign in to Codex on studio-mac... Your login stays on studio-mac" so credentials are visibly kept off the record (design.md). Actual: "Sign in on studio-mac to run assigned tasks. Verification follows automatically." The credential assurance and the named agent are missing. Minor.
6. Show sign-in steps button: it is a full-width bar glued to the card bottom with no inset, so it overlaps the card hairline. It has a cyan label and Enter keycap, but it is not an inset primary button as on the board. Minor.
7. Layout: the title is duplicated (page H1 and card title) and about half the frame is empty. Minor.
