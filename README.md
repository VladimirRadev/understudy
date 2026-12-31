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
([`results/`](results/), `speed`). The first two columns are six hosts with two models of processor. The last two are the hosts of one
model (Xeon 6975P-C), three with virtax 0.1.21 and three with 0.1.20. The agent was `0e9fece`. Later we changed what happens when a process dies,
and compared the two on three hosts, where they took turns: one client's answers took 338 and then 339 ms, 289 and 284 ms, 410 and 418 ms:

| A Redis in memory, clients outside the cluster | Unprotected, 0.1.21 | Protected, 0.1.21 | the same, one model | Protected, 0.1.20, that model |
| - | - | - | - | - |
| One client, one question after the other: answer after | 0.7 to 1.9 ms | 321 to 478 ms | 378 to 388 ms | 400 to 402 ms |
| A chat: what one client says, another one hears after | 1.6 to 3.5 ms | 504 to 1,134 ms | 619 to 641 ms | 661 to 758 ms |
| One client with 1,000 writes on their way at once, a second | 184,343 to 351,838 | 1,457 to 2,803 | 1,457 to 2,222 | 1,556 to 1,976 |
| 100 clients with 50 writes on their way each, a second | 51,625 to 312,970 | 605 to 4,390 | 1,305 to 1,360 | 980 to 1,500 |
| 100 clients with one write each, a second | 1,999 to 6,994 | 13 to 95 | 26 to 30 | 22 to 30 |

The host makes a larger difference than the release of virtax does. With five earlier versions of the agent, one client's answers took 287 to 502
ms on 29 hosts.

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
| this version (`1b0102b`), virtax 0.1.21 as released | on | 17 | **0** | 17 | 2.65 s (2.4 to 2.9) |
| `871dfc7`, before four last corrections, 0.1.21 | on | **51** | **0** | **51** | **2.9 s** (2.5 to 3.9) |
| `3343786`, a point every second, 0.1.18 with our patch | **off** | 3 | **853** | 0 | |

The last row is the reason for the hold: without it a cut loses what Redis had confirmed. [Every single
cut](results/processes-die/cuts.md) of the 51 is in [`results/`](results/), and so are the starts that ended without a result. What the
four corrections changed is [there](results/README.md) too.

