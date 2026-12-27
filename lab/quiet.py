#!/usr/bin/env python3
"""What becomes of a connection whose client only listens, when its machine gets a successor. Such a client sends nothing by itself, so the first
packet after the takeover is the machine's. Shows the maps in which virtax's packet programs keep the connection, before and after, puts a missing
entry back by hand, and deletes one that is there. Then the same client on a machine without the agent: hibernated and woken, and moved.
usage: quiet.py [ROUNDS]"""
import json, socket, subprocess, sys, threading, time
import cuts
from checks import address_of, agent, taken_by
from cuts import ask, on, public, safe, say, start, until, vj, vx

class Quiet(threading.Thread):
    """Subscribes to `room`, and only listens from then on."""
    def __init__(self, port):
        super().__init__(daemon=True); self.port, self.heard, self.ended = port, {}, None
        self.socket = socket.create_connection((public, port), 30); self.socket.sendall(b"SUBSCRIBE room\r\n"); self.file = self.socket.makefile("rb"); [self.file.readline() for _ in range(6)]
        self.socket.settimeout(None); self.own = self.socket.getsockname(); self.start()
    def run(self):
        try:
            for line in self.file:
                if line.startswith((b"say:", b"pong")): self.heard[line.strip().decode()] = time.time()
            self.ended = "end of the stream"
        except OSError as error: self.ended = repr(error)
    def hears(self, what, limit):
        began = time.time()
        while time.time() < began + limit and what not in self.heard and not self.ended: time.sleep(0.1)
        return round(self.heard[what] - began, 1) if what in self.heard else self.ended or f"nothing in {limit} s"

def maps(vm, *words): return on(vm, f"sudo python3 maps.py {' '.join(words)}").strip()
def entry(address, own, port):
    """The key of a connection in both maps, and what the ingress node's says of it (`FlowKey` and `Back` in virtax's worker/network/maps)."""
    two = lambda n: n.to_bytes(2, "big").hex()
    return socket.inet_aton(address).hex() + socket.inet_aton(own[0]).hex() + two(6379) + two(own[1]) + "06000000", socket.inet_aton(public).hex() + two(port) + "0000"
def kept(address, own):
    """What the ingress node and both workers keep of one connection."""
    name = f"{own[0]}:{own[1]} > {address}:6379"; found = {}
    for vm, table in ("ctl", "VIRTAX_ENTERED"), ("w0", "VIRTAX_FLOWS"), ("w1", "VIRTAX_FLOWS"):
        there = json.loads(maps(vm, "show"))[table]; found[f"{vm} {table}"] = there.get(name) if isinstance(there, dict) else there
    return found
def tell(port, what): return ask(port, b"PUBLISH", b"room", what.encode()).decode()
def listen():
    """What goes between the client and the servers, for lab/packets.log, and between the servers in virtax's tunnel (UDP port 6082), for
    lab/tunnel.pcap.log. Seen on the bridge outside the servers."""
    for name, what in ("packets.log", ["-ttlnn", f"tcp and not port 22 and (host {public} or host 172.30.0.1)"]), ("tunnel.pcap.log", ["-U", "-s", "200", "-w", "-", "udp port 6082"]):
        subprocess.Popen(["sudo", "timeout", "7000", "tcpdump", "-i", "lab0", *what], stdout=open(f"{cuts.here}/{name}", "a"), stderr=subprocess.DEVNULL)
    for vm in "ctl", "w0", "w1": subprocess.run([f"{cuts.here}/on", "-p", vm, f"{cuts.here}/node/maps.py", f"{cuts.here}/node/knock.py"], check=True)
def journal():
    with open(f"{cuts.here}/ingress.log", "w") as file: file.write(on("ctl", "sudo journalctl -u virtax-ingress -o short-unix --no-pager -q | sed 's/\\x1b\\[[0-9;]*m//g'"))

