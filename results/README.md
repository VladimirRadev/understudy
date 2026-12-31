# Raw results

One JSON line for each measurement, as `lab/cuts.py` wrote it on GitHub's x86-64 runners (Intel; on the AMD ones virtax's guests hang at
boot, three levels of virtualization deep). `lab/table.py FILE...` makes a table of them.

## virtax 0.1.21, 27 December: a process that dies on a server that lives

All of it is in [`processes-die/`](processes-die/). The reason for the change is what the final agent of 26 December (`0e9fece`) does in that case: it lost everything in memory in 10 of 12 rounds, 6 of 6 in
[`worker-and-machine-killed/`](worker-and-machine-killed/) and 4 of 6 in `old-agent-killed-1.jsonl` and `-2`. In the two others its server fell silent after 20 s, and the other one went on.

**Two versions were measured.** The large campaign ran with the agent of `871dfc7`. A second reading of that agent then led to four corrections, and this version is `1b0102b`. It had a short measurement only, in [`processes-die/last/`](processes-die/last/).
The four corrections:

- When virtax has forgotten the last point, a stop or a move that it still remembers counts. Before, a machine that somebody stopped and started again then was not heard any more.
- An agent whose machine virtax does not start again goes on telling the others that it is there. Before, it fell silent after 20 s, and the other server took the machines beside that one too.
- A hold is taken away only when its tap is surely gone, not when that cannot be read.
- Only points that this worker took are removed.

| File in `processes-die/` | Lab and agent | What |
| - | - | - |
| [`cuts.md`](processes-die/cuts.md), `cuts-job-1.jsonl`, `-2`, `-3` | `bc9f4fb`, agent of `871dfc7` | 51 power cuts with the seeds 2027, 2028 and 2029 (runs 52137338423, 52137343982, 52137349620): none lost, pause 2.9 s in the median, 3.9 s at worst |
| `killed-1.jsonl`, `-2` | the same | worker and machine process killed, 12 rounds (runs 52137305074, 52137299349): none lost, 12 connections went on. `unwanted_run` is the run that virtax began by itself: how many packets it `said` at its tap, how many its hold `let_go`, and how many of the machine's packets were on the wire before the new one was heard |
| `agent-killed-too.jsonl` | the same | the agent killed with them, 6 rounds (run 52137311426): none lost, 6 connections went on |
| `reset.jsonl`, `reset-alone.jsonl` | the same | the server reset, with the other agent there and without it, 6 rounds each (runs 52137316947, 52137322447): none lost, 12 connections went on |
| `chains.jsonl` | the same | forced chains, 90 rounds, seed 2398 (run 52137354942): none wrong, 518 takeovers |
| `cost-host-1.jsonl`, `-2`, `-3` | the same, and the agent of `0e9fece` | the two agents in turns on one host, twelve turns of a minute each (runs 52137366048, 52137360251, 52137371292). `one` is `0e9fece`, `other` is `871dfc7` |
| `checks-1.txt`, `-2` | `8aeb00e`, agent of `871dfc7` | all 39 checks (runs 52143200993, 52143195923) |
| `checks-3.txt`, `-4` | `ecc69fe`, agent of `871dfc7` | the same with part 12 first (runs 52145179298, 52145174206) |
| `old-agent-killed-1.jsonl`, `-2` | `871dfc7` and `bc9f4fb`, agent of `0e9fece` | worker and machine process killed, 3 rounds each (runs 52135054335, 52137376333): 2 lost in each |
| [`last/`](processes-die/last/) | `1b0102b`, the same agent the short measurement of this version: `cuts.jsonl`, 17 power cuts with the seed 2027 (run 52151683888): none lost, pause 2.65 s in the median, 2.89 s at worst. `killed.jsonl`, 6 rounds (run 52151678445): none lost, 6 connections went on. `chains.jsonl`, 30 rounds, seed 2401 (run 52151689572): none wrong, 205 takeovers. `checks-1.txt`, `-2`, all 39 checks (runs 52151667528, 52151673076) |

The agents' logs of these runs are not here, because they are too large. All starts:

