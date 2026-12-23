# Dead ends

- Blamed leaked notification waits on `handle_action` using a second D-Bus connection: a probe showed it returns as soon as the popup is closed (`NotificationClosed` is broadcast). The waits last because KDE sent no close signal for expired popups from a live sender in a 58 s watch.
- Ran the app headless with `XDG_DATA_HOME` under the Claude scratchpad (`/tmp/claude-1000/s/<id>/scratchpad/...`): it fails with "session path is too long for a Unix socket; choose a shorter directory" and leaves an `lc serve` behind. Use a short root such as `/tmp/claude-1000/lx/d`.
- Filled in a depth-1 clone's history with `git fetch --unshallow`: 35.3 s for git/git from GitHub, against 10.0 s to fetch everything into an empty repository and 1.1 s to adopt its packs. The server computes a pack for the first and has one ready for the second.
- Took buttons past x=1277 for dead in a 1400 px window under Xvfb: xdotool's pointer never reached the app beyond that, though it moved on the screen. Keep the window at 1270 px or less.
- Wrapped long tooltip text with `max_w` and a smaller available width in `layout_as_root`: still one 380x34 px line running out of the bubble. A flex row without a set width keeps its one-line width; set `w` and lay out again.
