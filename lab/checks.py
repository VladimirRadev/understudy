#!/usr/bin/env python3
"""The promises of docs/correctness.md, one after the other, on the cluster of the lab. Every line must say "pass".
usage: checks.py               all of them
       checks.py processes     part 12 alone
       checks.py known-limit   a case that the agent does not cover, which is expected to fail"""
import base64, random, re, socket, struct, subprocess, sys, threading, time
import cuts
from cuts import Writer, machine, on, safe, until, vj, vx

failed = []
def check(what, true, found=""):
    print(f"{'pass' if true else 'FAIL'}  {what}{f': {found}' if found != '' else ''}", flush=True)
    if not true: failed.append(what)
def shell(m, line): return vx(f"machine exec {m} -- sh -c '{line}'", check=False)
def listen(address, seconds): return f"sudo timeout {seconds} tcpdump -tt -lni any -Q out 'src host {address}' 2>/dev/null | grep -vE 'virtax-x|us[01]' || true"
def times(text): return [float(line) for line in re.findall(r"^(\d+\.\d+) ", text, re.M)]
def sent_by(vm, address, seconds): return on(vm, listen(address, seconds)).strip()
def address_of(m): return vj(f"machine get {m}")["shape"]["devices"][1]["address"]
def taps(vm): return on(vm, "ip -br link | grep -c virtax-x || true").strip()
def cut_off(vm, cut):
    """Drops what goes between a server and the control node, and the agents' heartbeats. Storage and clients stay."""
    for rule in "-p tcp -m multiport --ports 7400,7401,7402,7403", "-p udp --dport 7415":
        on(vm, f"for c in INPUT OUTPUT; do sudo iptables -{'I' if cut else 'D'} $c {rule} -j DROP; done")
class Wire:
    """What a server sends of the machine that has this address, seen on the bridge outside the servers: on its way to the ingress node in virtax's tunnel (UDP port 6082),
    or past it under the server's own address. And what each run of the machine has said at its tap, and how much of that its hold has let go."""
    def __init__(self, vm, m, net="eth0"):
        number = {"w0": 220, "w1": 221}[vm]; self.vm, self.address, self.file = vm, socket.inet_aton(address_of(m)), f"{cuts.here}/wire-{time.time():.0f}.pcap"
        tap = 0x811c9dc5
        for byte in f"{m}/{net}".encode(): tap = (tap ^ byte) * 0x01000193 % 2 ** 32
        tap = f"{tap:08x}"[:15 - len("virtax-x")]; of = lambda device, what: f"$(cat /sys/class/net/{device}/{what} 2>/dev/null || echo -)"; held = "statistics/rx_packets"
        began = time.time(); there = float(on(vm, "date +%s.%N")); self.ahead = there - (began + time.time()) / 2  # the server's clock
        self.wire = subprocess.Popen(["sudo", "timeout", "300", "tcpdump", "-i", "lab0", "-U", "-s", "200", "-w", "-", f"ether src 52:54:00:77:00:{number:02x} and (udp port 6082 or (tcp and src host 172.30.0.{number} and dst host 172.30.0.1 and not src port 22))"], stdout=open(self.file, "wb"), stderr=subprocess.DEVNULL)
        line = f"for i in $(seq 1500); do echo {of('virtax-x' + tap, 'ifindex')} {of('virtax-x' + tap, held)} {of('us0p-' + tap, held)} {of('us1p-' + tap, held)}; sleep 0.1; done"
        self.said = subprocess.Popen([f"{cuts.here}/on", vm, line], stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True); time.sleep(1)
    def end(self):
        """For each tap that the machine has had: how many packets it has sent there, and how many of them its hold has let go."""
        self.wire.terminate(); self.said.terminate(); runs = {}
        for line in self.said.communicate()[0].splitlines():
            index, *counts = line.split()
            if index != "-" and len(counts) == 3: runs[index] = [max(a, int(b) if b != "-" else 0) for a, b in zip(runs.get(index, [0, 0, 0]), counts)]
        return [{"said": said, "let_go": max(near, far)} for said, near, far in runs.values()]
    def left(self, since, until_=9e9):
        """How many packets of the machine left the server between two moments of its clock, and to which ports of clients those went that ended a connection."""
        data = open(self.file, "rb").read(); at, found, ends = 24, 0, []
        while at + 16 <= len(data):
            seconds, micros, length, _ = struct.unpack("<IIII", data[at:at + 16]); packet = data[at + 16:at + 16 + length]; at += 16 + length; inner = re.search(rb"\x45.{11}" + re.escape(self.address), packet, re.S); past = packet[23:24] == b"\x06"
            if (inner or past) and since < seconds + micros / 1e6 + self.ahead < until_:
                ip = inner.start() if inner else 14; found += 1
                if packet[ip + 9:ip + 10] == b"\x06" and len(packet) > ip + 33 and packet[ip + 33] & 4: ends.append(int.from_bytes(packet[ip + 22:ip + 24], "big"))
        return found, ends
