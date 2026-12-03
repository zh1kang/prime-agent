"""Captain storage and self-recovery: report files only for long reports with bounded retention,
one wake for a repeated need, job lock clean-up, worktree reclaim, a retried turn after a
transient error, and automatic resume of a factory run paused by a transient error.
Usage: captain_storage.py PA TEMP"""
import atexit, fcntl, json, os, pathlib, sqlite3, subprocess, sys, time, uuid

P = pathlib.Path
binary = str(P(sys.argv[1]).resolve())
temp = P(sys.argv[2]).resolve()
a = temp / "alpha"; a.mkdir()
hub = temp / "hub"; native = temp / "native"; native.mkdir()
base = hub / "captains"
mock = temp / "bin"; mock.mkdir()
calls = temp / "calls"
(mock / "claude").write_text("""#!/usr/bin/env python3
import json,os,pathlib,sys
body=sys.stdin.read()
calls=pathlib.Path(os.environ["CALLS"])
with calls.open("a") as f:f.write(json.dumps(body)+"\\n")
flag=calls.parent/"fail-once"
text="Checked."
if "long report" in body:text="Long findings. "+"x"*2000
if "needy" in body:text="NEEDS YOU: An incompatible Prime Agent daemon is running."
print(json.dumps({"type":"result","session_id":"fa16e11d-0a87-47ae-a8d1-f6e3a12b806f","result":text,"is_error":False}))
""")
(mock / "claude").chmod(0o755)
# The daemon's own provider retry is off, so the scripted failure reaches the Captain.
(native / "settings.json").write_text(json.dumps({"retry": {"enabled": False}, "onboardingShown": True}))
# Prime crew turns run on this test's own daemon; the macOS socket path limit is 104 bytes.
SOCK = f"/tmp/pa-cst-{os.getpid()}.sock"
atexit.register(subprocess.run, ["pkill", "-f", SOCK], check=False)
# The first Prime turn ends with no reply, as a provider that drops a turn does; the retry succeeds.
faux = {"engine": "faux", "repeatLastResponse": True, "responses": [
    {"content": [], "stopReason": "error", "errorMessage": "No response produced."}, "Checked."]}
env = dict(os.environ, PA_CAPTAIN_HOME=str(hub), PRIME_AGENT_CODING_AGENT_DIR=str(hub), PA_CAPTAIN_NATIVE_HOME=str(native),
           PRIME_AGENT_DAEMON_SOCKET=str(temp / "socket"), PA_CAPTAIN_NATIVE_SOCKET=SOCK, DO_NOT_TRACK="1",
           CALLS=str(calls), PRIME_AGENT_FAUX_SCRIPT=json.dumps(faux), PATH=str(mock) + ":" + os.environ["PATH"])
for key in ("PA_CAPTAIN_ACTOR", "PA_CAPTAIN_SESSION", "RLM_SESSION_ID", "PA_CAPTAIN_NATIVE_SOCKET"):
    env.pop(key, None)


def run(*args, body=None, allow=False, extra=None):
    cp = subprocess.run([binary, "thread", *args], cwd=a, env=dict(env, **(extra or {})), input=body, text=True,
                        capture_output=True, timeout=120)
    if not allow and cp.returncode:
        raise RuntimeError(str(args) + " " + cp.stderr[-1500:])
    return cp


def act(op, **args):
    return json.loads(run("captain", "act", op, body=json.dumps(args)).stdout)


def db():
    return sqlite3.connect(hub / "captains/projects.sqlite3")


def one(sql, *params):
    return db().execute(sql, params).fetchone()


def wait(f, what, limit=90):
    for _ in range(int(limit / 0.2)):
        value = f()
        if value:
            return value
        time.sleep(0.2)
    raise RuntimeError("timeout: " + what + " " + str(db().execute("select purpose,status,result from jobs").fetchall()))


def settled(jid):
    wait(lambda: one("select status from jobs where id=?", jid)[0] not in ("queued", "running", "parked"), "job " + jid)
    return one("select status,result from jobs where id=?", jid)


def git(*args, cwd=a):
    return subprocess.check_output(["git", "-C", str(cwd), *args], text=True).strip()


def files(root):
    return sorted(str(p.relative_to(root)) for p in root.rglob("*"))


