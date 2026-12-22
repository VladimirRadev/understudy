use std::time::Duration;

use anyhow::{Context, Result, bail};

mod agent;
mod bpf;
mod flows;
mod hold;
#[cfg(test)]
mod model;

const USAGE: &str = "usage: understudy agent --worker NAME [--patience MS] [--rest MS]
       understudy forget TAP
VIRTAX_API and VIRTAX_API_KEY name one control node and prove who asks, as for vx.
A machine is protected while it has the label understudy=on: vx machine update MACHINE --label understudy=on";

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<()> {
    let words: Vec<String> = std::env::args().skip(1).collect();
    let words: Vec<&str> = words.iter().map(String::as_str).collect();
    let (flags, worker) = match words.as_slice() {
        ["agent", "--worker", worker, flags @ ..] => (flags, *worker),
        ["forget", tap] => return hold::forget(tap),
        _ => bail!(USAGE),
    };
    let mut settings = agent::Settings {
        worker: worker.into(),
        patience: Duration::from_millis(1000),
        rest: Duration::from_millis(5000),
        no_hold: lab("UNDERSTUDY_NO_HOLD"),
        late: lab("UNDERSTUDY_LATE").unwrap_or_default(),
        gather: std::env::var("UNDERSTUDY_GATHER")
            .ok()
            .and_then(|spans| {
                spans.split(',').map(|span| span.parse().ok()).collect::<Option<Vec<_>>>()?.try_into().ok()
            })
            .unwrap_or(agent::GATHER),
    };
    for flag in flags.chunks(2) {
        let [name, value] = flag else { bail!(USAGE) };
        let value = Duration::from_millis(value.parse().with_context(|| format!("{name} {value}"))?);
        match *name {
            "--patience" => settings.patience = value,
            "--rest" => settings.rest = value,
            _ => bail!(USAGE),
        }
    }
    agent::run(virtax::Client::from_env().await?, settings).await
}

/// A setting of the lab's tests, in milliseconds.
fn lab(name: &str) -> Option<Duration> {
    std::env::var(name).ok()?.parse().ok().map(Duration::from_millis)
}