def goes_on(writer, since, limit=60): return until("the client goes on", lambda: writer.wrong or writer.replies[-1][0] > since, limit)
def taken_by(worker): return until(f"the takeover by {worker}", lambda: (lambda x: x and x["on"] == worker and x)(machine()))["id"]
def agent(vm, what): on(vm, f"sudo systemctl {what} understudy")
def power(vm, what):
    subprocess.run([f"{cuts.here}/power", what, vm], check=True, capture_output=True)
    if what == "on":
        until(f"{vm} answers", lambda: on(vm, "systemctl is-active virtax-worker").strip() == "active"); time.sleep(5)
        until(f"{vm} is alive", lambda: any(k["name"] == f"worker-{vm[-1]}" and k["health"] == "alive" for k in vj("node list")["members"]))
def next_writer(writer, port):
    """Another client in the place of `writer`, once that has its last answer. It may have sent that question long ago, before a power
    cut, and asked between two questions of the new one it would look like a write too many."""
    writer.stopping = True; writer.join(60); writer = Writer(port); writer.start(); return writer
def has(port, key=b"n"): return int(until("Redis answers", lambda: cuts.ask(port, b"GET", key), 90))
def missing(m, told):
    """The numbers up to `told` that are not on the disk of the machine (cuts.write_blocks). A machine whose Redis has ended is off, and
    what it had read by then says nothing: it is started again, and what Redis said is printed."""
    def read():
        text = shell(m, 'tr -cd "0-9\\n" < /data/blocks; echo end').split()
        if text[-1:] == ["end"]: return text
        if vj(f"machine get {m}")["phase"] == "stopped": print("      Redis ended by itself:", " | ".join(vx(f"machine logs {m}", check=False).splitlines()[-8:])[-900:], flush=True); vx(f"machine start {m}")
    there = set(until("the file is read to its end", read, 200)); return [n for n in range(1, told + 1) if str(n) not in there]

def holds(what, true, limit=90):
    try: until(what, true, limit); return True
    except RuntimeError: return False
