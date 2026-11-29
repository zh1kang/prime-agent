"""Auto-detect and run baseline static checks + changed-file summary for prove-it."""
from pathlib import Path
import shutil
import subprocess

LOG_CAP = 12_000


def _run(cmd, timeout=300):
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


def probe(inputs):
    cwd = Path.cwd()
    _, status = _run("git status --short", timeout=30)
    _, stat = _run("git diff --stat HEAD", timeout=30)
    changed = f"git status:\n{status or '(clean)'}\n\ngit diff --stat:\n{stat or '(no unstaged/staged diff vs HEAD)'}"

    cmds = []
    if (cwd / "Cargo.toml").is_file() and shutil.which("cargo"):
        cmds.append("cargo check --workspace --all-targets")
    if ((cwd / "pyproject.toml").is_file() or (cwd / "setup.py").is_file()):
        if shutil.which("ruff"):
            cmds.append("ruff check .")
        elif shutil.which("python3"):
            cmds.append("python3 -m compileall -q .")
    if (cwd / "package.json").is_file() and (cwd / "tsconfig.json").is_file():
        tsc = cwd / "node_modules/.bin/tsc"
        if tsc.is_file():
            cmds.append(f"{tsc} --noEmit")
    if (cwd / "go.mod").is_file() and shutil.which("go"):
        cmds.append("go vet ./...")

    logs = []
    all_ok = True
    for cmd in cmds:
        code, out = _run(cmd)
        logs.append(f"$ {cmd}\nexit {code}\n{out[-3500:]}")
        if code != 0:
            all_ok = False
            break

    return {
        "changed_files": changed[:4000],
        "check_log": ("\n\n".join(logs) if logs else "No baseline check command auto-detected.")[-LOG_CAP:],
        "checks_passed": all_ok,
    }
