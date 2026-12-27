#!/usr/bin/env python3
"""Cuts the power of the server that runs a protected Redis, again and again, while one client outside every server writes
to it without a pause over one TCP connection. Only while the server that was cut starts again it writes once in 5 s, because every
point takes room in the pool for good (README, "Limits").
usage: cuts.py COUNT SEED        COUNT cuts at the moments that SEED gives
       cuts.py speed NAME        how fast clients are served, first unprotected, then protected
       cuts.py protected NAME    the second part of that alone
       cuts.py restarts COUNT    what a client feels when virtax-control is started again, with no server cut
       cuts.py pool POINTS       what so many points take of the pool, for a Redis that keeps its data in memory and for one that writes all to its disk
Every result is one JSON line, in cuts.jsonl too."""
import base64, json, os, platform, random, re, selectors, shutil, socket, statistics, subprocess, sys, threading, time
here = os.path.dirname(os.path.abspath(__file__)); mac = platform.system() == "Darwin"
public, api, arch = ("192.168.64.212", "192.168.104.210", "arm64") if mac else ("172.30.0.212", "172.30.0.210", "x86-64")

def on(vm, line, check=True):
    done = subprocess.run([f"{here}/on", vm, line], capture_output=True, text=True, timeout=180)
    if check and done.returncode: raise RuntimeError(f"{vm}: {line}: {done.stderr or done.stdout}")
    return done.stdout
def vx(line, check=True):
    return on("ctl", f"VIRTAX_API={api} VIRTAX_API_KEY=$(cat ~/lab/.virtax-state/api-key) vx {line}", check)
def vj(line):
    line, dashes, command = line.partition(" -- "); return json.loads(vx(f"{line} --json{dashes}{command}"))
def until(what, true, limit=180):
    end = time.time() + limit
    while time.time() < end:
        try:
            got = true()
            if got: return got
        except (RuntimeError, subprocess.TimeoutExpired, ValueError, KeyError, OSError): pass
        time.sleep(0.5)
    raise RuntimeError(f"waited {limit} s in vain: {what}")

def returned(what, true, before=lambda: None):
    """Waits until a server that lost its power does its work again. After a power cut virtax 0.1.18 sometimes never sent the
    returned worker the entries of the log it lost (docs/correctness.md, "Two failures in a row"). If a worker stands still, the
    control node is started again. Says whether that was needed."""
    try: until(what, true, 60); return False
    except RuntimeError: before(); on("ctl", "sudo systemctl restart virtax-control"); until(what, true, 180); return True

class Writer(threading.Thread):
    """INCR n over one connection, never made again. `confirmed` is the last value Redis told it."""
    def __init__(self, port):
        super().__init__(daemon=True); self.port = port; self.confirmed = 0; self.replies = []; self.wrong = None; self.stopping = False; self.slow = threading.Event()
        def connected():
            try: return socket.create_connection((public, port), 30)
            except OSError: return None
        self.socket = until("the first connection", connected, 120); self.socket.settimeout(45)
    def run(self):
        file = self.socket.makefile("rb")
        try:
            while not self.stopping:
                sent = time.time(); self.socket.sendall(b"*2\r\n$4\r\nINCR\r\n$1\r\nn\r\n"); line = file.readline(); now = time.time()
                value = int(line[1:])
                if self.confirmed and value != self.confirmed + 1: self.wrong = f"{value} after {self.confirmed}"; return
                self.confirmed = value; self.replies.append((now, now - sent))
                for _ in range(50):
                    if self.slow.is_set(): time.sleep(0.1)
        except (OSError, ValueError) as error: self.wrong = f"the connection ended: {error!r}"

def ask(port, *words, wait=30):
    with socket.create_connection((public, port), wait) as s:
        s.sendall(b"*%d\r\n" % len(words) + b"".join(b"$%d\r\n%s\r\n" % (len(w), w) for w in words)); file = s.makefile("rb"); head = file.readline()
        return b"0" if head[:3] == b"$-1" else file.readline().strip() if head[:1] == b"$" else head[1:].strip()

