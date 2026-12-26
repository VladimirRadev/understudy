//! Taps and their holds as files, because the agent asks the file system whether a tap is there. A tap that was made again under the
//! same name is another one and has no hold, as in `hold.rs`.

use std::fs;
use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};

use anyhow::{Result, bail};

pub use crate::hold::Passed;

static MADE: AtomicUsize = AtomicUsize::new(0);

pub fn tap_name(machine: &str, net: &str) -> String {
    std::env::temp_dir().join(format!("understudy-test-{}-{machine}-{net}", std::process::id())).display().to_string()
}

fn held(tap: &str) -> String {
    format!("{tap}.hold")
}

/// The worker makes the tap of a machine that starts.
pub fn make(tap: &str) {
    fs::write(tap, MADE.fetch_add(1, SeqCst).to_string()).unwrap();
}

pub fn is_closed(tap: &str) -> bool {
    fs::read(tap).is_ok_and(|now| fs::read(held(tap)).is_ok_and(|held| held == now))
}

pub struct Hold {
    tap: String,
    made: Vec<u8>,
}

impl Hold {
    pub fn close(tap: &str) -> Result<Self> {
        let made = fs::read(tap)?;
        fs::write(held(tap), &made)?;
        Ok(Self { tap: tap.to_owned(), made })
    }

    pub fn passed(&self) -> Result<Passed> {
        fs::read(&self.tap)?;
        Ok(Passed::default())
    }

    pub fn mark(&self) -> Result<()> {
        Ok(())
    }

    pub fn let_go(&self) -> Result<()> {
        if fs::read(&self.tap)? != self.made {
            bail!("No such device");
        }
        Ok(())
    }
}

pub fn open(tap: &str) -> Result<()> {
    forget(tap)
}

pub fn forget(tap: &str) -> Result<()> {
    let _ = fs::remove_file(held(tap));
    Ok(())
}
