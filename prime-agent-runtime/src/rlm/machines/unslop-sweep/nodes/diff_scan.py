"""Collect branch diff and deterministic slop/hygiene signals for unslop-sweep."""
import re
import subprocess

CAP = 100_000
CLICHES = re.compile(
    r"\b(delve|tapestry|testament to|seamlessly|not just .{1,40}, but|comprehensive overview|it's worth noting)\b",
    re.IGNORECASE,
)


def _git_diff():
    for cmd in ("git diff HEAD", "git diff main...HEAD", "git diff master...HEAD", "git show --format= HEAD"):
        done = subprocess.run(cmd, shell=True, capture_output=True, text=True, stdin=subprocess.DEVNULL)
        if done.returncode == 0 and done.stdout.strip():
            return cmd, done.stdout
    return "git diff HEAD", ""


def collect(inputs):
    source_cmd, diff = _git_diff()
    added = sum(1 for line in diff.splitlines() if line.startswith("+") and not line.startswith("+++"))
    removed = sum(1 for line in diff.splitlines() if line.startswith("-") and not line.startswith("---"))
    hits = []
    current = "<diff>"
    for line in diff.splitlines():
        if line.startswith("+++ b/"):
            current = line[6:]
        elif line.startswith("+") and not line.startswith("+++") and CLICHES.search(line):
            hits.append(f"{current}: {line[1:].strip()[:90]}")
    notes = [f"Source: `{source_cmd}` (+{added} / -{removed} lines)"]
    if hits:
        notes.append("Prose cliche hits:\n" + "\n".join(f"- {h}" for h in hits[:15]))
    return {"diff": diff[:CAP], "summary": "\n".join(notes)}
