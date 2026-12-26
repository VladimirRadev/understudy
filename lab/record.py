#!/usr/bin/env python3
"""Records one scene as raw data, so that it can be drawn at its real speed. One client counts over one TCP connection that is never made
again. Every answer, every packet that leaves a server, what waits in the holds and what the agents say is one JSON line.
usage: record.py hold      the server loses its power
       record.py nohold    the same without a hold: start the agents with UNDERSTUDY_NO_HOLD=1000
       record.py chain     the server is cut off, and the one that takes over loses its power before the new machine has let anything out
       record.py verdict   the server is cut off, but it lives. Both machines run, and each sends a number five times a second
`t` counts seconds from the first failure by the clock of the computer around the lab. What a server noted is brought to that clock by the
difference in the first line. The last line is calculated from the lines before it."""
import json, os, re, socket, subprocess, sys, threading, time
import cuts
from chains import nets, protected
from checks import address_of, cut_off, taps
from cuts import Writer, safe, until, vj, vx

SERVERS, TICKS = ("w0", "w1"), 9999
# What the machines' taps have taken in so far, and how many packets wait in the holds
LOOK = r"""while sleep 0.1; do echo "$(date +%s.%N) $(cat /sys/class/net/virtax-x*/statistics/rx_packets 2>/dev/null | tr '\n' ' ')| $(sudo tc -s qdisc show | grep -A2 'qdisc plug' | grep -oE '[0-9]+p' | tr -d p | tr '\n' ' ')"; done"""

def ahead(vm):
    """How far the clock of a server is ahead of this computer's: the quickest of twenty questions over one connection."""
    with subprocess.Popen([f"{cuts.here}/on", vm, "while read x; do date +%s.%N; done"], stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True, bufsize=1) as shell:
        best = (9.0, 0.0)
        for _ in range(20): asked = time.time(); shell.stdin.write("\n"); there = float(shell.stdout.readline()); now = time.time(); best = min(best, (now - asked, there - (asked + now) / 2))
        shell.stdin.close(); return best[1]

def who(m, port):
    """What only this very process in this very memory can answer: Redis draws its run_id when it starts, the kernel its boot_id."""
    with socket.create_connection((cuts.public, port), 30) as s:
        s.sendall(b"INFO server\r\n"); file = s.makefile("rb"); info = dict(l.split(":", 1) for l in file.read(int(file.readline()[1:])).decode().splitlines() if ":" in l)
    uptime, boot = vx(f"machine exec {m} -- cat /proc/uptime /proc/sys/kernel/random/boot_id").split()[::2]
    return {"machine": m, "redis_run_id": info["run_id"], "redis_process_id": int(info["process_id"]), "redis_uptime_s": int(info["uptime_in_seconds"]), "guest_boot_id": boot, "guest_uptime_s": float(uptime)}

