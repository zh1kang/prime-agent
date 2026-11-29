"""Deterministic pre-scan for AI code/prose slop signals in the active diff."""
import re
import subprocess

DIFF_CAP = 80_000
PROSE_CLICHES = re.compile(
    r"\b(delve|tapestry|testament to|seamlessly|not just .{1,40}, but|leverage|comprehensive overview|it's worth noting)\b",
    re.IGNORECASE,
)
NARRATED_COMMENT = re.compile(
    r"^\+\s*(//|#)\s*(Here we|Now we|This function simply|Added .* for|Step \d+:)",
    re.IGNORECASE,
)
TODO_STUB = re.compile(r"^\+.*\b(TODO|FIXME|HACK|XXX)\b")


def scan(inputs):
    subject = str(inputs.get("subject") or "")
    done = subprocess.run(
        "git diff HEAD",
        shell=True,
        capture_output=True,
        text=True,
        stdin=subprocess.DEVNULL,
    )
    diff = (done.stdout or "").strip() or subject
    signals = []
    added = 0
    removed = 0
    current_file = "<diff>"
    for line in diff.splitlines():
        if line.startswith("+++ b/"):
            current_file = line[6:]
            continue
        if line.startswith("+") and not line.startswith("+++"):
            added += 1
            if PROSE_CLICHES.search(line):
                signals.append(f"{current_file}: AI prose cliche: {line[1:].strip()[:90]}")
            if NARRATED_COMMENT.search(line):
                signals.append(f"{current_file}: narrated process comment: {line[1:].strip()[:90]}")
            if TODO_STUB.search(line):
                signals.append(f"{current_file}: unfinished TODO/FIXME marker: {line[1:].strip()[:90]}")
        elif line.startswith("-") and not line.startswith("---"):
            removed += 1

    header = f"Diff size: +{added} / -{removed} lines."
    body = "\n".join(f"- {s}" for s in signals[:20]) if signals else "No regex slop markers tripped."
    return {
        "diff_excerpt": diff[:DIFF_CAP],
        "signals": f"{header}\n{body}",
    }
