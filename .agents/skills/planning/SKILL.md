---
name: planning
description: Use when you have a spec, issue, or multi-step requirement before writing code - breaks work into bite-sized, independently verifiable tasks with exact file paths, interface contracts, TDD steps, and Section 9 QA gates. Compatible with antigravity and opencode-ai.
---

# Planning (Section 9 / Superpowers Adaptation)

## Overview

Write implementation plans as concrete, bite-sized vertical slices so any engineer or coding agent (`antigravity`, `opencode-ai`) can execute each task unambiguously without guessing file paths, signatures, or verification commands.

**Core principles:** DRY, YAGNI, TDD (Red-Green-Refactor), small focused diffs, and explicit verification at every step.

**Announce at start:** State briefly that you are using the `planning` skill to structure the implementation plan.

## When to Use

- Multi-file features, bug fixes, or refactors with non-trivial dependencies.
- Any GitHub issue (`status/ready` -> `status/in-progress`) requiring code + tests + QA validation.
- **Skip** for trivial 1-file typo/config edits where the change and test are obvious.

## Scope & File Mapping (Before Defining Tasks)

1. **Scope check:** If the issue spans independent subsystems, split into separate vertical slices so each slice produces working, testable software on its own.
2. **File map:** List every file to create or modify and its single responsibility:
   - Prefer small, cohesive modules over monolithic edits.
   - Follow existing repository conventions (e.g., `src/routes/*.rs`, `docs/*.md`, `.agents/skills/<name>/SKILL.md`).
3. **Right-size tasks:** A task is the smallest unit that carries its own test cycle and can be reviewed independently. Fold configuration/wiring into the task that needs it.

## Plan Structure

Every plan should include:

1. **Goal & Constraints:** One-sentence goal, tech stack, and hard constraints (Section 9 rules, CI gates, compatibility with `antigravity` / `opencode-ai`).
2. **Review Focus (Failure Modes):** List the 3–5 edge cases or failure modes most likely to break in production (e.g., empty inputs, auth bypass, concurrent access, missing env vars, QA pod crashloop) and bind each one to a specific task's test.
3. **Ordered Tasks:** Each task uses this template:

```markdown
### Task N: [Component / Slice Name]

**Files:**
- Create: `exact/path/to/new_file`
- Modify: `exact/path/to/existing_file`
- Test: `exact/path/to/test_file`

**Interfaces:**
- Consumes: [exact function/struct/API signatures from prior tasks]
- Produces: [exact signatures/endpoints this task exposes]

- [ ] **Step 1: Write the failing test** (exact test name and assertions)
- [ ] **Step 2: Run test to verify it fails** (`cargo test <name>` / `pytest ...`)
- [ ] **Step 3: Implement minimal code** (follow repo patterns, no duplication)
- [ ] **Step 4: Run test & linters to verify pass** (`cargo fmt --all -- --check && cargo clippy -- -D warnings && cargo test`)
- [ ] **Step 5: Commit** (Conventional Commits: `feat(...)` / `fix(...)`)
```

## Self-Review Checklist (Run Before Coding)

1. **Spec coverage:** Every acceptance criterion in the issue maps to at least one task.
2. **Step precision:** No vague steps ("handle edge cases", "add appropriate tests", "TBD"). Every step names exact files, symbols, and commands.
3. **Type & name consistency:** Symbol names and signatures match across tasks.
4. **Failure modes covered:** Every item in *Review Focus* has an explicit test.
5. **Section 9 readiness:** Plan includes local CI (`local-ci.sh` / `cargo test`), `amaraki-qa` smoke/log validation (when runtime behavior changes), QA cleanup, and PR creation with `Closes #<num>` (never auto-merged).
