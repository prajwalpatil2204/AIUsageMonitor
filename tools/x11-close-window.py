#!/usr/bin/env python3
"""Asks the window titled NAME to close, as a window manager does when the user
clicks its close button (a WM_DELETE_WINDOW message). For the Linux smoke test.
usage: x11-close-window.py NAME
"""
import sys

from Xlib import X, display
from Xlib.protocol import event

name = sys.argv[1]
d = display.Display()
root = d.screen().root


def find(window):
    try:
        if window.get_wm_name() == name:
            return window
        for child in window.query_tree().children:
            found = find(child)
            if found:
                return found
    except Exception:
        return None
    return None


target = find(root)
if target is None:
    sys.exit(f"no window named {name!r}")
protocols = d.intern_atom("WM_PROTOCOLS")
delete = d.intern_atom("WM_DELETE_WINDOW")
message = event.ClientMessage(window=target, client_type=protocols,
                              data=(32, [delete, X.CurrentTime, 0, 0, 0]))
target.send_event(message, event_mask=X.NoEventMask)
d.flush()
print(f"asked {name!r} to close")
