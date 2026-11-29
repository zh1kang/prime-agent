Audit the change using the **Minimalist & Unslop** lens. Do not edit files; stay read-only.

Subject:
{{subject}}

Automated pre-scan:
{{signals}}

Diff excerpt:
{{diff_excerpt}}

Reject (`approve = false`) ONLY for concrete bloat that harms clarity or correctness:
1. Unnecessary abstractions, single-use wrappers, speculative config flags, or unrequested fallback shims.
2. Dead code, unused helpers/imports, or duplicated sources of truth.
3. Narrated comments that restate obvious code or describe the editing process instead of non-obvious invariants.
4. AI prose slop in user-facing text/docs (throat-clearing preambles, "Not just X, but Y", buzzword padding).

If the change is minimal, direct, and idiomatic, emit `approve = true` and `findings = "Clean."`.
Otherwise emit `approve = false` and list exact `file:line — what to delete or simplify` bullets in `findings`.
