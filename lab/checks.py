#!/usr/bin/env python3
"""The promises of docs/correctness.md, one after the other, on the cluster of the lab. Every line must say "pass".
usage: checks.py"""
import base64, subprocess, sys, time
import cuts
from cuts import Writer, machine, on, safe, until, vj, vx

failed = []
def check(what, true, found=""):
    print(f"{'pass' if true else 'FAIL'}  {what}{f': {found}' if found != '' else ''}", flush=True)
    if not true: failed.append(what)
def shell(m, line): return vx(f"machine exec {m} -- sh -c '{line}'", check=False)
def listen(address, seconds): return f"sudo timeout {seconds} tcpdump -tt -lni any -Q out 'src host {address}' 2>/dev/null | grep -vE 'virtax-x|us[01]' || true"
def sent_by(vm, address, seconds): return on(vm, listen(address, seconds)).strip()
def cut_off(vm, cut):
    """Drops what goes between a server and the control node, and the agents' heartbeats. Storage and clients stay."""
    for rule in "-p tcp -m multiport --ports 7400,7401,7402,7403", "-p udp --dport 7415":
        on(vm, f"for c in INPUT OUTPUT; do sudo iptables -{'I' if cut else 'D'} $c {rule} -j DROP; done")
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
    until("a safe point", safe); boot = vj(f"machine get {new}")["shape"]["devices"][0]["disk"]
    ticks = base64.b64encode(b"i=0; while :; do i=$((i+1)); echo $i >> /data/ticks; sync; sleep 0.1; done").decode()
    shell(new, f"echo {ticks} | base64 -d > /data/tick.sh; nohup sh /data/tick.sh > /dev/null 2>&1 &"); time.sleep(6)
    cut_off("w1", True); cut = time.time()
    back = until("the takeover", lambda: (lambda x: x and x["on"] == "worker-0" and x)(machine()))["id"]; took = time.time() - cut; goes_on(writer, time.time())
    check("the machine is taken over", back != new, f"seen after {took:.1f} s"); check("the client goes on over its one connection", writer.wrong is None, writer.wrong or f"{writer.confirmed} confirmed")
    check("the old machine still runs beside the new one, unheard", "1" == on("w1", "ip -br link | grep -c virtax-x || true").strip())
    shape = vj(f"machine get {back}")["shape"]["devices"]; heard = sent_by("w1", shape[1]["address"], 8); check("no packet of it leaves its server", heard == "", heard[:300])
    written = shell(back, "cat /data/ticks").split()
    check("both write to a disk of their own", shape[0]["disk"] != boot); check("the new one's file has each number once, in order", written == [str(n + 1) for n in range(len(written))], f"{len(written)} numbers")
    cut_off("w1", False); before = writer.confirmed; until("the old machine is gone", lambda: on("w1", "ip -br link | grep -c virtax-x || true").strip() == "0", 90); time.sleep(5)
    check("once the cut heals, its server ends it", True); check("the client noticed nothing", writer.wrong is None and writer.confirmed > before, writer.wrong or writer.confirmed - before)

    print("\n3. The cut comes after an epoch was confirmed and before it is let out, which is stretched to 8 s. It goes out beside the new machine.")
    until("a safe point", safe); on("w0", "echo UNDERSTUDY_LATE=8000 | sudo tee -a /etc/understudy.env > /dev/null; sudo systemctl restart understudy"); time.sleep(2)
    last = lambda: on("w0", "sudo journalctl -u understudy -o cat -n 1"); until("an epoch is safe", lambda: " safe in " in last()); until("the next one is confirmed", lambda: "let out in" in last())
    cut_off("w0", True); listening = subprocess.Popen([f"{cuts.here}/on", "w0", listen(shape[1]["address"], 25)], stdout=subprocess.PIPE, text=True)
    there = until("the takeover", lambda: (lambda x: x and x["on"] == "worker-1" and x)(machine())); after = time.time(); late = listening.communicate()[0].strip().splitlines()
    beside = [line for line in late if float(line.split()[0]) > after]
    check("the late epoch went out after the takeover", len(beside) > 0, f"{len(beside)} packets"); goes_on(writer, time.time())
    check("the client goes on, every number in order", writer.wrong is None and there["id"] != back, writer.wrong or f"{writer.confirmed} confirmed")
    cut_off("w0", False); on("w0", "sudo sed -i /UNDERSTUDY_LATE/d /etc/understudy.env; sudo systemctl restart understudy")
    writer.stopping = True; print(f"\n{len(failed)} failed"); sys.exit(bool(failed))

if __name__ == "__main__": main()
