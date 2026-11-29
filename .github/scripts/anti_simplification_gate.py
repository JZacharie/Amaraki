#!/usr/bin/env python3
"""Slack anti-simplification gate for Section 9 repositories (Wave 4 — Amaraki #7, jo3 #99).

Detects removal of capabilities (routes, public handlers/functions, tests, agents) in a git diff
against `main` and blocks merge unless approved by Joseph via Slack / PR label.
"""
import json
import os
import re
import subprocess
import sys
import urllib.request
from dataclasses import dataclass, asdict
from typing import List

REMOVAL_PATTERNS = [
    ("route", re.compile(r"^-\s*\.route\(")),
    ("pub_fn", re.compile(r"^-\s*pub\s+(?:async\s+)?fn\s+([a-zA-Z0-9_]+)")),
    ("test_fn", re.compile(r"^-\s*#\[(?:tokio::)?test\]")),
    ("agent_def", re.compile(r"^-\s*(?:agent_name|\"name\")\s*:\s*\"([a-zA-Z0-9_-]+)\"")),
]


@dataclass
class CapabilityRemoval:
    kind: str
    file: str
    line: str


def analyze_diff(diff_text: str) -> List[CapabilityRemoval]:
    removals: List[CapabilityRemoval] = []
    current_file = "<unknown>"
    added_lines = set()

    for raw in diff_text.splitlines():
        if raw.startswith("+") and not raw.startswith("+++"):
            added_lines.add(raw[1:].strip())

    for raw in diff_text.splitlines():
        if raw.startswith("--- a/"):
            current_file = raw[6:]
            continue
        if not raw.startswith("-") or raw.startswith("---"):
            continue
        stripped = raw[1:].strip()
        # Ignore pure refactors/moves where the exact signature still exists as an added line
        if stripped in added_lines:
            continue
        for kind, pat in REMOVAL_PATTERNS:
            if pat.search(raw):
                removals.append(CapabilityRemoval(kind=kind, file=current_file, line=stripped))
                break

    return removals


def notify_slack(webhook_url: str, repo: str, pr_ref: str, removals: List[CapabilityRemoval]) -> None:
    lines = "\n".join(f"• `{r.kind}` dans `{r.file}`: `{r.line[:100]}`" for r in removals[:10])
    payload = {
        "text": f"🛑 *Section 9 Anti-Simplification Gate* — Suppression de capacité détectée sur `{repo}` ({pr_ref})",
        "blocks": [
            {
                "type": "section",
                "text": {
                    "type": "mrkdwn",
                    "text": (
                        f"🛑 *Anti-Simplification Gate ({repo})*\n"
                        f"PR: `{pr_ref}` — {len(removals)} suppression(s) détectée(s):\n{lines}\n\n"
                        "Ajoutez le label `approved-by-joseph` sur la PR ou approuvez via Slack pour débloquer."
                    ),
                },
            }
        ],
    }
    req = urllib.request.Request(
        webhook_url,
        data=json.dumps(payload).encode("utf-8"),
        headers={"Content-Type": "application/json"},
        method="POST",
    )
    with urllib.request.urlopen(req, timeout=10) as resp:
        if resp.status >= 300:
            raise RuntimeError(f"Slack webhook returned HTTP {resp.status}")


def main() -> int:
    base_ref = os.environ.get("BASE_REF", "origin/main")
    repo = os.environ.get("GITHUB_REPOSITORY", "JZacharie/Amaraki")
    pr_ref = os.environ.get("GITHUB_REF", "local")
    approved = os.environ.get("JOSEPH_APPROVED", "false").lower() == "true"

    diff = subprocess.check_output(["git", "diff", f"{base_ref}...HEAD"], text=True, errors="replace")
    removals = analyze_diff(diff)

    if not removals:
        print("✅ Anti-simplification gate: aucune suppression de capacité détectée.")
        return 0

    print(f"⚠️ {len(removals)} suppression(s) potentielle(s) détectée(s):")
    for r in removals:
        print(json.dumps(asdict(r), ensure_ascii=False))

    webhook = os.environ.get("SLACK_WEBHOOK_URL", "").strip()
    if webhook:
        try:
            notify_slack(webhook, repo, pr_ref, removals)
        except Exception as exc:
            print(f"⚠️ Notification Slack échouée: {exc}", file=sys.stderr)

    if approved:
        print("✅ Approbation explicite de Joseph détectée (`approved-by-joseph`). Merge autorisé.")
        return 0

    print("❌ Merge bloqué : règle non-régression Section 9 (approbation Slack de Joseph requise).")
    return 1


if __name__ == "__main__":
    sys.exit(main())