- Four runs of `lab/checks.py` with the agent of `871dfc7` ended with an error of the lab, and no check failed in them: 52137328004 (the script waited on one server while virtax had started the machine on the other), 52137333165 (no guest booted within 40 s,
  probably because machines of other parts booted at the same time), 52141515994 (virtax refused a command while it held the machine still for a point) and 52141510865 (virtax did not end a machine that another part had left, for more than 180 s). The script was corrected after each, and nothing in the agent.
- Trials are not here. With versions before `871dfc7` 17 rounds of a killed worker and process, and 11 with the agent killed too, lost nothing. In 2 of these the script looked too early to say whether the connection went on. With `871dfc7` itself a trial
  of 3 rounds and 1 (run 52135047263) lost nothing either, and is not counted.
- No run of the short measurement failed. In round 5 of `last/killed.jsonl` the field `let_go` is 50, although that run had said 8 packets. The counter is the one of the hold of the run before, which was there for a moment longer. No packet was on the wire.
- Jobs that met an AMD host ended at once and were started again, as always.

## virtax 0.1.21 as it is released, 25 and 26 December

In this section "final agent" is `0e9fece`, the final one of 26 December.

The agent had five versions on this release that were measured. They differ in what they do at a takeover: the one of campaign 5 (`5e79c3f`,
the same source as on 0.1.20), the first fix for chained takeovers (`c138c74`), the second (`b0979e5`), the one before the last (`8a26d79`), and
the final one (`0e9fece`). What was wrong with the first four is in `docs/correctness.md`, "Faults found in our own agent, and how". A new cluster starts with the newest
rules, so all measurements ran under rules 10; each `jsonl` file names them in its first line.

