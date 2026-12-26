---
name: session-handoff
description: >-
  Use this skill when a conversation grows long (approaching context rot),
  when pausing mid-task, or before switching to a fresh session or different
  coding agent, writing a concise ephemeral .agents/handoff.md for seamless
  continuation.
---

# Session Handoff

Transfer exact working state to the next session or agent with zero context rot and zero re-exploration.

- **Proactive Phase-Boundary Trigger:** Offer or write `.agents/handoff.md` at major phase boundaries (e.g., after completing Bootstrap or a full Baseline Audit before launching heavy Tier 3 remediation) or whenever conversation context exceeds ~150k–200k tokens.

## Steps

1. **Ensure `.agents/handoff.md` is gitignored:**
   - Check `.gitignore`. If `.agents/handoff.md` is not ignored, warn the user (or add it with approval) so scratch state is never committed.
2. **Capture live state:**
   - Run `git branch --show-current` and `git status --short` (if Git is initialized).
3. **Write `.agents/handoff.md` (strictly under 35 lines):**
   Use this exact compact structure:

   ```markdown
   # Session Handoff (<YYYY-MM-DD>)

   - **Goal:** <1-sentence objective>
   - **Branch / State:** `<branch>` — <clean or summary of modified files>
   - **Verified Facts:**
     - <Only facts observed directly from files/commands>
   - **Ruled-Out Hypotheses / Dead Ends:**
     - <What was already tried and failed—so the next agent never repeats it>
   - **Open Decisions / Blockers:**
     - <Unresolved questions, if any>
   - **Exact Next Step:**
     - <Next concrete file to edit or exact command to run>
   ```

4. **Clean up when done:**
   - Remind the user that the next agent should read `.agents/handoff.md` first (via `orient-codebase`) and delete it once the task finishes.
