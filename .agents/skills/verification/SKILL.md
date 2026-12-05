---
name: verification
description: Use before claiming work is complete, fixed, passing, or ready for PR - requires running fresh verification commands and inspecting actual output, logs, and git diff before making any completion claim. Compatible with antigravity and opencode-ai.
---

# Verification Before Completion (Section 9 / Superpowers Adaptation)

## Overview

**Core principle:** Evidence before assertions, always.

## The Iron Law

```
NO COMPLETION CLAIMS WITHOUT FRESH VERIFICATION EVIDENCE
```

If you did not run the exact verification command in the current turn/session after your final edit, you cannot claim it passes.

## The 5-Step Gate Function

Before claiming any status, committing, or opening a PR:

1. **IDENTIFY:** Which exact command proves this claim?
2. **RUN:** Execute the full command (not a subset, not cached memory).
3. **READ:** Inspect the full output, exit code, and failure/skip counts.
4. **VERIFY:** Confirm the output matches the claim:
   - If NO: report the actual status and fix the gap.
   - If YES: state the claim together with the observed evidence.
5. **CLAIM:** Only now report completion or open the PR.

## Section 9 Verification Matrix

| Claim | Required Fresh Evidence | Not Sufficient |
|-------|-------------------------|----------------|
| Rust formatting clean | `cargo fmt --all -- --check` exits 0 | "Formatted earlier" |
| Rust lints clean | `cargo clippy -- -D warnings` exits 0 | `cargo check` only |
| Tests pass | `cargo test` (or `pytest` / `npm test`) shows 0 failures, 0 unexpected skips | "Should pass", partial run |
| Docker / Helm valid | `docker build` / `helm lint` exits 0 | Linter only |
| QA (`amaraki-qa`) healthy | `kubectl wait --for=condition=ready pod ... -n amaraki-qa` + `kubectl logs -n amaraki-qa ... --tail=200` shows 0 errors, 0 panics, 0 crashloops, 0 5xx | Pod Running without checking logs |
| QA cleaned up | `helm uninstall` / `kubectl delete` confirmed in `amaraki-qa` | Assumed cleaned |
| Anti-simplification / secrets | `git diff` reviewed; no removed tests/assertions, no hardcoded secrets | Unchecked `git commit -a` |
| Acceptance criteria met | Line-by-line check against issue criteria + `git status` / `git diff` | "Tests pass, done" |

## Red Flags — STOP and Re-Verify

- Using hedging words: *"should"*, *"probably"*, *"seems to"*, *"looks right"*.
- Expressing completion before running checks after the last edit.
- Trusting a subagent's `"success"` message without inspecting `git diff` and test output.
- Extrapolating from a single filtered test to the entire suite.

## Rationalization Prevention

| Excuse | Reality |
|--------|---------|
| "Only edited docs / markdown" | Still run repo CI (`cargo fmt --check`, `clippy`, `cargo test`, `git diff`) to prove zero regression. |
| "Tests passed before my last tweak" | Re-run after the final edit; stale evidence is invalid. |
| "Clippy passed so build is fine" | Run the full test suite and build. |
| "Subagent said it's done" | Independently verify `git diff` and command outputs. |