def forks(writer):
    """Two machines made from points of one that was taken over once, as virtax's documentation shows it (docs.virtax.dev/build/fork)."""
    writer.stopping = True; cuts.end(until("one machine", machine)["id"])
    for old in vj("machine list").get("machines", []): vx(f"machine stop {old['id']} --force --wait"); vx(f"machine remove {old['id']}")
    m, port = cuts.start("original", "--label understudy=on"); net = vj(f"machine get {m}")["shape"]["devices"][1]["network"]; writer = Writer(port); writer.start(); until("a safe point", safe); time.sleep(3)
    power("w0", "cut"); m = taken_by("worker-1"); power("w0", "on"); stood = cuts.returned("its old machine is ended", lambda: not vj("machine list --label understudy=replaced")["machines"]); print(f"      virtax-control had to be started again: {stood}"); until("a safe point", safe)
    def points(of): return [p for p in vj("point list").get("points", []) if p["of"] == of and p.get("ready")]
    def fork(point, name, worker):
        copy = vj(f"disk copy {next(d['disk'] for d in point['disks'] if d['name'] == 'boot')} --name {name}")["id"]; vx(f"disk wait {copy}")
        made = vj(f"machine create {copy} --point {point['id']} --name {name} --net eth0={net} --on {worker}")["id"]; until(f"{name} runs", lambda: vj(f"machine get {made}")["phase"] == "running", 60)
    def by_hand(of, name): point = until("a point taken by hand", lambda: vj(f"machine capture {of} --name {name}")["id"]); vx(f"point wait {point}"); return point
    # One from a point that somebody takes, and one from the newest point of the agent, which removes it soon: so the agents pause meanwhile.
    ours = [by_hand(m, "point-1")]; fork(vj(f"point get {ours[0]}"), "fork-1", "worker-0")
    both = [threading.Thread(target=agent, args=(vm, "stop")) for vm in ("w0", "w1")]; [t.start() for t in both]; [t.join() for t in both]  # at once, or one calls the other silent
    newest = max((p for p in points(m) if "understudy.epoch" in p["labels"]), key=lambda p: int(p["labels"]["understudy.epoch"]), default=None)
    if newest: fork(newest, "fork-2", "worker-1")
    [agent(vm, "start") for vm in ("w1", "w0")]
    if not newest: check("the original keeps its safe point beside a fork", False, [(x["name"], x["labels"]["understudy"]) for x in vj("machine list")["machines"]]); return
    def there(): return {x["name"]: x for x in vj("machine list --label understudy=on")["machines"] if x["phase"] == "running"}
    def protected(on):
        """Whether the three run on these servers, each with a safe point that the agent took of it."""
        def true():
            now = there(); own = {p["of"] for p in vj("point list").get("points", []) if p.get("ready") and "understudy.epoch" in p["labels"] and p["id"] not in ours}
            return {name: x["on"] for name, x in now.items()} == dict(zip(("original", "fork-1", "fork-2"), on)) and {x["id"] for x in now.values()} <= own
        return true
    def counts(): return {name: int(vx(f"machine exec {there()[name]['id']} -- redis-cli get n")) for name in ("fork-1", "fork-2")}
    def leads_to(): return next(p.get("to", {}).get("machine") for p in vj("port list")["ports"] if p["port"] == port)
    ready = holds("three machines", protected(["worker-1", "worker-0", "worker-1"])); time.sleep(20); now = there()
    check("the original and both forks are there after 20 s, each with a safe point of its own", ready and holds("three machines", protected(["worker-1", "worker-0", "worker-1"]), 10) and now["original"]["id"] == m, sorted(now))
    if ready:
        ours.append(by_hand(now["fork-2"]["id"], "point-2")); had = counts(); until("a safe point", protected(["worker-1", "worker-0", "worker-1"])); known = writer.confirmed; power("w1", "cut"); cut = time.time()
        check("after the next power cut all three are there on the other server, each with a safe point of its own", holds("three machines", protected(["worker-0"] * 3)), sorted((x["name"], x["on"]) for x in there().values())); goes_on(writer, cut + 2)
        check("the public port leads to the original, which has every confirmed write", leads_to() == there()["original"]["id"] and has(port) >= known, f"{known} confirmed, Redis has {has(port)}")
        check("each fork has what it had", counts() == had, had); power("w1", "on"); cuts.returned("the old machines are ended", lambda: not vj("machine list --label understudy=replaced")["machines"])
    check("the client of the original goes on over its one connection", writer.wrong is None and leads_to() == there().get("original", {}).get("id"), writer.wrong or f"{writer.confirmed} confirmed")
    left = {p["id"] for p in vj("point list")["points"]}; check("the points that somebody took are left alone", set(ours) <= left, [p in left for p in ours])

def stopped_early():
    """Somebody stops the new machine before its takeover is done, perhaps before it has run at all, and starts it again later."""
    _, port = cuts.start("stopped-" + time.strftime("%H%M%S"), "--label understudy=on"); until("a safe point", safe); time.sleep(3); power("w0", "cut")
    m = until("the new machine", lambda: next((x["id"] for x in vj("machine list --label understudy=on")["machines"] if x.get("on") == "worker-1"), None), 60); vx(f"machine stop {m} --force --wait")
    let_out = on("w1", f"sudo journalctl -u understudy -o cat --no-pager | grep -cE '^{m}: epoch [0-9]+ safe in' || true").strip(); time.sleep(4); until("it is started", lambda: vx(f"machine start {m}") or True, 30)
    heard = holds("Redis answers", lambda: cuts.ask(port, b"PING", wait=5) == b"PONG")
    check("a machine that was stopped in the middle of its takeover is heard when it runs again, and has a safe point", heard and holds("a safe point", safe) and machine()["id"] == m, f"it had let out {let_out} epochs before")
    power("w0", "on"); cuts.returned("the old machine is ended", lambda: not vj("machine list --label understudy=replaced")["machines"])

