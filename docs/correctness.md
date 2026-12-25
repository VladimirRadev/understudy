# What must hold, and why it does

Words. *Point n*: the n-th snapshot of the protected machine (memory, processors, disks, one instant). *Safe*: the cluster
has marked the point ready, so its memory and disk layers are in the shared pool. *Hold*: the queue on the machine's worker
that keeps the machine's outgoing packets. *Takeover*: another worker starts a machine from the newest safe point.
Principle: output commit, as in Remus (Xen, 2008) and COLO (QEMU). It is not ours.

## (a) Disk writes after the last safe point must not be visible to the machine that takes over
- A point freezes every disk's live layer at the same pause as the memory. Later writes go to a new live layer.
- The takeover machine never opens the old machine's disk. It gets a copy of the disk *frozen in the point*. The old live
  layer, whatever part of it reached the pool, is not in that copy's chain.
- So a write that was fsynced after point n is gone after a takeover from n. That is correct only because nobody outside was
  told about it: see (c).
- That the disks and the memory of a point are of one instant is virtax's promise. From 0.1.11 to 0.1.19 it did not always keep it
  ([issue 1987](https://github.com/boxd-sh/virtax/issues/1987)), so Understudy needs 0.1.20. What that means for our older numbers
  is [below](#a-points-disk-and-our-numbers-before-25-december).
- Test A (`lab/checks.py`, part 1): write marker file 1, wait for a safe point, write and sync marker file 2, cut the server. The takeover machine
  must have marker 1 and must not have marker 2.

- Test F (`lab/checks.py`, part 7): a program writes numbers to its disk, syncs each and then gives it to Redis. The machine is taken
  over, a client asks Redis for the newest number, and the machine is stopped by force and started again, so that it has only its disk.
  That number and all before it must be there. Each run tests one point.

## (b) The old server must never act beside the new one when it is only cut off
Three layers, the first alone is enough for what the outside sees:
1. No safe point, no output. A cut-off worker cannot get a point marked ready, because that needs the control nodes. Its
   hold therefore never opens again. The hold is kernel state: it stays closed if our agent crashes or hangs.
2. The takeover starts by unplugging the old machine's nets in the cluster's state. That is one entry in the Raft log. It
   needs no word from the old worker and no verdict of virtax's that the worker is dead, and it frees the addresses.
3. When the cut ends, the old worker learns that the machine is to be stopped and ends its process.
- The race that remains: the cut heals just after the unplugging, and a late report still makes point n+1 ready. Rule for
  opening the hold for n: see point n ready, THEN see the machine with its nets, both answered by the same control node, in
  that order. Rule for the takeover: unplug the nets, see them gone, THEN read the ready points on the same control node and
  take the newest.
  Proof: "n ready, then nets there" on one node means that n became ready before the unplugging in the cluster's log. The
  takeover reads the points after the unplugging, so it finds n. It starts from n or newer. Nothing that left is lost.
  Stale answers do no harm, because the order in the log is what counts. A wrong verdict does none either: a machine whose
  server was well all along is moved, at the price of a pause.

Step by step, why a server that is cut off cannot say anything new, although nobody tells it about the takeover:
1. Everything the machine sends goes into the hold, a queue in the server's kernel. Nothing leaves it by itself or with time.
2. Only the agent opens the hold, and only for one epoch, and only after two answers of a control node: "point n is ready" and
   "the machine has its nets".
3. Point n becomes ready by an entry in the cluster's log. The server reaches the log only through a control node. Reaching the
   shared storage is not enough: the memory and the disks may all be in the pool, but no entry says so.
4. So a server that loses the control node gets neither answer. It waits, with the hold shut, for as long as the cut lasts.
5. When the cut ends, the second answer is "no nets", and the agent gives up without opening the hold.

The nasty moments:
- *The cut comes after both answers and before the hold opens.* Then the server lets epoch n out although it is cut off, perhaps
  long after the takeover and beside the new machine. That is harmless. Point n was ready before the nets were taken away, so
  the takeover started from n or a newer point, and the new machine has all of that in its past. To the outside the late
  packets are what a slow network delivers late: bytes with sequence numbers that the new machine has sent too or will
  accept as sent. The old server can do this once, for one epoch. It gets no answer for the next.
- *The server loses the control node but still reaches the storage and its callers.* Callers' packets no longer come to it,
  because the ingress node follows the cluster's state, and what its machine says stays in the hold (steps 3 and 4).
- *Its disk writes after the takeover* go on into the pool, to the old machine's own disk. The new machine works on copies of
  the disks frozen in its point, which are other disks. No block is written by both.
- Both machines *execute* for a while. Only one of them can say anything that is not already covered.
- Disks: the two never share a disk, see (a).
- Test B (`lab/checks.py`, parts 2 and 3): cut a worker from the control node only (its client and storage paths stay up), let
  the takeover finish, heal the cut, keep the client running. No packet of the old machine leaves its server, both write to disks
  of their own, and the old process ends. Then the same with the opening of the hold stretched to 8 seconds, so that the cut
  falls between the answers and the opening: the late epoch does go out beside the new machine, and the client notices nothing.
- Test C: `src/model.rs` has the rule for one takeover as a small model and goes through every order of cut, heal, late report, crash of the
  agent and takeover. The model without either half of the rule loses an epoch, or it would prove nothing.

## (c) A packet may leave only after the point that covers it is safe
- Linux has the queue for it: `net/sched/sch_plug.c`. In the source of Linux 7.0, its header comment describes
  output commit for checkpointing and names Remus. BUFFER closes the current epoch, RELEASE_ONE lets the last closed one go.
  Limit found in the code: BUFFER overwrites `pkts_last_epoch`, so only one closed epoch may wait at a time. Our epochs are
  serial, so this fits. Ubuntu has it as a module.
- Order per epoch n: BUFFER; ask for point n; wait until n is ready and the machine is present; RELEASE_ONE.
  BUFFER comes before the request, so every packet it closes in was sent before the pause and is covered by point n. Packets
  sent between BUFFER and the pause wait one epoch longer. That costs time, never correctness.
  So the moment of BUFFER is free, and the agent chooses it: it waits up to a quarter of a second for the machine to answer what
  the last opening set off. An answer that just misses its epoch waits for two (`results/trial-wait-for-answer.jsonl`).
- Where: before virtax's own program on the machine's tap. An eBPF program placed first on the tap's ingress sends every
  packet to a veth pair whose first end has the plug; the second end puts it back on the tap, marked, for virtax's program.
  Acknowledgements are held like data, so a peer never believes that lost data arrived.
- Not covered, to be said openly: what leaves through virtax's own channel into the machine (exec, logs, console, fs).
- Test D (`lab/checks.py`, part 3): with the opening stretched to 8 seconds, no packet leaves the server before the hold opens,
  and the epoch does leave then. In part 1 nothing leaves a hold whose agent was killed.
- Test E (`lab/cuts.py`): over many cuts at random moments, every write confirmed to the client is there after the takeover. The same test
  without the hold must lose writes, or the test proves nothing.

## (d) To which point a machine may be taken back
Only to one after which nothing it said was heard without a hold. A point is not enough; it has to be the right one.
- A point says on which worker it was taken. A machine that somebody moved speaks without a hold on the other worker until the
  agent there closes one, and never gets one where no agent runs. So a takeover uses only points taken on the worker the
  machine is on. Without one it does nothing.
- An agent that finds a running machine of its worker without a hold does not know what it has said. It removes the points and
  begins anew. The same goes for a machine that gets another net, that somebody stopped or hibernated, or that nobody wants
  protected any more: first the points go, then the hold.
- A machine that took another one's place goes on from that one's point until it has a safe one of its own, because until then it
  has let nothing out: its hold is closed before its first packet. So a second failure right after a takeover loses nothing
  either (part 4 of `lab/checks.py`).
- One case is the other way round. A server that loses its power and comes back before anybody took its machine starts it from its
  disks, with an empty memory. A point says which start of the server it belongs to. If that start is over, the agent takes the
  machine back to its point (part 5). Between the start from the disks and that moment, the machine speaks as if it were new.

## (e) The connections must go on, not only the machine
Two things on the way back to a caller know nothing of the new machine:
- A worker answers through an ingress node only callers whose packets it has seen. The new worker has seen none. If the
  machine speaks first, its packet would leave under the worker's own address and end the connection. So before the hold opens
  for the first time, the agent reads the machine's connections and writes them into virtax's flow map (`src/flows.rs`).
- Between the unplugging and the new route, a public port leads nowhere for some milliseconds, and the ingress node's own
  kernel would answer a caller with a reset. `deploy/ingress.nft` makes it say nothing; the caller sends again.
Connections that the machine itself opened to the outside go through its server's address translation and end with the
server. Connections of virtax's own proxy (hosts on 80 and 443) are the proxy's, and it makes new ones.

## What this rests on
- The two answers in (b) must not go back in time. With one control node they cannot. With several, the client follows the leader,
  and around a change of leader the second answer could come from a node that is behind the first. Understudy 0.1 is meant for
  a cluster with one control node, and tested only there.
- What virtax calls ready is in the pool, and the pool survives.
- The agents' heartbeats decide when a takeover is tried, never whether it is safe.

## A point's disk, and our numbers before 25 December
From 0.1.11 to 0.1.19 a virtax worker now and then froze a disk for a point shortly before it held the machine still. What the machine
wrote in between is then in the point's memory, and not on its disk. A machine that goes on from such a point answers correctly, because
it answers from its memory. But when it is later stopped by force, or loses its power and is started from its disks, writes that it
had confirmed are missing. Nothing in the point tells.

- Everything we measured before 25 December 2026 ran on 0.1.18, so with this fault. In the one long log of a worker that we have kept from
  then, 2 of 360 captures had it. Both disks were frozen 0.19 s too early.
- Our cuts and checks could not see it. The Redis in them keeps everything in memory, and none of them started a machine that had been
  taken over from its disk. So "no confirmed write lost" was true of what the machine answered after a takeover. For what a program had
  written to its disk we had not tested it, and after about one point in 200 it could be false.
- Test F shows it. While it waits, the labels of another machine change all the time, because that makes the fault more likely. On 0.1.18
  a disk was frozen too early in 2 of the about 15 captures made meanwhile. After the takeover from one of them and a forced stop, 1 of
  the 228 numbers that Redis had confirmed inside the machine was not on the disk. Before we made those changes the test had passed on
  0.1.18, with none of 328 captures too early.
- On 0.1.20 none of the more than 400 captures made while the labels changed was too early, in twelve runs. In all 15 runs of Test F no
  number was missing. That alone would say little: with a fault in one point of 200, 15 runs would pass 93 times out of 100.
- The cuts say little about this. Of the 1,317 points taken in the 51 cuts, the workers' logs still have 528 captures, none of them too
  early. The last captures before each cut were lost from the logs with the server's power. The agents' logs show 49 of the 51 takeovers,
  and none of the points that these went on from is in the logs.

## Two failures in a row
A server that has just come back can take a machine as soon as its worker follows the cluster again, usually a second or two after
its start. With virtax 0.1.18 it sometimes never did: after 7 of 52 cuts. In one of our logs the worker's copy of the Raft log stood at
entry 2597 over three starts of `virtax-worker`, while the cluster went on and heartbeats arrived. It then began and ended no machine,
and the agent said so in its log. Starting `virtax-control` again brought the worker up to date. `lab/cuts.py` does that when a returned
worker stands still for a minute, and it counts it and measures what the client feels of it. Until then the cluster has one server less
to take machines, but nothing is lost: the points are in the pool.

virtax 0.1.19 fixed a fault that fits what we saw: a leader that waited for the answer of a node could send it nothing more once that
node had lost its power ([issue 1903](https://github.com/boxd-sh/virtax/issues/1903)). On 0.1.20 no worker stood still, in 51 cuts and in
15 runs of `lab/checks.py` with two power cuts each. We have not shown that 1903 was the cause of what we saw.
