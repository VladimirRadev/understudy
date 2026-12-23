#!/usr/bin/env python3
"""What the video shows: 100 clients that write without a pause, each over one connection that is never made again, and one
power cut. Every 50 ms it writes down the time, the writes confirmed so far and the connections that are still open. After the cut
a new connection asks Redis again and again what it has.
usage: record.py NAME       record-NAME.jsonl"""
import json, selectors, socket, subprocess, sys, threading, time
import cuts
from cuts import on, safe, until, vj, vx

def main():
    name = sys.argv[1]; m, port = cuts.start("record-" + time.strftime("%H%M%S")); vx(f"machine update {m} --label understudy=on"); until("a safe point", safe)
    chosen = selectors.DefaultSelector(); said = b"INCR n\r\n"
    for _ in range(100):
        s = socket.create_connection((cuts.public, port), 30); s.setblocking(False); chosen.register(s, selectors.EVENT_READ); s.send(said)
    has = []
    def ask():
        while True:
            try: has.append(int(cuts.ask(port, b"GET", b"n", wait=1)))
            except (OSError, ValueError): pass
            time.sleep(0.2)
    start = time.time(); confirmed = 0; open_ = 100; told = []; cut = None; next_ = 0.0; went_on = None; back = False; off = None; gone = None
    def dead():  # the server has been without power for long enough that nothing it sent is still on its way
        nonlocal gone
        if gone is None and off and off.poll() is not None: gone = time.time()
        return gone is not None and time.time() - gone > 0.3
    with open(f"{cuts.here}/record-{name}.jsonl", "w") as file:
        def note(**what): file.write(json.dumps({"t": round(time.time() - start, 3), **what}) + "\n")
        note(machine=safe()); end = start + 120
        while time.time() < end:
            for key, _ in chosen.select(0.02):
                try: got = key.fileobj.recv(4096)
                except OSError: got = b""
                if not got: open_ -= 1; chosen.unregister(key.fileobj); continue
                for line in got.split(): told.append(int(line[1:])); confirmed += 1
                now = time.time()
                if not went_on and dead(): went_on = now; note(went_on=True); end = now + 12
                key.fileobj.send(said)
            dead(); now = time.time() - start
            if now >= next_: note(confirmed=confirmed, open=open_); next_ = now + 0.05
            while has:
                value = has.pop(0)
                if dead(): note(redis=value, lost=sum(n > value for n in told) if not back else None); end = min(end, time.time() + 12) if not back else end; back = True
            if cut is None and now > 12:
                cut = time.time(); note(cut="w0"); off = subprocess.Popen([f"{cuts.here}/power", "cut", "w0"]); threading.Thread(target=ask, daemon=True).start()
        # A number told twice was given twice, so one write of the two is gone. A number above what Redis has is gone too.
        redis = int(cuts.ask(port, b"GET", b"n")); lost = len(told) - len(set(told)) + sum(n > redis for n in set(told))
        note(confirmed=confirmed, redis_has=redis, lost_at_the_end=lost, open=open_, machine=safe())
        print(json.dumps({"confirmed": confirmed, "redis_has": redis, "lost": lost, "open": open_, "went_on_after": went_on and round(went_on - cut, 2)}))
        for vm in "ctl", "w1": file.write(json.dumps({"log": vm, "text": on(vm, "sudo journalctl -u understudy -o short-precise --no-pager -n 40 2>/dev/null || true")}) + "\n")
        file.write(json.dumps({"machines": vj("machine list")["machines"]}) + "\n")
    # The lab is left as it was, for what comes next.
    subprocess.run([f"{cuts.here}/power", "on", "w0"], check=True); cuts.returned("worker-0 has ended its old machine", lambda: not vj("machine list --label understudy=replaced")["machines"])
    cuts.end(cuts.machine()["id"])

if __name__ == "__main__": main()
