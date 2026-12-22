#!/usr/bin/env python3
"""Prints the cuts of result files as a table for the README: table.py results/campaign-3-*.jsonl"""
import json, statistics, sys
rows, pauses, restarts = [], [], []
for path in sys.argv[1:]:
    cuts = {}
    for line in open(path):
        r = json.loads(line)
        if r["what"] == "cut": cuts[r["n"]] = r
        elif r["what"].startswith("the returned worker stood still"): cuts[r["n"]]["restart"] = r.get("longest_silence_s", "?")
    rows += [(path.split("/")[-1].removesuffix(".jsonl"), r) for r in cuts.values()]
print("| Job | Cut | Server | Confirmed writes lost | Connection kept | Pause | Pause when `virtax-control` was started again |\n| - | - | - | - | - | - | - |")
for job, r in rows:
    pause = r["pause_s"]; pauses += [pause] if pause else []; restarts += [r["restart"]] if "restart" in r else []
    print(f"| {job} | {r['n']} | {r['server']} | {'unknown' if r['lost'] is None else r['lost']} | {'yes' if r['connection_kept'] else 'no'} | {f'{pause:.2f} s' if pause else 'none: ' + str(r.get('failed') or r.get('wrong'))[:40]} | {str(r['restart']) + ' s' if 'restart' in r else ''} |")
known = [r["lost"] for _, r in rows if r["lost"] is not None]
print(f"\n{len(rows)} cuts, {sum(known)} confirmed writes lost in {len(known)} of them, {sum(r['connection_kept'] for _, r in rows)} connections kept" + (f", pause {statistics.median(pauses):.1f} s median, {min(pauses):.1f} to {max(pauses):.1f} s" if pauses else "") + f", {len(restarts)} restarts of virtax-control {restarts}")
