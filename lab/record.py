#!/usr/bin/env python3
"""What the video shows: 100 clients that write without a pause, each over one connection that is never made again, and one
power cut. Every 50 ms it writes down the time, the writes confirmed so far and the connections that are still open.
usage: record.py NAME       record-NAME.jsonl"""
import json, selectors, socket, subprocess, sys, time
import cuts
from cuts import on, safe, until, vj, vx

def main():
    name = sys.argv[1]; m, port = cuts.start("record-" + time.strftime("%H%M%S")); vx(f"machine update {m} --label understudy=on"); until("a safe point", safe)
    chosen = selectors.DefaultSelector(); said = b"INCR n\r\n"
    for _ in range(100):
        s = socket.create_connection((cuts.public, port), 30); s.setblocking(False); chosen.register(s, selectors.EVENT_READ); s.send(said)
    start = time.time(); confirmed = 0; open_ = 100; highest = 0; cut = None; next_ = 0.0; went_on = None; last = start
    with open(f"{cuts.here}/record-{name}.jsonl", "w") as file:
        def note(**what): file.write(json.dumps({"t": round(time.time() - start, 3), **what}) + "\n")
        note(machine=safe()); end = start + 120
        while time.time() < end:
            for key, _ in chosen.select(0.02):
                try: got = key.fileobj.recv(4096)
                except OSError: got = b""
                if not got: open_ -= 1; chosen.unregister(key.fileobj); continue
                for line in got.split(): highest = max(highest, int(line[1:])); confirmed += 1
                now = time.time()
                if cut and not went_on and now - last > 1: went_on = now; note(went_on=True); end = now + 12
                last = now; key.fileobj.send(said)
            now = time.time() - start
            if now >= next_: note(confirmed=confirmed, open=open_); next_ = now + 0.05
            if cut is None and now > 12:
                cut = time.time(); note(cut="w0"); subprocess.Popen([f"{cuts.here}/power", "cut", "w0"])
        redis = int(cuts.ask(port, b"GET", b"n")); note(confirmed=confirmed, highest_confirmed=highest, redis_has=redis, open=open_, machine=safe())
        print(json.dumps({"confirmed": confirmed, "highest_confirmed": highest, "redis_has": redis, "lost": max(0, highest - redis), "open": open_, "went_on_after": went_on and round(went_on - cut, 2)}))
        for vm in "ctl", "w1": file.write(json.dumps({"log": vm, "text": on(vm, "sudo journalctl -u understudy -o short-precise --no-pager -n 40 2>/dev/null || true")}) + "\n")
        file.write(json.dumps({"machines": vj("machine list")["machines"]}) + "\n")

if __name__ == "__main__": main()
