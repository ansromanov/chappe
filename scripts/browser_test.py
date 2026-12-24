#!/usr/bin/env python3
"""Opens every page of chappe-bus in a headless browser, with a filled and an empty
database, on a desktop and on a phone; the pages of the four sections also in the dark
theme and in Russian.

A page fails on a console error, a request answered with 4xx or 5xx, horizontal
scrolling, or no content. The list of pages comes from the router: a GET route that
this file does not know is a failure, so a new page cannot be forgotten.

    python3 scripts/browser_test.py [path/to/chappe-bus]

The data is made up and the server listens on 127.0.0.1 only. CHAPPE_BROWSER_CHANNEL
(for example `chrome`) picks an installed browser; unset, Playwright's own is used.
"""

import hashlib
import hmac
import json
import os
import re
import socket
import subprocess
import sys
import tempfile
import time
import urllib.error
import urllib.request
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
SRC = ROOT / "crates" / "chappe-bus" / "src"
WIDTHS = (1440, 390)

# GET routes that are not pages: assets, streams, JSON and the fragments the script fetches.
NOT_PAGES = {
    "/app.css",
    "/app.js",
    "/board",
    "/dash.css",
    "/dash.js",
    "/events",
    "/healthz",
    # The page of `github-app create`, served by the command on this machine, not by the service.
    "/created",
    # The Prometheus listener, a port of its own.
    "/metrics",
    "/hosts.json",
    "/tasks.json",
    "/nav",
    "/p/{project}/people",
    "/p/{project}/{topic}/messages",
}

# The address of each page, filled in from the seeded data; None: no such page in an empty
# database.
PAGES = {
    "/": ("/", "/"),
    "/live": ("/live", "/live"),
    "/sessions": ("/sessions", "/sessions"),
    "/notifications": ("/notifications", "/notifications"),
    "/stats": ("/stats", "/stats"),
    "/hosts": ("/hosts", "/hosts"),
    "/tasks": ("/tasks", "/tasks"),
    "/tasks/{project}": ("/tasks/demo", "/tasks/all"),
    "/r/{project}": ("/r/demo", "/r/all"),
    "/p/{project}": ("/p/demo", "/p/all"),
    "/p/{project}/{topic}": ("/p/demo/general", "/p/all/general"),
    "/m/{id}": ("/m/{message}", None),
    "/t/{id}": ("/t/{message}", None),
    "/s/{handle}": ("/s/{handle}", None),
}

# The pages of the four sections: two languages and two themes.
SECTIONS = ("/", "/live", "/sessions", "/stats")

# A route and its first method. The agent interface and the webhooks are not the owner's.
ROUTE = re.compile(r'\.route\(\s*"([^"]+)",\s*(\w+)\b')

TOKENS = {name: f"{name.replace('.', '-')}-" + "x" * 40 for name in ("host-a.claude", "host-b.codex", "host-a.host")}
SECRET = "made-up-webhook-secret"


PRICES = {
    "currency": "EUR",
    "accounts": {
        "0123456789abcdef": {"label": "main account", "monthly": [{"from": "2020-01-01", "price": 100}]},
        "fedcba9876543210": {"label": "second account", "monthly": [{"from": "2020-01-01", "price": 20}]},
        "1111222233334444": {"label": "spare account", "monthly": [{"from": "2020-01-01", "price": 20}]},
    },
}


# The ids of the tools' own sessions, so that usage is of registered sessions.
RUNS = [f"00000000-0000-4000-8000-00000000000{n}" for n in (1, 2, 3)]


def usage_report(now, sessions):
    """A week of made-up usage of two accounts, with a fresh and a stale limit."""
    rows = []
    for day in range(7):
        for number, (session, account, tool, project, size) in enumerate(sessions):
            rows.append(
                {
                    "account": account,
                    "tool": tool,
                    "project": project,
                    "session": session,
                    "subagent": "helper" if number == 0 and day % 2 else "",
                    "model": "claude-sonnet-5" if tool == "claude" else "gpt-5",
                    "at": now - day * 86_400 - 3600,
                    "input": size * (day + 1) * 100,
                    "cache_read": size * (8 - day) * 9000,
                    "cache_write": size * 300,
                    "output": size * (day + 2) * 120,
                    "calls": 4 + day,
                    "direct": (day + number) % 4,
                }
            )
    limit = lambda account, window, used, age: {
        "account": account,
        "tool": "claude",
        "window": window,
        "used_permille": used,
        "resets_at": now + 3 * 86_400,
        "observed_at": now - age,
    }
    return {
        "version": 1,
        "accounts": [
            {"account": "0123456789abcdef", "tool": "claude", "plan": "max"},
            {"account": "fedcba9876543210", "tool": "codex", "plan": "plus"},
        ],
        "rows": rows,
        "limits": [
            limit("0123456789abcdef", "seven_day", 960, 120),
            limit("1111222233334444", "seven_day", 200, 120),
            limit("0123456789abcdef", "five_hour", 310, 3 * 3600),
        ],
    }


