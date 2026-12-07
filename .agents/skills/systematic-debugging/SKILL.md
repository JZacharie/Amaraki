---
name: systematic-debugging
description: Use when encountering any bug, CI failure, test failure, or unexpected behavior in Section 9 repos before proposing fixes
---

# Systematic Debugging

**Iron Law:** NO FIXES WITHOUT ROOT CAUSE INVESTIGATION FIRST. Random patches waste tokens and mask underlying failures.

## The Four Phases

Complete each phase before advancing to the next:

### 1. Root Cause Investigation
- **Read errors completely:** Inspect full compiler/Clippy diagnostics, stack traces, or `gh run view --log-failed` / `kubectl logs -n amaraki-qa --tail=200`.
- **Reproduce deterministically:** Run the exact failing command locally (`cargo test <name>`, `cargo clippy -- -D warnings`, `pytest -k <test>`).
- **Check recent changes:** Inspect `git diff`, recent commits, dependency bumps (`Cargo.lock`, `renovate`), or environment/RBAC drift.
- **Trace data flow:** Follow bad values backward to their origin rather than patching at the symptom site.

### 2. Pattern Analysis
- Compare failing code against working equivalents in the same repository.
- Verify all assumptions about contracts, types, environment variables, and K8s RBAC/NetworkPolicy boundaries.

### 3. Hypothesis and Testing
- Form a single explicit hypothesis: *"X fails because Y causes Z."*
- Test with the smallest reversible change; do not bundle multiple speculative fixes.
- Write or update a failing regression test **before** applying the fix.

### 4. Implementation & Verification
- Apply the minimal fix addressing the root cause.
- Re-run the full verification gate (`cargo fmt --all -- --check`, `cargo clippy -- -D warnings`, `cargo test`, and `amaraki-qa` if applicable).
- **3-Fix Circuit Breaker:** If 3 consecutive fix attempts fail, stop patching and escalate the architectural mismatch.
