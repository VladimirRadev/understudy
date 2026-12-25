#!/usr/bin/env python3
"""Diagnosis: the label is taken off again and again while a client writes. How long is it not answered, and which packet is lost?"""
import os, subprocess, sys, time
import cuts
from cuts import Writer, machine, on, safe, until, vj, vx

class Slow(Writer):
    def run(self):
        file = self.socket.makefile("rb")
        try:
            while not self.stopping:
                sent = time.time(); self.socket.sendall(b"*2\r\n$4\r\nINCR\r\n$1\r\nn\r\n"); line = file.readline(); now = time.time()
                self.confirmed = int(line[1:]); self.replies.append((now, now - sent)); time.sleep(0.05)
        except (OSError, ValueError) as error: self.wrong = f"the connection ended: {error!r}"

m, port = cuts.start("off-" + time.strftime("%H%M%S")); gaps = []
for n in range(35):
    vx(f"machine update {m} --label understudy=on"); until("a safe point", safe)
    writer = Slow(port); writer.start(); time.sleep(3); mine = writer.socket.getsockname()[1]
    dumps = [subprocess.Popen(line, stdout=open(f"{cuts.here}/round-{n}-{where}.log", "w"), stderr=subprocess.DEVNULL) for where, line in (
        ("client", ["sudo", "timeout", "19", "tcpdump", "-ttnni", "any", f"tcp port {port} and tcp port {mine}"]), ("worker", [f"{cuts.here}/on", "w0", f"sudo timeout 19 tcpdump -ttnni any tcp port 6379 and tcp port {mine}"]))]
    time.sleep(1.5); at = time.time(); vx(f"machine update {m} --label understudy=off"); time.sleep(15); now = time.time()
    times = [at] + [t for t, _ in writer.replies if t > at] + [now]; gap = max(b - a for a, b in zip(times, times[1:])); gaps.append(gap)
    before = [round(d, 2) for t, d in writer.replies if t < at][-4:]
    print(f"round {n}: {at:.3f} longest silence {gap:.2f} s, {len(times) - 2} answers after, answers before took {before}, {writer.wrong}", flush=True)
    writer.stopping = True; [d.wait() for d in dumps]
    if gap < 1.6 and n > 1:
        for where in "client", "worker": open(f"{cuts.here}/round-{n}-{where}.log", "w").close()
print(f"{sum(g > 1.6 for g in gaps)} of {len(gaps)} rounds longer than 1.6 s, worst {max(gaps):.2f} s")
