//! UDP datagrams read from a `pcap` or `pcapng` capture file, as Wireshark,
//! `tcpdump` or `pktmon` (after conversion) write them.

use anyhow::{bail, ensure, Context, Result};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};

/// One UDP datagram from a capture.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Datagram {
    /// When it was captured, in microseconds since the Unix epoch.
    pub micros: u64,
    /// Who sent it.
    pub source: SocketAddr,
    /// Who it was sent to.
    pub destination: SocketAddr,
    /// The UDP payload.
    pub payload: Vec<u8>,
}

/// Every UDP datagram in a capture file's bytes, in capture order. Frames
/// that are not UDP over IPv4 or IPv6, and IP fragments, are skipped.
///
/// # Errors
/// Returns an error when the bytes are neither a `pcap` nor a `pcapng` file,
/// or a block or record runs past the end of the file.
pub fn datagrams(file: &[u8]) -> Result<Vec<Datagram>> {
    let magic = read_u32(file, 0, false).context("capture file is empty")?;
    if magic == 0x0a0d_0d0a {
        pcapng(file)
    } else {
        pcap(file)
    }
}

/// The classic `pcap` format: one global header, then records.
fn pcap(file: &[u8]) -> Result<Vec<Datagram>> {
    let (big, nanos) = match read_u32(file, 0, false)? {
        0xa1b2_c3d4 => (false, false),
        0xd4c3_b2a1 => (true, false),
        0xa1b2_3c4d => (false, true),
        0x4d3c_b2a1 => (true, true),
        magic => bail!("not a capture file (magic {magic:#010x})"),
    };
    let link = read_u32(file, 20, big)?;
    let mut out = Vec::new();
    let mut at = 24;
    while at < file.len() {
        let seconds = u64::from(read_u32(file, at, big)?);
        let fraction = u64::from(read_u32(file, at + 4, big)?);
        let length = usize::try_from(read_u32(file, at + 8, big)?)?;
        let frame = slice(file, at + 16, length)?;
        let micros = seconds * 1_000_000 + if nanos { fraction / 1000 } else { fraction };
        if let Some(datagram) = frame_datagram(link, frame, micros) {
            out.push(datagram);
        }
        at += 16 + length;
    }
    Ok(out)
}

/// The `pcapng` format: blocks, with each interface's link type and clock
/// resolution in its description block.
fn pcapng(file: &[u8]) -> Result<Vec<Datagram>> {
    let mut out = Vec::new();
    let mut interfaces: Vec<(u32, u64)> = Vec::new();
    let mut big = false;
    let mut at = 0;
    while at + 12 <= file.len() {
        let kind = read_u32(file, at, big)?;
        if kind == 0x0a0d_0d0a {
            big = match read_u32(file, at + 8, false)? {
                0x1a2b_3c4d => false,
                0x4d3c_2b1a => true,
                magic => bail!("bad pcapng byte-order magic {magic:#010x}"),
            };
            interfaces.clear();
        }
        let length = usize::try_from(read_u32(file, at + 4, big)?)?;
        ensure!(
            length >= 12 && length % 4 == 0,
            "bad pcapng block length {length}"
        );
        let block = slice(file, at, length)?;
        match kind {
            // Interface description: link type, then options.
            1 => {
                let link = u32::from(read_u16(block, 8, big)?);
                interfaces.push((link, interface_resolution(block, big)));
            }
            // Enhanced packet.
            6 => {
                let interface = usize::try_from(read_u32(block, 8, big)?)?;
                let &(link, per_second) = interfaces
                    .get(interface)
                    .context("packet names an undescribed interface")?;
                let stamp = u64::from(read_u32(block, 12, big)?) << 32
                    | u64::from(read_u32(block, 16, big)?);
                let captured = usize::try_from(read_u32(block, 20, big)?)?;
                let frame = slice(block, 28, captured)?;
                let micros = u64::try_from(u128::from(stamp) * 1_000_000 / u128::from(per_second))?;
                if let Some(datagram) = frame_datagram(link, frame, micros) {
                    out.push(datagram);
                }
            }
            // Simple packet: interface 0, no time stamp.
            3 => {
                let &(link, _) = interfaces.first().context("packet before any interface")?;
                let original = usize::try_from(read_u32(block, 8, big)?)?;
                let frame = slice(block, 12, original.min(length - 16))?;
                if let Some(datagram) = frame_datagram(link, frame, 0) {
                    out.push(datagram);
                }
            }
            _ => (),
        }
        at += length;
    }
    Ok(out)
}

