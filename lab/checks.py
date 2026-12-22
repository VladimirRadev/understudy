#!/usr/bin/env python3
"""The promises of docs/correctness.md, one after the other, on the cluster of the lab. Every line must say "pass".
usage: checks.py"""
import sys, time
import cuts
from cuts import Writer, machine, on, safe, until, vj, vx

failed = []
def check(what, true, found=""):
    print(f"{'pass' if true else 'FAIL'}  {what}{f': {found}' if found != '' else ''}", flush=True)
    if not true: failed.append(what)
def shell(m, line): return vx(f"machine exec {m} -- sh -c '{line}'", check=False)
def goes_on(writer, since, limit=60): return until("the client goes on", lambda: writer.wrong or writer.replies[-1][0] > since, limit)

def main():
    m, port = cuts.start("checks-" + time.strftime("%H%M%S"), "--label understudy=on")
    writer = Writer(port); writer.start(); until("a safe point", safe)

    print("\n1. The agent dies. The hold stays shut, and the machine is taken over although its server lives.")
    shell(m, "echo early > /data/early; sync"); time.sleep(5)
    on("w0", "sudo systemctl kill -s KILL understudy; sudo systemctl stop understudy"); time.sleep(1); stopped = time.time(); quiet = writer.confirmed
    shell(m, "echo late > /data/late; sync"); time.sleep(0.3)
    check("nothing leaves a hold whose agent is dead", writer.confirmed == quiet or writer.replies[-1][0] > stopped + 1, writer.confirmed - quiet)
    new = until("the takeover", lambda: (lambda x: x and x["on"] == "worker-1" and x)(machine()))["id"]; goes_on(writer, time.time())
    check("the client goes on over its one connection", writer.wrong is None, writer.wrong or f"{writer.confirmed} confirmed")
    files = shell(new, "cd /data; ls").split()
    check("a file written before the last safe point is there", "early" in files); check("a file written and synced after it is not", "late" not in files)
    on("w0", "sudo systemctl start understudy"); until("the old machine is gone", lambda: len(vj("machine list")["machines"]) == 1, 60); time.sleep(3)
    check("its old server has ended the old machine", "0" == on("w0", "ip -br link | grep -c virtax-x || true").strip())

    print("\n2. The server is cut off from the control node and the other agent, but it lives and still reaches its clients.")
    until("a safe point", safe); time.sleep(5)
    rule = "-p tcp -m multiport --ports 7400,7401,7402,7403 -j DROP"; beat = "-p udp --dport 7415 -j DROP"
    on("w1", f"for c in INPUT OUTPUT; do sudo iptables -I $c {rule}; sudo iptables -I $c {beat}; done"); cut = time.time()
    back = until("the takeover", lambda: (lambda x: x and x["on"] == "worker-0" and x)(machine()))["id"]; took = time.time() - cut; goes_on(writer, time.time())
    check("the machine is taken over", back != new, f"seen after {took:.1f} s"); check("the client goes on over its one connection", writer.wrong is None, writer.wrong or f"{writer.confirmed} confirmed")
    check("the old machine still runs beside the new one, unheard", "1" == on("w1", "ip -br link | grep -c virtax-x || true").strip())
    address = vj(f"machine get {back}")["shape"]["devices"][1]["address"]
    heard = on("w1", f"sudo timeout 8 tcpdump -lni any -Q out 'src host {address}' 2>/dev/null | grep -vE 'virtax-x|us[01]' || true").strip()
    check("no packet of it leaves its server", heard == "", heard[:300])
    on("w1", f"for c in INPUT OUTPUT; do sudo iptables -D $c {rule}; sudo iptables -D $c {beat}; done"); before = writer.confirmed
    until("the old machine is gone", lambda: on("w1", "ip -br link | grep -c virtax-x || true").strip() == "0", 90); time.sleep(5)
    check("once the cut heals, its server ends it", True); check("the client noticed nothing", writer.wrong is None and writer.confirmed > before, writer.wrong or writer.confirmed - before)
    writer.stopping = True; print(f"\n{len(failed)} failed"); sys.exit(bool(failed))

if __name__ == "__main__": main()
