# Understudy

**A virtax machine that outlives its server.** Cut the power of the server: the machine carries on from another one, with
the same memory, the same processes and the same open TCP connections, and nothing it ever told anybody is lost.

virtax's own runbook says of a worker that dies: *"Its machines can't be started on another worker, so you bring the worker
back."* Understudy is a small agent on every worker that removes that sentence. Nothing changes inside the machine.

```sh
vx machine update "$M" --label understudy=on     # that is all: the machine is protected
```

<!-- NUMBERS: filled from lab/cuts.jsonl of the campaigns, never by hand from memory -->

## How it works

A protected machine is captured as a virtax **point** several times a second. What it sends is held on its own server
until the point that covers it is safe in the pool. So whatever the outside has seen, another server can continue from.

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

- it is built from the outside, on a platform's public API, with no change to the hypervisor's checkpoint code;
- the fence is one entry in the platform's own log, so there is no lease, no heartbeat that safety depends on, and no pair
  of servers: any worker can take over any machine, and the machine is protected again right after;
- the release rule and its counterexamples are checked exhaustively.

Everything in this repository was written during the hackathon (22 December 2026 on).

## Limits

- A server's death costs a pause, because it has to be noticed and the machine started. See the numbers.
- Every answer waits for a point, so protection adds that delay to each round trip. It suits machines whose loss is worse
  than some milliseconds: game servers, agents' sandboxes, in-memory stores, control programs. Not high-frequency trading.
- What leaves through virtax's own channel (`exec`, `logs`, `console`, `fs`) is not held.
- The pool and the control nodes must survive. Understudy protects against the loss of workers, not of the storage.
- An agent talks to one control node; the rule above relies on that node's answers never going back in time.
- **A patch to `virtax-worker` is needed for more than 63 checkpoints in a row**
  ([`patches/`](patches/), two lines). virtax keeps at most 64 layers of a machine's memory and merges old ones only when no
  point names them. A protected machine always has a point, so on the released worker its protection stops there, with the
  hold shut. The patch lets a machine's own points stand aside once its chain is half full.

## Run it

You need a virtax cluster with two workers, or one Linux computer with nested KVM, 7 GB of memory and 15 GB of disk:

```sh
lab/up.sh                                   # a virtax cluster of three VMs on this computer
cargo zigbuild --release --target x86_64-unknown-linux-musl
WORKER=virtax-worker lab/deploy.sh target/x86_64-unknown-linux-musl/release/understudy
lab/cuts.py 5                               # five power cuts under a client that writes without a pause
lab/checks.py                               # the promises of docs/correctness.md on the running cluster
```

`.github/workflows/cuts.yml` does the same on GitHub's own runners, which is where the numbers above come from.

## Licence

Apache-2.0. The patch in `patches/` changes a file of virtax's core and is under that file's licence (PolyForm Noncommercial
1.0.0 with the Virtax Small Company Exception), Copyright (c) 2026 Azin Tech Operating Company B.V.
