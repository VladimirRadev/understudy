//! The hold: a queue in front of a machine's tap that lets nothing the machine sends go on until it is told to.
//!
//! ```text
//! machine > tap > [into the hold] > near end: sch_plug > far end > [back to the tap] > tap > virtax's own program
//! ```
//!
//! It is kernel state. When this program ends, however it ends, the hold stays as it was and lets nothing more go.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::{fs, io};

use anyhow::{Context, Result, bail};

use crate::bpf::First;

const PINS: &str = "/sys/fs/bpf/understudy";
/// The most a hold keeps, in bytes. What comes after is dropped, which is safe: nobody has heard of it.
const ROOM: u32 = 64 << 20;

/// What a machine has sent, and what it has been sent.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Passed {
    pub sent: Way,
    pub heard: Way,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Way {
    pub packets: u64,
    pub bytes: u64,
}

impl Way {
    /// Whether anything went this way since `before` but bare acknowledgements of TCP, which are 66 bytes long. A guess: it
    /// is for the choice of a good moment alone.
    fn said(self, before: Self) -> bool {
        self.bytes.saturating_sub(before.bytes) > 66 * self.packets.saturating_sub(before.packets)
    }
}

impl Passed {
    /// Whether the machine has been asked something since `before` and has not begun to answer.
    pub fn owes(self, before: Self) -> bool {
        self.heard.said(before.heard) && !self.sent.said(before.sent)
    }
}

impl std::ops::Add for Passed {
    type Output = Self;
    fn add(self, other: Self) -> Self {
        let add = |a: Way, b: Way| Way { packets: a.packets + b.packets, bytes: a.bytes + b.bytes };
        Self { sent: add(self.sent, other.sent), heard: add(self.heard, other.heard) }
    }
}

/// The name virtax gives the tap of net `net` of machine `machine` (`tap_name` in its worker/bin/src/vmm.rs).
pub fn tap_name(machine: &str, net: &str) -> String {
    let hash = format!("{machine}/{net}")
        .bytes()
        .fold(0x811c_9dc5_u32, |hash, byte| (hash ^ u32::from(byte)).wrapping_mul(0x0100_0193));
    format!("virtax-x{hash:08x}")[..15].to_owned()
}

/// The process of virtax that has `tap` open and so runs its machine, and when it began. A machine that starts again, wakes or
/// arrives gets another process, and a net that is plugged in again gets another tap of the same one.
pub fn process_of(proc: &Path, tap: &str) -> Option<String> {
    let open = format!("iff:\t{tap}\n");
    let mut processes = fs::read_dir(proc).ok()?.flatten().map(|process| process.path());
    let process = processes.find(|process| {
        let is_vmm = fs::read_to_string(process.join("comm")).is_ok_and(|name| name.starts_with("virtax-vmm"));
        let mut files = fs::read_dir(process.join("fdinfo")).into_iter().flatten().flatten();
        is_vmm && files.any(|file| fs::read_to_string(file.path()).is_ok_and(|info| info.contains(&open)))
    })?;
    Some(format!("{}@{}", process.file_name()?.to_str()?, began(&process)?))
}

/// Whether the process that `process_of` named is still there. Its number alone may be another one's by now.
pub fn lives(proc: &Path, process: &str) -> bool {
    process.split_once('@').is_some_and(|(number, start)| began(&proc.join(number)).as_deref() == Some(start))
}

/// When a process began, unless it is dead and only waits to be forgotten.
fn began(process: &Path) -> Option<String> {
    let stat = fs::read_to_string(process.join("stat")).ok()?;
    // Behind its name, which can hold blanks: its state first, and the 20th word is its start.
    let words: Vec<&str> = stat.rsplit(')').next()?.split_whitespace().collect();
    (!["Z", "X"].contains(words.first()?)).then(|| words.get(19).map(|start| (*start).to_owned()))?
}

fn index(device: &str) -> Result<u32> {
    let path = format!("/sys/class/net/{device}/ifindex");
    Ok(fs::read_to_string(&path).with_context(|| path)?.trim().parse()?)
}

fn run(line: &str) -> Result<()> {
    let mut words = line.split(' ');
    let done = Command::new(words.next().unwrap_or_default()).args(words).output().with_context(|| line.to_owned())?;
    if !done.status.success() {
        bail!("{line}: {}", String::from_utf8_lossy(&done.stderr).trim());
    }
    Ok(())
}

/// The two holds a tap can have, each by the names of its near and its far end. One is in force; the other takes its place.
fn holds(tap: &str) -> [(String, String); 2] {
    let hash = tap.trim_start_matches("virtax-x");
    [0, 1].map(|n| (format!("us{n}-{hash}"), format!("us{n}p-{hash}")))
}

/// Which of the holds of `tap` is in force: the one whose first program runs at this very device. A tap that was made
/// again under the same name has none.
fn in_force(tap: &str) -> Option<usize> {
    let device = index(tap).ok()?;
    holds(tap).iter().position(|(near, _)| First::device_of(&pin(near)) == Some(device))
}

pub fn is_closed(tap: &str) -> bool {
    in_force(tap).is_some()
}

/// Whoever has this has noted what is let out next (`note` in src/agent.rs). To let go first and to note then would be too late.
pub struct Noted;

pub struct Hold {
    tap: String,
    near: String,
    first: First,
}