| File | Lab and agent | What |
| - | - | - |
| [`campaign-9.md`](campaign-9.md) | `e8143c0`, final agent | the 51 cuts of the README as a table |
| `campaign-9-job-1.jsonl`, `-2`, `-3` | the same | the same cuts in three jobs of 17, with the seeds of campaigns 3 to 8 (2027, 2028, 2029; runs 51925306040, 51925318614, 51925327265). `...-agents.txt` is what the agents logged |
| `campaign-9-speed-host-*.jsonl` | the same | the speed on six hosts (runs 51925383804, 51925394944, 51925407363, 51925420370, 51925432232, 51925446388) |
| `campaign-9-chains-job-*.jsonl`, `...-agents.txt` | the same | the forced chains of the README, thirty rounds in each of twelve jobs with the seeds 201 to 212 (runs 51925482506, 51925494547, 51925506303, 51925518050, 51925530656, 51925541752, 51925554271, 51925565983, 51925578457, 51925589849, 51925601086, 51925614075). The last line of each file is counted from the agents' logs. Jobs 3, 4, 9 and 10 delay every opening by 0.3 s, jobs 5, 6, 11 and 12 by 1 s |
| `long-chains-job-1.jsonl`, `-2`, `...-agents.txt` | `199beb8`, final agent | two longer rows of forced chains, 90 rounds each, seeds 2398 and 2399 (runs 52015515064 and 52015518201), because of virtax's issue 2398: lines of 106 and 101 machines, each started from a point of the one before |
| [`virtax-0.1.22/`](virtax-0.1.22/) | `9e27a91` to `0feddce` on the branch `try/virtax-0.1.22`, final agent | **the same agent on virtax 0.1.22, where a takeover can silence a connection:** 17 cuts, all good (run 52015548960); forced chains, of which 3 of 18 rounds failed (run 52015545929); the checks twice, once with 6 failures (run 52015542169) and once with none (run 52015538909). Then the cause: forced chains with the ingress node's map at each failure, where its entry was missing 3 of 3 times and the connection went on once it was put back (run 52020876626); clients that only listen, on 0.1.22 (run 52022403907) and on 0.1.21, where deleting the entry by hand does the same (run 52022410436); and a bare acknowledgement in the client's name, which brings the entry back (run 52023586868) |
| [`virtax-0.1.24/`](virtax-0.1.24/) | `3a8d882` and later on the branch `try/virtax-0.1.24`, the agent of this version | **this agent on virtax 0.1.24, with 4.2 GB free on each server:** 17 cuts, all taken over, no write lost, 16 connections went on (run 52179339663); clients that only listen, 9 of 9 cut off (run 52179347882); worker and machine process killed, 3 rounds, no write lost, one connection silent (run 52179364356); the checks once, 37 passed and 2 failed, both the old connection (run 52179355959). With at most 1.5 GB free no takeover worked, 0 of 7 (runs 52176336282, 52176350121, 52176359005 and 52176365969) |
| [`virtax-0.1.29/`](virtax-0.1.29/) | `d2d9c89` on the branch `try/virtax-0.1.29`, the agent of this version | **this agent on virtax 0.1.29, with 4.2 GB free on each server:** 17 cuts, all taken over, no write lost, 17 connections went on, pause 3.1 s in the median, 3.4 s at worst (run 53033633005); clients that only listen, 9 of 9 cut off, each time with the entry missing in the ingress node's map (run 53033643113); forced chains, 175 takeovers in 30 rounds, of which 1 round failed, with the same entry missing, and the connection went on once it was put back (run 53033684827); worker and machine process killed, 3 rounds, no write lost, 3 connections went on (run 53033674648); the checks twice, each time 38 passed and 1 failed, the old connection in part 9 (runs 53033654219 and 53033664734); and machines without the agent that hibernate and wake, where a client that only listens heard nothing in 3 of 3 wakes, one of them on the same server (runs 53033643113 and 53036699711) |
| [`virtax-0.1.23/`](virtax-0.1.23/) | `46207e4` on the branch `try/virtax-0.1.23`, final agent | **the same agent on virtax 0.1.23, the same result:** 17 cuts, all good (run 52110738495); forced chains, of which 3 of 13 rounds failed before the lab stopped, each time with the entry missing in the ingress node's map (run 52110745771); the checks twice, with 1 failure (run 52110722943) and with 4 (run 52110730616), every one of them the old connection; clients that only listen, 18 of 18 cut off (run 52110752941); and machines without the agent that hibernate and wake (runs 52110752941 and 52113429224; the second is red because we asked for four rounds and the lab's memory allows two) |
| [`worker-and-machine-killed/`](worker-and-machine-killed/) | `7a43030` on the branch `try/issue-2414`, final agent, virtax 0.1.21 | **where the protection ends:** worker and machine process killed on a server that lives, 6 rounds, everything in memory lost each time, and the machine's process alone, 3 rounds (`killed.jsonl`, run 52117017141); servers reset without warning, 16 rounds, nothing lost (`reset-1.jsonl`, run 52117025026, and `reset-2.jsonl`, run 52119965392). In `reset-1.jsonl` the field `lost` also counts writes confirmed while the script was still asking Redis; the script was corrected for `reset-2.jsonl` |
| `run-it.jsonl`, `checks.txt` | the same | the commands of the README's "Run it" in their order (run 51925373207): 5 cuts, not counted among the 51, none lost, and then all 31 checks |
| `checks-with-agent-8a26d79.txt` | `b83934e`, agent of `8a26d79` | the checks with the version before, where part 10 must fail and does |
| `known-limit.txt` | `c4d5be5` and `66d21f4`, final agent | a case that the agent does not cover and that is expected to fail (`docs/correctness.md`, "Known, and left as it is"; runs 51961453128, 51961481316 and 51963882798). In the first two runs the packets of machines from earlier rounds are counted too |
| [`not-shipped-045987b/`](not-shipped-045987b/) | `0b77f02` and `c4d5be5`, agent of `045987b` | **a version that is not shipped**, with a repair of three lines that was not enough: 51 cuts, 120 forced chains, the speed on one host, five jobs of the checks, and the known limit, where it fails too. None of our numbers are from there |
| [`campaign-8.md`](campaign-8.md) | `e5b177b`, agent of `8a26d79` | 51 cuts, the same seeds |
| `campaign-8-job-1.jsonl`, `-2`, `-3` | the same | the same cuts in three jobs (runs 51867170023, 51867219270 and 51867231062) |
| `campaign-8-speed-host-*.jsonl` | the same | the speed on 5 hosts (runs 51867274728 to 51867300042) |
| `chains-job-*.jsonl`, `...-agents.txt` | `f7ca7ec` and `e5b177b`, agent of `8a26d79` | 360 forced chains with the seeds 101 to 112, thirty rounds in each of twelve jobs (run 51863962523, and 51867306415 to 51867319381). The last line of each file is counted from the agents' logs. Jobs 3, 4, 9 and 10 delay every opening by 0.3 s, jobs 5, 6, 11 and 12 by 1 s |
| `run-it-8a26d79.jsonl`, `checks-8a26d79.txt` | `e5b177b`, agent of `8a26d79` | the commands of the README's "Run it" as they were then (run 51867267511): 5 cuts, not counted among the 51, none lost, and then all 24 checks |
| [`campaign-7.md`](campaign-7.md) | `391c7cb`, second fix | 51 cuts, the same seeds |
| `campaign-7-job-1.jsonl`, `-2`, `-3` | the same | the same cuts in three jobs |
| [`campaign-6.md`](campaign-6.md), `campaign-6-job-*` | `43b1031`, first fix | 51 cuts, the same seeds |
| [`campaign-5.md`](campaign-5.md), `campaign-5-job-*` | `d11bec3`, before the fixes | 51 cuts, the same seeds |
| `campaign-5-speed-host-*.jsonl`, `campaign-6-...`, `campaign-7-...` | as the campaigns | the speed on 16 hosts. Two more are in the first job of campaigns 5 and 6 |
| `pool-300-*.jsonl`, `pool-1000-*`, `pool-2500-*` | as campaign 5; 0.1.20 on the branch `control/virtax-0.1.20` | what the points of a machine take of the pool, on both releases, with that many points. In the runs of 300 the second machine was a shell loop that wrote only between some of the points. In the others it is a Redis that syncs every write |
| `run-it-second-fix.jsonl`, `checks-redis-ended.txt` | `0508cae`, second fix | the same commands (run 51831583692): 5 cuts, not counted among the 51, none lost, and then the checks. 23 of 24 passed, see below |
| [`footage/`](footage/) | `1331433` and `5452708`, agent of `8a26d79` | five scenes as raw data with times, for a film. The final agent does the same in them, but for one more entry in the cluster's log before it unplugs a net. From "taken over" to the new machine it took 23 ms in the median of campaign 8, and 32 ms in campaign 9 |
| `checks-virtax-0.1.18.txt` | branch `control/virtax-0.1.18` | the first 22 checks on virtax 0.1.18 with our patch, where the two of part 7 must fail and do. The third failure is a mistake of the lab: the command that writes the early file failed without a word |

