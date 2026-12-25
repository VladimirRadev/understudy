#!/usr/bin/env python3
"""Diagnosis: a server that lives is cut off from the control node again and again, as in part 2 of the checks. Once the client's
connection was reset there. Who sends the reset? Packets are recorded at the client and on all servers; those of good rounds are dropped."""
import subprocess, sys, time
import cuts
from cuts import Writer, machine, on, safe, until, vx

def cut_off(vm, cut):
    for rule in "-p tcp -m multiport --ports 7400,7401,7402,7403", "-p udp --dport 7415":
        on(vm, f"for c in INPUT OUTPUT; do sudo iptables -{'I' if cut else 'D'} $c {rule} -j DROP; done")
def taps(vm): return on(vm, "ip -br link | grep -c virtax-x || true").strip()

m, port = cuts.start("reset-" + time.strftime("%H%M%S"), "--label understudy=on"); writer = Writer(port); writer.start(); bad = 0; rounds = int(sys.argv[1]) if len(sys.argv) > 1 else 150
print("The cluster:", cuts.vj("cluster version"), "public port", port, flush=True)
for n in range(rounds):
    server = until("a safe point", safe)["on"]; old = "w" + server[-1]; new = "w1" if old == "w0" else "w0"; time.sleep(1.5)
    dumps = [subprocess.Popen(line, stdout=open(f"{cuts.here}/reset-{n}-{where}.log", "w"), stderr=subprocess.DEVNULL) for where, line in [("client", ["sudo", "timeout", "14", "tcpdump", "-ttnnei", "any", f"tcp port {port}"])]
        + [(vm, [f"{cuts.here}/on", vm, f"sudo timeout 14 tcpdump -ttnnei any 'udp port 6081 or tcp port 6379 or tcp port {port}'"]) for vm in ("ctl", "w0", "w1")]]
    time.sleep(1.5); cut = time.time(); cut_off(old, True)
    until("the takeover", lambda: (lambda x: x and x["on"] != server)(machine()), 60)
    try: until("the client goes on", lambda: writer.wrong or writer.replies[-1][0] > cut + 2.5, 40)
    except RuntimeError as error: writer.wrong = str(error)
    time.sleep(1); cut_off(old, False); until("the old machine is gone", lambda: taps(old) == "0", 90); [d.wait() for d in dumps]
    print(f"round {n}: {old} cut off at {cut:.3f}, {writer.wrong or 'the client went on'}", flush=True)
    if writer.wrong:
        bad += 1; writer = Writer(port); writer.start()
        if bad == 6: break
    else:
        for where in "client", "ctl", "w0", "w1": open(f"{cuts.here}/reset-{n}-{where}.log", "w").close()
print(f"{bad} of {n + 1} rounds ended the connection")