def router_pages():
    """The GET routes of the router that are pages or unknown."""
    found = set()
    for path in SRC.rglob("*.rs"):
        if "test" in path.name or path.parent.name == "tests":
            continue
        for route, method in ROUTE.findall(path.read_text(encoding="utf-8")):
            if method == "get" and not route.startswith("/v1/"):
                found.add(route)
    return found - NOT_PAGES


class Server:
    def __init__(self, binary, work):
        with socket.socket() as s:
            s.bind(("127.0.0.1", 0))
            port = s.getsockname()[1]
        self.base = f"http://127.0.0.1:{port}"
        tokens = work / "tokens"
        tokens.mkdir(parents=True)
        for name, token in TOKENS.items():
            (tokens / name).write_text(token, encoding="utf-8")
        # Only what the server needs: nothing of the caller's CHAPPE_* settings.
        env = {k: v for k, v in os.environ.items() if not k.startswith("CHAPPE_")}
        env.update(
            CHAPPE_LISTEN=f"127.0.0.1:{port}",
            CHAPPE_DB=str(work / "bus.db"),
            CHAPPE_TOKENS_DIR=str(tokens),
            CHAPPE_PROJECTS="all",
            CHAPPE_WEBHOOK_SECRET=SECRET,
            CHAPPE_EXPECTED_MACHINES="host-z",
            CHAPPE_TEST_PROJECTS="probe",
            CHAPPE_USAGE="on",
            CHAPPE_USAGE_FILE=str(work / "prices.json"),
        )
        (work / "prices.json").write_text(json.dumps(PRICES), encoding="utf-8")
        self.log = open(work / "server.log", "w", encoding="utf-8")
        self.process = subprocess.Popen([str(binary)], env=env, stdout=self.log, stderr=self.log)
        for _ in range(100):
            try:
                urllib.request.urlopen(self.base + "/healthz", timeout=1)
                return
            except (urllib.error.URLError, ConnectionError):
                time.sleep(0.1)
        self.stop()
        raise SystemExit("chappe-bus did not start: " + (work / "server.log").read_text(encoding="utf-8"))

    def stop(self):
        self.process.terminate()
        self.process.wait(timeout=10)
        self.log.close()

    def post(self, path, body, token=None, headers=None):
        data = json.dumps(body).encode()
        request = urllib.request.Request(self.base + path, data=data, method="POST")
        request.add_header("content-type", "application/json")
        if token:
            request.add_header("authorization", f"Bearer {TOKENS[token]}")
        for name, value in (headers or {}).items():
            request.add_header(name, value)
        try:
            with urllib.request.urlopen(request, timeout=10) as response:
                raw = response.read()
        except urllib.error.HTTPError as e:
            raise SystemExit(f"seeding {path}: {e.code} {e.read().decode()}") from e
        return json.loads(raw) if raw.strip() else None

    def webhook(self, delivery, event, payload):
        body = json.dumps(payload).encode()
        signature = "sha256=" + hmac.new(SECRET.encode(), body, hashlib.sha256).hexdigest()
        request = urllib.request.Request(self.base + "/hooks/github", data=body, method="POST")
        for name, value in (
            ("content-type", "application/json"),
            ("x-github-delivery", delivery),
            ("x-github-event", event),
            ("x-hub-signature-256", signature),
        ):
            request.add_header(name, value)
        urllib.request.urlopen(request, timeout=10).close()