All starts on 0.1.21:

- `lab/checks.py` ran to its end in 30 jobs before the forks. The first of them could not count the captures, because the names of layers have
  changed. With the agent before the fixes, part 9 failed in 2 of 3 jobs, as it must (run 51806652415). Every other check passed,
  but for one. In run 51831583692 the check of part 7 said that 1,881 of 2,316 numbers were missing. What had happened is that
  Redis had ended with code 1 a moment after the start from the disk, virtax had switched the machine off, and the read had been
  cut short. The check now reads to an end mark, and prints what Redis says when it ends. Why it ended is not known: 750 more starts from
  the disk did not show it again (run 51844109182). 40 rounds of a power cut, a takeover, a forced
  stop and a start from the disk, with checksums of all program files, were all right (run 51835830446).
- Two later runs of `lab/checks.py` with the final agent failed. 51965461984 on `50a650d` passed 30 of 31. In part 2 the file of the new machine had no numbers. The script that writes
  them had not started: the machine wrote to its disk in 2 of the 13 captures before the cut, as often as without the script, and in 6 of 11 in a run in which it worked (51927363116). The
  command that starts it had failed without a word. It is now repeated until there are numbers, and says so if there are none.
  In 51968338134 on `655d247` one fork of part 10 was not taken over. The check had stopped the two agents a second apart, so one began to take the fork over and was stopped in the middle, and virtax
  gave the address to the next machine that the check made. The check now stops both at once, and the case is a limit in `docs/correctness.md`. In part 11 of that run virtax had started the
  machine on the server without power, where it was heard and protected after the return of that server.
- With the parts 10 and 11 about forks and stopped machines, `lab/checks.py` passed all 31 checks in all 5 runs with the final agent (runs 51924916604, 51924927118, 51925348334, 51925361762 and
  51925373207). Before that it had ended twice with an error in part 10, a mistake in the script, after all 24 checks of the other parts had passed (runs 51903892224 and
  51903904151, agent of `94d3b30`). With the agent of `8a26d79` part 10 failed in all 3 runs, as it must: in the runs 51903915822 and 51927363116 only the
  second of the two forks was left, and in run 51924937476 the original had lost its points before the second fork was made. That run ended with an error of the script, which
  says what is there since `b83934e`. Part 11 failed too in 51927363116, the only one that reached it.
