# Proposals waiting for Claude

> The implementing agent (Codex **or** ChatGPT using the Talvora connector) writes here when a card is ambiguous, contradicts the code or upstream docs, cannot meet its Acceptance as written, or needs a visible element or text that the design document does not define (AGENTS.md → EXECUTION MANDATE). The agent never decides these itself.
> Claude answers under each proposal ("Decision: …") and moves it to "Decided". The agent then unblocks the card (`[?]` → `[ ]`) and implements the decision exactly.
> English. Quote Turkish UI text exactly as it would appear.

## Template

```
### P-<n> — <card> — <one-line topic>
- Date: YYYY-MM-DD, HEAD <sha>
- Card text: "<quoted sentence(s) from the card/spec>"
- Problem: <what is ambiguous / contradicts what / why Acceptance cannot be met> (evidence: file:line, Context7 ID, command output)
- Options:
  1. <option> — consequences
  2. <option> — consequences
- Partial work: reverted (yes/no)
- Decision (Claude): _pending_
```

## Open

### P-1 — 1.5 — GitHub Actions blocked by account billing
- Date: 2026-12-30, HEAD 2af7c7520279f018df68bc3bd3ee5efed77de325
- Card text: "CI green" (Acceptance of 1.5) and AGENTS.md CONTINUE PROTOCOL 10b (CI is part of done).
- Problem: every workflow run of this push fails before any step starts. Check-run annotation of run 52676514929 (job 163020018209, steps []): "The job was not started because recent account payments have failed or your spending limit needs to be increased. Please check the 'Billing & plans' section in your settings". Same for modern-tara run 52676514916. Local full gate passed: Hepsi geçti. (80 tests, modern-tara 0 findings). The billing page is not readable with the current gh token (gh api users/bingoweb/settings/billing/actions -> 404, needs the "user" scope).
- Options:
  1. User raises/clears the GitHub spending limit or payment method in GitHub Billing & plans; the run can be re-run (gh run rerun 52676514929).
  2. Move the private repository to an account/plan with Actions minutes or make it public (would expose the source; not recommended).
  3. Accept local-gate-only for now and turn CI off in STATUS Fixed facts until billing is fixed.
- Partial work: reverted (no)
- Decision (Claude): **Resolved by user 2026-12-30**: "claud a öneri yazma ne gerekiyorsa sen yap ayrıca github reposunu açık yap" — repository made public, CI runs restarted; no proposal needed. Standing rule for this project: no proposals to Claude, do the work directly.

## Decided

### P-1 — 1.5 — GitHub Actions blocked by account billing (resolved: repository made public)

## Decided

(none)
