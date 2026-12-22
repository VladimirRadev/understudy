#!/usr/bin/env python3
"""Cuts the power of the server that runs a protected Redis, again and again, while one client outside every server writes
to it without a pause over one TCP connection.
usage: cuts.py COUNT [SEED]      one JSON line for each measurement, in cuts.jsonl too"""
import json, os, platform, random, socket, statistics, subprocess, sys, threading, time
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
        except (RuntimeError, subprocess.TimeoutExpired, ValueError, KeyError): pass
        time.sleep(0.5)
    raise RuntimeError(f"waited {limit} s in vain: {what}")

class Writer(threading.Thread):
    """INCR n over one connection, never made again. `confirmed` is the last value Redis told it."""
    def __init__(self, port):
        super().__init__(daemon=True); self.port = port; self.confirmed = 0; self.replies = []; self.wrong = None; self.stopping = False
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
        except (OSError, ValueError) as error: self.wrong = f"the connection ended: {error!r}"

def ask(port, *words):
    with socket.create_connection((public, port), 30) as s:
        s.sendall(b"*%d\r\n" % len(words) + b"".join(b"$%d\r\n%s\r\n" % (len(w), w) for w in words)); file = s.makefile("rb"); head = file.readline()
        return file.readline().strip() if head[:1] == b"$" else head[1:].strip()

def machine():
    found = [m for m in vj("machine list --label understudy=on").get("machines", []) if m.get("phase") == "running"]
    return found[0] if len(found) == 1 else None
def safe():  # a point of the machine that runs now is safe
    now = machine()
    return now and any(p.get("ready") and p.get("of") == now["id"] for p in vj("point list").get("points", [])) and now

def start(name, labels=""):
    """A Redis that keeps everything in memory alone, on worker-0, and its public port. Three levels of virtualization deep a
    guest's kernel sometimes hangs before it runs anything; then another machine is made."""
    net = vj(f"network create --name {name}")["id"]
    boot = vj(f"disk from-image docker.io/library/redis:8-alpine --name {name} --architecture {arch}")["id"]; vx(f"disk wait {boot}")
    for attempt in range(5):
        disk = vj(f"disk copy {boot} --name {name}-{attempt}")["id"]; vx(f"disk wait {disk}")
        m = vj(f"machine create {disk} --name {name} --memory 256M --net eth0={net} --on worker-0 {labels} -- redis-server --save '' --appendonly no --protected-mode no")["id"]
        try: until("the machine runs", lambda: vj(f"machine get {m}")["phase"] == "running", 40)
        except RuntimeError:
            print(f"a guest hung at boot, attempt {attempt + 1}", flush=True); vx(f"machine stop {m} --force --wait"); vx(f"machine remove {m}"); continue
        return m, vj(f"port allocate ports tcp --to {m}:eth0:6379 --name {name}")["port"]
    raise RuntimeError("no guest boots")

def quantiles(seconds):
    ms = sorted(s * 1e3 for s in seconds)
    return {"writes": len(ms), "p50_ms": round(ms[len(ms) // 2], 2), "p99_ms": round(ms[len(ms) * 99 // 100], 2)} if ms else {"writes": 0}

def say(what, **more):
    line = json.dumps({"what": what, **more}); print(line, flush=True)
    with open(f"{here}/cuts.jsonl", "a") as file: file.write(line + "\n")

def main():
    count = int(sys.argv[1]); random.seed(int(sys.argv[2]) if len(sys.argv) > 2 else None)
    m, port = start("cuts-" + time.strftime("%H%M%S"))
    writer = Writer(port); writer.start(); time.sleep(10); say("delay, unprotected", **quantiles(d for _, d in writer.replies))
    vx(f"machine update {m} --label understudy=on"); until("a safe point", safe); time.sleep(2); protected = len(writer.replies); time.sleep(15)
    say("delay, protected", **quantiles(d for _, d in writer.replies[protected:])); results = []
    for n in range(1, count + 1):
        server = until("a safe point", safe)["on"]; vm = "w" + server[-1]; time.sleep(random.uniform(2, 10))
        cut = time.time(); subprocess.run([f"{here}/power", "cut", vm], check=True); confirmed = writer.confirmed
        # A reply that was on its way still arrives after the cut. The pause is the longest silence from then on.
        def next_reply(): return writer.wrong or time.time() - cut > 3 and writer.replies[-1][0] > cut + 1
        until("the client goes on or gives up", next_reply, 90); kept = writer.wrong is None
        times = [t for t, _ in writer.replies if t > cut - 5]; pause = max((b - a for a, b in zip(times, times[1:])), default=None) if kept else None
        now = int(until("Redis answers", lambda: ask(port, b"GET", b"n"), 90))
        lost = max(0, writer.confirmed - now) if not kept else 0
        results.append((lost, kept, pause)); say("cut", n=n, server=server, confirmed=confirmed, redis_has=now, lost=lost, connection_kept=kept, wrong=writer.wrong, pause_s=pause and round(pause, 2))
        if not kept: writer = Writer(port); writer.start()
        subprocess.run([f"{here}/power", "on", vm], check=True, capture_output=True)
        until(f"{server} is alive", lambda: any(k["name"] == server and k["health"] == "alive" for k in vj("node list")["members"]))
        until("its agent is back", lambda: on(vm, "systemctl is-active understudy").strip() == "active")
    writer.stopping = True; pauses = sorted(p for _, _, p in results if p)
    say("all", cuts=count, lost_confirmed_writes=sum(l for l, _, _ in results), cuts_with_loss=sum(l > 0 for l, _, _ in results), connections_kept=sum(k for _, k, _ in results),
        pause_s_median=round(statistics.median(pauses), 2) if pauses else None, pause_s_worst=round(pauses[-1], 2) if pauses else None)

if __name__ == "__main__": main()
