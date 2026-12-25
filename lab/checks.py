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
cuts.write_blocks(m); time.sleep(60); new = m; told = int(until("Redis answers", lambda: cuts.ask(port, b"GET", b"disk"), 90)); vx(f"machine update {m} --label understudy=off"); print(told, "told", flush=True)
for n in range(150):
    vx(f"machine stop {new} --force --wait"); vx(f"machine start {new}")
    try: until("it runs", lambda: phase(new) == "running", 40)
    except RuntimeError: print(f"round {n}: a guest hung at boot", flush=True); continue
    text = shell(new, "tr -cd \"0-9\\n\" < /data/blocks; echo end").split(); there = set(text[:-1]); lost = [k for k in range(1, told + 1) if str(k) not in there]; time.sleep(3); after = phase(new)
    if after == "running" and text[-1:] == ["end"] and not lost: continue
    bad += 1; log = vx(f"machine logs {new}", check=False); shown = vx(f"machine get {new}", check=False)
    print(f"round {n}: {after}, {len(lost)} missing{f' ({lost[0]} to {lost[-1]})' if lost else ''}, read to its end: {text[-1:] == ['end']}\n   Redis said: {' | '.join(log.splitlines()[-14:])}\n   vx says: {' | '.join(l.strip() for l in shown.splitlines() if 'nded' in l or 'ait' in l or 'hase' in l)}", flush=True)
    if after != "running":
        vx(f"machine start {new}"); until("it runs", lambda: phase(new) == "running", 60); time.sleep(6); text = shell(new, "tr -cd \"0-9\\n\" < /data/blocks; echo end").split(); there = set(text[:-1]); found = sums(new)
        print(f"   started once more: {len([k for k in range(1, told + 1) if str(k) not in there])} missing, {len([f for f in right if found.get(f) != right[f]])} files differ", flush=True)
    if bad >= 5: break
print(f"{bad} of {n + 1} starts were not right")
