//! The hold: a queue in front of a machine's tap that lets nothing the machine sends go on until it is told to.
//!
//! ```text
//! machine > tap > [into the hold] > near end: sch_plug > far end > [back to the tap] > tap > virtax's own program
//! ```
//!
//! It is kernel state. When this program ends, however it ends, the hold stays as it was and lets nothing more go.

use std::path::PathBuf;
use std::process::Command;
use std::{fs, io};

use anyhow::{Context, Result, bail};

use crate::bpf::First;

const PINS: &str = "/sys/fs/bpf/understudy";
/// The most a hold keeps, in bytes. What comes after is dropped, which is safe: nobody has heard of it.
const ROOM: u32 = 64 << 20;

/// The name virtax gives the tap of net `net` of machine `machine` (`tap_name` in its worker/bin/src/vmm.rs).
pub fn tap_name(machine: &str, net: &str) -> String {
    let hash = format!("{machine}/{net}")
        .bytes()
        .fold(0x811c_9dc5_u32, |hash, byte| (hash ^ u32::from(byte)).wrapping_mul(0x0100_0193));
    format!("virtax-x{hash:08x}")[..15].to_owned()
}

fn index(device: &str) -> Result<u32> {
    let path = format!("/sys/class/net/{device}/ifindex");
    Ok(fs::read_to_string(&path).with_context(|| path)?.trim().parse()?)
}

pub fn run(line: &str) -> Result<()> {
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

    /// How many packets the machine has sent, those in the hold included.
    pub fn sent(&self) -> Result<u64> {
        let path = format!("/sys/class/net/{}/statistics/rx_packets", self.tap);
        Ok(fs::read_to_string(&path).with_context(|| path)?.trim().parse()?)
    }

    /// Ends an epoch: what is in the hold now is what the next [`let_go`](Self::let_go) lets out. The kernel keeps count
    /// of one ended epoch, so every `mark` is followed by its `let_go` before the next one.
    pub fn mark(&self) -> Result<()> {
        run(&format!("tc qdisc change dev {} root plug block", self.near))
    }

    /// Lets out the epoch the last [`mark`](Self::mark) ended.
    pub fn let_go(&self) -> Result<()> {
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
    #[test]
    fn a_tap_is_named_as_virtax_names_it() {
        // As seen on a worker of release 0.1.18.
        assert_eq!(super::tap_name("mch_b1509c10ac9222f74bff", "eth0"), "virtax-xd3e29b5");
    }
}
