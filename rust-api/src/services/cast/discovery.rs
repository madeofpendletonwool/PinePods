//! Finding Cast and UPnP devices: one multicast question each (mDNS and SSDP), answered straight
//! back to the socket that asked. No standing listener, and no port shared with another mDNS
//! service on the host.

use std::collections::{HashMap, HashSet};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::time::Duration;

use tokio::net::UdpSocket;
use tokio::time::Instant;

use super::db::{Found, Kind};
use super::driver::clean_text;
use super::upnp;

const CAST_SERVICE: &str = "_googlecast._tcp.local";
const RENDERER: &str = "urn:schemas-upnp-org:device:MediaRenderer:1";
/// More answers than any home has devices.
const MAX_ANSWERS: usize = 200;

/// Ask for Cast devices at `to` (the mDNS group, or one device).
pub async fn find_cast(to: SocketAddr, wait: Duration) -> std::io::Result<Vec<Found>> {
    let mut found: HashMap<String, Found> = HashMap::new();
    for (packet, from) in ask(to, &cast_question(), wait).await? {
        for device in read_answer(&packet, from) {
            found.insert(device.key.clone(), device);
        }
    }
    Ok(found.into_values().collect())
}

/// Ask for renderers at `to`; returns the addresses of their descriptions.
pub async fn find_renderers(to: SocketAddr, wait: Duration) -> std::io::Result<Vec<String>> {
    let question = format!("M-SEARCH * HTTP/1.1\r\nHOST: {to}\r\nMAN: \"ssdp:discover\"\r\nMX: 2\r\nST: {RENDERER}\r\n\r\n");
    let mut found = HashSet::new();
    for (packet, from) in ask(to, question.as_bytes(), wait).await? {
        if let Some(location) = location_of(&String::from_utf8_lossy(&packet)).filter(|l| upnp::advertised_by(l, from.ip())) {
            found.insert(location);
        }
    }
    Ok(found.into_iter().collect())
}

/// Send a question twice (UDP gets lost) and collect the answers.
async fn ask(to: SocketAddr, question: &[u8], wait: Duration) -> std::io::Result<Vec<(Vec<u8>, SocketAddr)>> {
    let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).await?;
    let _ = socket.set_multicast_ttl_v4(4);
    socket.send_to(question, to).await?;
    let started = Instant::now();
    let mut again = false;
    let mut answers = Vec::new();
    let mut buf = vec![0u8; 9000];
    while answers.len() < MAX_ANSWERS {
        let until = started + if again { wait } else { wait / 4 };
        match tokio::time::timeout_at(until, socket.recv_from(&mut buf)).await {
            Ok(Ok((n, from))) => answers.push((buf[..n].to_vec(), from)),
            // An unreachable port on one device doesn't end the search.
            Ok(Err(_)) => tokio::time::sleep(Duration::from_millis(20)).await,
            Err(_) if again => break,
            Err(_) => {
                again = true;
                let _ = socket.send_to(question, to).await;
            }
        }
    }
    Ok(answers)
}

fn location_of(answer: &str) -> Option<String> {
    let mut lines = answer.lines();
    if !lines.next()?.starts_with("HTTP/1.1 200") {
        return None;
    }
    lines
        .filter_map(|l| l.split_once(':'))
        .find(|(name, _)| name.trim().eq_ignore_ascii_case("location"))
        .map(|(_, v)| v.trim().to_string())
        .filter(|v| v.len() <= 500)
}

// ---------------------------------------------------------------------------------------------
// DNS
// ---------------------------------------------------------------------------------------------

const A: u16 = 1;
const PTR: u16 = 12;
const TXT: u16 = 16;
const SRV: u16 = 33;

fn cast_question() -> Vec<u8> {
    let mut q = vec![0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0];
    for label in CAST_SERVICE.split('.') {
        q.push(label.len() as u8);
        q.extend_from_slice(label.as_bytes());
    }
    q.push(0);
    q.extend_from_slice(&PTR.to_be_bytes());
    q.extend_from_slice(&0x8001u16.to_be_bytes()); // IN, answer to the sender
    q
}

fn u16_at(p: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_be_bytes([*p.get(at)?, *p.get(at + 1)?]))
}

