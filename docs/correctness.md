# Understudy: the three correctness questions (written 22 Dec 2026, before any code)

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
- Test A: write marker file 1, wait for a safe point, write and sync marker file 2, cut the server. The takeover machine
  must have marker 1 and must not have marker 2, on disk and in the page cache alike, and `fsck` must find nothing.

## (b) The old server must never act beside the new one when it is only cut off
Three layers, the first alone is enough for what the outside sees:
1. No safe point, no output. A cut-off worker cannot get a point marked ready, because that needs the control nodes. Its
   hold therefore never opens again. The hold is kernel state: it stays closed if our agent crashes or hangs.
2. The takeover starts by removing the old machine from the cluster state. virtax allows this only for a worker it has
   marked dead, and the same change fails every point whose state is not yet kept.
3. When the cut ends, the old worker learns that the machine is gone and ends its process.
- The race that remains: the cut heals just after the removal, and a late report still makes point n+1 ready (possible when
  its state was kept and only a disk layer was missing). Rule for opening the hold for n: see point n ready, THEN see the
  machine still present, both answered by the same control node, in that order. Rule for the takeover: remove the machine,
  see it absent, THEN read the list of ready points on the same control node, take the newest.
  Proof: "ready(n) seen, then present seen" on one node means ready(n) is before remove in the cluster's log. The takeover
  reads the list after remove, so its list contains n. The takeover starts from n or newer. Nothing that left is lost.
  Stale answers do no harm, because the order in the log is what counts.
- Both machines may *execute* at the same time for a while; only one can be heard. The README must say it this way.
- Disks: the two never share a disk, see (a).
- Test B: cut worker 0 from the control nodes only (its client and storage paths stay up), let the takeover finish, heal the
  cut, keep the client running. Pass: no packet from the old worker reaches the client after the cut, and the old process ends.
- Test C: the rules above as a small model, every interleaving of cut, heal, late report, crash of the agent and takeover,
  checked exhaustively. The rule without "machine still present" must fail in the same model, or the model proves nothing.

## (c) A packet may leave only after the point that covers it is safe
- Linux has the queue for it: `net/sched/sch_plug.c`. Checked in the v7.0 source on 22 Dec: its header comment describes
  output commit for checkpointing and names Remus. BUFFER closes the current epoch, RELEASE_ONE lets the last closed one go.
  Limit found in the code: BUFFER overwrites `pkts_last_epoch`, so only one closed epoch may wait at a time. Our epochs are
  serial, so this fits. Ubuntu's kernel has it as a module (to be confirmed on the lab kernel).
- Order per epoch n: BUFFER; ask for point n; wait until n is ready and the machine is present; RELEASE_ONE.
  BUFFER comes before the request, so every packet it closes in was sent before the pause and is covered by point n. Packets
  sent between BUFFER and the pause wait one epoch longer. That costs time, never correctness.
- Where: before virtax's own program on the machine's tap. An eBPF program placed first on the tap's ingress sends every
  packet to a veth pair whose first end has the plug; the second end puts it back on the tap, marked, for virtax's program.
  Acknowledgements are held like data, so a peer never believes that lost data arrived.
- Not covered, to be said openly: what leaves through virtax's own channel into the machine (exec, logs, console, fs).
- Test D: capture packets at the client and compare with the times the points became ready: no packet of epoch n may arrive
  before point n is ready.
- Test E: over many cuts at random moments, every write confirmed to the client is there after the takeover. The same test
  without the hold must lose writes, or the test proves nothing.