reports = a / ".prime/captain/reports"
held = []
shell = None
try:
    git("init", "-q")
    git("-c", "user.name=Fixture", "-c", "user.email=test@localhost", "commit", "--allow-empty", "-qm", "base")
    pid = act("init", objective="Ship Alpha", provider="claude")["id"]
    wait(lambda: one("select 1 from jobs where purpose='brief' and status='done'"), "brief turn")

    # A turn that fails with a transient error is retried once on the same model and then succeeds.
    flaky = act("delegate", project=pid, provider="prime", task="flaky check")
    job = one("select id from jobs where member=? order by created desc", flaky["id"])[0]
    state, result = settled(job)
    assert state == "done" and result.startswith("_Auto-retried after: ") and "No response produced" in result.splitlines()[0], (state, result)
    assert result.rstrip().endswith("Checked."), result
    thread = json.loads((hub / "threads" / (flaky["id"] + ".json")).read_text())
    assert [m[0] for m in thread["messages"]] == ["user", "assistant"] and thread["pending"] is None, thread
    print("Verified a transient turn failure is retried once and the result says so.", flush=True)

    # A short report stays in the table only; a long one also gets a file.
    path = one("select report_path,length(detail) from reports where id=?", "job/" + job)
    assert path[0] == "" and path[1] < 1500, path
    assert not reports.exists() or not list(reports.glob("*.md")), list(reports.glob("*"))
    reports.mkdir(parents=True, exist_ok=True)
    old = time.time() - 86400
    for i in range(100):
        stale = reports / f"stale-{i:03}.md"
        stale.write_text("old")
        os.utime(stale, (old + i, old + i))
    with db() as c:
        c.execute("update reports set report_path='.prime/captain/reports/stale-000.md' where id=?", ("job/" + job,))
    longer = act("delegate", project=pid, provider="claude", task="long report")
    ljob = one("select id from jobs where member=? order by created desc", longer["id"])[0]
    settled(ljob)
    path = one("select report_path from reports where id=?", "job/" + ljob)[0]
    assert path.startswith(".prime/captain/reports/") and (a / path).is_file(), path
    assert "x" * 2000 in (a / path).read_text()
    kept = sorted(p.name for p in reports.glob("*.md"))
    assert len(kept) == 100 and "stale-000.md" not in kept and "stale-001.md" in kept, kept
    assert one("select report_path from reports where id=?", "job/" + job)[0] == ""
    print("Verified report files only for long reports, the newest 100 kept, and no dangling pointer.", flush=True)

    # The same need three times: three rows. The second still notifies, so a failed retry is
    # seen; the third does not notify or wake the Captain again.
    needy = act("delegate", project=pid, provider="claude", task="needy work")
    first = one("select id from jobs where member=? order by created desc", needy["id"])[0]
    assert settled(first)[0] == "needs_you"
    seen = [first]
    for text in ("needy again", "needy once more"):
        wakes = one("select count(*) from jobs where purpose='digest'")[0]
        act("reply", project=pid, member=needy["id"], text=text)
        marks = ",".join("?" * len(seen))
        job_id = wait(
            lambda: one(f"select id from jobs where member=? and id not in ({marks}) order by created desc", needy["id"], *seen),
            "reply job",
        )[0]
        assert settled(job_id)[0] == "needs_you"
        seen.append(job_id)
    rows = db().execute("select detail,report_path from reports where member=? order by rowid", (needy["id"],)).fetchall()
    assert len(rows) == 3 and rows[0][0] == rows[1][0] == rows[2][0] and rows[2][1] == "", rows
    assert one("select count(*) from notifications where member=? and kind='needs_you'", needy["id"])[0] == 2
    assert one("select count(*) from jobs where purpose='digest'")[0] == wakes
    print("Verified the third identical need keeps its row but does not notify or wake the Captain again.", flush=True)

    # Lock files: a finished job leaves none; a sweep removes stale ones and keeps a held one.
    wait(lambda: not one("select 1 from jobs where status in ('queued','running')"), "idle queue")
    for jid in (job, ljob, *seen):
        assert not (base / f"job-{jid}.lock").exists(), jid
    stale_lock = base / f"job-{uuid.uuid4()}.lock"; stale_lock.touch()
    done_lock = base / f"job-{job}.lock"; done_lock.touch()
    held_lock = base / f"job-{uuid.uuid4()}.lock"
    handle = held_lock.open("a+b"); fcntl.flock(handle, fcntl.LOCK_EX); held.append(handle)
    run("captain", "reconcile")
    assert not stale_lock.exists() and not done_lock.exists() and held_lock.exists()
    print("Verified the lock sweep removes only free locks of final or unknown jobs.", flush=True)

    # Worktree reclaim. The reconcile above stamped the hourly pass, so only the command runs it.
    trees = base / "worktrees"
    head = git("rev-parse", "HEAD")

    def tree(name, crew=None):
        path = trees / name
        git("worktree", "add", "-q", "-b", "pa/" + name, "--", str(path), head)
        (path / "target").mkdir()
        (path / "target/CACHEDIR.TAG").write_text("Signature: 8a477f597d28d172789f06886806bc55\n")
        (path / "target/build.bin").write_bytes(b"0" * 50000)
        if crew:
            with db() as c:
                c.execute("insert into crew(id,project,kind,ref,title,cwd,provider,state,detail,updated,archived) "
                          "values(?,?,'thread',?,'w',?,'claude',?,'',?,?)",
                          (name, pid, name, str(path), crew[0], time.time() - crew[1], crew[2]))
        return path

    archived = str(uuid.uuid4())
    t1 = tree(archived, ("done", 0, 1))
    (t1 / "app/.venv").mkdir(parents=True)
    (t1 / "app/.venv/pyvenv.cfg").write_text("home = /usr/bin\n")
    (t1 / "app/.venv/lib.py").write_text("x" * 9000)
    (t1 / "web/node_modules").mkdir(parents=True)
    (t1 / "web/node_modules/vendored.js").write_text("tracked")
    git("add", "-f", "web/node_modules/vendored.js", cwd=t1)
    git("-c", "user.name=Fixture", "-c", "user.email=test@localhost", "commit", "-qm", "vendor", cwd=t1)
    busy = str(uuid.uuid4())
    t2 = tree(busy, ("running", 0, 0))
    fresh = str(uuid.uuid4())
    t3 = tree(fresh, ("done", 60, 0))
    idle = str(uuid.uuid4())
    t4 = tree(idle, ("done", 13 * 3600, 0))
    clean_orphan = str(uuid.uuid4())
    t5 = tree(clean_orphan)
    dirty_orphan = str(uuid.uuid4())
    t6 = tree(dirty_orphan)
    (t6 / "notes.txt").write_text("unsaved")
    # A background process that outlived its turn still works in an archived member's worktree.
    used = str(uuid.uuid4())
    t7 = tree(used, ("done", 0, 1))
    shell = subprocess.Popen(["sleep", "300"], cwd=t7)
    other = trees / "scratch"; (other / "target").mkdir(parents=True)
    (other / "target/CACHEDIR.TAG").write_text("Signature: 8a477f597d28d172789f06886806bc55\n")

    before = files(trees)
    dry = json.loads(run("captain", "reclaim", "--dry-run").stdout)
    assert files(trees) == before, "a dry run changes nothing"
    by = {w["member"]: w for w in dry["worktrees"]}
    assert set(by) == {archived, busy, fresh, idle, clean_orphan, dirty_orphan, used}, by
    assert by[used]["action"] == "skip" and "running process" in by[used]["reason"], by[used]
    assert by[archived]["action"] == "trim" and sorted(by[archived]["trimmed"]) == ["app/.venv", "target"], by[archived]
    assert by[busy]["action"] == "skip" and by[fresh]["action"] == "skip", (by[busy], by[fresh])
    assert by[idle]["trimmed"] == ["target"] and by[clean_orphan]["action"] == "remove", (by[idle], by[clean_orphan])
    assert by[dirty_orphan]["action"] == "trim" and "untracked" in by[dirty_orphan]["reason"], by[dirty_orphan]
    real = json.loads(run("captain", "reclaim").stdout)
    assert [(w["member"], w["action"], w["bytes"]) for w in real["worktrees"]] == \
        [(w["member"], w["action"], w["bytes"]) for w in dry["worktrees"]], (dry, real)
    assert not (t1 / "target").exists() and not (t1 / "app/.venv").exists() and (t1 / "web/node_modules/vendored.js").is_file()
    assert (t2 / "target/build.bin").exists() and (t3 / "target/build.bin").exists() and not (t4 / "target").exists()
    assert not t5.exists() and git("rev-parse", "--verify", "pa/" + clean_orphan)
    assert t5.name not in git("worktree", "list")
    assert (t6 / "notes.txt").is_file() and not (t6 / "target").exists()
    assert (other / "target/CACHEDIR.TAG").is_file()
    assert (t7 / "target/build.bin").exists()
    shell.kill(); shell.wait()
    assert json.loads(run("captain", "reclaim").stdout)["worktrees"] and not (t7 / "target").exists()
    print("Verified reclaim: an exact dry run, cache trims, a busy or in-use worktree kept, and only a clean orphan removed.", flush=True)

    # A factory run paused by a transient error resumes on its own twice at one node, then needs
    # the user; progress on another node resets the count; a real review pause always waits.
    mid, mjob, run_id = str(uuid.uuid4()), str(uuid.uuid4()), str(uuid.uuid4())
    session = str(native / "sessions" / (mid + ".jsonl"))
    journal = temp / "run-captain" / "runs.jsonl"; journal.parent.mkdir()
    journal.touch()
    control = base / "runs" / mid; control.mkdir(parents=True)
    # This test holds the run's host and job locks, standing in for a live host.
    for lock in (control / "host.lock", base / f"job-{mjob}.lock"):
        handle = lock.open("a+b"); fcntl.flock(handle, fcntl.LOCK_EX); held.append(handle)
    with db() as c:
        c.execute("insert into crew(id,project,kind,ref,title,cwd,provider,state,detail,updated) values(?,?,'factory',?,'gate',?,'prime','running','',?)",
                  (mid, pid, session, str(a), time.time()))
        c.execute("insert into jobs(id,project,member,purpose,body,status,created,pid) values(?,?,?,'machine','{}','running',?,?)",
                  (mjob, pid, mid, time.time(), os.getpid()))
        c.execute("insert into machines(member,owner,state,children,job,session) values(?,'','running','[]',?,?)", (mid, mjob, session))
        c.execute("insert into watches(project,session,file,offset) values(?,?,?,0)", (pid, session, str(journal)))
    owner = uuid.uuid4().hex + ".owner"
    seq = [0]
    spawn = "state review failed: spawn admission failed: spawn RLM child session sub-1: supervisor link request timed out"

    def emit(kind, state, node=None, detail=None):
        seq[0] += 1
        row = {"seq": seq[0], "kind": kind, "run": run_id, "title": "gate", "state": state, "owner": owner}
        row.update({k: v for k, v in (("node", node), ("detail", detail)) if v})
        with journal.open("a") as out:
            out.write(json.dumps(row) + "\n")
        run("captain", "reconcile")
        return seq[0]

    def crew_state():
        return one("select state,detail from crew where id=?", mid)

    emit("run_started", "running")
    for pause in (0, 1):
        at = emit("paused", "paused", "review", spawn + "; resume with answer")
        assert one("select request,decision,text from answers where member=? and pause=?", mid, pause) == \
            (f"auto:{mid}/{run_id}/{at}", "resume", ""), pause
        assert json.loads((control / f"answer-{pause}.json").read_text())["request"] == f"auto:{mid}/{run_id}/{at}"
        assert crew_state()[0] == "running" and crew_state()[1].startswith("Auto-resumed after a transient error: state review failed"), crew_state()
        emit("resumed", "running", "review")
    emit("paused", "paused", "review", spawn)
    assert one("select count(*) from answers where member=?", mid)[0] == 2
    assert crew_state()[0] == "needs_you" and "Answer to resume or stop." in crew_state()[1], crew_state()
    emit("resumed", "running", "review")
    emit("paused", "paused", "review", "max_transitions 48 exceeded")
    assert one("select count(*) from answers where member=?", mid)[0] == 2 and crew_state()[0] == "needs_you"
    emit("resumed", "running", "review")
    emit("state_entered", "running", "build")
    emit("paused", "paused", "review", spawn)
    assert one("select count(*) from answers where member=?", mid)[0] == 3 and crew_state()[0] == "running", crew_state()
    print("Verified automatic resume of transient factory pauses, its limit, and real pauses waiting for the user.", flush=True)
finally:
    if shell and shell.poll() is None:
        shell.kill()
    for handle in held:
        handle.close()
    # With no watch left, the background watch worker exits.
    if (hub / "captains/projects.sqlite3").exists():
        with db() as c:
            c.execute("delete from watches")
