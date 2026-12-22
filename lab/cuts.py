#!/usr/bin/env python3
"""Cuts the power of the server that runs a protected Redis, again and again, while one client outside every server writes
to it without a pause over one TCP connection.
usage: cuts.py COUNT [SEED]      one JSON line per cut in cuts.jsonl, and a summary"""
import json, os, platform, random, socket, statistics, subprocess, sys, threading, time
here = os.path.dirname(os.path.abspath(__file__)); mac = platform.system() == "Darwin"
public, api, arch = ("192.168.64.212", "192.168.104.210", "arm64") if mac else ("172.30.0.212", "172.30.0.210", "x86-64")
count = int(sys.argv[1]); random.seed(int(sys.argv[2]) if len(sys.argv) > 2 else None)

def on(vm, line, check=True):
    done = subprocess.run([f"{here}/on", vm, line], capture_output=True, text=True, timeout=180)
    if check and done.returncode: raise RuntimeError(f"{vm}: {line}: {done.stderr or done.stdout}")
    return done.stdout
def vx(line, check=True):
    return on("ctl", f"VIRTAX_API={api} VIRTAX_API_KEY=$(cat ~/lab/.virtax-state/api-key) vx {line}", check)
def vj(line): return json.loads(vx(line + " --json"))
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
            try: return socket.create_connection((public, port), 2)
            except OSError: return None
        self.socket = until("the first connection", connected, 60); self.socket.settimeout(45); self.name_ = self.socket.getsockname()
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
    with socket.create_connection((public, port), 5) as s:
        s.settimeout(5); s.sendall(b"*%d\r\n" % len(words) + b"".join(b"$%d\r\n%s\r\n" % (len(w), w) for w in words)); return s.makefile("rb").readline() and s and None if False else _bulk(s)
def _bulk(s):
    f = s.makefile("rb"); head = f.readline()
    return f.readline().strip() if head[:1] == b"$" else head[1:].strip()

def machine():
    found = [m for m in vj("machine list --label understudy=on").get("machines", []) if m.get("phase") == "running"]
    return found[0] if len(found) == 1 else None
def safe(name):  # a point of the machine that runs now is safe
    now = machine()
    return now and any(p.get("ready") and p.get("of") == now["id"] for p in vj("point list").get("points", [])) and now

def main():
    tag = time.strftime("%H%M%S"); net = vj(f"network create --name cuts-{tag}")["id"]
    boot = vj(f"disk from-image docker.io/library/redis:8-alpine --name cuts-{tag} --architecture {arch}")["id"]; vx(f"disk wait {boot}")
    m = vj(f"machine create {boot} --name cuts-{tag} --memory 256M --net eth0={net} --on worker-0 --label understudy=on -- redis-server --save \"''\" --appendonly no --protected-mode no")["id"]
    vx(f"machine wait {m} running"); port = vj(f"port allocate ports tcp --to {m}:eth0:6379 --name cuts-{tag}")["port"]
    writer = Writer(port); writer.start(); results = []
    for n in range(1, count + 1):
        now = until("a safe point", lambda: safe(tag)); on_ = now["on"]; vm = "w" + on_[-1]
        time.sleep(random.uniform(2, 8)); before = writer.confirmed; replies = len(writer.replies)
        cut = time.time(); subprocess.run([f"{here}/power", "cut", vm], check=True)
        settled = writer.replies[-1][0]
        def on_again(): return writer.wrong or (writer.replies[-1][0] > cut + 0.5)
        until("the client goes on or gives up", on_again, 90)
        seen = int(until("Redis answers", lambda: ask(port, b"GET", b"n"), 90) or 0)
        times = [t for t, _ in writer.replies]; after = next((t for t in times if t > cut + 0.5), None)
        last = max((t for t in times if after is None or t < after), default=cut)
        result = {"cut": n, "server": on_, "confirmed_at_cut": before, "seen_after": seen, "lost": max(0, writer.confirmed - seen) if writer.wrong else 0,
                  "same_connection": writer.wrong is None, "wrong": writer.wrong, "pause_s": round(after - last, 2) if after else None}
        results.append(result); print(json.dumps(result), flush=True); open(f"{here}/cuts.jsonl", "a").write(json.dumps(result) + "\n")
        if writer.wrong: writer = Writer(port); writer.start()
        subprocess.run([f"{here}/power", "on", vm], check=True, capture_output=True)
        until(f"{on_} is alive", lambda: any(k.get("name") == on_ and k.get("health") == "alive" for k in vj("node list")["members"]))
        until("the agent is back", lambda: "active" in on(vm, "systemctl is-active understudy"))
    writer.stopping = True; pauses = sorted(r["pause_s"] for r in results if r["pause_s"]); delays = sorted(d for _, d in writer.replies)
    print(json.dumps({"cuts": count, "lost_confirmed_writes": sum(r["lost"] for r in results), "cuts_with_loss": sum(r["lost"] > 0 for r in results),
        "connections_kept": sum(r["same_connection"] for r in results), "pause_s_median": statistics.median(pauses) if pauses else None, "pause_s_worst": max(pauses, default=None),
        "delay_ms_p50": round(delays[len(delays)//2]*1e3, 1), "delay_ms_p99": round(delays[len(delays)*99//100]*1e3, 1), "writes": len(delays)}))
if __name__ == "__main__": main()
