#!/usr/bin/env python3
"""Fail closed: every job the `ok` aggregator needs must have succeeded.

A job listed in ALLOW_SKIPPED may also be `skipped` (it runs only for some events).
Anything else - failure, cancelled, skipped, an empty or unknown result - fails.

Environment: NEEDS (the `toJSON(needs)` of the workflow), ALLOW_SKIPPED (comma list),
PR_ALLOW_SKIPPED (comma list; jobs gated by changed paths: on `pull_request` only these
may be skipped, never on any other event), EVENT_NAME (on `pull_request` ALLOW_SKIPPED does
not apply: the pull-request-only jobs must have run).
"""
import json
import os
import sys


def bad_jobs(needs, allow_skipped, event="", pr_allow_skipped=()):
    if event == "pull_request":
        # the pull-request-only jobs must have run; only path-gated jobs may be skipped
        allow_skipped = set(pr_allow_skipped)
    else:
        allow_skipped = set(allow_skipped)
    if not needs:
        return ["(no needed jobs)"]
    bad = []
    for name, job in needs.items():
        result = job.get("result")
        if result == "success" or (result == "skipped" and name in allow_skipped):
            continue
        bad.append(name)
    return bad


def main():
    try:
        needs = json.loads(os.environ["NEEDS"])
    except (KeyError, json.JSONDecodeError) as e:
        print(f"NEEDS must hold the JSON of the needs context: {e!r}", file=sys.stderr)
        return 1
    def names(var):
        return {n.strip() for n in os.environ.get(var, "").split(",") if n.strip()}

    allow = names("ALLOW_SKIPPED")
    for name, job in needs.items():
        print(f"{name}: {job.get('result')!r}")
    bad = bad_jobs(needs, allow, os.environ.get("EVENT_NAME", ""), names("PR_ALLOW_SKIPPED"))
    if bad:
        print("not successful: " + ", ".join(bad), file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
