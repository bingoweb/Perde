# Audit procedure — Perde

Trigger: the user says "Perde'yi denetle", "kontrol et" or "ChatGPT ne yaptı bak". The auditor is Claude. Every finding becomes a `D<n>` card, or, when Claude has already reproduced and tested the fix, a `[C]` item that Claude ships itself. The report to the user is in Turkish.

## 0. Starting point
- After every audit an annotated tag `audit/YYYY-MM-DD-NN` is placed on the last audited commit and pushed to both remotes. The next audit reviews `<newest audit/* tag>..HEAD`.
- When no `audit/*` tag exists yet, the first audit's range starts at the F0 commit (Claude's foundation) and ends at HEAD.
- The agent never touches `audit/*` tags.

## 1. Preparation
1. `git fetch origin && git fetch github`; are the two `main` branches identical?
2. Is the working tree clean? If not, the agent is mid-card: do not touch STATUS, use `docs/codex/QUEUE-ADDITIONS.md`.
3. Run the full gate as the signed-in user: `pwsh -NoProfile -File scripts/kapi.ps1` (last line `Hepsi geçti.`). Check the CI result of every commit in the range.

## 2. Rule audit (every commit in the range)
- One card = one commit; the card was the first `[ ]` in the queue; the last line is exactly one `Card: <ID>`; STATUS changed in the same commit; the message is Turkish and reads as written by the developer (no tool or AI names, no `Co-Authored-By`).
- Stayed inside the card's **Files**; nothing observable was added that the card does not name; literal blocks were copied exactly.
- `.context7/verification.json` matches the card's Context7 line (untouched where the card says "gerekmiyor"); every recorded question was really asked.
- Did the agent edit governance text, ADRs, card text or a `Decision (Claude)` line, or close its own proposal?
- Are evidence files real (invented evidence is CRITICAL)? Are `[x]` ticks real, and are field or visual checks `[~]`?
- Log entries are at most 8 lines and carry the four `Self-review —` lines.

## 3. Defect audit
Security, data loss, concurrency, error handling, edge cases (Turkish characters included), platform differences, performance. Does the code do its job correctly and efficiently? Every finding is confirmed by tracing the code path or by a test outside the repository; what cannot be confirmed is written as "POSSIBLE".

## 4. Usability
Look at the real screens (run the app; capture the real window), in both themes where the product has them: they match `docs/DESIGN.md` and the Turkish is right. Check the main task path end to end: every action gives feedback, targets and focus work.

## 5. Decisions and hand-over
- Critical decisions (product behaviour, architecture, security, cost, data, public text, anything hard to undo, a choice between real alternatives) are put to the user with the recommended option first. Routine fixes need no question.
- Every open proposal gets `Decision (Claude, <date>): …`; the card text is corrected and `[?]` becomes `[ ]`.
- Every finding becomes a full D card at the top of the queue, or a `[C]` item Claude ships itself with red test, gate, evidence and CI.
- `[~] visual check pending (Claude)` cards are approved with a screenshot or become D cards.
- Public pages and release notes are updated (in the developer's voice, no infrastructure detail).

## 6. Closing
- Cleanup: remove finished queue lines, finished cards, decided proposals no open card names, answered findings and Log entries older than the previous audit (git keeps them).
- The documents are pushed to both remotes in a Turkish, human commit; the `audit/*` tag is set and pushed.
- The user gets a short Turkish summary: "ChatGPT'de «Perde'ye devam et» demeniz yeterli."