/// Ticks per second of an interface's time stamps: its `if_tsresol`
/// option, or microseconds.
fn interface_resolution(block: &[u8], big: bool) -> u64 {
    let mut at = 16;
    while let (Ok(code), Ok(length)) = (read_u16(block, at, big), read_u16(block, at + 2, big)) {
        if code == 0 {
            break;
        }
        if code == 9 && length == 1 {
            if let Some(&value) = block.get(at + 4) {
                let exponent = u32::from(value & 0x7f);
                let base: u64 = if value & 0x80 == 0 { 10 } else { 2 };
                return base.checked_pow(exponent).unwrap_or(1_000_000).max(1);
            }
        }
        at += 4 + usize::from(length).next_multiple_of(4);
    }
    1_000_000
}

/// The UDP datagram one captured frame carries, if it carries one.
fn frame_datagram(link: u32, frame: &[u8], micros: u64) -> Option<Datagram> {
    let ip = match link {
        // Ethernet, with any 802.1Q tags.
        1 => {
            let mut at = 12;
            let mut ether_type = read_u16(frame, at, true).ok()?;
            while ether_type == 0x8100 || ether_type == 0x88a8 {
                at += 4;
                ether_type = read_u16(frame, at, true).ok()?;
            }
            matches!(ether_type, 0x0800 | 0x86dd).then_some(())?;
            frame.get(at + 2..)?
        }
        // BSD loopback: a 4-byte address family in host order.
        0 | 108 => frame.get(4..)?,
        // Raw IP.
        12 | 101 | 228 | 229 => frame,
        // Linux cooked capture, versions 1 and 2.
        113 => frame.get(16..)?,
        276 => frame.get(20..)?,
        _ => return None,
    };
    let (source, destination, protocol, transport) = match ip.first()? >> 4 {
        4 => {
            let header = usize::from(ip.first()? & 0x0f) * 4;
            let flags_offset = read_u16(ip, 6, true).ok()?;
            // A fragment: only whole datagrams are read.
            if flags_offset & 0x3fff != 0 {
                return None;
            }
            let total = usize::from(read_u16(ip, 2, true).ok()?);
            let source = Ipv4Addr::from(<[u8; 4]>::try_from(ip.get(12..16)?).ok()?);
            let destination = Ipv4Addr::from(<[u8; 4]>::try_from(ip.get(16..20)?).ok()?);
            (
                IpAddr::V4(source),
                IpAddr::V4(destination),
                *ip.get(9)?,
                ip.get(header..total.min(ip.len()))?,
            )
        }
        6 => {
            let length = usize::from(read_u16(ip, 4, true).ok()?);
            let source = Ipv6Addr::from(<[u8; 16]>::try_from(ip.get(8..24)?).ok()?);
            let destination = Ipv6Addr::from(<[u8; 16]>::try_from(ip.get(24..40)?).ok()?);
            (
                IpAddr::V6(source),
                IpAddr::V6(destination),
                *ip.get(6)?,
                ip.get(40..(40 + length).min(ip.len()))?,
            )
        }
        _ => return None,
    };
    if protocol != 17 {
        return None;
    }
    let source_port = read_u16(transport, 0, true).ok()?;
    let destination_port = read_u16(transport, 2, true).ok()?;
    let length = usize::from(read_u16(transport, 4, true).ok()?);
    let payload = transport.get(8..length.min(transport.len()))?;
    Some(Datagram {
        micros,
        source: SocketAddr::new(source, source_port),
        destination: SocketAddr::new(destination, destination_port),
        payload: payload.to_vec(),
    })
}

fn slice(bytes: &[u8], at: usize, length: usize) -> Result<&[u8]> {
    at.checked_add(length)
        .and_then(|end| bytes.get(at..end))
        .context("capture record runs past the end of the file")
}

fn read_u16(bytes: &[u8], at: usize, big: bool) -> Result<u16> {
    let raw: [u8; 2] = slice(bytes, at, 2)?.try_into()?;
    Ok(if big {
        u16::from_be_bytes(raw)
    } else {
        u16::from_le_bytes(raw)
    })
}

fn read_u32(bytes: &[u8], at: usize, big: bool) -> Result<u32> {
    let raw: [u8; 4] = slice(bytes, at, 4)?.try_into()?;
    Ok(if big {
        u32::from_be_bytes(raw)
    } else {
        u32::from_le_bytes(raw)
    })
}
