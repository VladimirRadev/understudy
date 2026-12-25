#!/usr/bin/env python3
"""Part 9 of the checks alone, many times: a server that lives is cut off from the control node and the other agent for 1 to 5 s. After each
cut one machine must be left, with a safe point, and the client must go on over its one connection."""
import random, subprocess, sys, time
import cuts
from cuts import Writer, machine, on, safe, until, vj

def cut_off(vm, cut):
    for rule in "-p tcp -m multiport --ports 7400,7401,7402,7403", "-p udp --dport 7415":
        on(vm, f"for c in INPUT OUTPUT; do sudo iptables -{'I' if cut else 'D'} $c {rule} -j DROP; done")

seed = int(sys.argv[1]) if len(sys.argv) > 1 else int(time.time()); lengths = random.Random(seed)
print("The cluster:", vj("cluster version"), "seed", seed, flush=True)
m, port = cuts.start("short-" + time.strftime("%H%M%S"), "--label understudy=on"); writer = Writer(port); writer.start(); moved = bad = 0
resets = subprocess.Popen(["sudo", "tcpdump", "-ttnnei", "any", "-U", f"tcp port {port} and tcp[13] & 4 != 0"], stdout=open(f"{cuts.here}/resets.log", "w"), stderr=subprocess.DEVNULL)
for n in range(200):
    wrong = None; server = until("a safe point", safe)["on"]; vm = "w" + server[-1]; time.sleep(1.5); length = lengths.uniform(1, 5)
    cut_off(vm, True); time.sleep(length); cut_off(vm, False); healed = time.time(); time.sleep(3)
    try:
        until("one machine is left and has a safe point", lambda: len(vj("machine list --label understudy=on")["machines"]) == 1 and not vj("machine list --label understudy=replaced")["machines"] and safe(), 60)
        until("the client goes on", lambda: writer.wrong or writer.replies[-1][0] > healed + 2, 60); wrong = writer.wrong; moved += machine()["on"] != server
    except RuntimeError as error: wrong = str(error)
    if wrong or n % 20 == 0: print(f"cut {n + 1}, {vm}, {length:.2f} s, healed at {healed:.1f}: {wrong or 'ok'}, {writer.confirmed} confirmed", flush=True)
    if wrong: bad += 1; break
from chains import takeovers
print(takeovers())
print(f"{bad} of {n + 1} short cuts went wrong, the machine had moved after {moved}, {writer.confirmed} confirmed"); sys.exit(bad > 0)