/// The name at `at`, lowercased, and where the next field starts.
fn name_at(p: &[u8], mut at: usize) -> Option<(String, usize)> {
    let mut name = String::new();
    let mut end = None;
    // A name has at most 127 labels; a pointer loop runs into this too.
    for _ in 0..128 {
        let len = *p.get(at)? as usize;
        match len {
            0 => return Some((name.to_lowercase(), end.unwrap_or(at + 1))),
            1..=63 => {
                if !name.is_empty() {
                    name.push('.');
                }
                name.push_str(&String::from_utf8_lossy(p.get(at + 1..at + 1 + len)?));
                at += 1 + len;
            }
            _ if len & 0xc0 == 0xc0 => {
                end.get_or_insert(at + 2);
                at = (u16_at(p, at)? & 0x3fff) as usize;
            }
            _ => return None,
        }
        if name.len() > 1024 {
            return None;
        }
    }
    None
}

/// The Cast devices an mDNS answer describes.
fn read_answer(p: &[u8], from: SocketAddr) -> Vec<Found> {
    let mut services: HashMap<String, (String, u16)> = HashMap::new();
    let mut texts: HashMap<String, HashMap<String, String>> = HashMap::new();
    let mut hosts: HashMap<String, Ipv4Addr> = HashMap::new();
    let mut read = || -> Option<()> {
        if u16_at(p, 2)? & 0x8000 == 0 {
            return None; // a question
        }
        let mut at = 12;
        for _ in 0..u16_at(p, 4)? {
            at = name_at(p, at)?.1 + 4;
        }
        let records = u16_at(p, 6)? as usize + u16_at(p, 8)? as usize + u16_at(p, 10)? as usize;
        for _ in 0..records.min(500) {
            let (name, next) = name_at(p, at)?;
            let kind = u16_at(p, next)?;
            let len = u16_at(p, next + 8)? as usize;
            let start = next + 10;
            let data = p.get(start..start + len)?;
            at = start + len;
            match kind {
                SRV => {
                    let port = u16_at(data, 4)?;
                    services.insert(name, (name_at(p, start + 6)?.0, port));
                }
                TXT => {
                    let mut rest = data;
                    let entry = texts.entry(name).or_default();
                    while let Some((&n, tail)) = rest.split_first() {
                        let Some(text) = tail.get(..n as usize) else { break };
                        rest = &tail[n as usize..];
                        if let Some((k, v)) = String::from_utf8_lossy(text).split_once('=') {
                            entry.insert(k.to_lowercase(), clean_text(v, 100));
                        }
                    }
                }
                A if len == 4 => {
                    hosts.insert(name, Ipv4Addr::new(data[0], data[1], data[2], data[3]));
                }
                _ => {}
            }
        }
        Some(())
    };
    // Whatever was read before a damaged record still counts.
    let _ = read();
    services
        .into_iter()
        .filter(|(name, _)| name.ends_with(&format!(".{CAST_SERVICE}")))
        .filter_map(|(name, (host, port))| {
            let text = texts.remove(&name).unwrap_or_default();
            let ip = hosts.get(&host).map(|ip| IpAddr::V4(*ip)).unwrap_or(from.ip());
            let id = text.get("id").filter(|i| !i.is_empty())?;
            let model = text.get("md").cloned().unwrap_or_default();
            let name = text.get("fn").filter(|n| !n.is_empty()).cloned().unwrap_or_else(|| model.clone());
            // Bit 0: it has a screen.
            let video = text.get("ca").and_then(|c| c.parse::<u32>().ok()).is_some_and(|c| c & 1 == 1);
            Some(Found { kind: Kind::Cast, key: format!("cast:{id}"), name, model: (!model.is_empty()).then_some(model), address: SocketAddr::new(ip, port).to_string(), video })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const FROM: &str = "192.168.1.5:5353";

    #[test]
    fn answers_with_pointer_loops_end() {
        let mut p = vec![0, 0, 0x84, 0, 0, 0, 0, 1, 0, 0, 0, 0];
        p.extend_from_slice(&[0xc0, 12, 0, 16, 0, 1, 0, 0, 0, 0, 0, 0]);
        assert_eq!(name_at(&p, 12), None);
        assert!(read_answer(&p, FROM.parse().unwrap()).is_empty());
    }

    #[test]
    fn damaged_answers_find_nothing() {
        for len in 0..40 {
            assert!(read_answer(&vec![0xff; len], FROM.parse().unwrap()).is_empty());
        }
        assert!(read_answer(&cast_question(), FROM.parse().unwrap()).is_empty());
    }

    #[test]
    fn locations_are_read_whatever_their_case() {
        assert_eq!(location_of("HTTP/1.1 200 OK\r\nST: x\r\nLocation: http://1.2.3.4/d.xml\r\n\r\n").as_deref(), Some("http://1.2.3.4/d.xml"));
        assert_eq!(location_of("NOTIFY * HTTP/1.1\r\nLOCATION: http://1.2.3.4/\r\n\r\n"), None);
    }
}
