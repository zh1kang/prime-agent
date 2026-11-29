"""Zero-token branch cleanliness and GitHub PR CI/review check gate."""
import json
import shutil
import subprocess


def _cmd(args, timeout=60):
    try:
        done = subprocess.run(
            args,
            capture_output=True,
            text=True,
            stdin=subprocess.DEVNULL,
            timeout=timeout,
        )
        return done.returncode, done.stdout.strip(), done.stderr.strip()
    except (OSError, subprocess.TimeoutExpired) as exc:
        return 1, "", str(exc)


def run(inputs):
    require_pr = bool(inputs.get("require_open_pr", False))
    issues = []
    notes = []

    code, status_out, status_err = _cmd(["git", "status", "--porcelain"])
    if code != 0:
        return {"passed": False, "summary": f"git status failed: {status_err or status_out}"}
    if status_out:
        dirty = "\n".join(status_out.splitlines()[:20])
        issues.append(f"Uncommitted changes in working tree:\n{dirty}")
    else:
        notes.append("Working tree clean.")

    if not shutil.which("gh"):
        if require_pr:
            issues.append("gh CLI is not installed, cannot verify required open PR.")
        else:
            notes.append("gh CLI not installed; skipped remote PR check.")
        return {"passed": not issues, "summary": "\n".join(issues or notes)}

    code, pr_raw, pr_err = _cmd(
        ["gh", "pr", "view", "--json", "url,state,mergeStateStatus,reviewDecision,statusCheckRollup"]
    )
    if code != 0 or not pr_raw:
        if require_pr:
            issues.append(f"No open PR found for current branch ({pr_err or 'gh pr view failed'}).")
        else:
            notes.append("No open GitHub PR for current branch yet; local git state verified.")
        return {"passed": not issues, "summary": "\n".join(issues or notes)}

    try:
        pr = json.loads(pr_raw)
    except ValueError:
        return {"passed": not issues, "summary": "\n".join(issues + [f"Unparseable gh pr view output: {pr_raw[:400]}"])}

    url = pr.get("url") or "<pr>"
    merge_state = (pr.get("mergeStateStatus") or "").upper()
    review_decision = (pr.get("reviewDecision") or "").upper()
    notes.append(f"PR: {url} (mergeState={merge_state or 'UNKNOWN'}, review={review_decision or 'NONE'})")

    if merge_state == "DIRTY":
        issues.append(f"{url} has merge conflicts (mergeStateStatus=DIRTY).")
    if review_decision == "CHANGES_REQUESTED":
        issues.append(f"{url} has CHANGES_REQUESTED in review.")

    failing = []
    pending = []
    for item in pr.get("statusCheckRollup") or []:
        if not isinstance(item, dict):
            continue
        name = item.get("name") or item.get("context") or "check"
        conclusion = (item.get("conclusion") or "").upper()
        state = (item.get("status") or item.get("state") or "").upper()
        if conclusion in ("FAILURE", "TIMED_OUT", "CANCELLED", "ACTION_REQUIRED") or state in ("FAILURE", "ERROR"):
            failing.append(f"{name} ({conclusion or state})")
        elif state in ("IN_PROGRESS", "QUEUED", "PENDING") and not conclusion:
            pending.append(name)

    if failing:
        issues.append("Failing PR checks: " + ", ".join(failing[:15]))
    elif pending:
        notes.append("Pending PR checks: " + ", ".join(pending[:10]))
    else:
        notes.append("All reported PR checks passed.")

    return {"passed": not issues, "summary": "\n".join(issues + notes)[-6000:]}