- Only cutting a server off for 1 to 5 s, again and again: with the first fix it failed at cut 7 of one job and at cut 32 of another (run
  51809159110, branch `diagnose/short-cuts`), with the second it went through 200 in each of two jobs (run 51825515492), and in none of these 400 was a
  machine taken over twice in a row. With `8a26d79`: 200 in each of two jobs without a fault, and again no machine that had let nothing out was taken over (runs 51867325961 and 51867332018, branch `diagnose/short-cuts-2`). With the final agent the same (`lab/short.py`, runs 51925459040 and 51925469986).
- Tries of the forced chains. With `9c5a929`: 10 rounds, one connection reset (run 51850546413). With `992a41c`: 30 rounds, one connection reset
  (run 51852868018). With `b3e948e`: 50 rounds, one connection reset (run 51854492478). With `5d6aad8`: 75 rounds, none wrong (run 51855912092), and then 3 of 180 (run 51857613842), with three different causes. All of them were faults of ours and are fixed. The agent of
  `1270937` under the same chains, on the branch `control/agent-1270937`: 2 of 50 rounds went wrong, one with a reset connection and one with a
  machine that nobody took any more (run 51854665828). So a job of 25 rounds can pass with a faulty agent, and one did.
- The Actions page shows 35 red runs for 25 and 26 December. In 4 of them nothing failed: their jobs had met an AMD host, and until `e5b177b`
  such a job ended with an error. The other 31 have a job that really failed, and most of those before `e5b177b` have such AMD jobs beside it: 6 times a fault of our agent
  or its rule for the ingress node, 9 times a mistake of the lab, 6 times a control that has to fail, 5 times the known limit, once the address that was gone, once the reset connection and once the Redis
  that ended (both above), once the check of the format, and
  once a recording without a hold that was meant to lose writes and lost none (`footage/README.md`).
- The same with cuts of about 4 s, on the branch `diagnose/reset`: 300 rounds on 0.1.21 in two jobs without a fault, and in a third nobody
  could go on with the machine after 6 rounds, a fault of our agent that we overlooked until 26 December (run 51796462873). On
  0.1.20 the fault of our agent showed after 5 rounds in one job and after 74 in the other (run 51804264647). Nobody reset a
  connection in any of them.
- The two pool runs of 2,500 points ended early, in the second half: the pool had filled the 40 GB of the lab's control VM. One
  run of 1,000 ended after its first half, because the script asked Redis before it listened.
- About two of three jobs met an AMD host. They end at once and were started again: 62 times in campaign 9 and its trials, for 33 runs.

A cut takes the last captures before it from the workers' logs. So what these files count as captures is less than the points that were taken: 1,355
in campaign 7, 1,574 in campaign 6 and 1,608 in campaign 5.

## virtax 0.1.20 as it is released, 25 December

The agent is the same in all rows for 0.1.20 (`5e79c3f`). On the branch `control/virtax-0.1.18` it is
the agent of campaign 3 with the SDK of 0.1.18.

| File | Lab | What |
| - | - | - |
| [`campaign-4.md`](campaign-4.md) | `9540f22` | 51 cuts as a table |
| `campaign-4-job-1.jsonl`, `-2`, `-3` | `9540f22` | the same cuts in three jobs of 17, with the seeds of campaign 3 (2027, 2028, 2029). Job 1 begins with the speed. `...-agents.txt` is what the agents logged. The last line of each job counts the captures in the workers' logs and those that froze a disk too early (virtax issue 1987). These logs are incomplete: a cut takes the last captures before it from them, and among these the points that the machines went on from. They have 695 captures, 167 of the speed part and 528 of the 1,317 points of the cuts |
| `campaign-4-speed-host-2.jsonl`, `-3` | `94bdfb2` | the speed on two more hosts |
| `campaign-4-speed-virtax-0.1.18-host-1.jsonl`, `-2` | branch `control/virtax-0.1.18` | the speed of virtax 0.1.18 with our patch on the same day. All five speeds were measured on the same model of processor (Xeon 6975P-C) |

