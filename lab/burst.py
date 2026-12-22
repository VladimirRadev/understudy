#!/usr/bin/env python3
"""One TCP connection to a Redis that is never made again. Reads a count from standard input per line, sends that many
INCR n, and prints what Redis confirmed. usage: burst.py HOST PORT"""
import socket, sys, time
for _ in range(60):
    try: s = socket.create_connection((sys.argv[1], int(sys.argv[2])), 2); break
    except OSError: time.sleep(0.5)
else: sys.exit("no connection")
s.settimeout(90); f = s.makefile("rb")
print("connected from %s:%d" % s.getsockname(), flush=True)
for line in sys.stdin:
    start = time.time(); values = []
    try:
        for _ in range(int(line)):
            s.sendall(b"*2\r\n$4\r\nINCR\r\n$1\r\nn\r\n"); values.append(int(f.readline()[1:]))
        print(f"{len(values)} confirmed, {values[0]}..{values[-1]}, in {time.time()-start:.2f}s, in order: {values == list(range(values[0], values[0]+len(values)))}", flush=True)
    except (OSError, ValueError) as error:
        print(f"the connection failed after {len(values)}: {error!r}", flush=True); sys.exit(1)
