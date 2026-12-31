"""Prints the shape of Continue's saved chat sessions, without the chat text:
which keys exist and where the token counts are. Used by the Continue check in CI,
to confirm that the Continue reader matches the files the real CLI writes.
"""

import json
import os
import pathlib
import sys


def shape(value, depth=0):
    if isinstance(value, dict):
        return {key: shape(item, depth + 1) for key, item in value.items()} if depth < 4 else "{...}"
    if isinstance(value, list):
        return [f"{len(value)} item(s)", shape(value[0], depth + 1)] if value and depth < 4 else f"{len(value)} item(s)"
    if isinstance(value, str):
        return f"text({len(value)} chars)"
    return value


def main() -> int:
    home = pathlib.Path(os.environ.get("CONTINUE_GLOBAL_DIR") or pathlib.Path.home() / ".continue")
    sessions = home / "sessions"
    files = sorted(sessions.glob("*.json")) if sessions.is_dir() else []
    print(f"sessions folder: {sessions} (exists: {sessions.is_dir()})")
    print(f"session files: {[f.name for f in files]}")
    if not files:
        return 1
    for file in files:
        if file.name == "sessions.json":
            continue
        session = json.loads(file.read_text(encoding="utf-8"))
        print(f"\n== {file.name}")
        print("top-level keys:", sorted(session.keys()))
        print("session usage:", json.dumps(session.get("usage"), sort_keys=True))
        history = session.get("history", [])
        print(f"history items: {len(history)}")
        for position, item in enumerate(history):
            message = item.get("message", {})
            print(f"  [{position}] role={message.get('role')} keys={sorted(message.keys())}")
            if "usage" in message:
                print(f"      message usage: {json.dumps(message['usage'], sort_keys=True)}")
        print("shape of first item:", json.dumps(shape(history[0]) if history else None, indent=1)[:1500])
    return 0


if __name__ == "__main__":
    sys.exit(main())
