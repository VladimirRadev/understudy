#!/usr/bin/env python3
"""virtax's issue 2414 and the agent: a point that was asked for before the machine's process ended is taken of the machine that virtax starts
again from its disks, and is ready like any other. Each round has a machine of its own, a client that writes without a pause, and one failure on
the machine's server (worker-0), DELAY seconds after the agent has let an epoch out, so that a point is open or is asked for at once.
usage: late.py killed ROUNDS     the worker's and the machine's process are killed, the server and the agent live
       late.py all ROUNDS        the same, and the agent is killed with them
       late.py process ROUNDS    the machine's process alone is killed
       late.py reset ROUNDS      the server is reset (sysrq b), the other agent is there
       late.py alone ROUNDS      the same, and the other agent stands still until the server is back"""
import json, re, subprocess, sys, time
import cuts
from checks import Wire, agent, holds
from cuts import Writer, ask, machine, on, safe, say, start, until, vj, vx

FAIL = {"killed": "systemctl kill -s KILL virtax-worker; pkill -9 virtax-vmm", "all": "systemctl kill -s KILL virtax-worker understudy; pkill -9 virtax-vmm", "process": "pkill -9 virtax-vmm"}
RESET = "echo b > /proc/sysrq-trigger"
DELAYS = 0, 0.03, 0.06, 0.1, 0.2, 0.3
OPEN = 0.02, 0.03, 0.01, 0.04, 0.05, 0.025  # for a reset: the point is asked for by then, and the worker has often not taken it yet

def fail(how, delay, vm="w0"):
    """Waits on that server for the agent's next opening, says when that was, and then waits for DELAY s. A reset ends the connection to the server
    too, so what it says needs a moment to get out."""
    delay = delay if how in FAIL else max(delay, 0.01)
    line = f"exec 3< <(journalctl -fn0 -u understudy -o cat 2>/dev/null); while read -r l <&3; do case $l in *'safe in'*) break;; esac; done; date +%s.%N; sleep {delay}; {FAIL.get(how, RESET)}"
    return delay, subprocess.Popen([f"{cuts.here}/on", vm, f"sudo bash -c \"{line.replace('$', chr(92) + '$')}\""], stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True)

def clean():
    """No machine and no point is left, so that the lab's memory is enough for the next round."""
    for m in vj("machine list").get("machines", []): vx(f"machine update {m['id']} --label understudy=off", check=False)
    for m in vj("machine list").get("machines", []): vx(f"machine stop {m['id']} --force --wait", check=False); vx(f"machine remove {m['id']}", check=False)
    for p in vj("point list").get("points", []): vx(f"point remove {p['id']}", check=False)
    until("nothing is left", lambda: not vj("machine list").get("machines") and not vj("point list").get("points"))

def journal(vm, unit, since): return re.sub(r"\x1b\[[0-9;]*m", "", on(vm, f"sudo journalctl -u {unit} -o short-unix --no-pager -q --since @{int(since)}", check=False))
def times_of(m, since): return [float(at) for at in re.findall(rf"^(\d+\.\d+) .*{m}: epoch \d+ safe in", journal("w0", "understudy", since), re.M) if float(at) > since]  # each time its hold was opened
def changes(since): return [c for c in map(json.loads, on("ctl", "cat watch.log").splitlines()) if c["at"] >= since]