All starts of that day:

- `lab/checks.py` on 0.1.20 ran to its end in 15 jobs before the last two. Eleven passed all 22 checks, among them all four on the
  last version of `lab/checks.py` (`0347360`). The other four, on versions before it, failed in "its hold is opened" and nowhere
  else. The mistake was in the check: the last write of the client before came between two writes of the new one, which then
  stopped (`413 after 411`). In 140 rounds of taking the label off alone, on the branch `diagnose/label-off`, no silence was
  longer than 0.75 s.
- `lab/checks.py` on 0.1.18 ran to its end in two jobs: `checks-virtax-0.1.18.txt`, and one before it in a cluster without other
  changes, which passed all 22 with 0 of 328 captures too early. That is why the check now makes such changes.
- Campaign 4 and the speed: every job that ran is in the files above, and none failed.
- The commands of "Run it" in their order (run 51769055416, `run-it-virtax-0.1.20.jsonl`): 5 cuts, none lost, and then all 22
  checks passed.
- Two more jobs of the checks, with part 8, on the branch `control/virtax-0.1.20` (run 51794252835). One passed all 23. In the
  other the client's connection was reset in part 2, while a server that lived was cut off. Nothing was lost, and we do not know
  who sent the reset. Its logs of that moment were not kept.
- 50 of the first 78 jobs met an AMD host. They end at once and were started again. One job of a diagnosis was cancelled.

The runs behind the counts of too early disks: none of 4,602 captures in the 14 jobs of `lab/checks.py` on 0.1.20 (runs
51754552562, 51756201445, 51756403532, 51758187237, 51761960465 and 51761965838) and none of 406 in run 51769055416, 2 of 290 on 0.1.18
in a busy cluster (51756400106), none of 328 on 0.1.18 in a quiet one (51754460272), and 2 of 360 on 0.1.18 in the old log of 23
December (51208534939).

## virtax 0.1.18 with a patch of ours, 22 and 23 December

The patch in `patches/` let virtax capture a machine more than 63 times. virtax has fixed that since. Every point of these runs
could have a disk older than its memory (`docs/correctness.md`, "A point's disk, and our numbers before 25 December").

| File | Agent | What |
| - | - | - |
| [`campaign-3.md`](campaign-3.md) | `7db5ac8` | the 52 cuts as a table |
| `campaign-3-job-1.jsonl`, `-2`, `-3` | `7db5ac8` | 51 of them, in three jobs, because a runner has disk space for the pool of about 20 cuts. `...-agents.txt` is what the agents logged |
| `campaign-3-job-1-first-start.jsonl` | `7db5ac8` | the speed at that time, and one cut. Then the lab failed: the agent's files had been installed 30 seconds before the cut and not written out, so the server came back without an agent |
| `trial-wait-for-answer.jsonl` | between `3343786` and `7db5ac8` | an epoch as before (`old`), with a wait for the machine's answer (`new`, kept), with a longer one |
| `campaign-2.jsonl` | `3343786`, but for a comment | 6 cuts, then stopped by hand, because the runner's disk was nearly full |
| `without-hold.jsonl` | `3343786` | 3 cuts with the hold switched off and a point every second. It is meant to lose writes |
| `campaign-1.jsonl` | `ffe86d6` | 12 of 50 planned cuts. Before cuts 11 and 12 the other server's worker had not been brought up to date after its own power cut (`docs/correctness.md`, "Two failures in a row"), so nobody took the machine over, and whether writes were lost is not known |

`longest_silence_s` and `control_restart_pause_s` in campaigns 2 and 3 are too small: the script stopped looking about 6 seconds after
`virtax-control` had been started again. `lab/table.py` calculates the silence from the agents' log instead.

Without any result: two starts of campaign 2 and a job for the video, because the pool filled the runner's disk (for the last one we
only believe so, it hung and left no log); a third start, because the workers' disks were smaller than virtax wants; three
jobs for the video, because of mistakes in the lab's scripts; and two jobs that met no Intel host in 16 and in 5 tries. Campaigns of
the first day, on versions before `ffe86d6`, are not here: with the hold they lost no confirmed write in 10 cuts, but closed 2 of 10
connections; without it they lost 514 writes in 3 cuts.