def known_limit():
    """Not a promise: it shows a case that the agent does not cover, and is EXPECTED TO FAIL (docs/correctness.md, "Known, and left as it is"). Somebody
    stops the new machine by force before its takeover is done, as soon as its hold is closed, and starts it again. It has another tap then, without a
    hold, and what it answers before the agent notices leaves its server although the machine could still be taken back to the point of the one before."""
    _, port = cuts.start("stopped-" + time.strftime("%H%M%S"), "--label understudy=on"); old = until("a safe point", safe)["id"]; address = address_of(old)
    talk = base64.b64encode(b"i=0; while :; do i=$((i+1)); echo $i; sleep 0.05; done | nc -u 172.30.0.1 " + str(port).encode()).decode(); shell(old, f"echo {talk} | base64 -d > /tmp/talk.sh; nohup sh /tmp/talk.sh > /dev/null 2>&1 &")  # it always has something to say, to a port of its own, because the machines of earlier rounds still talk
    time.sleep(6); power("w0", "cut")
    # In one loop on the control node: between the closing of the hold and the moment in which the machine runs there are some tenths of a second.
    vx_there = f"export VIRTAX_API={cuts.api} VIRTAX_API_KEY=$(cat ~/lab/.virtax-state/api-key); "; held = "vx machine list --label understudy.held=yes --label understudy.at=worker-1 --json | grep -oE 'mch_[0-9a-z]+' | head -1"
    m = on("ctl", vx_there + f"for i in $(seq 1500); do m=$({held}); [ -n \"$m\" ] && break; sleep 0.02; done; vx machine stop $m --force --wait > /dev/null; echo $m").split()[-1]
    had_run = not vj(f"machine get {m}").get("from"); time.sleep(4)  # `from` is the point it starts from, until it has run
    # What it says to the outside leaves under the address of its server, and its answers to clients under its own. What a hold lets out passes a device us0-... or us1-... before.
    leaving = f"sudo timeout 45 tcpdump -tt -lni any -Q out '(ip and src host {address}) or udp dst port {port}' 2>/dev/null | grep -v virtax-x || true"
    listening = subprocess.Popen([f"{cuts.here}/on", "w1", leaving], stdout=subprocess.PIPE, text=True); time.sleep(2)
    older = [p["id"] for p in vj("point list").get("points", []) if p["of"] in (old, m) and "understudy.epoch" in p["labels"]]
    began = float(on("w1", "date +%s.%N")); until("it is started", lambda: vx(f"machine start {m}") or True, 30); where = vj(f"machine get {m}").get("on")
    heard = holds("Redis answers", lambda: cuts.ask(port, b"PING", wait=5) == b"PONG")
    check("a machine that was stopped in the middle of its takeover is heard when it runs again, and has a safe point", heard and holds("a safe point", safe) and machine()["id"] == m)
    seen = [(float(at), device, rest) for at, device, rest in re.findall(r"^(\d+\.\d+) (\S+) +Out (.*)$", listening.communicate()[0], re.M) if float(at) > began]
    let_out = min((at for at, device, _ in seen if re.match("us[01]-", device)), default=9e9); left = [x for x in seen if not re.match("us[01]", x[1])]; bare = [x for x in left if x[0] < let_out]
    log = re.findall(r"^([\d.]+) \S+ understudy\[\d+\]: (\S+): (.*)$", on("w1", "sudo journalctl -u understudy -o short-unix --no-pager -q"), re.M)
    print("      the agent:", " | ".join([f"{float(at) - began:.2f} s {line[:70]}" for at, of, line in log if float(at) > began and (of == m or "tap" in line)][:7]))
    print(f"      it was started again on {where}; it had run before it was stopped: {had_run}; points that it could be taken back to: {len(older)}; the hold let the first packet out after {let_out - began:.2f} s; {len(left)} left in all")
    for at, device, rest in bare[:5]: print(f"      past the hold: {at - began:.3f} s {device} {rest[:110]}")
    check("as long as it could be taken back, nothing leaves its server past the hold", let_out < 9e9 and not (older and bare), f"{len(bare)} packets")
    power("w0", "on"); cuts.returned("the old machine is ended", lambda: not vj("machine list --label understudy=replaced")["machines"])