impl Hold {
    /// Closes a new hold in front of `tap`. One that is in force there is replaced with no gap between the two, and what
    /// it kept is dropped, as a network may drop any packet: how much of it was safe to let go is not known.
    pub fn close(tap: &str) -> Result<Self> {
        let [zero, one] = holds(tap);
        let (new, old) = if in_force(tap) == Some(0) { (one, zero) } else { (zero, one) };
        // What an earlier try may have left half made.
        remove(&new)?;
        let (near, far) = new;
        fs::create_dir_all(PINS)?;
        let one = "numtxqueues 1 numrxqueues 1 mtu 65535";
        run(&format!("ip link add {near} {one} type veth peer name {far} {one}"))?;
        run(&format!("tc qdisc add dev {near} root plug limit {ROOM}"))?;
        for end in [&far, &near] {
            // No address of its own: the kernel would send packets of its own through the hold.
            run(&format!("ip link set {end} addrgenmode none"))?;
        }
        run(&format!("ip link set {far} up"))?;
        run(&format!("ip link set {near} up"))?;
        let device = index(tap)?;
        First::back_to_the_tap(index(&far)?, device, &pin(&far)).context("the program at the hold's far end")?;
        let first = First::into_the_hold(device, index(&near)?, &pin(&near)).context("the program at the tap")?;
        remove(&old)?;
        Ok(Self { tap: tap.to_owned(), near, first })
    }

    /// What has passed the tap so far, what is in the hold included.
    pub fn passed(&self) -> Result<Passed> {
        let count = |name| -> Result<u64> {
            let path = format!("/sys/class/net/{}/statistics/{name}", self.tap);
            Ok(fs::read_to_string(&path).with_context(|| path)?.trim().parse()?)
        };
        Ok(Passed {
            sent: Way { packets: count("rx_packets")?, bytes: count("rx_bytes")? },
            heard: Way { packets: count("tx_packets")?, bytes: count("tx_bytes")? },
        })
    }

    /// Ends an epoch: what is in the hold now is what the next [`let_go`](Self::let_go) lets out. The kernel keeps count
    /// of one ended epoch, so every `mark` is followed by its `let_go` before the next one.
    pub fn mark(&self) -> Result<()> {
        run(&format!("tc qdisc change dev {} root plug block", self.near))
    }

    /// Lets out the epoch the last [`mark`](Self::mark) ended.
    pub fn let_go(&self, _: &Noted) -> Result<()> {
        if !self.first.is_first()? {
            bail!("another program runs before the hold at {}", self.tap);
        }
        run(&format!("tc qdisc change dev {} root plug release", self.near))
    }
}

/// Lets out everything a hold of `tap` keeps and takes it away.
pub fn open(tap: &str) -> Result<()> {
    if let Some(n) = in_force(tap) {
        run(&format!("tc qdisc change dev {} root plug release_indefinite", holds(tap)[n].0))?;
    }
    forget(tap)
}

/// Whether there is no such device. If that cannot be read, nobody knows, and then its hold stays.
fn is_gone(device: &Path) -> bool {
    device.try_exists().is_ok_and(|exists| !exists)
}

/// Takes away the holds whose taps are gone, such as that of a run that nobody wanted, with what they keep.
pub fn forget_those_without_a_tap() -> Result<()> {
    for pin in fs::read_dir(PINS)?.flatten() {
        let name = pin.file_name();
        let tap = name.to_str().and_then(|name| name.split_once('-')).map(|(_, hash)| format!("virtax-x{hash}"));
        if let Some(tap) = tap.filter(|tap| is_gone(&Path::new("/sys/class/net").join(tap))) {
            forget(&tap)?;
        }
    }
    Ok(())
}

/// Takes away the holds of `tap`, with what they keep.
pub fn forget(tap: &str) -> Result<()> {
    holds(tap).iter().try_for_each(remove)
}

fn pin(device: &str) -> PathBuf {
    PathBuf::from(PINS).join(device)
}

fn remove((near, far): &(String, String)) -> Result<()> {
    for device in [near, far] {
        match fs::remove_file(pin(device)) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error.into()),
            _ => {}
        }
    }
    match index(near) {
        Ok(_) => run(&format!("ip link del {near}")),
        Err(_) => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::{Passed, Way};

    #[test]
    fn an_acknowledgement_is_no_answer() {
        let way = |packets, bytes| Way { packets, bytes };
        let before = Passed { sent: way(10, 900), heard: way(10, 900) };
        let asked = Passed { heard: way(11, 978), ..before };
        assert!(!before.owes(before) && asked.owes(before));
        assert!(Passed { sent: way(11, 966), ..asked }.owes(before), "it has only acknowledged");
        assert!(!Passed { sent: way(12, 1042), ..asked }.owes(before), "it has answered");
        assert!(!Passed { heard: way(11, 966), ..before }.owes(before), "it was only told that its answer has come");
    }

    #[test]
    fn a_tap_that_cannot_be_read_is_not_gone() {
        let file = std::env::current_exe().unwrap();
        assert!(!super::is_gone(&file));
        assert!(super::is_gone(&file.with_extension("no-such-file")));
        assert!(!super::is_gone(&file.join("in-a-file")), "an error is no answer");
    }

    #[test]
    fn a_tap_is_named_as_virtax_names_it() {
        // As seen on a worker of release 0.1.18.
        assert_eq!(super::tap_name("mch_b1509c10ac9222f74bff", "eth0"), "virtax-xd3e29b5");
    }
}