def seed(server):
    """Made-up sessions, messages, a failing machine and an issue, with long names."""

    def register(token, **body):
        return server.post("/v1/sessions", body, token)["handle"]

    builder = register(
        "host-a.claude",
        roles=["browser"],
        project="demo",
        name="A session with a rather long name and an agent",
        branch="feat/a-very-long-branch-name-that-does-not-break-anywhere-by-itself-0123456789",
        session_id=RUNS[0],
        worktree="/made/up/worktrees/demo-long",
    )
    audio = register("host-b.codex", roles=["audio"], project="demo", branch="main", session_id=RUNS[2])
    for agent in ("a1", "a2"):
        server.post("/v1/subagents", {"handle": builder, "agent": agent}, "host-a.claude")
    server.post(
        "/v1/inbox",
        {
            "handle": builder,
            "activity": {
                "tool": "Bash",
                "command": "cargo test --manifest-path /made/up/worktrees/demo-long/Cargo.toml",
                "turn_start": True,
                "repo": "forge.example/acme/demo",
            },
        },
        "host-a.claude",
    )
    ask = server.post(
        "/v1/messages",
        {
            "handle": builder,
            "kind": "ask",
            "to": "@audio",
            "what": "check the sound " + "with-a-long-unbroken-word-" * 5,
            "why": "the driver changed",
            "expect": "works or not",
            "by": "30m",
            "link": "https://forge.example/acme/demo/issues/1",
        },
        "host-a.claude",
    )
    server.post("/v1/inbox", {"handle": audio}, "host-b.codex")
    server.post(
        "/v1/messages",
        {"handle": audio, "kind": "answer", "ask": ask["id"], "result": "it works"},
        "host-b.codex",
    )
    server.post(
        "/v1/host/claim",
        {
            "running": {},
            "host": {
                "version": "1.0.0",
                "os": "linux",
                "served_tools": ["claude"],
                "tools": {"claude": {"binary_found": False}},
                "checks": [{"name": "wait_hook", "ok": False, "detail": "no settings file at /made/up/settings.json"}],
            },
        },
        "host-a.host",
    )
    server.webhook(
        "delivery-1",
        "issues",
        {
            "action": "opened",
            "issue": {"number": 1, "title": "A made-up issue with a long title " * 3, "state": "open", "labels": []},
            "repository": {"full_name": "acme/demo"},
        },
    )
    crowd = [
        register("host-a.claude", roles=["architect"], project="web", name="Architect", branch="main", session_id=RUNS[1]),
        register("host-a.claude", roles=["coordinator"], project="docs", name="Coordinator", branch="main"),
    ]
    server.post(
        "/v1/messages",
        {"handle": crowd[0], "kind": "owner", "topic": "general", "what": "keep the old database or the new one?", "why": "the work waits", "expect": "a name"},
        "host-a.claude",
    )
    server.post(
        "/v1/messages",
        {"handle": crowd[1], "kind": "ask", "to": crowd[0], "what": "take the next task", "why": "the queue is empty", "expect": "yes", "by": "30m"},
        "host-a.claude",
    )
    server.post(
        "/v1/leases",
        {"handle": builder, "resource": "host:host-a", "mode": "exclusive", "for": "1h"},
        "host-a.claude",
    )
    server.webhook(
        "delivery-2",
        "pull_request",
        {
            "action": "opened",
            "pull_request": {"number": 7, "title": "A made-up change", "state": "open", "merged": False, "head": {"ref": "main", "sha": "0" * 40}, "base": {"ref": "main"}},
            "repository": {"full_name": "acme/web", "default_branch": "main"},
        },
    )
    now = int(time.time())
    server.post(
        "/v1/host/usage",
        usage_report(
            now,
            [
                (RUNS[0], "0123456789abcdef", "claude", "demo", 9),
                (RUNS[1], "0123456789abcdef", "claude", "web", 4),
                (RUNS[2], "fedcba9876543210", "codex", "docs", 2),
            ],
        ),
        "host-a.host",
    )
    return {"message": ask["id"], "handle": builder, "audio": audio}


