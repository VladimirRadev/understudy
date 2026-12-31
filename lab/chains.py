#!/usr/bin/env python3
"""Takeovers in a row, many of a machine that has let nothing out yet, and most of them by a wrong verdict. In each round one to five things
happen to the servers, also at the same time: the agents do not hear each other, so that each takes the machine from the other again and again;
a server is cut off from the control node too; an agent is stopped for a moment and then goes on with what it was doing; an agent is
killed. Every fifth round ends with a power cut. The machine has two nets. After each round one machine must be left, with both nets, a safe point
and no point of another machine, and the client must go on over its one connection, every number in order.
usage: chains.py SEED [ROUNDS]"""
import random, re, subprocess, sys, threading, time
import cuts, quiet
from checks import power
from cuts import Writer, on, say, start, until, vj

def drop(flag, *rules): return "; ".join(f"for c in INPUT OUTPUT; do sudo iptables -{flag} $c {rule} -j DROP; done" for rule in rules)
def signal(name): return f"sudo systemctl kill -s {name} understudy"
beats, control = "-p udp --dport 7415", "-p tcp -m multiport --ports 7400,7401,7402,7403"
KINDS = {"unheard": (drop("I", beats), drop("D", beats)), "cut off": (drop("I", beats, control), drop("D", beats, control)),
         "stopped": (signal("STOP"), signal("CONT")), "killed": (signal("KILL"), "true")}

def protected(): return [vj(f"machine get {m['id']}") for m in vj("machine list --label understudy=on")["machines"]]
def nets(m): return [d["address"] for d in m["shape"]["devices"] if d.get("address")]
def settled():
    left, points = protected(), vj("point list").get("points", [])
    return len(left) == 1 and not vj("machine list --label understudy=replaced")["machines"] and left[0]["phase"] == "running" and len(nets(left[0])) == 2 \
        and {p["of"] for p in points} == {left[0]["id"]} and any(p.get("ready") for p in points) and left[0]
def may_go_on():
    """The server of the machine that has the address, once another one may go on from a point of it (README, "Limits")."""
    points = vj("point list").get("points", [])
    for m in protected():
        if nets(m) and ("understudy.held" in m.get("labels", {}) or any(p["of"] == m["id"] and p.get("ready") for p in points)): return m["on"]

def takeovers():
    """What the agents' logs say: how often a machine was taken over, how often one that had let nothing out, and the most of those in a row."""
    log = {vm: on(vm, "sudo journalctl -u understudy -o short-unix --no-pager -q") for vm in ("w0", "w1")}; let_out, row, older = set(), {}, 0
    for _, line in sorted((float(at), line) for text in log.values() for at, line in re.findall(r"^([\d.]+) \S+ understudy\[\d+\]: (.*)$", text, re.M)):
        if found := re.match(r"(\S+): epoch \d+ safe in", line): let_out.add(found[1])
        if found := re.match(r"(\S+): made in the place of (\S+), from epoch \d+ of (\S+)", line):
            new, old, of = found.groups(); row[new] = 0 if old in let_out else row.get(old, 0) + 1; older += of != old
    text = "\n".join(log.values()); early = [int(n) for n in re.findall(r"ms and (\d+) early packets", text)]
    return {"takeovers": len(row), "of_a_machine_that_had_let_nothing_out": sum(n > 0 for n in row.values()), "most_of_those_in_a_row": max(row.values(), default=0),
            "from_a_point_of_an_earlier_machine": older, "guards_that_met_half_a_fence": text.count("its nets are others now"), "gave_way": text.count("so it makes way"),
            "had_no_safe_point": len(set(re.findall(r"(\S+): there is no safe point to go on from", text))), "early_packets": sum(early)}

def main():
    seed, rounds = int(sys.argv[1]), int(sys.argv[2]) if len(sys.argv) > 2 else 30; chance = random.Random(seed); wrong = 0
    say("the lab", cluster=vj("cluster version"), seed=seed)
    # Who ends a connection: the last two digits of the sender's hardware address are those of the VM's number in lab/up.sh, in hex.
    subprocess.Popen(["sudo", "timeout", "7000", "tcpdump", "-ttlneqi", "lab0", "tcp[tcpflags] & tcp-rst != 0"], stdout=open(f"{cuts.here}/resets.log", "w"), stderr=subprocess.DEVNULL)
    quiet.listen()
    def begin():
        name = "chains-" + time.strftime("%H%M%S"); second = vj(f"network create --name {name}-b")["id"]; _, port = start(name, f"--label understudy=on --net eth1={second}", "--port 500-1023")  # virtax gives out low ports too, but seldom
        writer = Writer(port); writer.socket.settimeout(300); writer.start(); until("a safe point", settled); return writer
    writer = begin()
    for n in range(1, rounds + 1):
        at, steps = 0, []
        for _ in range(chance.randint(1, 5)):
            kind = chance.choices(list(KINDS), [3, 1, 1, 1])[0]; length = chance.uniform(1, 12) if kind == "unheard" else chance.uniform(0.3, 4); steps.append((round(at, 2), chance.choice(["w0", "w1"]), kind, round(length, 2))); at += chance.uniform(0, length + 1)
        result = {"n": n, "steps": steps}; began = time.time()
        try:
            doing = [threading.Thread(target=on, args=(vm, f"sleep {at}; {KINDS[kind][0]}; sleep {length}; {KINDS[kind][1]}")) for at, vm, kind, length in steps]
            [t.start() for t in doing]; [t.join() for t in doing]
            if n % 5 == 0:
                server = result["power_cut"] = until("a machine that another server may go on from", may_go_on, 90); vm = "w" + server[-1]; [on(v, "sudo journalctl --sync") for v in ("w0", "w1")]
                power(vm, "cut"); until("another server has it", lambda: may_go_on() not in (None, server), 60); power(vm, "on")
            left = until("one machine is left, with both nets and only its own points", settled, 120); result["settled_s"] = round(time.time() - began, 1); healed = time.time()
            until("the client goes on", lambda: writer.wrong or writer.replies and writer.replies[-1][0] > healed + 1, 180); result["goes_on_s"] = round(time.time() - began, 1); result["machine"] = left["id"]
        except (RuntimeError, subprocess.SubprocessError) as error: result["failed"] = str(error)[:300]
        result["confirmed"] = writer.confirmed; result["wrong"] = writer.wrong; say("round", **result)
        if "failed" in result or writer.wrong:
            try: quiet.stuck(writer)
            except (RuntimeError, OSError, subprocess.SubprocessError, ValueError) as error: say("not looked into", why=repr(error)[:300])
            wrong += 1; say("what is there", machines=[{k: m.get(k) for k in ("id", "on", "phase", "wanted", "labels")} | {"nets": nets(m)} for m in protected()], points=[(p["id"], p["of"], p.get("ready"), p["labels"]) for p in vj("point list").get("points", [])])
            if wrong == 3: break
            writer = begin()
    quiet.journal(); writer.stopping = True; say("all chains", rounds=n, went_wrong=wrong, **takeovers()); sys.exit(bool(wrong) or n < rounds)

if __name__ == "__main__": main()