def machine():
    found = [m for m in vj("machine list --label understudy=on").get("machines", []) if m.get("phase") == "running"]
    return found[0] if len(found) == 1 else None
def safe():  # a point of the machine that runs now is safe
    now = machine()
    return now and any(p.get("ready") and p.get("of") == now["id"] for p in vj("point list").get("points", [])) and now

def start(name, labels="", port=""):
    """A Redis that keeps everything in memory alone, on worker-0, and its public port. Three levels of virtualization deep a
    guest's kernel sometimes hangs before it runs anything; then another machine is made."""
    for old in vj("machine list --label understudy=on").get("machines", []): vx(f"machine update {old['id']} --label understudy=failed")
    net = vj(f"network create --name {name}")["id"]
    boot = vj(f"disk from-image docker.io/library/redis:8-alpine --name {name} --architecture {arch}")["id"]; vx(f"disk wait {boot}")
    for attempt in range(5):
        disk = vj(f"disk copy {boot} --name {name}-{attempt}")["id"]; vx(f"disk wait {disk}")
        m = vj(f"machine create {disk} --name {name} --memory 256M --net eth0={net} --on worker-0 {labels} -- redis-server --save '' --appendonly no --protected-mode no")["id"]
        try: until("the machine runs", lambda: vj(f"machine get {m}")["phase"] == "running", 40)
        except RuntimeError:
            print(f"a guest hung at boot, attempt {attempt + 1}", flush=True); vx(f"machine stop {m} --force --wait"); vx(f"machine remove {m}"); continue
        return m, vj(f"port allocate ports tcp {port} --to {m}:eth0:6379 --name {name}")["port"]
    raise RuntimeError("no guest boots")

def connect(port, clients):
    """That many connections, made at once: one after the other they would wait for an epoch each."""
    Writer(port).socket.close(); chosen = selectors.DefaultSelector(); ready = 0  # Redis answers from here on
    for n in range(clients): s = socket.socket(); s.setblocking(False); s.connect_ex((public, port)); chosen.register(s, selectors.EVENT_WRITE, n)
    while ready < clients:
        for key, _ in chosen.select(1):
            error = key.fileobj.getsockopt(socket.SOL_SOCKET, socket.SO_ERROR)
            if error: raise OSError(error, os.strerror(error))
            chosen.modify(key.fileobj, selectors.EVENT_READ, key.data); ready += 1
    return chosen

def load(port, clients, flying, seconds=10, meanwhile=None):
    """Confirmed writes a second of `clients` that each always have `flying` writes on their way."""
    chosen = connect(port, clients); done = 0
    for key in list(chosen.get_map().values()): key.fileobj.settimeout(30); key.fileobj.sendall(b"INCR load%d\r\n" % key.data * flying)
    if meanwhile: meanwhile()
    end = time.time() + seconds
    while time.time() < end:
        for key, _ in chosen.select(1):
            got = key.fileobj.recv(65536).count(b"\n"); done += got; key.fileobj.sendall(b"INCR load%d\r\n" % key.data * got)
    for key in list(chosen.get_map().values()): key.fileobj.close()
    return round(done / seconds)

def traced(m, port, name):
    """The packets of 100 clients for a few seconds, before the cluster and inside worker-0, and how often each side sent again."""
    def again():
        lines = [text.split("\nTcp:")[2].split() for text in (open("/proc/net/snmp").read(), vx(f"machine exec {m} -- cat /proc/net/snmp"))]
        return [int(line[11]) for line in lines]
    try:
        before = again(); caught = []
        def catch():
            for tool, where in (["sudo", "timeout", "7", "tcpdump", "-ttnni", "any", f"tcp port {port}"], "client"), ([f"{here}/on", "w0", "sudo timeout 7 tcpdump -ttnni any tcp port 6379"], "worker"):
                caught.append(subprocess.Popen(tool, stdout=open(f"{here}/packets-{name}-{where}.log", "w"), stderr=subprocess.DEVNULL))
        load(port, 100, 1, 8, catch); [c.wait() for c in caught]; after = again()
        say(f"packets sent again, {name}", by_the_clients=after[0] - before[0], by_the_machine=after[1] - before[1])
    except (OSError, IndexError, RuntimeError, subprocess.SubprocessError) as error: say(f"no trace, {name}", why=str(error)[:200])

