"""Fill a TokenPulse database with sample usage for screenshots.

Usage: python seed_sample.py <AIM_DATA_DIR> <migrations dir>

Applies the schema migrations the same way the app does, then writes a few
weeks of invented usage so every page has something to show. Only for CI
screenshots; never run this against a real data directory.
"""
import os
import random
import sqlite3
import sys
from datetime import datetime, timedelta, timezone

data_dir, migrations = sys.argv[1], sys.argv[2]
os.makedirs(data_dir, exist_ok=True)
db_path = os.path.join(data_dir, "tokenpulse.db")
if os.path.exists(db_path):
    os.remove(db_path)

MIGRATIONS = [
    (1, "init", "0001_init.sql"),
    (2, "indexes_rollups", "0002_indexes_rollups.sql"),
    (3, "overlay_compact", "0003_overlay_compact.sql"),
    (4, "via_tool", "0004_via_tool.sql"),
    (5, "cleanup", "0005_cleanup.sql"),
    (6, "opencode_account", "0006_opencode_account.sql"),
]
now = datetime.now(timezone.utc).replace(microsecond=0)

def iso(t):
    return t.strftime("%Y-%m-%dT%H:%M:%SZ")

db = sqlite3.connect(db_path)
db.execute("CREATE TABLE IF NOT EXISTS schema_migrations (version INTEGER PRIMARY KEY, name TEXT NOT NULL, applied_at TEXT NOT NULL)")
for version, name, file in MIGRATIONS:
    with open(os.path.join(migrations, file), encoding="utf-8") as f:
        db.executescript(f.read())
    db.execute("INSERT INTO schema_migrations VALUES (?,?,?)", (version, name, iso(now)))
db.commit()

providers = [
    ("anthropic", "Anthropic"),
    ("openai-codex", "OpenAI Codex"),
    ("opencode", "OpenCode"),
    ("openrouter", "OpenRouter"),
]
for pid, name in providers:
    db.execute("INSERT INTO providers VALUES (?,?,?,?,?)", (pid, name, "subscription", iso(now), iso(now)))

tools = [("claude-code", "Claude Code"), ("codex-cli", "Codex CLI"), ("opencode", "OpenCode")]
for tid, name in tools:
    db.execute("INSERT INTO ai_tools VALUES (?,?,?)", (tid, name, iso(now)))

# (provider, tool, model id, display name, family, price per million input tokens)
models = [
    ("anthropic", "claude-code", "claude-sonnet-4-5", "Claude Sonnet 4.5", "Claude", 3.0),
    ("anthropic", "claude-code", "claude-opus-4-1", "Claude Opus 4.1", "Claude", 15.0),
    ("anthropic", "claude-code", "claude-haiku-4-5", "Claude Haiku 4.5", "Claude", 1.0),
    ("openai-codex", "codex-cli", "gpt-5-codex", "GPT-5 Codex", "GPT", 1.25),
    ("openrouter", "opencode", "qwen3-coder", "Qwen3 Coder", "Qwen", 0.4),
    ("opencode", "opencode", "big-pickle", "Big Pickle (free)", "Free", 0.0),
]
for pid, tool, mid, label, family, _ in models:
    key = f"{pid}|{mid}"
    db.execute("INSERT INTO models VALUES (?,?,?,?,?,?,?,?,?)",
               (key, pid, mid, label, family, iso(now - timedelta(days=20)), iso(now), iso(now), iso(now)))

rng = random.Random(7)
projects = ["tokenpulse", "invoice-service", "docs-site", "mobile-app"]
sessions = {}
records = []
for day in range(20, -1, -1):
    for _ in range(rng.randint(3, 9)):
        pid, tool, mid, label, family, price = rng.choice(models)
        project = rng.choice(projects)
        sid = f"{tool}-{rng.randint(1000, 9999)}"
        ts = now - timedelta(days=day, minutes=rng.randint(0, 1400))
        inp = rng.randint(2_000, 90_000)
        out = rng.randint(300, 9_000)
        cache = rng.randint(0, 400_000)
        estimated = round((inp + cache * 0.1) / 1e6 * price + out / 1e6 * price * 5, 4)
        reported = round(estimated * 0.98, 4) if pid == "anthropic" and day < 5 else None
        records.append((
            f"{tool}:{sid}:{iso(ts)}:{mid}", tool, pid, mid, f"{pid}|{mid}", sid, None, project,
            iso(ts), inp, out, cache, 0, 0, reported, estimated,
            "reported" if reported is not None else ("estimated" if price else "unavailable"), iso(now),
        ))
        s = sessions.setdefault((tool, sid), {"project": project, "first": ts, "last": ts, "models": set()})
        s["first"] = min(s["first"], ts)
        s["last"] = max(s["last"], ts)
        s["models"].add(mid)

db.executemany("INSERT INTO usage_records (dedupe_key, tool_id, provider_id, model_id, model_key, session_id, request_id, project, ts, input_tokens, output_tokens, cache_read_tokens, cache_write_tokens, reasoning_tokens, reported_cost_usd, estimated_cost_usd, cost_source, collected_at) VALUES (?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)", records)
import json
for (tool, sid), s in sessions.items():
    db.execute("INSERT INTO usage_sessions VALUES (?,?,?,?,?,?,?,?,?,?,?)",
               (f"{tool}|{sid}", sid, tool, "anthropic" if tool == "claude-code" else "openai-codex",
                s["project"], None, iso(s["first"]), iso(s["last"]),
                json.dumps(sorted(s["models"])), iso(now), iso(now)))
db.commit()
db.close()
print(f"seeded {len(records)} requests in {len(sessions)} sessions at {db_path}")
