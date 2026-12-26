# Raw data of five scenes

Recorded with [`lab/record.py`](../../lab/record.py) on GitHub's runners, for a film that draws them at their real speed. One JSON line is one
event, and `t` counts seconds from the first failure. The first line names the run, the commit, the processor and by how much the servers' clocks
were ahead, which is already taken off. The last line of a scene is calculated from the lines before it.

| File | What happens | Run, commit, processor, date |
| - | - | - |
| `hold.jsonl` | One power cut. The client has 26 answers, waits 4.2 s (from -0.2 s to 4.0 s) and goes on with 27 over the same connection. Redis has all 50 at the end, with the same `run_id` and the same boot of the guest as before | 51872301611, `1331433`, Xeon 6975P-C, 26 December 2026 |
| `nohold.jsonl` | The same cut with the hold switched off and a point every second. Redis had confirmed 7,129 writes and has 6,885 afterwards: 244 are lost, and the connection too. The packets are not recorded here, and of the answers within 10 ms only the last | 51896122095, `5452708`, Xeon 6975P-C, 26 December 2026 |
| `chain.jsonl` | Server w0 is cut off, w1 takes the machine over at 2.6 s, w0 is reached again at 3.7 s, and w1 loses its power at 4.4 s, before the new machine has let anything out. w0 takes it over at 5.0 s from the point of the first machine. The client goes on after 6.9 s with the next number | 51872315572, `1331433`, Xeon 6975P-C, 26 December 2026 |
| `verdict.jsonl` | Server w0 is cut off from the control node, but lives and still reaches the clients. From 2.1 s on both machines run, and each says number after number to the outside, about 1.4 a second. Up to 156 packets wait in the hold of w0, and none leaves it. Outside, the numbers 1 to 88 arrive once each and in order, 1 to 30 from w0 and the rest from w1 | 51872322944, `1331433`, Xeon Platinum 8573C, 26 December 2026 |
| `pool.jsonl` | Places of 64 MiB that the pool has given away for a Redis that keeps its data in memory: 57 to 2,630 in 2,500 points on virtax 0.1.20, 41 to 183 on 0.1.21. Taken from `../pool-2500-*.jsonl` | 51796399227 and 51796370100, Xeon 6973P-C and 6975P-C, 25 December 2026 |

The scene without a hold was recorded three times. Once it lost 174 writes, but too few of its answers were kept to draw it. Once it lost
nothing and even the connection went on, because the power went while the machine was held still for a point. Without a hold it is a matter of luck.