def problems_of(page, url, base):
    """What is wrong with the page at `url`."""
    found = []
    page.on("console", lambda m: m.type == "error" and found.append(f"console: {m.text}"))
    page.on("pageerror", lambda e: found.append(f"script: {e}"))
    page.on("response", lambda r: r.status >= 400 and found.append(f"HTTP {r.status}: {r.url[len(base):]}"))
    page.goto(base + url, wait_until="load")
    # The script fetches its parts again once the event stream is open.
    page.wait_for_timeout(700)
    wide = page.evaluate(
        """() => {
            const found = [];
            const root = document.documentElement;
            if (root.scrollWidth > root.clientWidth) found.push('the page, by ' + (root.scrollWidth - root.clientWidth));
            document.querySelectorAll('body *').forEach((el) => {
                const x = getComputedStyle(el).overflowX;
                if ((x === 'auto' || x === 'scroll') && el.scrollWidth > el.clientWidth + 1) {
                    found.push((el.id || el.className || el.tagName) + ', by ' + (el.scrollWidth - el.clientWidth));
                }
            });
            return found;
        }"""
    )
    found += [f"horizontal scrolling: {w}" for w in wide]
    content = page.evaluate(
        "() => [...document.querySelectorAll('.main .scroll, .main .chat, #view')].map((e) => e.innerText).join('').trim()"
    )
    if not content:
        found.append("no content")
    return found


def updates_itself(browser, server, data):
    """A message posted while the page of a session or of a thread is open appears on it."""
    found = []
    for number, url in enumerate((f"/s/{data['handle']}", f"/t/{data['message']}")):
        page = browser.new_page()
        page.goto(server.base + url, wait_until="load")
        page.wait_for_timeout(500)
        word = f"fresh-word-{number}"
        if url.startswith("/s/"):
            path, form = f"{url}/post", f"text={word}"
        else:
            path, form = f"{url}/reply", f"text={word}"
        request = urllib.request.Request(server.base + path, data=form.encode(), method="POST")
        urllib.request.urlopen(request, timeout=10).close()
        try:
            page.wait_for_function(
                "(w) => (document.getElementById('messages') || {}).innerText?.includes(w)", arg=word, timeout=5000
            )
        except Exception:  # the timeout of Playwright
            found.append(f"{url} does not show a new message without a reload")
        page.close()
    return found


def refreshes_itself(browser, server, data):
    """A message written while the live view is open appears on it without a reload."""
    page = browser.new_page()
    page.goto(server.base + "/live", wait_until="load")
    page.wait_for_timeout(500)
    server.post(
        "/v1/messages",
        {"handle": data["audio"], "kind": "announce", "what": "live-word-1", "why": "w", "link": "https://forge.example/acme/demo/issues/1"},
        "host-b.codex",
    )
    try:
        page.wait_for_function("() => document.getElementById('stream').innerText.includes('live-word-1')", timeout=8000)
    except Exception:  # the timeout of Playwright
        return ["/live does not show a new message without a reload"]
    finally:
        page.close()
    return []


def main():
    from playwright.sync_api import sync_playwright

    binary = Path(sys.argv[1] if len(sys.argv) > 1 else ROOT / "target" / "debug" / "chappe-bus").resolve()
    unknown = router_pages() ^ set(PAGES)
    failures = [f"the router and PAGES differ, add the page to scripts/browser_test.py: {sorted(unknown)}"] if unknown else []
    with tempfile.TemporaryDirectory(prefix="chappe-browser-") as work, sync_playwright() as playwright:
        channel = os.environ.get("CHAPPE_BROWSER_CHANNEL") or None
        browser = playwright.chromium.launch(channel=channel)
        for filled in (False, True):
            server = Server(binary, Path(work) / str(filled))
            try:
                data = seed(server) if filled else {}
                for width in WIDTHS:
                    for route, urls in sorted(PAGES.items()):
                        url = urls[0 if filled else 1]
                        if url is None:
                            continue
                        url = url.format(**data)
                        looks = [("light", "en-US")]
                        if route in SECTIONS:
                            looks += [("dark", "ru-RU")]
                        for theme, locale in looks:
                            context = browser.new_context(
                                viewport={"width": width, "height": 844}, color_scheme=theme, locale=locale
                            )
                            name = f"{'filled' if filled else 'empty'} {width}px {theme} {locale} {route}"
                            failures += [f"{name}: {p}" for p in problems_of(context.new_page(), url, server.base)]
                            context.close()
                if filled:
                    failures += updates_itself(browser, server, data)
                    failures += refreshes_itself(browser, server, data)
            finally:
                server.stop()
        browser.close()
    for failure in failures:
        print(failure)
    print(f"browser test: {len(failures)} problem(s)")
    return 1 if failures else 0


if __name__ == "__main__":
    sys.exit(main())
