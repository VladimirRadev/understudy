"""Run on the control node of the lab: prints every change of a machine or a point, with the time at which it was seen.
usage: VIRTAX_API=... VIRTAX_API_KEY=... watch.py"""
import json, subprocess, time
before = {}
def listed(what):
    done = subprocess.run(["vx", what, "list", "--json"], capture_output=True, text=True, timeout=30); return json.loads(done.stdout).get(what + "s", [])
def of_machine(m): return {"on": m.get("on"), "phase": m.get("phase"), "wanted": m.get("wanted"), "nets": sum("address" in d for d in m["shape"]["devices"]), "labels": {k: v for k, v in m.get("labels", {}).items() if k != "understudy.disk"}}
def of_point(p): return {"of": p.get("of"), "epoch": p.get("labels", {}).get("understudy.epoch"), "boot": p.get("labels", {}).get("understudy.boot", "")[:8], "ready": bool(p.get("ready")), "failed": p.get("failed"), "doubtful": p.get("doubtful"), "made": p.get("made")}
while True:
    try:
        now = {m["id"]: of_machine(m) for m in listed("machine")} | {p["id"]: of_point(p) for p in listed("point")}; at = round(time.time(), 2)
        for which in now.keys() | before.keys():
            if now.get(which) != before.get(which): print(json.dumps({"at": at, "id": which, "is": now.get(which)}), flush=True)
        before = now
    except (subprocess.TimeoutExpired, ValueError, KeyError): pass
    time.sleep(0.05)