def processes():
    """virtax's worker and the machine's process die on a server that lives, as when its memory is used up. The worker comes back and starts the machine
    again from its disks. After that three things that look the same to an agent that did not see them, and are not: somebody stops the machine, hibernates
    it, or takes its net away, and takes that back at once. And at the end the control node starts again too, and does not remember what happened."""
    import late
    _, port = cuts.start("processes-" + time.strftime("%H%M%S"), "--label understudy=on"); until("a safe point", safe); writer = Writer(port); writer.start(); time.sleep(4)
    late.fail("killed", 0.1)[1].wait(60); died = time.time()
    went_on = holds("the client goes on", lambda: writer.wrong or writer.replies[-1][0] > died + 1, 60) and writer.wrong is None; told = writer.confirmed; found = has(port)
    check("no confirmed write is lost when the worker and the machine's process die", found >= told > 0, f"{told} confirmed, Redis has {found}")
    check("the client goes on over its one connection", went_on, writer.wrong or f"{writer.confirmed} confirmed"); writer.stopping = True; time.sleep(3)
    there = f"export VIRTAX_API={cuts.api} VIRTAX_API_KEY=$(cat ~/lab/.virtax-state/api-key); "
    def at_once(first, then):
        """Both in one line on the control node. Says which machine it was and what its Redis had, and waits until it runs again and has a safe point.
        virtax calls a hibernation off when the agent takes a point in the same moment, so the first is tried again."""
        m = until("a safe point", safe)["id"]; [cuts.ask(port, b"INCR", b"n") for _ in range(5)]; time.sleep(1); had = has(port)
        on("ctl", there + f"for i in 1 2 3 4 5 6 7 8 9; do vx machine {first.format(m)} && break; done && vx machine {then.format(m)}")
        time.sleep(6); settled = holds("a safe point", safe); return m, had, settled and machine()["id"] == m
    def redis(m): return int(until("Redis answers inside", lambda: vx(f"machine exec {m} -- redis-cli get n") or "0\n").strip() or 0)
    _, had, same = at_once("stop {} --force --wait", "start {} --wait"); found = has(port)
    check("a machine that somebody stops and starts at once comes from its disks, not from its last point", same and had > 0 == found, f"Redis had {had} and has {found}")
    m, had, same = at_once("hibernate {} --wait", "wake {} --wait"); check("one that somebody hibernates and wakes at once goes on as it is", same and redis(m) == had > 0, f"Redis had {had} and has {redis(m)}")
    net = next(d for d in vj(f"machine get {m}")["shape"]["devices"] if "address" in d)
    m, had, same = at_once("unplug {} eth0", f"plug {{}} net eth0 {net['network']}"); check("one whose net somebody takes away and gives back at once goes on as it is", same and redis(m) == had > 0, f"Redis had {had} and has {redis(m)}")
    [cuts.ask(port, b"INCR", b"n") for _ in range(5)]; now = until("a safe point", safe); m, vm = now["id"], "w" + now["on"][-1]; wire = Wire(vm, m); late.fail("killed", 0.1, vm)[1].wait(60); died = float(on(vm, "date +%s.%N")); on("ctl", "sudo systemctl restart virtax-control")
    until("it runs anew", lambda: int(on(vm, f"sudo journalctl -u virtax-worker -o cat -q --since @{int(died)} | grep -c 'the machine runs.*{m}' || true")))
    last = on(vm, f"cat /run/understudy/{m}").split()[0]; heard = holds("Redis answers", lambda: cuts.ask(port, b"PING", wait=3), 40); there = [p["id"] for p in until("the points", lambda: vj("point list")).get("points", []) if p["of"] == m]
    check("when virtax does not remember why a machine runs anew, it is not heard, and its last point alone is kept", not heard and there == [last], on(vm, f"sudo journalctl -u understudy -o cat -q | grep {m} | tail -1").strip())
    opened = float(on(vm, "date +%s.%N")); vx(f"machine update {m} --label understudy=off"); check("once its label is taken off, it goes on as it is", holds("Redis answers", lambda: cuts.ask(port, b"PING", wait=5) == b"PONG", 60) and not vj("point list").get("points"), f"Redis has {has(port)}")
    time.sleep(1); runs = wire.end(); left, after = wire.left(died + 1, opened)[0], wire.left(opened)[0]
    check("nothing of a run that nobody asked for leaves the server, although it speaks", left == 0 and after > 0 and runs[-1]["said"] > 0, f"it said {runs[-1]['said']} packets at its tap, {left} left the server before the label was taken off, {after} after it")

