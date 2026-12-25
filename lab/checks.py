#!/usr/bin/env python3
"""Diagnosis of run 51831583692: a machine was started from its disk after a forced stop, Redis ended with code 1, and the read of the
file was cut short. Here a machine is taken over after a power cut and started from its disk, again and again. Is what it reads right?"""
import sys, time
import cuts
from cuts import machine, on, safe, until, vj, vx

def shell(m, line): return vx(f"machine exec {m} -- sh -c '{line}'", check=False)
def sums(m): return dict(reversed(line.split(None, 1)) for line in shell(m, "find /usr /bin /sbin /lib /etc -xdev -type f -exec md5sum {} +").splitlines() if len(line) > 33)
def phase(m): return vj(f"machine get {m}").get("phase")
def power(vm, what): cuts.subprocess.run([f"{cuts.here}/power", what, vm], check=True, capture_output=True)

print("The cluster:", vj("cluster version"), flush=True); bad = 0
m, port = cuts.start("disk-" + time.strftime("%H%M%S"), "--label understudy=on"); until("a safe point", safe); right = sums(m); print(len(right), "files", flush=True)
for n in range(40):
    now = until("a safe point", safe); shell(now["id"], ": > /data/blocks"); cuts.write_blocks(now["id"]); time.sleep(8); vm = "w" + now["on"][-1]
    power(vm, "cut"); new = until("the takeover", lambda: (lambda x: x and x["on"] != now["on"] and x)(machine()), 90)["id"]; power(vm, "on")
    cuts.returned("the old machine is ended", lambda: not vj("machine list --label understudy=replaced")["machines"]); until("a safe point", safe); time.sleep(n % 7)
    told = int(until("Redis answers", lambda: cuts.ask(port, b"GET", b"disk"), 90)); vx(f"machine stop {new} --force --wait"); ended = []
    for attempt in range(6):
        vx(f"machine start {new}")
        try: until("it runs", lambda: phase(new) == "running", 40)
        except RuntimeError: vx(f"machine stop {new} --force --wait"); continue
        time.sleep(5)
        if phase(new) == "running": break
        ended.append(vx(f"machine logs {new}", check=False)[-1500:]); until("it is off", lambda: phase(new) == "stopped", 30)
    where = vj(f"machine get {new}").get("on"); text = shell(new, "tr -cd \"0-9\\n\" < /data/blocks; echo end").split(); there = set(text[:-1]); lost = [k for k in range(1, told + 1) if str(k) not in there]; found = sums(new)
    wrong = [f for f in right if found.get(f) != right[f]]
    ok = text[-1:] == ["end"] and not lost and not wrong and not ended; bad += not ok
    print(f"round {n}: {vm} cut, started on {where}, {told} told, {len(lost)} missing{f' ({lost[0]} to {lost[-1]})' if lost else ''}, read to its end: {text[-1:] == ['end']}, {len(wrong)} of {len(right)} files differ {wrong[:4]}, Redis ended by itself {len(ended)} times", flush=True)
    for log in ended: print("   Redis said:", " | ".join(log.splitlines()[-12:]), flush=True)
    if bad >= 4: break
print(f"{bad} of {n + 1} rounds were not right"); sys.exit(bad > 0)
