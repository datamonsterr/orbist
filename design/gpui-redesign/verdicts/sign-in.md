# sign-in

Verdict: fail
Score: 68
Majors: 1
Desktop tree: `74bf055e02a284a03d15cac90a95b71d6515d61f`

1. Top of the content area: expected the orbit mark and "orbist" wordmark above the headline (board Stg-SignIn). Actual: no mark or wordmark. Major.
2. Overall composition: expected a standalone full-frame sign-in step. Actual: it renders as a modal card over the live workspace chrome (tab bar, toolbar keycaps, status bar). The card contents are readable, but the chrome competes with the first-run step. Minor.
3. Headline, body, GitHub, Google, Skip: expected optional sign-in with GitHub or Google plus Skip, "sign in later in Settings → Devices" (design.md First run row). Actual: all present. The body also says "Sign-in alone grants no device access. Agent logins stay separate", which matches the no-trust rule. Pass.
4. Skip: expected a quiet text row with an Esc keycap, subordinate to the two providers (board). Actual: Skip is a full bordered button the same weight as GitHub and Google. Minor.
5. Keycaps: Ctrl+1, Ctrl+2 and Esc replace the board's ⌘ glyphs. Correct on Linux. Not a defect.
6. Typography and colour: Space Grotesk, sentence case, hairline borders, no emoji. Pass.
