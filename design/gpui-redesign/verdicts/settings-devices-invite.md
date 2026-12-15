# settings-devices-invite

Verdict: pass
Score: 85
Majors: 0
Desktop tree: `c847b9a97848c9fc53141f2e0435b71f180a708b`

Judged mainly against design.md Settings and Devices (the phone tile becomes the invite: QR, minutes left, addresses, Copy link, New code, Revoke) and against settings-devices. The board is worker-drawn.

1. Add a phone tile: QR, title "Add a phone", "Expires in 10 min", mono address 100.64.0.1:47624, and Copy link, New code and Revoke buttons are all present, in Space Grotesk and JetBrains Mono as expected. Severity: none.
2. Add a phone tile: only one address is shown; design.md says "the addresses a phone can be given by hand" (plural). Fine for one reachable address, but there is no sign of how more would list. Severity: minor.
3. Add a phone tile: Revoke wraps to a second row under Copy link and New code, as on the board. It uses a neutral outline; revoking is destructive but not marked lava. Matches the board. Severity: minor.
4. Add a phone tile: no keycap on Copy link or the other main actions, against the keyboard-first principle in design.md. The board has none either. Severity: minor.
5. Tile height: the Add a computer tile stretches to match the taller invite tile, and the page grows about 230px below it. Consistent with the other Settings tiles. Severity: minor.
6. Open device menu sits just above the invite title, close but not overlapping the content (the board overlaps). Menu icons are extra versus the board. Severity: minor.
7. Page anatomy otherwise identical to settings-devices: tab column with single accent Devices tab, banners, first mates, topology figure, device rows, connections, Tailscale. Severity: none.
