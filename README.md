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

**Every answer waits for a point.** Measured in the lab, a cluster of three VMs that is itself inside a VM of GitHub's
([`results/`](results/), `speed`). The first two columns are 18 hosts with four models of processor. The last two are the hosts of one
model (Xeon 6975P-C), four with virtax 0.1.21 and three with 0.1.20:

| A Redis in memory, clients outside the cluster | Unprotected, 0.1.21 | Protected, 0.1.21 | the same, one model | Protected, 0.1.20, that model |
| - | - | - | - | - |
| One client, one question after the other: answer after | 0.7 to 1.9 ms | 287 to 490 ms | 370 to 444 ms | 400 to 402 ms |
| A chat: what one client says, another one hears after | 1.4 to 4.3 ms | 453 to 954 ms | 639 to 706 ms | 661 to 758 ms |
| One client with 1,000 writes on their way at once, a second | 176,266 to 362,060 | 1,470 to 3,218 | 1,802 to 2,256 | 1,556 to 1,976 |
| 100 clients with 50 writes on their way each, a second | 65,665 to 337,500 | 1,010 to 6,380 | 1,255 to 1,505 | 980 to 1,500 |
| 100 clients with one write each, a second | 1,755 to 9,827 | 16 to 156 | 23 to 33 | 22 to 30 |

The host makes a larger difference than the release of virtax does.

About 0.2 s of the delay is the point itself. Up to half of that goes into 11 MB of virtax's own files, which every point carries
along. The rest is the machine at work: after a point its first write to each page of memory is slow, three levels of virtualization
deep. We conclude that from the traces, we have not timed a single page. On servers of your own both should take less, but we have
not measured it there. Many requests at once do not get around the delay: a program gets done what it has on its way, once for
every point at best.

