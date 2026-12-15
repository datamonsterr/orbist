# settings-device-health

Verdict: fail
Score: 72
Majors: 1
Desktop tree: `74bf055e02a284a03d15cac90a95b71d6515d61f`

Judged against Set-DeviceHealth and design.md "Machines and agent settings" (capacity, power, applied revision, links back to setup and work; smart wake and smart sleep opt-in, both off).

1. History list: "Build finished" is a bare line ("14:29 · Build finished"). The board adds the project and card ("Moonrise / Star chart") as a link back to work; design.md requires links back to setup and work. Only the setup link (Open session) exists. Severity: major.
2. Page header: the board has a "Settings / Devices" breadcrumb in ice-cyan with Esc and a subtitle "Worker · Moonrise · Connected over Tailscale". The capture shows a "Devices" back link, and the subtitle is only "Up to date" (no role, no connection). Severity: minor.
3. Health card: the board lists Available (Balanced, plugged in; agents and builds), Memory, Configuration applied as icon rows. The capture uses a two-column label and value grid with no icons, no Available headline and no "Matches the workspace template" line. Values are all present (contact, connection, rev 12, power, memory, agents, builds, recommendation). Severity: minor.
4. Power card: Smart wake and Smart sleep toggles, both off, with explanations, under "POWER · OFF BY DEFAULT". Matches. Descriptions are generic where the board names the computer; side by side rather than stacked. Severity: minor.
5. History: section label lacks "· today"; "Machine setup" row says "Environment agent" without "complete" and "5 of 5 steps"; Open session is ice-cyan with an Enter keycap where the board is neutral with an Enter keycap. Severity: minor.
6. Typography (Space Grotesk words, JetBrains Mono values), sentence case, hairlines and void background hold; no emoji. Severity: none.
