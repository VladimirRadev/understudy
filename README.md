# Understudy

**A virtax machine that outlives its server.** Cut the power of the server: the machine carries on from another one, with
the same memory, the same processes and the same open TCP connections, and nothing it ever told anybody is lost.

virtax's own runbook says of a worker that dies: *"Its machines can't be started on another worker, so you bring the worker
back, and it starts its machines again."* They start from their disks, with an empty memory. Understudy is a small agent on
every worker that takes them over instead. Nothing changes inside the machine, and virtax itself runs as it is released.

```sh
vx machine update "$M" --label understudy=on     # that is all: the machine is protected (name its other labels too)
```

## What it costs, and what it is for

**Every answer waits for a point.** Measured in the lab, a cluster of three VMs that is itself inside a VM of GitHub's, on three hosts
with virtax 0.1.20 and two with 0.1.18, all with the same processor ([`results/`](results/), `speed`):

| A Redis in memory, clients outside the cluster | Unprotected, 0.1.20 | Unprotected, 0.1.18 | Protected, 0.1.20 | Protected, 0.1.18 |
| - | - | - | - | - |
| One client, one question after the other: answer after | 0.7 to 0.8 ms | 0.7 ms | 400 to 402 ms | 388 ms |
| A chat: what one client says, another one hears after | 1.8 to 2.0 ms | 1.5 to 1.8 ms | 661 to 758 ms | 644 to 725 ms |
| One client with 1,000 writes on their way at once, a second | 342,097 to 356,484 | 350,136 to 351,624 | 1,556 to 1,976 | 1,949 to 2,066 |
| 100 clients with 50 writes on their way each, a second | 54,070 to 78,690 | 80,145 to 86,580 | 980 to 1,500 | 1,250 to 1,605 |
| 100 clients with one write each, a second | 1,545 to 1,715 | 2,624 to 3,116 | 22 to 30 | 27 to 31 |

So 0.1.20 is slower here in most rows. The largest difference is there without Understudy: 100 clients with one write each reach
about 1,600 writes a second on 0.1.20 and 2,600 to 3,100 on 0.1.18. A protected machine answers one client 3 % later, and the
slowest of about 30 answers took 0.7 to 0.9 s instead of 0.5 s. We do not know the cause. The two sides differ in more than the
release: the worker of 0.1.18 was our own build, with our patch and without link-time optimisation, and the agent there used the
SDK of 0.1.18. Our first figures (718 ms and 1,124 ms, on 0.1.18) came from an older processor.

About 0.2 s of the delay is the point itself. Up to half of that goes into 11 MB of virtax's own files, which every point carries
along. The rest is the machine at work: after a point its first write to each page of memory is slow, three levels of virtualization
deep. We conclude that from the traces, we have not timed a single page. On servers of your own both should take less, but we have
not measured it there. Many requests at once do not get around the delay: a program gets done what it has on its way, once for
every point at best.

