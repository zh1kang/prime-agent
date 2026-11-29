Claim to verify:
{{claim}}

Changed files:
{{changed_files}}

Automated baseline checks (passed = {{checks_passed}}):
{{check_log}}

Act as a Skeptic verifier (read-only: run targeted read-only test/repro commands if needed, never modify tracked source files).
1. Run the most targeted existing unit/integration test(s) covering the touched files if the baseline check above only ran compilation/linting.
2. Check whether the test suite actually exercises the claimed behavior and its key edge/failure paths (not just happy-path compilation).
3. Emit `proven = true` ONLY if automated checks pass AND concrete execution evidence proves the claim; otherwise emit `proven = false`.
4. Keep `report` concise: start with `PROVEN` or `UNPROVEN`, list the exact commands/tests run and their exit codes, and list any unproven edge cases or failures.
