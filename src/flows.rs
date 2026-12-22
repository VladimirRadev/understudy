//! The way back of connections that came in through a public port.
//!
//! A worker sends a machine's answers back through the ingress node a caller came in by, and it knows that node from the
//! caller's own packets. A machine moved by virtax takes that knowledge along. A machine that carries on after its server
//! died is on a worker that has seen none of its callers, and if it speaks before they do, its answer leaves the wrong way,
//! under the worker's own address, and ends the connection. So the worker is told, before the hold opens, of every
//! connection the machine had. Connections made later come in the usual way.

use std::net::Ipv4Addr;

use anyhow::{Context, Result};
use tokio_stream::StreamExt;
use virtax::{MachineHandle, Read};

use crate::bpf::Map;

const FLOWS: &str = "/sys/fs/bpf/virtax-net/VIRTAX_FLOWS";
const TCP: u8 = 6;

/// Tells this worker that the callers of `ports` at `address` of `machine` came in by `ingress`. Says how many there are.
pub async fn carry(machine: &MachineHandle, address: Ipv4Addr, ports: &[u16], ingress: Ipv4Addr) -> Result<usize> {
    // `FlowKey` and `Through` of virtax's worker/network/maps, which are 16 and 4 bytes.
    let map = Map::<16, 4>::open(FLOWS).with_context(|| FLOWS)?;
    let mut carried = 0;
    for file in ["/proc/net/tcp", "/proc/net/tcp6"] {
        let mut text = Vec::new();
        let mut read = machine.fs().read(file, None, None).await?;
        while let Some(part) = read.next().await {
            if let Read::Chunk(bytes) = part? {
                text.extend_from_slice(&bytes);
            }
        }
        for (local, caller) in String::from_utf8_lossy(&text).lines().filter_map(connection) {
            if local.0 == address && ports.contains(&local.1) {
                let mut key = [0; 16];
                key[..4].copy_from_slice(&address.octets());
                key[4..8].copy_from_slice(&caller.0.octets());
                key[8..10].copy_from_slice(&local.1.to_be_bytes());
                key[10..12].copy_from_slice(&caller.1.to_be_bytes());
                key[12] = TCP;
                map.set(&key, &ingress.octets())?;
                carried += 1;
            }
        }
    }
    Ok(carried)
}

type End = (Ipv4Addr, u16);

/// The two ends of a connection over IPv4, from a line of /proc/net/tcp or tcp6; nothing for a socket that listens.
fn connection(line: &str) -> Option<(End, End)> {
    let mut words = line.split_whitespace().skip(1);
    let (local, caller, state) = (words.next()?, words.next()?, words.next()?);
    if state == "0A" { None } else { Some((end(local)?, end(caller)?)) }
}

fn end(text: &str) -> Option<End> {
    let (address, port) = text.split_once(':')?;
    let address = match address.len() {
        8 => address,
        32 => address.strip_prefix("0000000000000000FFFF0000")?,
        _ => return None,
    };
    // The kernel prints the address as a number of the machine's own byte order, which is little-endian on both
    // architectures virtax has.
    let address = u32::from_str_radix(address, 16).ok()?.to_le_bytes();
    Some((address.into(), u16::from_str_radix(port, 16).ok()?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn connections_are_read_as_the_kernel_prints_them() {
        let ends = Some(((Ipv4Addr::new(10, 64, 0, 2), 6379), (Ipv4Addr::new(172, 30, 0, 1), 54294)));
        assert_eq!(
            connection("   1: 0200400A:18EB 01001EAC:D416 01 00000000:00000000 00:00000000 0 999 0 9041 1"),
            ends
        );
        let mapped =
            "   0: 0000000000000000FFFF00000200400A:18EB 0000000000000000FFFF000001001EAC:D416 01 0:0 00:0 0 999";
        assert_eq!(connection(mapped), ends);
        assert_eq!(
            connection("   0: 00000000:18EB 00000000:0000 0A 00000000:00000000 00:00000000 0 999 0 9040 1"),
            None
        );
        assert_eq!(
            connection("  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid"),
            None
        );
    }
}
