Focus: {{focus}}

{{summary}}

Diff:
{{diff}}

Act as a strict Minimalist & Unslop reviewer (read-only; do not modify files).
Produce a concise, actionable subtraction report (`report`) ranked most impactful first:
1. **Subtract before adding:** single-use wrappers, premature generalizations, speculative flags, or unrequested fallback shims that can be deleted.
2. **Dead weight & duplication:** unused helpers, shadowed logic, or duplicated state synchronization.
3. **Comment & prose slop:** narrated process comments (`// Now we...`), comments restating the code, or AI filler/buzzwords in docs and UI strings.

Set `clean = true` only when nothing material should be simplified or removed; otherwise set `clean = false` and list exact `file:line — deletion/simplification` bullets.