**Every point takes room in the pool for good.** For each point virtax adds a layer to each disk of the machine. It never merges
the layers of a disk, and each keeps at least one place of 64 MiB in the pool until the disk is removed. A busy machine gets 115
to 162 points a minute here, so it alone would fill a pool of 512 GiB (8,192 places) in 51 to 71 minutes. An idle one gets a point
every 5 seconds, which makes about 11 hours. This is calculated from the places we saw taken; we have not filled a pool. When it
is full, no point gets ready any more, and by its own rule a protected machine is then not heard until its label is taken off.
What would solve it is merging disk layers inside virtax, as it merges those of memory. An agent cannot do it from outside. We
reported it ([issue 1936](https://github.com/boxd-sh/virtax/issues/1936)). virtax answered on 24 December that two things come in
the release after 0.1.20: a disk that was not written since its last point is not frozen again, and an empty layer keeps no place
in the pool. That would help a program that keeps its data in memory: in the one long log we have of such a Redis, 292 of 358
layers were empty. It does not help a machine that writes to its disk.

So today Understudy is for **a short protection in a risky time**: a host's update, work on its power or network, a short job that
cannot be repeated. Put the label on before and take it off after. It is not for a machine that runs for weeks.

It suits programs that keep something in memory that must not be lost and that talk to people or to many clients at once: chat and
game servers, agents' sandboxes and long sessions, stores and queues in memory, a worker that reports a job when it is done. It does
not suit programs that go back and forth many times for one result, such as a database client that asks a hundred small questions in
a row, or anything that counts in microseconds.

## Power cuts

A client outside the cluster writes to a Redis that keeps everything in memory, over one TCP connection, and checks every answer.
At a random moment the server under the Redis loses its power: its VM is killed at once, nothing is written out. Then the next
server is cut, and so on. [`lab/cuts.py`](lab/cuts.py) does it, `.github/workflows/cuts.yml` runs it on GitHub's x86-64 hosts.

| Agent and virtax | Hold | Cuts | Confirmed writes lost | Connections that went on | Pause: median (range) |
| - | - | - | - | - | - |
| this version, virtax 0.1.20 as released | on | **51** | **0** | **51** | **3.5 s** (2.8 to 4.3) |
| `3343786`, a point every second, 0.1.18 with our patch | **off** | 3 | **853** | 0 | |

The last row is the reason for the hold: without it a cut loses what Redis had confirmed. [Every single cut](results/campaign-4.md) of
this version is in [`results/`](results/), and so are the starts that ended without a result.

Before, on virtax 0.1.18 with a patch of ours: [52 cuts](results/campaign-3.md), 0 confirmed writes lost, 52 connections kept,
pause 4.3 s in the median (3.3 to 7.4). 35 of them ran on an older processor. The last job of 17 ran on the same one as two jobs
of the new campaign (Xeon 6975P-C), and there the median was 4.35 s on 0.1.18 and 3.72 and 3.55 s on 0.1.20. Two earlier versions
of the agent had 18 cuts on 0.1.18. In two of these nobody took the machine over
([why](docs/correctness.md#two-failures-in-a-row)), and what was lost in them is unknown.

51 cuts without a loss do not prove that there is none. They only say that a loss in more than 6 of 100 cuts would be a surprise.
That none can happen is the claim of the [argument](docs/correctness.md) and of the [model](src/model.rs); the cuts look for what
both have overlooked. One thing they did overlook: this Redis keeps everything in memory, so the cuts say nothing about the
machine's disk. Until 0.1.19 a point's disk could be older than its memory, and that was so in all our earlier runs ([what it
meant](docs/correctness.md#a-points-disk-and-our-numbers-before-25-december)). A check of its own now takes a machine over, stops
it by force and starts it from its disk. It passed in all 15 runs on 0.1.20, but each run tests one point only. What says more is
how many captures froze a disk too early while other things changed in the cluster: 2 of about 15 on 0.1.18, and none of more than
400 on 0.1.20.

**The pause.** One second passes until the other agent calls the server silent, about 2 seconds (1.5 to 3) until the new machine is
in its place, and the rest until its first point is safe and TCP on both sides sends again.

**The control node.** On virtax 0.1.18 the returned worker stood still after 7 of the 52 cuts, until the lab started `virtax-control`
again. On 0.1.20 that happened after none of the 51 cuts (see "Limits").

## How it works

A protected machine is captured as a virtax **point** again and again, about twice a second here. What it sends is held on its own
server until the point that covers it is safe in the pool. So whatever the outside has seen, another server can continue from.

```text
  worker-0                                                     worker-1
  machine > tap > [ hold ] > virtax's network > client         agent: worker-0 is silent
               ^      |                                          1. unplug the old machine's net   (the fence)
               |      | opens for epoch n when                   2. read the newest safe point
        point n is asked for,  point n is ready AND              3. start a machine from it, same address
        after a mark is set    the machine still has its net     4. hold what it sends, and go on
```

1. **Mark.** The agent ends an epoch: a mark goes into the queue of held packets.
2. **Capture.** It asks virtax for a point. Every packet before the mark was sent before the machine was held still for the
   point, so the point covers it.
3. **Wait** until the point is ready, which means that its memory, its processors and its disks are in the pool.
4. **Look** at the machine once more. Only if it still has its net are the packets before the mark let go.

When a worker's agent is silent, another agent takes its machines over. It first takes the old machine's **net away in the
cluster's state**. That one change frees the address and is the fence: from then on step 4 fails for the old server, whether
it is dead, slow, or only cut off. Then it starts a machine from the newest safe point.

No clock and no lease is involved, and the verdict may even be wrong. The order of two entries in virtax's Raft log
decides: a packet was let go only if its point was ready *before* the net was taken away, and the takeover reads the points
*after* it. [`src/model.rs`](src/model.rs) checks every order of these steps, crashes and late reports included, and shows
that leaving out either half of the rule loses data. [`docs/correctness.md`](docs/correctness.md) has the argument.

### The hold

The hold is kernel state, not a process: two eBPF programs of 10 and 6 instructions ([`src/bpf.rs`](src/bpf.rs)), a veth pair,
and Linux's `sch_plug` queue. The first program runs before virtax's own at the machine's tap. If the agent crashes, the hold
stays shut. Acknowledgements are held like data, so a peer never believes that lost bytes arrived.

## What is new, and what is not

The principle is old and not ours. **Remus** (Cully et al., NSDI 2008, in Xen) introduced frequent checkpoints with output
that waits for them; Linux's `sch_plug` was written for it, and we use that queue as it is. **COLO** (QEMU) compares two
running copies to checkpoint less often. New here:

- it is built from the outside, on a platform's public API, with no change to virtax's code. It does depend on some of virtax's
  internals (see "Limits");
- the fence is one entry in the platform's own log, so there is no lease, no heartbeat that safety depends on, and no pair
  of servers: any worker can take over any machine, and the machine is protected again right after;
- the release rule and its counterexamples are checked exhaustively.

Everything in this repository was written during the hackathon (22 December 2026 on).

## Limits

- A server's death costs a pause: it has to be noticed, and the machine started. See the numbers.
- **virtax 0.1.20 or later is needed.** Before it, a machine that always has a point could be captured only 63 times. We reported that
  with a patch ([issue 1935](https://github.com/boxd-sh/virtax/issues/1935)), and virtax fixed it
  ([#1946](https://github.com/boxd-sh/virtax/pull/1946)). 0.1.20 also fixes the disk that is older than its memory
  ([issue 1987](https://github.com/boxd-sh/virtax/issues/1987)).
- **It depends on more than virtax's public API.** It writes a machine's callers into virtax's own flow map, whose layout it knows
  ([`src/flows.rs`](src/flows.rs)). It works out the names that virtax gives its taps, and it puts its program before virtax's there
  ([`src/hold.rs`](src/hold.rs), [`src/bpf.rs`](src/bpf.rs)). And every ingress node needs one nftables rule of ours
  ([`deploy/ingress.nft`](deploy/ingress.nft)). A new release of virtax may change any of this without notice. We have tested 0.1.20.
- The pool and the control node must survive. Understudy protects against the loss of workers. It is made for one control node
  ([why](docs/correctness.md#what-this-rests-on)).
- If no other worker can take the machine, it goes on from its last point when its own server is back. Until the agent there
  notices, virtax has started it from its disks, and it speaks as if it were new.
- After a power cut virtax 0.1.18 sometimes did not bring the returned worker up to date. That worker then took no machines until
  `virtax-control` was started again ([what we saw](docs/correctness.md#two-failures-in-a-row)). virtax 0.1.19 fixed a fault that fits
  this ([issue 1903](https://github.com/boxd-sh/virtax/issues/1903)), and we have not seen it on 0.1.20. The agent still says so in its
  log if a worker stands still, and the lab still counts it.
- What leaves through virtax's own channel (`exec`, `logs`, `console`, `fs`) is not held.
- Connections that came in through a public port go on, for a machine whose image has `cat`: the agent asks it for its
  connections. Without it they may end. Connections the machine opened to the outside, and those of virtax's own proxy for
  hosts, end with the server and are made again. SSH gateways are not led to the new machine.
- A protected machine is not heard while virtax moves it, because virtax takes no point then. A net plugged in later is held from
  the next point on.
- The agents tell each other that they live with plain UDP packets on port 7415. Whoever can forge them can keep a dead server's
  machines from being taken over, but cannot make anybody lose data. Let only workers reach that port. Each worker keeps an API
  key in `/etc/understudy.env`; make one for this purpose alone.

## Run it

You need a cluster of virtax 0.1.20 with two workers, or one Linux computer with nested KVM, 7 GB of memory and 15 GB of disk:

```sh
lab/up.sh                                   # a virtax cluster of three VMs on this computer
cargo zigbuild --release --target x86_64-unknown-linux-musl
lab/deploy.sh target/x86_64-unknown-linux-musl/release/understudy
lab/cuts.py 5 1                             # five power cuts under a client that writes; 1 is the seed of their moments
lab/checks.py                               # the promises of docs/correctness.md on the running cluster
```

`.github/workflows/cuts.yml` does all of this on GitHub's own runners, which is where the numbers above come from.
Those hosts are unmodified. During development the lab also ran on an Apple silicon Mac, nested in Lima. That needed two
workarounds in the lab's own VMs, a small kernel module that answers a cache instruction KVM refuses there, and the boot option
`kvm-arm.vgic_v3_group1_trap=1`. No number here comes from that machine.

## Licence

Apache-2.0, but for one file. [`patches/virtax-0.1.18-merge-past-own-points.patch`](patches/virtax-0.1.18-merge-past-own-points.patch) is
history: it is not needed since virtax 0.1.20 and stays because issue 1935 links to it. It changes a file of virtax's core and is under
that file's licence (PolyForm Noncommercial 1.0.0 with the Virtax Small Company Exception), Copyright (c) 2026 Azin Tech Operating
Company B.V.
