# Dead ends

- Blamed leaked notification waits on `handle_action` using a second D-Bus connection: a probe showed it returns as soon as the popup is closed (`NotificationClosed` is broadcast). The waits last because KDE sent no close signal for expired popups from a live sender in a 58 s watch.
- Ran the app headless with `XDG_DATA_HOME` under the Claude scratchpad (`/tmp/claude-1000/s/<id>/scratchpad/...`): it fails with "session path is too long for a Unix socket; choose a shorter directory" and leaves an `lc serve` behind. Use a short root such as `/tmp/claude-1000/lx/d`.
