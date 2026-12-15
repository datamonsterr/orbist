# settings-devices-invite

Verdict: pass
Score: 91
Majors: 0
Desktop tree: `1cc7ad89d498ff4475713475b15e45391c6b455b`

Judged mainly against design.md Settings and Devices (invite tile: QR, minutes left, every reachable address, Copy link Alt+C, New code Alt+N, Revoke Alt+X in lava) and against settings-devices. The board is worker-drawn.

Previous verdict items:
- Item 2 (single address): the tile lists the addresses the service reports; sample data has one (100.64.0.1:47624) in JetBrains Mono, so plural listing cannot be seen here. Not verifiable, not a defect. Severity: none.
- Item 3 (Revoke neutral): fixed. Revoke is lava text with an Alt+X keycap. Severity: none.
- Item 4 (no keycaps): fixed. Copy link Alt+C, New code Alt+N and Revoke Alt+X all carry keycaps in mono, matching design.md Devices. Severity: none.
- Item 5 (tile height): still present. The Add a computer tile stretches to the invite tile height with its label centred; consistent with other Settings tiles. Severity: minor.
- Item 6 (device menu): still sits just above the "Add a phone" title without overlapping it (the board overlaps); menu rows have leading icons the board lacks. Severity: minor.

1. Add a phone tile (right half, below device rows): QR, title in Space Grotesk, "Expires in 10 min" muted, address in mono, three buttons stacked in a column with Revoke on the third row. Board has the same stack. Present and correct. Severity: none.
2. Add a phone tile: the QR is vertically centred while the text column is top-aligned and the button stack runs to the tile bottom; slight imbalance versus the board, which keeps the QR top-left. Severity: minor.
3. Frame bottom: the taller invite pushes the Tailscale card below the 1580px frame, so the capture ends at its section label; the board shows the card. A frame-height effect of the tile growth, not a layout defect. Severity: minor.
4. Page anatomy otherwise matches settings-devices: tab column with single accent Devices tab, update and stalled-move banners, first mates, topology figure, device rows, connections list. Hairlines, void and ember/lava tokens correct, sentence case, no emoji. Severity: none.