def one(how, n, delay):
    m, port = start(f"late-{n}-" + time.strftime("%H%M%S"), "--label understudy=on"); until("a safe point", safe); until("Redis answers", lambda: ask(port, b"PING"))
    writer = Writer(port); writer.socket.settimeout(300); own = writer.socket.getsockname()[1]; writer.start(); time.sleep(4); boot = on("w0", "cat /proc/sys/kernel/random/boot_id").strip()
    if how == "alone": agent("w1", "stop")
    wire = Wire("w0", m) if how in FAIL else None
    began = time.time(); delay, failing = fail(how, delay); failed_at = float(failing.stdout.readline()) + delay; known = writer.confirmed
    if how in ("reset", "alone"):
        new_start = lambda: on("w0", "cat /proc/sys/kernel/random/boot_id").strip() != boot; hung = False
        try: until("the server is back", new_start, 75)
        except RuntimeError:  # three levels of virtualization deep a server sometimes hangs at its boot
            hung = True; subprocess.run([f"{cuts.here}/power", "cut", "w0"], check=True); subprocess.run([f"{cuts.here}/power", "on", "w0"], check=True); until("the server is back", new_start, 120)
        back = time.time(); failing.kill()
    else: failing.wait(30); back = None
    if how == "alone": until("its agent is back", lambda: on("w0", "systemctl is-active understudy").strip() == "active", 90); time.sleep(20); agent("w1", "start")
    # TCP sends again later and later, so the client can still wait when the machine is long back. It is asked only when its connection has gone on or has ended.
    time.sleep(25); decided = holds("the client goes on or its connection ends", lambda: writer.wrong or writer.replies[-1][0] > failed_at + 1, 120); result = {"n": n, "how": how, "delay_s": delay, "failed_at": failed_at, "confirmed_at_the_failure": known}
    if back: result |= {"server_back_s": round(back - failed_at, 1), "its_boot_hung": hung}
    told = writer.confirmed
    try: result["redis_has"] = int(until("Redis answers a new client", lambda: ask(port, b"GET", b"n", wait=10), 60))
    except RuntimeError as error: result["redis_has"] = str(error)[:80]
    now = until("one machine", machine, 60) if isinstance(result["redis_has"], int) else None
    after = [(at, value) for at, value in ((t, None) for t, _ in writer.replies) if at > failed_at + 0.05]
    result |= {"confirmed": writer.confirmed, "connection": writer.wrong or (f"lives, {len(after)} answers after the failure" if decided else "undecided, no answer for 145 s")}
    if after: times = [t for t, _ in writer.replies]; result["pause_s"] = round(max(b - a for a, b in zip(times, times[1:]) if b > failed_at), 2)
    if isinstance(result["redis_has"], int): result["lost"] = max(0, told - result["redis_has"])
    if now: result |= {"now": now["id"] if now["id"] != m else "the same machine", "on": now["on"], "up_s": vx(f"machine exec {now['id']} -- cat /proc/uptime", check=False).split(" ")[0], "after_the_failure_s": round(time.time() - failed_at, 1)}
    # Which point was taken of which run of the machine, by the workers' logs, and what became of it.
    runs, captured = [], {}
    for vm in "w0", "w1":
        log = journal(vm, "virtax-worker", began - 5)
        runs += [(float(at), of, vm) for at, of in re.findall(r"^(\d+\.\d+) .*the machine runs id=(mch_\w+)", log, re.M)]
        with open(f"{cuts.here}/late-{vm}.log", "a") as file: file.write(f"== {how} {n}\n" + "\n".join(line[:400] for line in log.splitlines() if re.search(r"the machine runs|captured point|held still are|began what|vmm is gone|found a machine|given up|WARN|ERROR", line)) + "\n")
        captured |= {point: (float(at), vm) for at, point in re.findall(r"^(\d+\.\d+) .*: captured point=(pnt_\w+)", log, re.M)}
    seen, points = changes(began - 8), {}
    for change in seen:
        if change["id"].startswith("pnt_"):
            point = points.setdefault(change["id"], {}); what = change["is"]
            if what: point |= {k: what[k] for k in ("of", "epoch", "failed", "doubtful")}; point.setdefault("seen", change["at"]); point |= {"ready": change["at"]} if what["ready"] and "ready" not in point else {}
            else: point["gone"] = change["at"]
    rel = lambda t: round(t - failed_at, 2); near = []
    for name, point in sorted(points.items(), key=lambda x: x[1].get("seen", 0)):
        taken = captured.get(name, (None,))[0]; started = [at for at, of, _ in runs if of == point.get("of") and at > failed_at]
        false = bool(taken and started and started[0] < taken and point["seen"] < started[0])
        if false or rel(point.get("seen", 0)) > -1.2: near.append({"epoch": point.get("epoch"), "of": "the machine" if point.get("of") == m else point.get("of"), "seen_s": rel(point["seen"]), "taken_s": taken and rel(taken), "ready_s": "ready" in point and rel(point["ready"]), "gone_s": "gone" in point and rel(point["gone"]), "failed": point.get("failed"), "doubtful": point.get("doubtful"), "FALSE": false})
    result |= {"runs": [(rel(at), "the machine" if of == m else of, vm) for at, of, vm in sorted(runs) if at > failed_at], "false_ready": sum(p["FALSE"] and p["ready_s"] is not False for p in near), "points": near[:7]}
    if wire:  # what the run that virtax began by itself has said, what of that left the server before the new machine was heard, and how long it was there
        said = wire.end(); anew = next((at for at, of, vm in sorted(runs) if of == m and at > failed_at), None); fenced = next((c["at"] for c in seen if c["id"] == m and c["is"] and not c["is"]["nets"]), None)
        opened = next(iter(times_of(now["id"] if now else m, anew or failed_at)), 9e9); ends = wire.left(failed_at + 0.05)[1]; ended = next((c["at"] for c in seen if fenced and c["id"] == m and c["at"] > fenced and (not c["is"] or c["is"]["phase"] == "stopped")), None)
        result["unwanted_run"] = {"said": said[1:], "left_the_server": anew and wire.left(anew, opened)[0], "resets_of_the_connection": ends.count(own), "of_others": len(ends) - ends.count(own), "left_later": wire.left(opened)[0], "fenced_after_s": anew and fenced and round(fenced - anew, 2), "ended_after_the_fence_s": ended and round(ended - fenced, 1)}
    writer.stopping = True; say("late", **result)
    for vm in "w0", "w1":
        lines = [(float(at), text) for at, text in re.findall(r"^(\d+\.\d+) \S+ understudy\[\d+\]: (.*)$", journal(vm, "understudy", began - 5), re.M) if float(at) > failed_at - 1.2]
        for at, text in lines[:14]: print(f"      {vm} agent {rel(at):+.2f} s  {text[:190]}", flush=True)
    return result