Before, with earlier versions of the agent, no confirmed write was lost and every connection went on in these:
[51](results/campaign-5.md), [51](results/campaign-6.md), [51](results/campaign-7.md), [51](results/campaign-8.md) and [51 cuts](results/campaign-9.md)
on virtax 0.1.21 (median 2.8, 2.9, 3.4, 3.3 and 2.9 s), 51 more there with `5d6aad8` (2.7 s, run 51857624647),
[51](results/campaign-4.md) on 0.1.20 (3.5 s), and [52](results/campaign-3.md) on 0.1.18 with a patch of ours (4.3 s). The
processors differ, and so do the hosts from one day to the next. Two early versions of the agent had 18 cuts on 0.1.18. In two of
these nobody took the
machine over ([why](docs/correctness.md#two-failures-in-a-row)), and what was lost in them is unknown.

A server that is only cut off is another case, because its agent still acts, and both agents can be wrong about each other. There every
version before `0e9fece` had [faults](docs/correctness.md#faults-found-in-our-own-agent-and-how) that could have cost data or a machine, and none of
these cuts showed them. Each is named there, with how it was found. Four tests now aim at such cases:

- **Takeovers in a row** ([`lab/chains.py`](lab/chains.py)). The agents do not hear each other for up to 12 s, so that each takes the machine from
  the other again and again. Meanwhile agents are stopped or killed and servers are cut off, and every fifth round ends with a power cut.
  This version had 30 rounds with 205 takeovers and 6 power cuts, and `871dfc7` 90 rounds with 518 takeovers and 18 power cuts. Before them, `0e9fece` had
  360 rounds with 2,134 takeovers and 72 power cuts. 1,713 of those takeovers were of a machine that had let nothing out yet, up to 24 in a
  row. No round went wrong: the client went on over its one connection, every number in order.
  Two more runs of 90 rounds each with `0e9fece` went the same way, with 1,007 takeovers and 36 power cuts. We made them because of a limit that was reported
  on 26 December ([issue 2398](https://github.com/boxd-sh/virtax/issues/2398)): when machines are started one from the other in a line and
  each one's point is kept while the next is captured, virtax cannot capture the 63rd copy. The agent removes the points of the machine before
  as soon as the new one has its own. The lines of these two runs were 106 and 101 machines long, and every capture went through.
  The version before that, `8a26d79`, went through 360 other such rounds in the same way. Two versions before that one had failed in
  2 of 50 and in 3 of 180. So a fault that shows that often is gone, and a rarer one may still be there.
- **400 single cuts of 1 to 5 s** ([`lab/short.py`](lab/short.py)), with `0e9fece`. None went wrong. They say little about chains: each
  was one takeover, and in none was a machine taken over that had let nothing out.
- **Forks** (part 10 of [`lab/checks.py`](lab/checks.py)). virtax's documentation shows how to make a machine from a point of another one. When that
  other one had been taken over before, `8a26d79` took the fork for its successor and removed the original. A review found that. The check
  makes two forks, waits, and then cuts the power of the original's server. It passed in the 5 runs with `0e9fece` and in the 2 runs with this version, and with `8a26d79` it fails. In another
  run one fork could not be taken over, because its address was gone (see "Limits").
- **A machine that somebody stops in the middle of its takeover** (part 11 there) must be heard when it is started again. That passed in those runs too. In another one virtax
  had started it on the server without power, so nobody heard it. What it says before the agent has closed a new hold is not covered (see "Limits").

One connection was lost beside the campaigns: in one of 17 runs of the checks on 0.1.20 the client's connection was reset while a
server that lived was cut off. No confirmed write was lost there. We do not know who sent the reset. It has not come back in 379
repetitions of that cut. Since then we have found four ways in which our own agent, or its rule for the ingress node, could end a connection.
One of them fits: that rule left out public ports below 1024, and virtax gives out such a port about once in 64 times. We cannot tell whether it
was that, because the logs do not say which port it was.

51 cuts without a loss do not prove that there is none. They only say that a loss in more than 6 of 100 cuts would be a surprise.
That none can happen is the claim of the [argument](docs/correctness.md) and of the [model](src/model.rs); the cuts look for what
both have overlooked. One thing they did overlook: this Redis keeps everything in memory, so the cuts say nothing about the
machine's disk. virtax has fixed two faults there since our first runs. Until 0.1.19 a point's disk could be older than its
memory, and until 0.1.20 a server that had lost its power could read its disks from copies that it had not finished writing ([what
both meant for us](docs/correctness.md#a-points-disk-and-our-numbers-before-25-december)). Two checks of their own now read the
disk, one after a forced stop and one on a server that has come back. Until 26 December the second passed in all 40 runs on 0.1.21, the first in 39. With this version both passed in 2 of 2.
In the one that failed, Redis had ended by itself just after the start from the disk, so the read was cut short and says nothing
about the data. We have not found out why it ended. It did not happen again in 750 more starts from the disk. In 40 starts after a power
cut every confirmed number was there, and all 706 program files were unharmed. Each run of the checks tests one point only.

**The pause.** One second passes until the other agent calls the server silent, about 2 seconds (1.5 to 3) until the new machine is
in its place, and the rest until its first point is safe and TCP on both sides sends again.

**The control node.** On virtax 0.1.18 the returned worker stood still after 7 of the 52 cuts, until the lab started `virtax-control`
again. On 0.1.20 and 0.1.21 that happened after none of 425 cuts (see "Limits").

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

Before the new machine is heard for the first time, the points of all machines before it are removed. So an agent that is late
cannot start an old one again, however many takeovers there were in a row.

No clock and no lease is involved, and the verdict may even be wrong. The order of two entries in virtax's Raft log
decides: a packet was let go only if its point was ready *before* the net was taken away, and the takeover reads the points
*after* it. [`src/model.rs`](src/model.rs) has three small models of this and goes through every order of their steps: one takeover, with
crashes and late reports, a chain of four machines, with agents that are late, and a machine whose process dies on a server that lives. Each shows that leaving out any part of the rule loses
data. [`docs/correctness.md`](docs/correctness.md) has the argument.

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
- the release rule and its counterexamples are checked exhaustively in three small models, of one takeover, of a chain of four machines and of a process that dies.

Everything in this repository was written during the hackathon (22 December 2026 on).

## Limits

- A server's death costs a pause: it has to be noticed, and the machine started. See the numbers.
- **If virtax's worker and the machine's process die on a server that lives**, for example for lack of memory, virtax starts the machine again from
  its disks. The agent sees that nobody asked for that and takes the machine back to the last point it had let something out for. In 24 of 24
  rounds, 18 with `871dfc7` and 6 with this version, no confirmed write was lost and the connection went on, after a pause of 11 to 28 s, of which virtax needs 8 to 18 s to start it again
  ([the rounds](results/processes-die)). Before that change `0e9fece` lost everything in memory in 10 of 12
  rounds ([the first six](results/worker-and-machine-killed), and six beside ours). If the control node was started
  again at the same moment, nobody knows why the machine runs anew: it stays silent and keeps its last point until its label is taken off, or until somebody stops it and starts it again.
  **If the machine's process alone is killed**, the machine stays off and its points are gone (3 of 3), because virtax records that like a machine that powers itself off.
  A server that is reset without warning is a power loss for it: 28 of 28 kept everything, 16 with `0e9fece` and 12 with `871dfc7`.
- **virtax 0.1.21 is needed. On 0.1.22, 0.1.23, 0.1.24 and 0.1.29 a takeover can silence a connection.** They came out from 26 to 31 December.
  We have not tried the four releases between the last two.
  When an address goes to another machine, its ingress node now forgets the connections of the one before. That is right for others,
  but a takeover does just that. The node learns a connection again from the client's next packet. So a client that still has something
  to send again goes on, and one that only waits for an answer waits in vain. No confirmed write was lost in 17 power cuts on each of the four.
  On 0.1.22, with the agent of `0e9fece`, the connection went on after 17 of 17 cuts. It was lost in 3 of 18 rounds of takeovers in a row, and in
  3 of 25 in a second run. A client that only listens (Redis `SUBSCRIBE`) heard nothing more in 18 of 18 cases, against 0 of 6 on 0.1.21
  ([what we ran](results/virtax-0.1.22)). On 0.1.23, with the same agent, it went on after 17 of 17 cuts, 3 of 13 rounds lost it, and 18 of 18
  listening clients were cut off ([results](results/virtax-0.1.23)). On 0.1.24, with the agent of this version, it went on after 16 of 17 cuts, and 9 of 9
  listening clients were cut off. We ran no takeovers in a row there ([results](results/virtax-0.1.24)). On 0.1.29, with the same agent, it went on
  after 17 of 17 cuts, 1 of 30 rounds lost it, and 9 of 9 listening clients were cut off ([results](results/virtax-0.1.29)).
  The assumption was ours: virtax never promised to keep them. With the forgotten entry put back by hand the connections went on, on all
  four; the agent does not do that yet.
- **virtax 0.1.24 also needs more free memory for a takeover.** A worker now starts a machine from a point only if its host has free the
  machine's own memory and at least 64 MiB for each memory layer that it lacks. That was 1.6 to 2.3 GiB for our machine of 256 MB. With 4.2 GB
  free on each server every takeover worked. With at most 1.5 GB none did (0 of 7), and our agent answers the refusal by making new machines
  again and again. On 0.1.21 a worker does not refuse in this way, and a cluster without room does not set off that loop. On 0.1.29 we have
  measured with 4.2 GB free only, and every takeover worked.
- **Older limits of virtax, now fixed.**
  Before 0.1.20 a machine that always has a point could be captured only 63 times ([issue
  1935](https://github.com/boxd-sh/virtax/issues/1935)), and before 0.1.21 every point took room in the pool ([issue
  1936](https://github.com/boxd-sh/virtax/issues/1936)). virtax fixed both after our reports, during the contest. The two releases
  also fix the faults of a point's disk ([issues 1987](https://github.com/boxd-sh/virtax/issues/1987) and
  [2009](https://github.com/boxd-sh/virtax/issues/2009)).
- **It depends on more than virtax's public API.** It writes a machine's callers into virtax's own flow map, whose layout it knows
  ([`src/flows.rs`](src/flows.rs)). It works out the names that virtax gives its taps, and it puts its program before virtax's
  there ([`src/hold.rs`](src/hold.rs), [`src/bpf.rs`](src/bpf.rs)). And every ingress node needs one nftables rule of ours
  ([`deploy/ingress.nft`](deploy/ingress.nft)). It finds the machine's process by the tap it has open, and reads virtax's events through a part
  of the SDK that is meant for `vx`. A new release of virtax may change any of this without notice. We have tested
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
  server, and in the new machine it is ended within 30 seconds. On 0.1.20 it ran on until it wrote something. virtax
  fixed this in 0.1.22 ([issue 2141](https://github.com/boxd-sh/virtax/issues/2141)); we know it from that report and have
  not tested it. The machine's own command and what that has started go on.
- Connections that came in through a public port go on, for a machine whose image has `cat`: the agent asks it for its
  connections. Without it they may end. Connections the machine opened to the outside, and those of virtax's own proxy for hosts,
  end with the server and are made again. SSH gateways are not led to the new machine.
- **A fork is a machine of its own, and it is protected too**, because virtax gives it the labels of the point it was made from. If you do not want
  that, make it with other labels. It keeps the labels `understudy.*` of the original, and the agents pass over them.
- **Leave the labels of a machine alone while it is being taken over**, which takes about 3 seconds. `vx machine update --label` replaces all
  labels, and with them those by which the agents know what the new machine is for. When that happens before it is heard for the first time, its
  nets stay shut, its public port leads nowhere, and the agents try to start the old machine again and again. Then somebody has to help, with
  `vx machine egress`, `vx port route`, and by taking the label off the old machine.
- **Points can stay behind in the pool.** An agent looks about four times a second. If a protected machine is stopped and removed faster than that, or if
  its label is taken off while its server is down, nobody removes its last point. `vx point list --label understudy=on` shows such points,
  `vx point get` names the machine of each, and `vx point remove` frees the room.
- **A new rule for what a net may send counts for a takeover from the next safe point on.** If the server dies before that, the new machine has the
  rule of its point, which can be an older one. A quiet machine gets a point every 5 seconds, a busy one about twice a second. If a rule matters, look at it
  after a takeover.
- **Do not stop a machine while it is being taken over**, which takes about 3 seconds. If somebody stops the new machine by force in that time and starts it again, its answers leave
  without a hold until the agent notices, for up to 1.2 s in our runs. If its server loses its power just then, what clients were told in that time is lost.
- A new machine that somebody stops before it has ever run, and then removes, is made again: the one before it is still protected, and its point is kept.
- **Update the agents on all workers together**, and make machines anew that an older version had taken over: a fork of such a machine can still replace it.
- By virtax's source, a point asked for just before a power loss can be taken after the server's restart. Then a machine could go back to an empty memory. No run has shown it.
- If a new machine sends something before its hold closes (8 of 4,555 times in our logs), a second power loss before its first own point costs its memory.
- In a takeover the address of the machine is free for some milliseconds. If somebody makes a machine in the same network just then, virtax can give it this address. Then the protected
  machine stays down until the other one gives the address back. Nothing is lost.
- If somebody stops a machine in the very moment in which it is taken over, it can be left without a net. Plug the net in again by hand.

  The reasons for these seven are [here](docs/correctness.md#known-and-left-as-it-is).
- A protected machine is not heard while virtax moves it, because virtax takes no point then. A net plugged in later is held from
  the next point on.
- If the agents cannot hear each other for long while both reach the control node, each takes the other's machines again and
  again. Nothing was lost when we did that for up to 12 s (`lab/chains.py`), but the machines are hardly heard until it is over.
- If a server loses its power between the making of a new machine and the closing of its hold, which takes about half a second, no other
  server goes on with that machine, because nobody knows what it said. It waits until that server is back.
- If the control node needs long for its answers, a dead server is noticed that much later. An answer that takes more than 5 s counts as
  none, and an agent without answers takes nothing over. The agent writes both to its log.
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
lab/chains.py 1                             # thirty rounds of takeovers in a row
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