def main():
    scene = sys.argv[1]; rows = []; stop = threading.Event(); clocks = {vm: ahead(vm) for vm in SERVERS}
    def note(at=None, **what): rows.append((at or time.time(), what))
    def follow(vm, command, read):  # each line of a command on a server, with its time there first
        def run():
            with subprocess.Popen([f"{cuts.here}/on", vm, command], stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True, errors="replace") as stream:
                for line in stream.stdout:
                    if stop.is_set(): stream.kill(); break
                    if found := re.match(r"(\d+\.\d+) (.*)", line): read(vm, float(found[1]) - clocks[vm], found[2].strip())
        threading.Thread(target=run, daemon=True).start()
    m, port = cuts.start("film-" + time.strftime("%H%M%S"), "--label understudy=on"); until("a safe point", safe); address = address_of(m); last = {}
    if scene == "verdict":  # it says a number to the outside five times a second
        vx(f"machine exec {m} -- sh -c 'nohup sh -c \"(i=0; while :; do i=\\$((i+1)); echo \\$i; sleep 0.2; done) | nc -u 172.30.0.1 {TICKS}\" > /dev/null 2>&1 &'")
        ear = socket.socket(socket.AF_INET, socket.SOCK_DGRAM); ear.bind(("0.0.0.0", TICKS))
        def hear():
            while True: data, (source, _) = ear.recvfrom(100); note(heard=int(data.split()[-1]), by=source)
        threading.Thread(target=hear, daemon=True).start()
    def looked(vm, at, text):
        said, waits = ([int(n) for n in part.split()] for part in text.split("|"))
        if last.get(vm) != (said, waits): last[vm] = (said, waits); note(at, server=vm, taps_took_in=said, waiting_in_holds=sum(waits))
    def left(vm, at, text): note(at, left=vm, by=text.split()[0], packet=text.split("IP ", 1)[-1][:90])
    def said(vm, at, text): note(at, agent=vm, says=text.split("]: ", 1)[-1])
    for vm in SERVERS:
        follow(vm, LOOK, looked); follow(vm, "sudo journalctl -fu understudy -o short-unix -n 0 --no-pager", said)
        if scene != "nohold": follow(vm, f"sudo tcpdump -tt -lni any -Q out 'src host {address} or udp dst port {TICKS}' | grep --line-buffered -vE 'virtax-x|us[01]'", left)
    def watch():
        seen = None
        while not stop.is_set():
            try: now = [{"id": x["id"], "on": x.get("on"), "phase": x.get("phase"), "has_its_net": bool(nets(x)), "held": "understudy.held" in x.get("labels", {})} for x in protected()]
            except (RuntimeError, ValueError, KeyError, subprocess.SubprocessError): continue
            if now != seen: seen = now; note(machines=now)
            time.sleep(0.1)
    threading.Thread(target=watch, daemon=True).start()
    writer = Writer(port); writer.start(); time.sleep(3); before = who(m, port); time.sleep(12)
    def new():  # the machine that took the place of the one before, held and with the address
        return next((x for x in protected() if x["id"] != m and nets(x) and "understudy.held" in x.get("labels", {})), None)
    def power_off(vm): note(event="power cut", server=vm); subprocess.run([f"{cuts.here}/power", "cut", vm], check=True); note(event="its power is gone", server=vm)
    zero = time.time(); second = None
    if scene in ("hold", "nohold"): power_off("w0")
    else: note(event="cut off from the control node and the other agent", server="w0"); cut_off("w0", True)
    if scene == "chain":
        while not (second := new()): pass
        note(event="the cut heals", server="w0"); cut_off("w0", False); power_off("w1"); m = second["id"]
    now = until("a new machine", new, 90); redis = None
    def asked():
        nonlocal redis
        redis = int(cuts.ask(port, b"GET", b"n", wait=3)); note(redis_has=redis); return True
    if scene == "nohold": until("Redis answers", asked, 90); told = writer.confirmed; time.sleep(5)
    else: until("the client goes on", lambda: writer.wrong or writer.replies[-1][0] > zero + 1.5 and time.time() - writer.replies[-1][0] < 1, 90); time.sleep(10)
    if scene == "verdict":
        note(event="both machines", taps={vm: int(taps(vm)) for vm in SERVERS}); note(event="the cut heals", server="w0"); cut_off("w0", False)
        until("the old machine has ended", lambda: taps("w0") == "0", 60); note(event="the old machine has ended", server="w0"); time.sleep(5)
    after = who(now["id"], port); writer.stopping = True; writer.join(5); stop.set(); time.sleep(0.5)
    first = writer.confirmed - len(writer.replies) + 1; answers = [(at, first + i) for i, (at, _) in enumerate(writer.replies)]
    # Of the answers within the same 10 ms only the last is kept. A silence is the time between two answers that follow one another.
    kept = [a for a, b in zip(answers, answers[1:] + [(9e9, 0)]) if int(a[0] * 100) != int(b[0] * 100)]; rows.extend((at, {"answer": n}) for at, n in kept)
    if scene != "nohold": asked(); told = writer.confirmed
    rows.sort(key=lambda row: row[0]); silent = max(((b[0] - a[0], a, b) for a, b in zip(answers, answers[1:]) if b[0] > zero), default=None)
    says = [(at - zero, x) for at, x in rows if "agent" in x]; gone = [at - zero for at, x in rows if x.get("left") == "w0"]; taken = min((t for t, x in says if "made in the place of" in x["says"]), default=None)
    end = {"same_process_and_memory": all(before[k] == after[k] for k in ("redis_run_id", "redis_process_id", "guest_boot_id")), "before": before, "after": after, "answers": len(answers), "last_answer": answers[-1][1], "redis_has": redis, "confirmed_writes_lost": max(0, told - redis),
           "connection_went_on": scene != "nohold" and writer.wrong is None, "taken_over_at": round(taken, 3)}
    if scene != "nohold": end |= {"last_answer_before_the_pause": {"t": round(silent[1][0] - zero, 3), "answer": silent[1][1]}, "first_answer_after_it": {"t": round(silent[2][0] - zero, 3), "answer": silent[2][1]}, "pause_s": round(silent[0], 3)}
    else: end |= {"last_answer_at": round(answers[-1][0] - zero, 3), "answer": told}
    good = end["same_process_and_memory"] and (end["confirmed_writes_lost"] > 0 if scene == "nohold" else writer.wrong is None and end["confirmed_writes_lost"] == 0)
    if scene == "chain": end |= {"second": second["id"], "second_let_something_out": any(re.match(rf"{second['id']}: epoch \d+ safe in", x["says"]) for _, x in says)}; good = good and not end["second_let_something_out"] and now["id"] != second["id"]
    if scene == "verdict":
        both = next(x["taps"] for _, x in rows if x.get("event") == "both machines"); heard = [(at - zero, x["heard"], x["by"]) for at, x in rows if "heard" in x]; end |= {"machines_that_ran_at_the_same_time": both, "packets_that_left_the_old_server_after_the_takeover": sum(t > taken for t in gone), "numbers_heard": len(heard), "each_number_once_and_in_order": [n for _, n, _ in heard] == list(range(heard[0][1], heard[0][1] + len(heard)))}
        good = good and both == {"w0": 1, "w1": 1} and len(heard) > 50
    processor = re.search(r"model name\s*: (.*)", open("/proc/cpuinfo").read())[1]
    with open(f"{cuts.here}/record-{scene}.jsonl", "w") as file:
        for line in [{"scene": scene, "commit": os.environ.get("GITHUB_SHA"), "run": os.environ.get("GITHUB_RUN_ID"), "processor": processor, "cluster": vj("cluster version"), "zero": round(zero, 3), "clocks_ahead_s": {vm: round(s, 4) for vm, s in clocks.items()}, "public_port": port}] + [{"t": round(at - zero, 3), **what} for at, what in rows] + [{"summary": end, "is_as_it_should_be": good}]: file.write(json.dumps(line) + "\n")
    print(json.dumps(end, indent=1), "\nas it should be:", good); sys.exit(not good)

if __name__ == "__main__": main()
