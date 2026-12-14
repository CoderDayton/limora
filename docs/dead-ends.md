# Dead ends

- Blamed leaked notification waits on `handle_action` using a second D-Bus connection: a probe showed it returns as soon as the popup is closed (`NotificationClosed` is broadcast). The waits last because KDE sent no close signal for expired popups from a live sender in a 58 s watch.