def main():
    how, rounds = sys.argv[1], int(sys.argv[2]); say("the lab", cluster=vj("cluster version")); done = []
    subprocess.run([f"{cuts.here}/on", "-p", "ctl", f"{cuts.here}/node/watch.py"], check=True)
    on("ctl", "pkill -f '[w]atch.py' || true"); on("ctl", f"VIRTAX_API={cuts.api} VIRTAX_API_KEY=$(cat ~/lab/.virtax-state/api-key) nohup python3 watch.py > watch.log 2>&1 < /dev/null &")
    for n in range(rounds):
        try: done.append(one(how, n + 1, (DELAYS if how in FAIL else OPEN)[n % len(DELAYS)]))
        except (RuntimeError, OSError, subprocess.SubprocessError, ValueError, KeyError, TypeError) as error: say("this round ended early", n=n + 1, how=how, why=repr(error)[:400])
        with open(f"{cuts.here}/watch-{how}.log", "w") as file: file.write(on("ctl", "cat watch.log"))
        try: agent("w1", "start"); clean()
        except (RuntimeError, OSError, subprocess.SubprocessError, ValueError) as error: say("the lab is not clean", why=repr(error)[:300]); break
    say("all late", how=how, rounds=len(done), rounds_with_loss=sum(bool(r.get("lost")) for r in done), rounds_with_a_false_ready_point=sum(r["false_ready"] > 0 for r in done), connections_kept=sum(r["connection"].startswith("lives") for r in done), undecided=sum(r["connection"].startswith("undecided") for r in done))

if __name__ == "__main__": main()
