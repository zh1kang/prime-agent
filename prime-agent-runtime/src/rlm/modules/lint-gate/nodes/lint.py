"""Deterministic, zero-token lint, format, typecheck, and diff-hygiene gate."""
from pathlib import Path
import re
import shutil
import subprocess

LOG_CHARS = 8000
CONFLICT_MARKER = re.compile(r"^\+(<<<<<<< |=======$|>>>>>>> )")
DEBUG_TRAP = re.compile(
    r"^\+.*\b(pdb\.set_trace\s*\(|ipdb\.set_trace\s*\(|breakpoint\s*\(|debugger\s*;)"
)


def _run_cmd(cmd, timeout=600):
    try:
        done = subprocess.run(
            cmd,
            shell=True,
            capture_output=True,
            text=True,
            stdin=subprocess.DEVNULL,
            timeout=timeout,
        )
        return done.returncode, (done.stdout + done.stderr).strip()
    except subprocess.TimeoutExpired:
        return 124, f"Timed out after {timeout}s: {cmd}"


def _scan_diff_hygiene():
    code, diff = _run_cmd("git diff HEAD --unified=0", timeout=30)
    if code != 0 or not diff:
        return []
    issues = []
    current_file = "<unknown>"
    for line in diff.splitlines():
        if line.startswith("+++ b/"):
            current_file = line[6:]
            continue
        if line.startswith("+++") or not line.startswith("+"):
            continue
        if CONFLICT_MARKER.search(line):
            issues.append(f"{current_file}: unresolved git conflict marker: {line[1:80]}")
        elif DEBUG_TRAP.search(line):
            issues.append(f"{current_file}: leftover interactive debug trap: {line[1:].strip()[:80]}")
    return issues[:25]


def _autodetect_commands(cwd: Path):
    cmds = []
    if (cwd / "Cargo.toml").is_file() and shutil.which("cargo"):
        cmds.append("cargo fmt --all -- --check")
        cmds.append("cargo check --workspace --all-targets")
    if ((cwd / "pyproject.toml").is_file() or (cwd / "setup.py").is_file()):
        if shutil.which("ruff"):
            cmds.append("ruff check .")
        elif shutil.which("python3"):
            cmds.append("python3 -m compileall -q .")
    if (cwd / "package.json").is_file():
        biome = cwd / "node_modules/.bin/biome"
        eslint = cwd / "node_modules/.bin/eslint"
        tsc = cwd / "node_modules/.bin/tsc"
        if biome.is_file() and ((cwd / "biome.json").is_file() or (cwd / "biome.jsonc").is_file()):
            cmds.append(f"{biome} check .")
        elif eslint.is_file():
            cmds.append(f"{eslint} .")
        if tsc.is_file() and (cwd / "tsconfig.json").is_file():
            cmds.append(f"{tsc} --noEmit")
    if (cwd / "go.mod").is_file() and shutil.which("go"):
        cmds.append("go vet ./...")
    return cmds


def run(inputs):
    hygiene = _scan_diff_hygiene()
    if hygiene:
        body = "\n".join(f"- {item}" for item in hygiene)
        return {"passed": False, "log": f"diff hygiene failed:\n{body}"[-LOG_CHARS:]}

    override = (inputs.get("lint_command") or "").strip()
    commands = [override] if override else _autodetect_commands(Path.cwd())
    if not commands:
        return {"passed": True, "log": "diff hygiene clean; no repo linter detected (skipped)."}

    logs = []
    for cmd in commands:
        code, out = _run_cmd(cmd)
        logs.append(f"$ {cmd}\nexit {code}" + (f"\n{out[-3000:]}" if out else ""))
        if code != 0:
            return {"passed": False, "log": "\n\n".join(logs)[-LOG_CHARS:]}
    return {"passed": True, "log": "\n\n".join(logs)[-LOG_CHARS:]}
