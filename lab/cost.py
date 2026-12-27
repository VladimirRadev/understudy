#!/usr/bin/env python3
"""What one version of the agent costs against another one, on the same host and for the same machine: they take turns, a minute each, in the order one, other,
other, one. One client asks one question after the other. Then it is quiet for a while.
usage: cost.py ONE OTHER [TURNS]     two binaries of the agent, and how often this order is gone through"""
import re, statistics, subprocess, sys, time
import cuts
from cuts import Writer, machine, on, safe, say, start, until, vj

def cpu(vm): return int(on(vm, "systemctl show understudy -p CPUUsageNSec --value")) / 1e6  # ms, the commands that it runs included
def epochs(vm, since, until_): return [float(at) for at in re.findall(r"^(\d+\.\d+) .* epoch \d+ safe in", on(vm, f"sudo journalctl -u understudy -o short-unix --no-pager -q --since @{int(since)}"), re.M) if since <= float(at) <= until_]
def ms(values): return round(statistics.median(values), 1)

def turn(binary, name, port, n):
    subprocess.run([f"{cuts.here}/deploy.sh", binary], check=True, capture_output=True); until("a safe point", safe); time.sleep(5); vm = "w" + machine()["on"][-1]
    writer = Writer(port); writer.start(); time.sleep(5); clock = lambda: float(on(vm, "date +%s.%N"))
    began, used, first = clock(), cpu(vm), len(writer.replies); time.sleep(60); ended, busy = clock(), cpu(vm) - used
    waited = sorted(d * 1e3 for _, d in writer.replies[first:]); at = epochs(vm, began, ended); writer.stopping = True; writer.join(60); time.sleep(3)
    quiet_from, used = clock(), cpu(vm); time.sleep(20); quiet_to, quiet = clock(), cpu(vm) - used; idle = epochs(vm, quiet_from, quiet_to)
    say("cost", n=n, agent=name, answers=len(waited), answer_ms_p50=ms(waited), answer_ms_p90=round(waited[len(waited) * 9 // 10], 1), epochs=len(at), epoch_ms_p50=ms([1e3 * (b - a) for a, b in zip(at, at[1:])]),
        cpu_ms_per_epoch=round(busy / len(at), 2), cpu_ms_per_s=round(busy / (ended - began), 2), quiet_epochs=len(idle), quiet_cpu_ms_per_s=round(quiet / (quiet_to - quiet_from), 2), wrong=writer.wrong)
    return name, ms(waited), 1e3 * (at[-1] - at[0]) / (len(at) - 1), busy / len(at), quiet / (quiet_to - quiet_from)

def main():
    one, other = sys.argv[1:3]; say("the lab", cluster=vj("cluster version"), processor=re.search(r"model name\s*: (.*)", open("/proc/cpuinfo").read())[1])
    _, port = start("cost-" + time.strftime("%H%M%S"), "--label understudy=on"); until("a safe point", safe); turns = []
    for n in range(int(sys.argv[3]) if len(sys.argv) > 3 else 3):
        for binary, name in (one, "one"), (other, "other"), (other, "other"), (one, "one"): turns.append(turn(binary, name, port, n + 1))
    for name in "one", "other":
        of = [t[1:] for t in turns if t[0] == name]; say("all cost", agent=name, turns=len(of), **{what: [round(t[i], 2) for t in of] + [f"median {statistics.median(t[i] for t in of):.2f}"] for i, what in enumerate(("answer_ms", "epoch_ms_mean", "cpu_ms_per_epoch", "quiet_cpu_ms_per_s"))})

if __name__ == "__main__": main()