def taken_over(rounds):
    m, port = start("quiet-" + time.strftime("%H%M%S"), "--label understudy=on"); until("a safe point", safe); until("Redis answers", lambda: ask(port, b"PING"))
    for n in range(rounds):
        now = until("a safe point", safe); here = "w" + now["on"][-1]; address = address_of(now["id"]); by_hand, by_itself, knocked = Quiet(port), Quiet(port), Quiet(port); all_three = by_hand, by_itself, knocked; key, back = entry(address, by_hand.own, port)
        tell(port, f"say:{n}a"); result = {"n": n, "before_s": [q.hears(f"say:{n}a", 20) for q in all_three], "kept_before": kept(address, by_hand.own)}; time.sleep(4)
        on(here, "sudo systemctl kill -s KILL understudy; sudo systemctl stop understudy"); taken_by("worker-" + str(1 - int(here[-1]))); agent(here, "start"); until("a safe point", safe)
        result["kept_after"] = kept(address, by_hand.own); result["clients_told"] = tell(port, f"say:{n}b"); result["after_s"] = [q.hears(f"say:{n}b", 15) for q in all_three]
        if f"say:{n}b" not in by_hand.heard:
            result["put_back"] = maps("ctl", "put", "VIRTAX_ENTERED", key, back); result["the_same_after_that_s"] = by_hand.hears(f"say:{n}b", 60)
            result["the_other_still_waits"] = f"say:{n}b" not in by_itself.heard; by_itself.socket.sendall(b"PING\r\n"); result["the_other_after_it_sent_something_s"] = by_itself.hears(f"say:{n}b", 60)
            there = "w" + until("one machine", safe)["on"][-1]; result["knocked"] = on(there, f"sudo python3 knock.py {knocked.own[0]} {knocked.own[1]} {public} {port}").strip(); time.sleep(1); result["kept_after_the_knock"] = kept(address, knocked.own)
            result["the_knocked_one_after_that_s"] = knocked.hears(f"say:{n}b", 60); tell(port, f"say:{n}d"); result["all_go_on_s"] = [q.hears(f"say:{n}d", 20) for q in all_three]; knocked.socket.sendall(b"PING\r\n"); result["and_the_knocked_one_is_answered_s"] = knocked.hears("pong", 20)
        else:
            result["deleted"] = maps("ctl", "delete", "VIRTAX_ENTERED", key); tell(port, f"say:{n}c"); result["after_that_s"] = [q.hears(f"say:{n}c", 15) for q in all_three]
            result["put_back"] = maps("ctl", "put", "VIRTAX_ENTERED", key, back); result["the_same_after_that_s"] = by_hand.hears(f"say:{n}c", 60)
        say("a client that only listens, over a takeover", **result); [q.socket.close() for q in all_three]
    vx(f"machine update {machine_of(port)} --label understudy=off")

def stuck(writer):
    """For lab/chains.py: what is kept of a connection that does not go on, and whether it does once the ingress node's entry is put back."""
    own, confirmed = writer.socket.getsockname(), writer.confirmed; m = until("one machine", safe); address = address_of(m["id"]); key, back = entry(address, own, writer.port)
    result = {"client": f"{own[0]}:{own[1]}", "machine": m["id"], "on": m["on"], "kept": kept(address, own), "a_new_connection_reads": ask(writer.port, b"GET", b"n").decode(), "confirmed": confirmed}
    if result["kept"]["ctl VIRTAX_ENTERED"] is None:
        result["put_back"] = maps("ctl", "put", "VIRTAX_ENTERED", key, back); began = time.time()
        while time.time() < began + 130 and writer.confirmed == confirmed and not writer.wrong: time.sleep(0.2)
        result["goes_on_after_s"] = round(time.time() - began, 1) if writer.confirmed > confirmed else None; time.sleep(5); result["confirmed_then"] = writer.confirmed
    say("a connection that does not go on", wrong=writer.wrong, **result)

def machine_of(port): return next(p["to"]["machine"] for p in vj("port list")["ports"] if p["port"] == port)
def without_the_agent():
    m, port = start("plain-" + time.strftime("%H%M%S")); address = address_of(m); until("Redis answers", lambda: ask(port, b"PING"))
    def once(what, *lines):
        quiet, first = Quiet(port), Quiet(port); vx(f"machine exec {m} -- redis-cli publish room say:{what}-a"); result = {"before_s": [q.hears(f"say:{what}-a", 20) for q in (quiet, first)], "kept_before": kept(address, quiet.own)}
        for line in lines: vx(line)
        until("it runs", lambda: vj(f"machine get {m}")["phase"] == "running"); time.sleep(3); result["kept_after"] = kept(address, quiet.own)
        first.socket.sendall(b"PING\r\n"); result["the_one_that_speaks_first_s"] = first.hears("pong", 20)
        result["told"] = vx(f"machine exec {m} -- redis-cli publish room say:{what}-b").strip(); result["after_s"] = [q.hears(f"say:{what}-b", 20) for q in (quiet, first)]; result["kept_then"] = kept(address, quiet.own)
        say(f"without the agent, {what}", on=vj(f"machine get {m}")["on"], **result)
    once("nothing-happens"); once("hibernated-and-woken", f"machine hibernate {m} --wait", f"machine wake {m} --wait"); once("moved", f"machine move {m} --to worker-1 --wait"); once("moved-back", f"machine move {m} --to worker-0 --wait")

def main():
    say("the lab", cluster=vj("cluster version"), release=vx("--version", check=False).strip()); listen(); wrong = 0
    for part in lambda: taken_over(int(sys.argv[1]) if len(sys.argv) > 1 else 3), without_the_agent:
        try: part()
        except (RuntimeError, OSError, subprocess.SubprocessError, ValueError, KeyError) as error: wrong += 1; say("this part ended early", why=repr(error)[:600])
        journal()
    sys.exit(bool(wrong))

if __name__ == "__main__": main()