def chat(port, seconds=10):
    """One client says something ten times a second, another one listens: how old a message is when it is heard."""
    with socket.create_connection((public, port), 30) as listener, socket.create_connection((public, port), 30) as speaker:
        listener.settimeout(20); listener.sendall(b"SUBSCRIBE room\r\n"); heard = listener.makefile("rb")
        for _ in range(6): heard.readline()
        ages = []
        def listen():
            try:
                while True:
                    line = heard.readline()
                    if line.startswith(b"said:"): ages.append(time.time() - float(line[5:]))
            except (OSError, ValueError): pass
        threading.Thread(target=listen, daemon=True).start(); end = time.time() + seconds
        while time.time() < end: speaker.sendall(b"PUBLISH room said:%.4f\r\n" % time.time()); time.sleep(0.1)
        time.sleep(3); return quantiles(ages)

def write_blocks(m):
    """The machine writes to its disk from now on, a number at a time. Each has a block of its own, which is never written again, and
    Redis gets it as `disk` once it is synced."""
    script = base64.b64encode(b'i=0; while :; do i=$((i+1)); printf "%4095s\\n" $i >> /data/blocks; sync; redis-cli set disk $i > /dev/null; sleep 0.01; done').decode()
    # virtax refuses a command while it holds the machine still for a point. It has not run then.
    until("the machine writes", lambda: vx(f"machine exec {m} -- sh -c 'echo {script} | base64 -d > /data/blocks.sh; nohup sh /data/blocks.sh > /dev/null 2>&1 &'") or True, 30)

def pool(points):
    """How many places of 64 MiB the pool has given away, every 10 s until the machine has had that many points. A client writes at full
    pace all the time, so that the points come as fast as they can. The second Redis syncs each write to its append-only file."""
    def places(): return sum(int(v["used"]) for v in vj("cluster pool")["volumes"]) >> 26
    def epoch(): return max(int(p["labels"]["understudy.epoch"]) for p in vj("point list")["points"])
    def layers():  # the frozen layers of all disks on this worker so far, and how many hold something
        log = re.sub(r"\x1b\[[0-9;]*m", "", on("w0", "sudo journalctl -u virtax-storage --no-pager -o cat | grep 'a frozen layer is whole in the pool' || true")); held = re.findall(r"extents=(\d+)", log)
        return {"layers": len(held), "layers_with_data": sum(n != "0" for n in held)}
    def disk_writes(m): return [int(line.split()[7]) for line in vx(f"machine exec {m} -- cat /proc/diskstats").splitlines() if line.split()[2] == "vda"]
    for what in "keeps its data in memory", "writes all to its disk":
        m, port = start("pool-" + time.strftime("%H%M%S")); say("pool, before the first point", machine=what, places=places(), guest_writes=disk_writes(m), **layers()); vx(f"machine update {m} --label understudy=on"); until("a safe point", safe)
        until("Redis answers", lambda: ask(port, b"PING"))
        if what == "writes all to its disk": [ask(port, b"CONFIG", b"SET", *words) for words in ((b"appendfsync", b"always"), (b"appendonly", b"yes"))]
        writer = Writer(port); writer.start(); time.sleep(5); first = until("a point", epoch); had = 0
        while had < points and writer.wrong is None: had = until("a point", epoch) - first; say("pool", machine=what, points=had, places=places(), worker_disk_mb=int(on("w0", "df -BM --output=used /var/lib/virtax | tail -1").strip(" M\n")), **layers()); time.sleep(10)
        writer.stopping = True; vx(f"machine update {m} --label understudy=off"); until("no point is left", lambda: vj("point list").get("points", []) == []); time.sleep(20)
        say("pool, 20 s after the last point is gone", machine=what, places=places(), guest_writes=disk_writes(m), wrong=writer.wrong, **layers()); end(m)

