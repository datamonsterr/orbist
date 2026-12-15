# settings-devices-invite

Verdict: fail
Score: 62
Majors: 1
Desktop tree: `a0223774c87a7c4745386b4d4b823436794a3317`

Judged mainly against design.md Settings > Devices (invite tile: QR, minutes left, addresses, Copy link Alt+C, New code Alt+N, Revoke Alt+X in lava) and settings-devices. The board is worker-drawn.

1. "Add a phone" tile, bottom right of the device section: the button stack (Copy link, New code, Revoke) is taller than the tile, so Revoke Alt+X sits outside the tile's bottom border, level with the "Connections from other devices" label. The tile has not grown to fit its content, and in the sibling capture the tile height is the same as the plain tile. The board draws the tile tall enough to contain all three buttons. Severity: major.
2. Same tile: the device row menu overlaps the tile and covers the title ("Add a ph...") and "Expires in..." text; the board overlaps the tile less and keeps the title legible. Menu positioning probably follows the open row, but the title and expiry are unreadable in the capture. Severity: minor.
3. Same tile: the address 100.64.0.1:47624 is in JetBrains Mono and Alt keycaps are in mono; Revoke is lava with Alt+X. Previous items 3 and 4 (Revoke neutral, no keycaps) remain fixed. Severity: none.
4. Previous item 2 (single address): sample data has one address, so listing every address cannot be seen; not verifiable. Severity: none.
5. Previous item 5 (tile height): worse than before; the sibling "Add a computer" tile is the shorter size and the invite tile is not stretched to its content (see item 1). Severity: covered by item 1.
6. Previous item 6 (menu icons): fixed; menu rows have no leading icons, matching the board. The menu still lands on the invite tile rather than clear of it. Severity: minor.
7. QR sits at the tile's left, vertically aligned to the stack's top, which matches the board. Severity: none.
8. Rest of the page matches settings-devices; the update and stalled banners are absent from the board but sample-data differences. Tokens, hairlines, sentence case and no emoji are correct. Severity: none.