def main():
    import late
    if sys.argv[1:] == ["processes"]: print("The cluster:", vj("cluster version")); processes(); print(f"\n{len(failed)} failed"); sys.exit(bool(failed))
    if sys.argv[1:] == ["known-limit"]: print("The cluster:", vj("cluster version"), "\n\nA known limit, expected to fail:"); known_limit(); print(f"\n{len(failed)} failed"); sys.exit(bool(failed))
    print("The cluster:", vj("cluster version"))
    # This part comes first. Its kill meets every machine on the server, and those that other parts leave there would all boot at once.
    print("\n12. virtax's worker and the machine's process die, and the server lives."); processes(); late.clean()
    m, port = cuts.start("checks-" + time.strftime("%H%M%S"), "--label understudy=on"); writer = Writer(port); writer.start(); until("a safe point", safe)

    print("\n1. The agent dies. The hold stays shut, and the machine is taken over although its server lives.")
    until("the early file is written", lambda: "early" in shell(m, "echo early > /data/early; sync; ls /data")); time.sleep(5); address = address_of(m)
    listening = subprocess.Popen([f"{cuts.here}/on", "w0", listen(address, 30)], stdout=subprocess.PIPE, text=True); time.sleep(2)
    agent("w1", "stop")  # so that there is time for the late file
    on("w0", "sudo systemctl kill -s KILL understudy; sudo systemctl stop understudy"); stopped = float(on("w0", "date +%s.%N"))
    written = shell(m, "echo late > /data/late; sync; ls /data").split(); time.sleep(3); agent("w1", "start")
    new = taken_by("worker-1"); goes_on(writer, time.time())
    check("the client goes on over its one connection", writer.wrong is None, writer.wrong or f"{writer.confirmed} confirmed")
    leaked = [t for t in times(listening.communicate()[0]) if t > stopped + 0.2]
    check("nothing leaves a hold whose agent is dead", leaked == [], leaked[:2])
    files = shell(new, "ls /data").split(); check("a file written before the last safe point is there", "early" in files)
    check("a file written and synced after it is not", "late" in written and "late" not in files, f"the old machine had {written}")
    agent("w0", "start"); until("the old machine is gone", lambda: len(vj("machine list")["machines"]) == 1, 60); time.sleep(3)
    check("its old server has ended the old machine", taps("w0") == "0")

    print("\n2. The server is cut off from the control node and the other agent, but it lives and still reaches its clients.")
    until("a safe point", safe); boot = vj(f"machine get {new}")["shape"]["devices"][0]["disk"]
    ticks = base64.b64encode(b"i=0; while :; do i=$((i+1)); echo $i >> /data/ticks; sync; sleep 0.1; done").decode()
    ticking = f"[ -e /data/tick.sh ] || {{ echo {ticks} | base64 -d > /data/tick.sh; nohup sh /data/tick.sh > /dev/null 2>&1 & }}; sleep 1; cat /data/ticks"
    until("the machine writes its numbers", lambda: shell(new, ticking).split()[1:], 60); time.sleep(6)
    cut_off("w1", True); cut = time.time(); back = taken_by("worker-0"); took = time.time() - cut; goes_on(writer, time.time())
    check("the machine is taken over", back != new, f"seen after {took:.1f} s"); check("the client goes on over its one connection", writer.wrong is None, writer.wrong or f"{writer.confirmed} confirmed")
    check("the old machine still runs beside the new one, unheard", taps("w1") == "1")
    heard = sent_by("w1", address, 8); check("no packet of it leaves its server", heard == "", heard[:300])
    written = shell(back, "cat /data/ticks").split(); check("both write to a disk of their own", vj(f"machine get {back}")["shape"]["devices"][0]["disk"] != boot)
    check("the new one's file has each number once, in order", len(written) > 5 and written == [str(n + 1) for n in range(len(written))], f"{len(written)} numbers")
    cut_off("w1", False); before = writer.confirmed; until("the old machine is gone", lambda: taps("w1") == "0", 90); time.sleep(5)
    check("once the cut heals, its server ends it", taps("w1") == "0"); check("the client noticed nothing", writer.wrong is None and writer.confirmed > before, writer.wrong or writer.confirmed - before)

    print("\n3. The cut comes after an epoch was confirmed and before it is let out, which is stretched to 8 s. It goes out beside the new machine.")
    until("a safe point", safe); on("w0", "echo UNDERSTUDY_LATE=8000 | sudo tee -a /etc/understudy.env > /dev/null; sudo systemctl restart understudy"); time.sleep(2)
    last = lambda: on("w0", "sudo journalctl -u understudy -o short-unix -n 1"); until("an epoch is safe", lambda: " safe in " in last())
    confirmed = float(until("the next one is confirmed", lambda: (lambda line: "let out in" in line and line)(last())).split()[0])
    cut_off("w0", True); listening = subprocess.Popen([f"{cuts.here}/on", "w0", listen(address, 25)], stdout=subprocess.PIPE, text=True)
    there = taken_by("worker-1"); after = float(on("w0", "date +%s.%N")); late = times(listening.communicate()[0])
    check("the late epoch went out after the takeover", any(t > after for t in late), f"{len(late)} packets"); goes_on(writer, time.time())
    check("nothing of it went out before it was let out", all(t > confirmed + 7.9 for t in late), f"first after {min(late, default=0) - confirmed:.2f} s")
    check("the client goes on, every number in order", writer.wrong is None and there != back, writer.wrong or f"{writer.confirmed} confirmed")
    cut_off("w0", False); on("w0", "sudo sed -i /UNDERSTUDY_LATE/d /etc/understudy.env"); agent("w0", "restart"); until("the old machine is gone", lambda: taps("w0") == "0", 90)

    print("\n4. The server fails again before the new machine has a safe point of its own.")
    until("a safe point", safe); agent("w1", "stop"); first = taken_by("worker-0"); power("w0", "cut"); known = writer.confirmed
    own = [p for p in vj("point list")["points"] if p["of"] == first and p["ready"]]; agent("w1", "start"); taken_by("worker-1"); found = has(port)
    check("no confirmed write is lost", found >= known, f"{known} confirmed, Redis has {found}, the first successor had {len(own)} safe points of its own")
    power("w0", "on"); stood = cuts.returned("its old machine is ended", lambda: not vj("machine list --label understudy=replaced")["machines"]); print(f"      virtax-control had to be started again: {stood}")

    print("\n5. The server loses its power and comes back, and nobody has taken its machine. virtax starts the machine from its disks.")
    writer = next_writer(writer, port); until("a safe point", safe); time.sleep(3); agent("w0", "stop"); power("w1", "cut"); known = writer.confirmed; power("w1", "on")
    stood = cuts.returned("the machine is taken back to its point", lambda: int(cuts.ask(port, b"GET", b"n")) >= known); print(f"      virtax-control had to be started again: {stood}"); found = has(port); check("it is taken back to its last safe point", found >= known, f"{known} confirmed, Redis has {found}"); agent("w0", "start")

    print("\n6. The label is taken off.")
    until("a safe point", safe); writer = next_writer(writer, port); time.sleep(3); slow = len(writer.replies); m = machine()["id"]; vx(f"machine update {m} --label understudy=off"); time.sleep(6)
    quick = len(writer.replies); time.sleep(3); quick = len(writer.replies) - quick; check("its hold is opened", quick > 20 * max(1, slow), writer.wrong or f"{slow} writes in 3 s before, {quick} after"); left = [(p["of"], p["labels"]) for p in vj("point list")["points"]]; check("no point is left", left == [], left)
    writer.stopping = True

    print("\n7. The machine is taken over, stopped by force and started from its disk alone. What it told is there, not only in its memory.")
    other = m; m, port = cuts.start("disk-" + time.strftime("%H%M%S"), "--label understudy=on"); until("a safe point", safe)
    cuts.write_blocks(m)
    # A cluster in which much happens: the labels of another machine change all the time. That made virtax before 0.1.20 freeze disks too early.
    busy = f"for n in 1 2 3 4; do (for i in $(seq 9999); do vx machine update {other} --label noise$n=$i; sleep 0.05; done) & done; wait"
    threading.Thread(target=on, args=("ctl", f"export VIRTAX_API={cuts.api} VIRTAX_API_KEY=$(cat ~/lab/.virtax-state/api-key); timeout 170 bash -c '{busy}' > /dev/null 2>&1", False), daemon=True).start()
    # The agent dies when that happens, so that this very point is the last one, or after 170 s without it.
    seen = on("w0", "sudo timeout 170 sh -c \"journalctl -fu virtax-worker -n0 -o cat | grep -m1 'names a newer live layer'\"; sudo systemctl kill -s KILL understudy; sudo systemctl stop understudy")
    new = taken_by("worker-1"); told = has(port, b"disk"); vx(f"machine stop {new} --force --wait"); print(f"      taken over from a point whose disk was frozen too early: {bool(seen)}")
    def from_disk():
        vx(f"machine start {new}")
        try: return until("it runs", lambda: vj(f"machine get {new}")["phase"] == "running", 40)
        except RuntimeError: vx(f"machine stop {new} --force --wait"); raise  # a guest hung at boot
    until("it starts from its disk", from_disk, 200); lost = missing(new, told); check("every number it told is on its disk", told > 100 and lost == [], f"{told} told, {len(lost)} missing")
    froze = cuts.frozen_early(); check("no disk is frozen before its machine is held still", froze["captures"] > 100 and froze["disks_frozen_early"] == 0, froze); agent("w0", "start")

    print("\n8. The server loses its power, comes back, and later takes the machine again. It has the disk whole, not only what it had written out before the cut.")
    m, port = cuts.start("again-" + time.strftime("%H%M%S"), "--label understudy=on"); until("a safe point", safe); cuts.write_blocks(m); time.sleep(20)
    power("w0", "cut"); taken_by("worker-1"); power("w0", "on"); stood = cuts.returned("its old machine is ended", lambda: not vj("machine list --label understudy=replaced")["machines"]); print(f"      virtax-control had to be started again: {stood}")
    until("a safe point", safe); time.sleep(6); agent("w1", "stop"); again = taken_by("worker-0"); told = has(port, b"disk")
    # What the machine knows of its disk from before is forgotten, so that it reads the disk itself.
    print("      memory of the disk dropped:", shell(again, "sync; echo 3 > /proc/sys/vm/drop_caches && echo yes").strip()); lost = missing(again, told); check("every number it told is on the disk that the returned server reads", told > 100 and lost == [], f"{told} told, {len(lost)} missing"); agent("w1", "start")

    print("\n9. A server is cut off from the control node and the other agent for a moment, ten times, for 1 to 5 s. Both agents may be wrong about each other then.")
    m, port = cuts.start("short-" + time.strftime("%H%M%S"), "--label understudy=on"); writer = Writer(port); writer.start(); lengths = random.Random(1); wrong = None; moved = 0
    for n in range(10):
        try:
            server = until("a safe point", safe)["on"]; vm = "w" + server[-1]; time.sleep(1.5); length = lengths.uniform(1, 5)
            cut_off(vm, True); time.sleep(length); cut_off(vm, False); healed = time.time(); time.sleep(3)
            until("one machine is left and has a safe point", lambda: len(vj("machine list --label understudy=on")["machines"]) == 1 and not vj("machine list --label understudy=replaced")["machines"] and safe(), 60)
            goes_on(writer, healed + 2); moved += machine()["on"] != server
        except RuntimeError as error: wrong = f"cut {n + 1}, {length:.1f} s: {error}"
        if wrong or writer.wrong: break
    check("after each cut one machine is left, and the client goes on over its one connection", not wrong and writer.wrong is None, wrong or writer.wrong or f"the machine was on the other server after {moved} of 10, {writer.confirmed} confirmed")
    print("\n10. Somebody makes two machines from points of one that was taken over once. Then the server of the original and of one of them loses its power.")
    forks(writer)

    print("\n11. The server loses its power, and somebody stops the new machine before its takeover is done. Later it is started again."); stopped_early()
    print(f"\n{len(failed)} failed"); sys.exit(bool(failed))

if __name__ == "__main__": main()