def quantiles(seconds):
    ms = sorted(s * 1e3 for s in seconds)
    return {"writes": len(ms), "p50_ms": round(ms[len(ms) // 2], 2), "p99_ms": round(ms[len(ms) * 99 // 100], 2)} if ms else {"writes": 0}

def say(what, **more):
    line = json.dumps({"at": round(time.time(), 1), "what": what, **more}); print(line, flush=True)
    with open(f"{here}/cuts.jsonl", "a") as file: file.write(line + "\n")

def silence(writer, since):
    """The longest time without an answer after `since`, once the client has gone on for some answers."""
    until("the client goes on or gives up", lambda: writer.wrong or sum(t > since + 4 for t, _ in writer.replies) > 5, 120)
    times = [t for t, _ in writer.replies]; return None if writer.wrong else round(max(b - a for a, b in zip(times, times[1:]) if b > since), 2)

def frozen_early():
    """Of the captures in the workers' logs, how many froze a disk before its machine was held still for them, so that the
    point's disk is older than its memory. virtax 0.1.11 to 0.1.19 did that now and then (its issue 1987). From 0.1.21 on a disk that
    was not written is not frozen at all."""
    held, alone, kept = set(), set(), 0
    for vm in "w0", "w1":
        log = on(vm, "sudo journalctl -u virtax-worker --no-pager -o cat | grep -E 'names a newer live layer|machine.capture.*(Freeze|kept as they are)' || true"); log = re.sub(r"\x1b\[[0-9;]*m", "", log)
        held |= set(re.findall(r'machine\.capture.*Freeze.*LayerName\("([\w.]+)"\)', log)); alone |= set(re.findall(r"names a newer live layer .*live=([\w.]+)", log)); kept += len(re.findall(r"machine\.capture.* kept=1 ", log))
    return {"captures": len(held), "disks_not_written": kept, "disks_frozen_early": len(held & alone)}

def end(m):
    """Leaves the lab as it was, for what comes next. The agent removes the points of a machine that runs, not of one that is gone."""
    vx(f"machine update {m} --label understudy=off"); until("no point is left", lambda: vj("point list").get("points", []) == []); vx(f"machine stop {m} --force --wait"); vx(f"machine remove {m}")

def main():
    count, seed = sys.argv[1:3]
    say("the lab", cluster=vj("cluster version"), processor=re.search(r"model name\s*: (.*)", open("/proc/cpuinfo").read())[1] if not mac else "Apple")
    if count == "pool": pool(int(seed)); return
    m, port = start("cuts-" + time.strftime("%H%M%S"))
    def measure(what):
        writer = Writer(port); writer.start(); time.sleep(12); writer.stopping = True; time.sleep(3)
        say(f"one client, {what}", **quantiles(d for _, d in writer.replies)); 
        for clients, flying in (100, 1), (100, 50), (1, 1000): say(f"{clients} clients with {flying} writes on their way each, {what}", writes_per_s=load(port, clients, flying)); time.sleep(3)
        say(f"chat, {what}", **chat(port))
    if count == "speed": measure("unprotected")
    vx(f"machine update {m} --label understudy=on"); until("a safe point", safe); time.sleep(2)
    if count in ("speed", "protected"): measure(f"protected, {seed}"); traced(m, port, seed); end(m); return
    writer = Writer(port); writer.start(); results = []
    if count == "restarts":
        for n in range(int(seed)):
            time.sleep(8); at = time.time(); on("ctl", "sudo systemctl restart virtax-control"); say("virtax-control was started again", n=n + 1, longest_silence_s=silence(writer, at), wrong=writer.wrong)
        writer.stopping = True; end(m); return
    count = int(count); random.seed(int(seed))
    for n in range(1, count + 1):
        result = {"n": n, "server": None, "lost": None, "connection_kept": False, "pause_s": None}; results.append(result)
        try:
            server = result["server"] = until("a safe point", safe)["on"]; vm = "w" + server[-1]; time.sleep(random.uniform(2, 10))
            result["disk_free_gb"] = round(shutil.disk_usage(os.environ.get("LAB", here)).free / 1e9, 1)
            cut = time.time(); subprocess.run([f"{here}/power", "cut", vm], check=True); result["confirmed"] = writer.confirmed
            # A reply that was on its way still arrives after the cut. The pause is the longest silence from then on.
            until("the client goes on or gives up", lambda: writer.wrong or time.time() - cut > 3 and writer.replies[-1][0] > cut + 1, 90)
            result["connection_kept"] = writer.wrong is None; result["wrong"] = writer.wrong
            times = [t for t, _ in writer.replies]
            if writer.wrong is None: result["pause_s"] = round(max(b - a for a, b in zip(times, times[1:]) if b > cut), 2)
            now = result["redis_has"] = int(until("Redis answers", lambda: ask(port, b"GET", b"n"), 60)); result["lost"] = max(0, writer.confirmed - now) if writer.wrong else 0
        except (RuntimeError, OSError) as error: result["failed"] = str(error)[:200]
        say("cut", **result); writer.slow.set(); restart = []
        def full_pace(): writer.slow.clear(); time.sleep(8); restart.append(time.time())
        try:
            on_host = subprocess.run([f"{here}/power", "on", vm], capture_output=True, text=True); assert on_host.returncode == 0, on_host.stderr
            until(f"{server} is alive", lambda: any(k["name"] == server and k["health"] == "alive" for k in vj("node list")["members"]))
            until("its agent is back", lambda: on(vm, "systemctl is-active understudy").strip() == "active")
            back = time.time(); stood = returned(f"{server} has ended its old machine", lambda: not any(k.get("on") == server for k in vj("machine list --label understudy=replaced")["machines"]), full_pace)
            if stood:  # the client feels it too: without the control node nothing is let go
                result["control_restart_pause_s"] = silence(writer, restart[0])
                say("the returned worker stood still until virtax-control was started again", n=n, server=server, seconds=round(time.time() - back), longest_silence_s=result["control_restart_pause_s"])
            if "failed" in result:  # so that one failure does not hide what the next cuts would show
                m, port = start(f"cuts-{time.strftime('%H%M%S')}", "--label understudy=on")
            assert result.get("disk_free_gb", 9) > 1.5, "this computer's disk is nearly full"
        except (RuntimeError, AssertionError) as error:
            say("the lab itself failed", why=str(error)[:200], agent=on(vm, "systemctl status understudy 2>&1 | head -4; stat -c '%s %n' /usr/local/bin/understudy /etc/systemd/system/understudy.service 2>&1", check=False)[-400:]); break
        writer.slow.clear()
        if writer.wrong or "failed" in result: writer = Writer(port); writer.start()
    writer.stopping = True; pauses = sorted(r["pause_s"] for r in results if r["pause_s"])
    say("all", cuts=len(results), lost_confirmed_writes=sum(r["lost"] or 0 for r in results), cuts_with_loss=sum(bool(r["lost"]) for r in results), connections_kept=sum(r["connection_kept"] for r in results),
        failed=sum("failed" in r for r in results), pause_s_median=round(statistics.median(pauses), 2) if pauses else None, pause_s_worst=pauses[-1] if pauses else None,
        control_restarts=sum("control_restart_pause_s" in r for r in results), their_pauses_s=[r["control_restart_pause_s"] for r in results if "control_restart_pause_s" in r], **frozen_early())
    if last := machine(): end(last["id"])
    sys.exit(any(r["lost"] != 0 or r.get("wrong") or "failed" in r for r in results) or len(results) < count)

if __name__ == "__main__": main()