**A write to the disk costs room in the pool for good.** When a machine has written to its disk since its last point, the next
point adds a layer to that disk. virtax does not merge the layers of a disk that hold data, and each of them keeps two places of
64 MiB in the pool until the disk is removed. A point of a machine that has written nothing took a place too, until virtax 0.1.20.
We reported that ([issue 1936](https://github.com/boxd-sh/virtax/issues/1936)), and virtax fixed it in 0.1.21. Measured with a
client that writes at full pace (`lab/cuts.py pool`), one number for each host:

| Places of 64 MiB that the pool gives away for each point | virtax 0.1.20 | virtax 0.1.21 |
| - | - | - |
| Redis that keeps its data in memory, points 200 to 1,000 | 1.0 on each of 4 hosts | **0.0, 0.0, 0.0, 0.0, 0.1** |
| the same, points 1,000 to 2,500 | 1.0 on one host | **0.0** on one host |
| Redis that syncs every write to its disk, points 200 to 1,000 | 1.9, 2.0, 2.0 | 1.7, 1.9, 2.0, 2.0 |

So a Redis in memory hardly takes room any more. In the longest run it took 162 places in its first two minutes, when its guest
still writes some files, and then none in 2,300 points and 17 minutes. In the four shorter runs it took 14 to 186 places in 1,000
points. The memory's own layers do not pile up, because only the newest point is kept: between point 208 and point 2,519 of the
long run the pool had 170 to 203 places in use.

A machine that writes has to be watched. A pool of 512 GiB has 7,168 places after the reserve that virtax keeps, and that is about
4,000 points of a machine that writes between any two of them. Our longest run took 3,979 places with 2,251 points in 42 minutes.
It is the points with a write that count, not how much is written: a program that adds one line to a log every minute takes 128
MiB a minute, about 180 GiB a day (calculated). And the points of such a machine come slower and slower as its disk's chain of
layers grows, so its answers do too: one point in 0.5 s at first, one in 2.1 s after 2,200 points. We have not looked for the
cause. A Redis in memory stays at 0.4 s on 0.1.21. When the pool is full, no point gets ready any more, and by its own rule a
protected machine is then not heard until its label is taken off. An agent cannot merge layers from outside.

So there are two cases. **A machine that writes to its disk** should be protected for a short, risky time: a host's update, work
on its power or network, a short job that cannot be repeated. Put the label on before and take it off after. **A program that
keeps its data in memory and hardly writes to its disk** no longer fills the pool, so the pool does not stand against a long
protection any more. We have measured that for 18 minutes and 2,519 points, not for days. What still stands against it is the
delay of every answer.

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
| this version (`b0979e5`), virtax 0.1.21 as released | on | **51** | **0** | **51** | **3.4 s** (3.1 to 4.1) |
| `3343786`, a point every second, 0.1.18 with our patch | **off** | 3 | **853** | 0 | |

The last row is the reason for the hold: without it a cut loses what Redis had confirmed. [Every single
cut](results/campaign-7.md) of this version is in [`results/`](results/), and so are the starts that ended without a result.

Before, with earlier versions of the agent, no confirmed write was lost and every connection went on in these:
[51](results/campaign-5.md) and [51 cuts](results/campaign-6.md) on virtax 0.1.21 (median 2.8 and 2.9 s),
[51](results/campaign-4.md) on 0.1.20 (3.5 s), and [52](results/campaign-3.md) on 0.1.18 with a patch of ours (4.3 s). The
processors differ. On one model (Xeon 6975P-C) the medians of the single jobs of 17 cuts were 4.4 s on 0.1.18, 3.7 and 3.6 s on
0.1.20, and 3.4 s in all three on 0.1.21. Two early versions of the agent had 18 cuts on 0.1.18. In two of these nobody took the
machine over ([why](docs/correctness.md#two-failures-in-a-row)), and what was lost in them is unknown.

A server that is only cut off is another case, because its agent still acts. There the versions before this one had [a fault that
could have cost data](docs/correctness.md#a-fault-of-our-own-found-on-25-december), which none of these cuts showed. This version
went through 400 cuts of 1 to 5 s, and none went wrong.

One connection was lost beside the campaigns: in one of 17 runs of the checks on 0.1.20 the client's connection was reset while a
server that lived was cut off. No confirmed write was lost there. We do not know who sent the reset. It has not come back in 379
repetitions of that cut.

51 cuts without a loss do not prove that there is none. They only say that a loss in more than 6 of 100 cuts would be a surprise.
That none can happen is the claim of the [argument](docs/correctness.md) and of the [model](src/model.rs); the cuts look for what
both have overlooked. One thing they did overlook: this Redis keeps everything in memory, so the cuts say nothing about the
machine's disk. virtax has fixed two faults there since our first runs. Until 0.1.19 a point's disk could be older than its
memory, and until 0.1.20 a server that had lost its power could read its disks from copies that it had not finished writing ([what
both meant for us](docs/correctness.md#a-points-disk-and-our-numbers-before-25-december)). Two checks of their own now read the
disk, one after a forced stop and one on a server that has come back. The second passed in all 18 runs on 0.1.21, the first in 17.
In the one that failed, Redis had ended by itself just after the start from the disk, so the read was cut short and says nothing
about the data. We are looking for the cause. In 40 more starts from the disk after a power cut every confirmed number was there,
and all 706 program files were unharmed. Each run tests one point only.

**The pause.** One second passes until the other agent calls the server silent, about 2 seconds (1.5 to 3) until the new machine is
in its place, and the rest until its first point is safe and TCP on both sides sends again.

**The control node.** On virtax 0.1.18 the returned worker stood still after 7 of the 52 cuts, until the lab started `virtax-control`
again. On 0.1.20 and 0.1.21 that happened after none of 204 cuts (see "Limits").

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
cluster's state**. That one change frees the address and is the fence: from then on step 4 fails for the old server, whether it is
dead, slow, or only cut off. Then it starts a machine from the newest safe point.

Before the new machine is heard for the first time, the points of the machines before it are removed. So an agent that is late
cannot start an old one again.

No clock and no lease is involved, and the verdict may even be wrong. The order of two entries in virtax's Raft log
decides: a packet was let go only if its point was ready *before* the net was taken away, and the takeover reads the points
*after* it. [`src/model.rs`](src/model.rs) checks every order of these steps, crashes, late reports and late agents
included, and shows that leaving out any part of the rule loses data. [`docs/correctness.md`](docs/correctness.md) has the argument.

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
- **virtax 0.1.21 or later is needed.** Before 0.1.20 a machine that always has a point could be captured only 63 times ([issue
  1935](https://github.com/boxd-sh/virtax/issues/1935)), and before 0.1.21 every point took room in the pool ([issue
  1936](https://github.com/boxd-sh/virtax/issues/1936)). virtax fixed both after our reports, during the contest. The two releases
  also fix the faults of a point's disk ([issues 1987](https://github.com/boxd-sh/virtax/issues/1987) and
  [2009](https://github.com/boxd-sh/virtax/issues/2009)).
- **It depends on more than virtax's public API.** It writes a machine's callers into virtax's own flow map, whose layout it knows
  ([`src/flows.rs`](src/flows.rs)). It works out the names that virtax gives its taps, and it puts its program before virtax's
  there ([`src/hold.rs`](src/hold.rs), [`src/bpf.rs`](src/bpf.rs)). And every ingress node needs one nftables rule of ours
  ([`deploy/ingress.nft`](deploy/ingress.nft)). A new release of virtax may change any of this without notice. We have tested
  0.1.21.
- The pool and the control node must survive. Understudy protects against the loss of workers. It is made for one control node
  ([why](docs/correctness.md#what-this-rests-on)).
- If no other worker can take the machine, it goes on from its last point when its own server is back. Until the agent there
  notices, virtax has started it from its disks, and it speaks as if it were new.
- After a power cut virtax 0.1.18 sometimes did not bring the returned worker up to date. That worker then took no machines until
  `virtax-control` was started again ([what we saw](docs/correctness.md#two-failures-in-a-row)). virtax 0.1.19 fixed a fault that
  fits this ([issue 1903](https://github.com/boxd-sh/virtax/issues/1903)), and we have not seen it on 0.1.20 or 0.1.21. The agent
  still says so in its log if a worker stands still, and the lab still counts it.
- What leaves through virtax's own channel (`exec`, `logs`, `console`, `fs`) is not held.
- **A command that somebody runs with `vx machine exec` does not survive a takeover on virtax 0.1.21.** Its caller stays behind with the old
  server, and in the new machine it is ended within 30 seconds. On 0.1.20 it ran on until it wrote something. virtax has confirmed this and
  will fix it in the release after 0.1.21 ([issue 2141](https://github.com/boxd-sh/virtax/issues/2141)); we know it from that report and have
  not tested it. The machine's own command and what that has started go on.
- Connections that came in through a public port go on, for a machine whose image has `cat`: the agent asks it for its
  connections. Without it they may end. Connections the machine opened to the outside, and those of virtax's own proxy for hosts,
  end with the server and are made again. SSH gateways are not led to the new machine.
- A protected machine is not heard while virtax moves it, because virtax takes no point then. A net plugged in later is held from
  the next point on.
- If the agents cannot hear each other for long while both reach the control node, each takes the other's machines again and
  again. By the rule nothing is lost, but the machines hardly get on. We have not tested it.
- The agents tell each other that they live with plain UDP packets on port 7415. Whoever can forge them can keep a dead server's
  machines from being taken over, but cannot make anybody lose data. Let only workers reach that port. Each worker keeps an API
  key in `/etc/understudy.env`; make one for this purpose alone.

## Run it

You need a cluster of virtax 0.1.21 with two workers, or one Linux computer with nested KVM, 7 GB of memory and 15 GB of disk:

```sh
lab/up.sh                                   # a virtax cluster of three VMs on this computer
cargo zigbuild --release --target x86_64-unknown-linux-musl
lab/deploy.sh target/x86_64-unknown-linux-musl/release/understudy
lab/cuts.py 5 1                             # five power cuts under a client that writes; 1 is the seed of their moments
lab/checks.py                               # the promises of docs/correctness.md on the running cluster
```

`.github/workflows/cuts.yml` does all of this on GitHub's own runners, which is where the numbers above come from. Those hosts are
unmodified. During development the lab also ran on an Apple silicon Mac, nested in Lima. That needed two workarounds in the lab's
own VMs with virtax 0.1.18, a small kernel module that answers a cache instruction KVM refuses there, and the boot option
`kvm-arm.vgic_v3_group1_trap=1`. virtax 0.1.21 steps over that instruction itself ([issue
2030](https://github.com/boxd-sh/virtax/issues/2030)), so the module should not be needed any more. We have not tried it. No
number here comes from that machine.

## Licence

Apache-2.0, but for one file. [`patches/virtax-0.1.18-merge-past-own-points.patch`](patches/virtax-0.1.18-merge-past-own-points.patch) is
history: it is not needed since virtax 0.1.20 and stays because issue 1935 links to it. It changes a file of virtax's core and is under
that file's licence (PolyForm Noncommercial 1.0.0 with the Virtax Small Company Exception), Copyright (c) 2026 Azin Tech Operating
Company B.V.
