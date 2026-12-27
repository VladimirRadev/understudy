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
- That the disks and the memory of a point are of one instant is virtax's promise, and so is that every worker reads the same disk from the
  pool. Releases before 0.1.21 did not always keep the two ([issues 1987](https://github.com/boxd-sh/virtax/issues/1987) and
  [2009](https://github.com/boxd-sh/virtax/issues/2009)), so Understudy needs 0.1.21. What that means for our older numbers is
  [below](#a-points-disk-and-our-numbers-before-25-december).
- Test A (`lab/checks.py`, part 1): write marker file 1, wait for a safe point, write and sync marker file 2, cut the server. The takeover machine
  must have marker 1 and must not have marker 2.

- Test F (`lab/checks.py`, part 7): a program writes numbers to its disk, syncs each and then gives it to Redis. The machine is taken
  over, a client asks Redis for the newest number, and the machine is stopped by force and started again, so that it has only its disk.
  That number and all before it must be there. Each run tests one point.
- Test G (`lab/checks.py`, part 8): the same program runs, the server loses its power, comes back and takes the machine again. The machine is
  made to forget what it has in memory of its disk, and reads all numbers from it. Each run tests one return.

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
  Stale answers do no harm, because the order in the log is what counts. One wrong verdict does none either: a machine whose
  server was well all along is moved, at the price of a pause. Several in a row need more than this proof, which is about one takeover.
  They need the rule of (d), and [our own faults](#faults-found-in-our-own-agent-and-how) were there.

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
- Test H (`lab/checks.py`, part 9): a server is cut off ten times, for 1 to 5 s, so that both agents can be wrong about each other. After
  each cut one machine must be left, with a safe point, and the client must go on over its one connection.
- Test I (`lab/chains.py`): takeovers in a row, most of them by a wrong verdict, and many of a machine that has let nothing out yet. The agents do not hear
  each other for up to 12 s while both reach the control node, so that each takes the machine from the other again and again. Servers are cut
  off, agents are stopped for a moment or killed, also at the same time, and every fifth round ends with a power cut. The machine has two
  nets. After each round one machine must be left, with both nets and no point of another one, and the client must go on over its one connection.
- Test K (`lab/checks.py`, part 10): a machine is taken over, and somebody makes two machines from points of it, one from a point taken by hand and
  one from the newest point of the agent. After 20 s all three must be there, each with a safe point of its own. Then the server of the original and
  of one fork loses its power. All three must go on, each with what it had, the public port must lead to the original, and the points that somebody
  took must still be there.
- Test L (`lab/checks.py`, part 11): a server loses its power, and somebody stops the new machine by force as soon as it is in the list. Later it is
  started again. It must be heard, and have a safe point. The test does not look at what leaves without a hold. `lab/checks.py known-limit` does that, and shows a
  [limit](#known-and-left-as-it-is).
- Test C: `src/model.rs` has the rule for one takeover as a small model and goes through every order of cut, heal, late report, crash of the
  agent and takeover. The model without either half of the rule loses an epoch, or it would prove nothing. A second one has a chain of four
  machines, see (d). A third one has a process that dies, see (e).
- Test J: `src/agent/tests/chains.rs` runs the agent itself against an imitated control node, which holds back or refuses single calls of one
  agent. So it can test orders of events that a real cluster does not give on demand. There is no hold and no network in it.
  With the agent of `1270937` 19 of its 25 tests fail, and with that of `8a26d79` the 6 that were written after it. The others guard what was
  right before.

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
  begins anew, but for [one case](#e-a-run-that-ended-although-its-server-lives). The same goes for a machine that gets another net, that somebody stopped or hibernated, or that nobody wants
  protected any more: first the points go, then the hold.
- A machine that took another one's place is taken back to a point of a machine before it until it has a safe one of its own, because until
  then it has let nothing out: its hold is closed before its first packet. So a second failure right after a takeover loses nothing either
  (part 4 of `lab/checks.py`). Which machines came before it is written on every machine and every point: the label `understudy.first`
  names the first machine of the chain.
- virtax gives a point the labels of its machine, and a machine that somebody makes from a point those of the point. So a fork says of itself what is true
  of the original only. What it cannot have is the original's boot disk: a disk belongs to one machine at a time, and a boot disk is never
  unplugged. So the label `understudy.disk` names the disk of the machine that the other labels are about, on the machine and on its points. If it is not
  the disk of the machine that has the label, the agents pass over all of them, and a fork is a first machine like any other. The label is part of
  the request that makes a machine, so there is no moment without it.
- That the hold was closed in time is written on the machine too (`understudy.held`), once it is so. If the agent dies before, or its server
  does, the machine may have said anything. Then nobody goes on from an older point. It stands still until its own server is back.
  That one takes it back to the older point, because what it said is gone with its memory in any case.
- And once it has let something out, nobody may go back to a point of a machine before it, not only of the last one. An agent can be late: it
  has read an old point, and wants to start the old machine from it when others have long gone on. All that would stop it is the address,
  which is free for a moment during every takeover. So before a machine lets out its first epoch, its agent takes four steps, once the
  machine's first own point is ready:
  1. It looks whether the machine still has its net. If so, whoever takes the machine over later will find its own point, and nobody needs an
     older one.
  2. It removes all points of all machines before it. From then on nobody can start from one.
  3. It looks once more. If the net is still there, the address was never free until now, so nobody has started from one either.
  4. It opens the hold.

  `src/model.rs` goes through every order of this for a chain of four machines, any of them made by an agent that was late. Each shorter or
  other order fails there: without the last look, or with the removal after the opening, an old state can come back; with the removal
  before the first look a rightful successor loses the point it was started from; and with the points of the last two machines alone, which
  is what this agent removed until `2203c50`, an old state can come back in the third takeover.
- A late agent can still make a machine in the one moment between steps 1 and 2. That machine has said nothing, and it cannot start, because its
  point is removed. virtax stops it, and the agent then takes its net away, so that the rightful one can go on.
- Before a new machine is heard for the first time, everything else of the takeover is done: what is public leads to it, those before it are
  marked as replaced, and its callers are known (f). An agent that is started again in the middle finishes that first.
- One case is the other way round. A server that loses its power and comes back before anybody took its machine starts it from its
  disks, with an empty memory. A point says which start of the server it belongs to. If that start is over, the agent takes the
  machine back to its point (part 5). Between the start from the disks and that moment, the machine speaks as if it were new.

## (e) A run that ended although its server lives
When virtax's worker and the machine's process die together, for example because the server has no memory left, the worker comes back, finds the
process dead and starts the machine again from its disks. For the machine that is a power loss, and the server's start does not tell it. So the agent has to know two more things.

**Was this run begun by nobody?** Two questions, and only two yeses make it so:
1. *Does another process run the machine than the one that had said what was let out last?* It is the process of virtax that has the machine's tap open, by its number and the
   moment of its start. A tap that is new is not enough: a net that somebody takes away and gives back gets a new tap too, and the machine has spoken there without a hold.
2. *Has virtax noted nothing since that point was asked for?* virtax's control node tells every change of a machine's phase and of its worker as an event. A stop, a hibernation, a move, a
   command that ended: each is such a change, however short it was. A process that dies while its worker is dead is none, because nobody was there to say so. For virtax the
   machine has run all the time.

When the process is gone and no other one is there yet, the agent waits: virtax will either start the machine again or say that it stopped. There is no end to this waiting (see [below](#known-and-left-as-it-is)).
When another process is there, the agent closes the hold first and asks then, because the new run would speak beside the machine that is about to take its place, with the same address.
When the control node does not remember the point any more, it was started again itself or 50,000 events have passed. Then all that it still remembers came after that point. Its list begins with the state at its own start, and later only the oldest events are
dropped (`record` and `add` in `control/bin/src/events.rs`). The point is still there, so if the list does not have its capture, the point was in that first state. So a stop or a move in the list still says that somebody wanted this run. If there is none, the agent
cannot know. The hold stays shut, the last point stays, and the log says so. This ends when somebody takes the label off, or stops the machine and starts it again. The agent looks every 20 s then, so it can take that long until the machine is heard. The
last point goes in both cases. Whoever wants what the machine had in memory makes a machine from that point first.

**To which point?** Not to the newest. virtax takes every point that was asked for and not taken, and the worker that came back takes it of the new run ([issue
2414](https://github.com/boxd-sh/virtax/issues/2414)). It is ready like any other and carries the labels of the run before. And not to the oldest either: the next epoch can be let out already
when the point before it is not removed yet. So the agent notes on its server, in `/run`, before every opening of the hold, which point it opens it for and which process runs the machine. The order is:
1. It sees point n ready, and the machine with its nets, see (b).
2. It looks whether the process that it began to guard still lives. If so, point n was taken of that run: virtax starts the next one only when this process is dead.
3. It notes n.
4. It opens the hold.

So nothing was let out after the point in the note, and that point is of the run that let it out. When the process is gone and its tap too, the agent removes every other point that it took of the
machine. The tap goes only when the worker is back. In 18 rounds the removal came 4.5 to 14.1 s after the process had died, and each time about 4 s before virtax started the machine again. No false point was taken then. In any case it comes before the fence, because every agent goes
on with a machine that is fenced, and from the newest point there is. Then all goes on as after a power loss. The note outlives the agent and not the server, and after a start of the
server it is not needed. If it cannot be written, the old one is removed, and it is as if the process could not die: the machine is heard, and its memory is lost when that happens. If the old note cannot be removed either, nothing is let out and the
agent falls silent. A note that cannot be read is an error and no reason to remove points.

What is proven, and what is only argued:
- `src/model.rs` has two agents, up to three points and one death of the process. It goes through every order in which these fall: the steps of the guard, the death of the agent here between any two of them, the death of the process, the return of the worker, late
  captures and reports, the removal of the points and the fence as steps of their own, and the other agent, which goes on as soon as there is a fence and reads and makes in two steps. The new run may even be behind the same tap and the same hold. The rule holds. It fails
  without the removal, with the removal after the fence, when the oldest point is kept, with the note after the opening, without the look at the process, and with that look before the point is ready.
- The model leaves out: a second death of the process, a third server, how the agent tells a run that nobody asked for from another one, what happens to the new machine once it has started (that is the chain of (d)), a note that fails, and time. It says itself what stays
  wrong: if the other agent calls this one silent before the points are removed, it can choose the false one.
- `src/agent/tests/processes.rs` runs the agents themselves against an imitated control node: this one is late at each step of the way back while the other one looks. It dies at each step, and a new
  agent on the same server goes on. It dies between the removal and the fence, and the other server's agent goes on, alone or together with a new one here. The other one takes the machine during the removal. It hears of the false point before it sees the process dead.
  The control node has forgotten, also when somebody stopped the machine after that. Somebody stopped or moved the machine, or the process is the same. A second machine beside it is well. The note cannot be written, removed or read.
- Test M (`lab/checks.py`, part 12) kills both processes on the real cluster while a point is open. Every confirmed write must be there, and the client must go on over its one connection. Then somebody stops
  the machine, hibernates it, or takes its net away, and takes that back in the same line: none of these may be mistaken. At the end the control node is started again together with the crash, so that
  nobody knows what happened. Then the machine must not be heard, its last point must be there, and no packet of it may be on the wire between the servers, although it speaks at its tap.
- Argued only, from virtax's source at 0.1.21: that the worker starts a machine again only when nobody answers on the socket of its process (`worker/bin/src/work.rs`), that a stop, a hibernation and a move always change
  the phase or the worker in the cluster's state (`transitioned` in `cluster/src/apply.rs`), and that the control node has written an event down (`control/bin/src/events.rs`) before the machine runs again.

**The machine's process alone is another case, and it stays as it was.** Its worker lives, sees the process end and says that the machine stopped. It says the same when the system inside
powers itself off. The cluster's state does not tell the two apart, so the agent does not either: the machine stays off, and its points go.

## (f) The connections must go on, not only the machine
Two things on the way back to a caller know nothing of the new machine:
- A worker answers through an ingress node only callers whose packets it has seen. The new worker has seen none. If the
  machine speaks first, its packet would leave under the worker's own address and end the connection. So before the hold opens
  for the first time, the agent reads the machine's connections and writes them into virtax's flow map (`src/flows.rs`).
- Between the unplugging and the new route, a public port leads nowhere for some milliseconds, and the ingress node's own
  kernel would answer a caller with a reset. `deploy/ingress.nft` makes it say nothing; the caller sends again.
Connections that the machine itself opened to the outside go through its server's address translation and end with the
server. Connections of virtax's own proxy (hosts on 80 and 443) are the proxy's, and it makes new ones.

### A shut net is not a closed hold
The agent makes every new machine with the rule that its nets send nothing to the outside. That does not make it silent. The worker's program at the tap sends an answer to a caller
of a public port back to its ingress node, and a packet for another machine of the same network to that machine, before it looks at the rule (virtax's documentation, "What the tap
program does", and `route` in `worker/ebpf/src/machine.rs` of 0.1.21). We had not seen that until 26 December. The rule does one thing for us: an answer to a caller whom the worker does
not know is dropped, and does not leave under the server's own address. So nothing may rest on the rule where silence is needed. These are the places:

- *The new machine, from its start until its hold is closed.* What counts is the tap's packet counter. Once the hold is closed, the agent reads how much the machine has sent since the tap
  exists. Only if that is nothing, it writes the label `understudy.held`, and only with this label does anybody go back to an older point. If it is something, the agent removes the older
  points. So nobody is taken back behind anything that was heard. A caller of a public port hears nothing in that time anyway: the port still leads to the old machine, which has no net.
  The agent leads it on after the hold is closed, only then the worker learns of the callers, and virtax has forgotten the callers of an earlier machine once its address has a new
  owner. In a chain it can be otherwise: a machine that is not yet marked as replaced has a task of its own, which may lead its port on before the hold is closed. A machine on the same network can hear the new one at any time.
  In 8 of the 4,555 closings in our logs the machine had sent something. All 8 were in forced chains, in which the lab had stopped or killed the agent itself, and none in a cut. What
  stays of that is a limit, see below.
- *The old machine after the fence.* It is silent because its hold is closed and is never opened again, see (b). That its server takes the net away comes on top.
- *The last confirmed epoch of the old server.* A point covers it, from which the takeover started or an older one. If the worker still knows the callers, it reaches them the right way. If not, the rule drops it.
- *A machine that is started again* has a new tap and no hold. Here silence is not given, and the agent can only notice it. After a power loss that is described in (d). When
  somebody does it in the middle of a takeover, it is a limit, see below.

## What this rests on
- The two answers in (b) must not go back in time. With one control node they cannot. With several, the client follows the leader,
  and around a change of leader the second answer could come from a node that is behind the first. Understudy 0.1 is meant for
  a cluster with one control node, and tested only there.
- The events in (e) must have no gap. A control node writes them down by comparing the state with what it saw before. With one node there is a worker's work of many milliseconds between a stop, its end and the next start, and the node looks at every new entry (argued, not
  measured). One that starts again reads the entries of its last second at once (it keeps its state every second or every 500 entries), and with several, one that was behind catches up in one jump. A stop and a start that both fall into that leave no event. If the client asks that one, the agent takes a machine that somebody stopped back to its last point.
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

## What virtax 0.1.21 fixed, and our runs before it
Three more faults that 0.1.21 fixes could have touched us. We have seen none of them, and mostly because we had not looked.

- **A server that comes back read half-written copies** ([issue 2009](https://github.com/boxd-sh/virtax/issues/2009)). A worker keeps copies of
  disk layers on its own disk. After a power loss it took a copy that it had not finished writing for the whole layer, and what was right in
  the pool read as zeros there. In our cuts every server comes back and soon takes the machine again, so this could have met us at every second
  takeover. The cuts could not show it, because their Redis never reads its disk again. So what the machine answered from memory was measured, and
  what its disk held on a server that had lost its power before was not. Test G looks at that now. It passed in both runs on 0.1.20 and in
  all 40 on 0.1.21. So we have not seen the fault in our own case, but two runs do not show that 0.1.20 was safe.
- **A capture while the storage server starts again** ([2017](https://github.com/boxd-sh/virtax/issues/2017),
  [2057](https://github.com/boxd-sh/virtax/issues/2057)) could become ready without the last writes to the disk. Our agent takes a point about twice a
  second, so on a server that lives, a restart of `virtax-storage` alone would probably have met this. We have never tried that. In our cuts the
  whole server goes.
- **A point asked for just before a device changes** ([2058](https://github.com/boxd-sh/virtax/issues/2058)) could become ready and start no machine.
  Our fence is such a change: it unplugs the old machine's net, and the takeover then goes on from the newest point. If the old server still
  lives and a point waits at that very moment, the takeover could have chosen one that starts no machine. We conclude that from the
  report. We have not seen a machine that did not start for this reason; those that did not were our own fault (next section). 0.1.21 takes a waiting point before it makes the change.

## Faults found in our own agent, and how
All of these are fixed in this version. The version on `main` before it (`3ccc725`) has all but the ones marked with "since". No cut of the
campaigns met any of them: a server without power has no agent that could be wrong, nobody made a fork, and each of those cuts ended with one
machine and the right counter. That says something about those cuts, not about the agent.

1. **Repeating one check many times** (part 2, on 25 December) showed two faults. Until `c138c74`:
   - *It judged others by a time in which it had heard nothing itself.* When a cut healed after a few seconds, its question to the control
     node was answered late, and it called the other agent silent at once.
   - *It did not finish a chain.* When both agents were wrong about each other at the same moment, a machine was taken over again before its
     successor was done. The first machine stayed marked as protected, with a safe point, and the public port still led to it. So the client
     was cut off, and both agents tried again and again to start the old machine. Only the address, which was in use, kept them from it.
2. **Repeating the new check in longer jobs** showed that our fix `c138c74` was wrong in both halves. It removed the old points before the
   first look, so a rightful successor could lose the point it was started from. And its verdict was still wrong, because it was given in the
   very look that had waited. It had passed Test H in 4 of 4 jobs, and then failed after 7 and after 32 short cuts. `b0979e5` corrected both.
   (Since `c138c74`.)
3. **A review by somebody else**, who read the agent and ran it against an imitated control node, showed that `b0979e5` holds for one
   takeover and one more, and not for longer chains. 400 short cuts had passed with it, but in none of them was a machine taken over twice in
   a row, and we had not counted that. Until `2203c50`:
   - An agent knew only the points of the machine right before its own. An older one could stay for good, and an agent that was late could go
     back to it. Confirmed writes would have been lost.
   - When marking a replaced machine or leading its public port failed once, and the next takeover came before that was repeated, nobody
     made it good any more. The agents tried to start the old machine for ever, or the port led nowhere for good.
   - A slow agent could lead the port of the right machine to one that was already taken over. If it died just then, that was for good.
     (Since `c138c74`.)
   - A machine with two nets could lose its last safe point when its server was well and wrongly judged. Its agent saw one net go, took that
     for a change that somebody had asked for, and removed the points. Then nobody could go on.
   - When an agent died after it had asked for a machine and before it had closed its hold, the machine could say anything, and could still be
     taken back to the point before.
   - When the control node regularly took longer than about 0.75 s to answer, no agent called another one silent any more, and nothing said so.
     (Since `b0979e5`.)
4. **Forcing chains on the real cluster** (Test I) showed two in its first 40 rounds, and three more in the next 305, when we already took the
   agent for finished:
   - An agent that was killed in the middle of a takeover, and started again, let the new machine be heard before its callers were known. The
     answer left under the server's own address, the caller's computer reset the connection it did not know, and it ended. (Until `6cd1ae1`.)
   - An agent that was stopped for a moment between making a machine and closing its hold caused the same. Now virtax drops what a new
     machine says to callers that its worker does not know, until the takeover is done. (Until `ca824d2`.)
   - The old server may still let out its last confirmed epoch after the takeover, see (b). If it was well and knew of the takeover, it no
     longer knew the callers, and that epoch left the same wrong way. (Until `dc3c6e0`. The lab stretches that moment to a second, otherwise it is
     far below a millisecond.)
   - An agent was stopped between taking away the first and the second net of a machine. The machine's own agent took the net that was left for
     all there is, removed the points with both, and the first net was gone for good. Now a mark on the machine says that a takeover has begun,
     and whoever finds it finishes that. (Until `dc3c6e0`.)
   - The rule for the ingress node, which keeps its kernel from resetting callers during a takeover, began at port 1024. virtax gives out lower
     ports too, about once in 64 times. (Until `8a26d79`.)
5. **Writing these tests** made us read what virtax does in such cases, and showed three more.
   - The machine of a late agent whose point is gone cannot start, but it kept the address for good, and nobody could go on. We had listed that
     as a limit. (Until `6cd1ae1`.)
   - An agent waited up to a minute for its new machine to run, although that had been taken over long ago. (Until `5d6aad8`.)
   - systemd gave up on an agent for good that found no control node five times within ten seconds. (Until `6e77969`.)

6. **A further review**, when 360 rounds of chains had passed with `8a26d79` and we took the agent for finished again, showed three. Writing the
   tests for them showed two more, the second and the last one here:
   - *The agents took a fork for the successor of the original.* Somebody makes a machine from a point of one that was taken over before, as virtax's
     documentation shows it. The fork had the label that names the first machine of the chain, so both were one machine to the agents. They
     marked the original as replaced, led its public port to the fork and removed it with its points. This is the worst fault we have had: once a
     machine had been taken over, a fork was enough, with no further failure. We had brought it in with the label, and no test of ours had made a fork. (Since `2203c50`, until `94d3b30`.)
   - *They removed points that were not theirs.* A fork made from a point of the agent had also the label by which the agent knows its own points.
     So a point that somebody took of this fork looked like one of them, and was removed with the next. (Until `94d3b30`.)
   - *Nobody finished a fence that stopped just before its end.* An agent took the only net of a machine away and lost its connection, or died, before it
     had stopped the machine. Then all servers were well and nobody went on, because a machine without a net can also be what somebody wanted. The mark that
     a takeover has begun was set only for machines with several nets. (Until `63b2851`.)
   - *A net stayed shut for good.* When somebody stopped a new machine before its takeover was done, or its command ended, the agent removed the points, and
     only they said what the nets may send. Started again, the machine was protected and not heard. (Since `ca824d2`, until `7b1c010`.)
   - *A machine could not be started any more.* When somebody stopped the new machine before it had run at all, the agent removed the points too. But
     virtax starts such a machine from its point, so it could not start, and then the agent took it for one that was made too late and
     unplugged its net. (Until `0e9fece`.)

   The review named four more cases that we have not changed. A last review of this version named more, one of them in the logs of our own Test L, which had looked only at
   whether the machine is heard. They are all in the next section.

The argument and the model had been right about what they covered, and that was one takeover. Our tests had been right about what they
measured, and nobody had asked how often they met the case they were made for. `lab/chains.py` counts that now.

## Known, and left as it is
Most of these would need a new mechanism, and every new one so far has brought faults of its own.

- *Somebody stops a new machine in the middle of its takeover, and starts it again.* It takes a person for that: the machine has to be stopped by force within the few seconds of the
  takeover, after its hold is closed and before it runs. When it is started again, virtax gives it a new tap, and the hold is gone with the old one. Its older point is kept, because virtax starts
  it from there, and it still has the label that says it has said nothing. Until the agent notices and closes a new hold, its answers to callers leave without one. In 4 of
  the 5 runs of campaign 9 its net was open without a hold for 0.29 to 0.61 s. Answers to callers do not wait for the net, they leave from the start of the machine on: in run
  51963882798 the first one left 0.66 s after the start, and the new hold was closed after 1.86 s. If its server loses its power just then, another one takes the machine back to the older point, and what the callers were told
  is lost. We have seen such answers leave on the real cluster; the loss was shown only against an imitated one.
  We tried a repair of three lines (`045987b`): before it opened the net, the agent looked whether the hold was still there. That was not enough, because a shut net does
  not keep back answers to callers. In run 51961438221 a client had its answer 0.2 s before the agent noticed. So we took the repair out again, and this version is the one that
  was measured. **Do not stop a machine while it is being taken over.** It is done when the machine has a point of its own.
  Also, virtax can start such a machine on the very server that has just lost its power. Then it is not heard until that server is back. That was so in several of our runs.
- *A point stays behind in the pool* when a protected machine is stopped and removed faster than an agent looks, or when its label is taken off while its server is down.
- *A new rule for a net is lost* when the server dies before the next safe point.
- *Labels that somebody replaces in the middle of a takeover* are also those by which the agents know what the new machine is for. It is cut short then.
- *A mark is left.* If an agent dies after it has set the mark of a takeover and before it has taken a net away, the machine goes on with the mark. If somebody later takes a
  net of that machine away by hand, the agents take it for a takeover that stopped, and the machine comes back with all its nets.
- *A machine comes back.* Somebody stops a new machine before it has ever run, and removes it. The point it was made from is kept, and the machine before it is still protected. So the
  agents make a new one in its place. Take the label off the old machine to end that.
- *Agents of different versions.* A machine that a version before `94d3b30` has taken over does not carry the label that names its disk. A fork made from an old point of it, or from a point
  taken by hand, can still replace it. And an old agent that takes over a machine of a new one copies the label with the wrong disk. So update all agents together, and make such machines anew.
- *A point of before that is taken after.* By its source, a virtax worker takes every point that was asked for and is not marked as taken, also when it has just started again
  (`work.rs` of 0.1.21, lines 4538 and 7594 to 7625). A point asked for just before a power loss could so be taken of the machine that virtax has started from its disks. It
  carries the labels of the time before, so the agent would take the machine back to it, and with that to an empty memory. virtax confirmed the fault on 27 December ([issue 2414](https://github.com/boxd-sh/virtax/issues/2414)).
  When we killed the worker and the machine's process on a server that lives, such a point was there in 4 of 6 rounds with the version before; now the agent there removes what was asked for as soon as the process is gone, see (e). After a reset
  of the server there was none in 16 rounds, because the machine is fenced before the worker starts it again. What is left of it: another server knows no note. If the server dies or its agent falls silent
  after the worker has taken such a point and before the agent has removed it, the other one takes the newest point, which is this one.
- *virtax does not start the machine again.* The agent waits for that without an end, and it goes on telling the others that it is there. So no other server takes the machine. Its last point stays, and somebody can make a machine from it by hand. We had the agent fall silent after 20 s, but it speaks
  for all machines of its server: with a quiet one beside it the other server took both, and with a busy one it took none (against the imitated control node).
- *Both processes die in the middle of a takeover.* Until the new machine has let something out there is no note for it, so the agent takes a run that virtax began by itself for the one it had made. Its memory is lost
  then, as before this version. That takes a second failure within about two seconds of the first.
- *A new machine that sends before its hold is closed.* Nobody knows then what it has said, so the points of the machines before it are removed, and until its first own point is safe there
  is none to go back to. That took 1.0 to 1.4 s in the logs. If its server loses its power in that time, its memory is lost, with what another machine or a caller may have heard of it.
- *An address that somebody else gets.* Between the fence and the new machine the address belongs to nobody, for less than 23 to 32 ms in the median, and longer if an agent ends just then or its
  server has no room. A machine that is made in the same network in that time without an address of its own choice can get this one from virtax. Then the agents try again and again, and the
  protected machine stays down until the other one is gone or gives the address back. Its point is kept, so nothing is lost. We met it once, when a check stopped both agents in the
  middle of a takeover and then made a machine (run 51968338134). Machines that are made with an address of their own choice, or in another network, cannot take it.
- *A stop that meets a fence.* If somebody stops a machine in the very moment in which an agent takes its net away, it can be left stopped and without a net. It has to be
  plugged in again by hand.

## Two failures in a row
A server that has just come back can take a machine as soon as its worker follows the cluster again, usually a second or two after
its start. With virtax 0.1.18 it sometimes never did: after 7 of 52 cuts. In one of our logs the worker's copy of the Raft log stood at
entry 2597 over three starts of `virtax-worker`, while the cluster went on and heartbeats arrived. It then began and ended no machine,
and the agent said so in its log. Starting `virtax-control` again brought the worker up to date. `lab/cuts.py` does that when a returned
worker stands still for a minute, and it counts it and measures what the client feels of it. Until then the cluster has one server less
to take machines, but nothing is lost: the points are in the pool.

virtax 0.1.19 fixed a fault that fits what we saw: a leader that waited for the answer of a node could send it nothing more once
that node had lost its power ([issue 1903](https://github.com/boxd-sh/virtax/issues/1903)). On 0.1.20 and 0.1.21 no worker stood
still, in 425 cuts, 144 power cuts among the forced chains and in 57 runs of `lab/checks.py` with two to five power cuts each. We have not shown that 1903 was the cause
of what we saw.