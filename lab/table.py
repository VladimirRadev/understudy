#!/usr/bin/env python3
"""Prints the cuts of result files as a table: table.py results/campaign-3-job-*.jsonl
For a restart of virtax-control it calculates how long the machine was not heard, if the agents' log lies beside the file: from the
restart to the next cut a point should have been safe every so often, and some are missing."""
import json, os, re, statistics, sys

def unheard(log, restart):
    seen = [(float(m[1]), "safe" if m[2] else "takeover", int(m[2] or m[3])) for line in open(log) if (m := re.match(r"([\d.]+) .*?(?:epoch (\d+) safe|taken over from epoch (\d+))", line))]
    pace = statistics.median(b[0] - a[0] for a, b in zip(seen, seen[1:]) if a[1] == b[1] == "safe" and b[2] == a[2] + 1 and b[0] - a[0] < 2.5)
    last = [s for s in seen if s[1] == "safe" and s[0] < restart + 1][-1]; cut = next((s for s in seen if s[1] == "takeover" and s[0] > restart + 6), None)
    # A takeover begins about 1.2 s after its cut.
    return cut and max(0, cut[0] - 1.2 - last[0] - (cut[2] - last[2]) * pace)

rows, pauses, restarts = [], [], []
for path in sys.argv[1:]:
    cuts = {}; log = path.removesuffix(".jsonl") + "-agents.txt"
    for line in open(path):
        r = json.loads(line)
        if r["what"] == "cut": cuts[r["n"]] = r
        elif r["what"].startswith("the returned worker stood still"):  # started again after 60 s of waiting and 8 s at full pace
            cuts[r["n"]]["restart"] = unheard(log, r["at"] - r["seconds"] + 68) if os.path.exists(log) else None
    rows += [(os.path.basename(path).removesuffix(".jsonl"), r) for r in cuts.values()]
print("| Job | Cut | Server | Confirmed writes lost | Connection went on | Pause | `virtax-control` started again: machine not heard for |\n| - | - | - | - | - | - | - |")
for job, r in rows:
    pause = r["pause_s"]; pauses += [pause] if pause else []; again = "restart" in r; restarts += [r["restart"]] if again else []
    print(f"| {job} | {r['n']} | {r['server']} | {'unknown' if r['lost'] is None else r['lost']} | {'yes' if r['connection_kept'] else 'no'} | {f'{pause:.2f} s' if pause else 'none: ' + str(r.get('failed') or r.get('wrong'))[:40]} | {(f'about {r['restart']:.0f} s' if r['restart'] else 'yes, not known') if again else ''} |")
known = [r["lost"] for _, r in rows if r["lost"] is not None]
print(f"\n{len(rows)} cuts, {sum(known)} confirmed writes lost in {len(known)} of them, {sum(r['connection_kept'] for _, r in rows)} connections went on" + (f", pause {statistics.median(pauses):.1f} s median, {min(pauses):.1f} to {max(pauses):.1f} s" if pauses else "") + f", virtax-control started again {len(restarts)} times")
