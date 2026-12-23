# Raw results

One JSON line for each measurement, as `lab/cuts.py` wrote it on GitHub's x86-64 runners (Intel; on the AMD ones virtax's guests hang at
boot, three levels of virtualization deep). `lab/table.py FILE...` makes a table of them.

| File | Agent | What |
| - | - | - |
| [`campaign-3.md`](campaign-3.md) | `7db5ac8` | the 52 cuts of the README as a table |
| `campaign-3-job-1.jsonl`, `-2`, `-3` | `7db5ac8` | 51 of them, in three jobs, because a runner has disk space for the pool of about 20 cuts. `...-agents.txt` is what the agents logged |
| `campaign-3-job-1-first-start.jsonl` | `7db5ac8` | the speed in the README, and one cut. Then the lab failed: the agent's files had been installed 30 seconds before the cut and not written out, so the server came back without an agent |
| `checks.txt` | `7db5ac8` | `lab/checks.py`, the promises of `docs/correctness.md` |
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
