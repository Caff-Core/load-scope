//! Port Finder (AC-003): which processes own TCP listeners and UDP sockets on a port.
//!
//! Sockets come from Linux socket diagnostics (netlink sock_diag), which sees every socket in
//! the current network namespace. Owners come from `/proc/<pid>/fd`, which is only readable
//! for processes we may inspect, so ownership can be incomplete while the socket list is not.
// Owner lookup and parsing are used only by the Linux scan.
#![cfg_attr(not(target_os = "linux"), allow(unused_imports))]

use crate::linux::parse;
use monitor_core::{ProcessId, Reading};
#[cfg(target_os = "linux")]
use netlink_packet_core::{
    NLM_F_DUMP, NLM_F_REQUEST, NetlinkHeader, NetlinkMessage, NetlinkPayload,
};
#[cfg(target_os = "linux")]
use netlink_packet_sock_diag::{
    SockDiagMessage,
    constants::{AF_INET, AF_INET6, IPPROTO_TCP, IPPROTO_UDP},
    inet::{ExtensionFlags, InetRequest, SocketId, StateFlags},
};
#[cfg(target_os = "linux")]
use netlink_sys::{Socket as NlSocket, SocketAddr as NlAddr, protocols::NETLINK_SOCK_DIAG};
use std::{collections::HashMap, fs, io, net::SocketAddr, sync::Arc};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Protocol {
    Tcp,
    Udp,
}

impl Protocol {
    pub fn label(self) -> &'static str {
        match self {
            Protocol::Tcp => "TCP",
            Protocol::Udp => "UDP",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Owner {
    pub id: ProcessId,
    pub name: Arc<str>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Socket {
    pub protocol: Protocol,
    pub local: SocketAddr,
    /// Owning user ID as reported by the kernel, visible even when the process is not.
    pub uid: u32,
    /// User name for `uid`, or the number when it has no passwd entry.
    pub user: Arc<str>,
    pub inode: u64,
    /// Visible processes holding this socket. Empty when every holder is hidden from us.
    pub owners: Vec<Owner>,
}

impl Socket {
    /// Bound to all addresses (0.0.0.0 or ::).
    pub fn wildcard(&self) -> bool {
        self.local.ip().is_unspecified()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PortStatus {
    NoListener,
    /// Every matching socket has at least one visible owner.
    Owned,
    /// At least one matching socket exists whose owner we cannot see.
    OwnerHidden,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PortScan {
    pub protocol: Protocol,
    pub sockets: Vec<Socket>,
    /// Processes whose open files we could not inspect; owners among them are not shown.
    pub hidden_processes: usize,
    /// The network namespace observed, e.g. `net:[4026531840]`.
    pub namespace: Reading<Arc<str>>,
}

impl PortScan {
    pub fn on_port(&self, port: u16) -> impl Iterator<Item = &Socket> {
        self.sockets.iter().filter(move |s| s.local.port() == port)
    }

    pub fn status(&self, port: u16) -> PortStatus {
        let mut found = self.on_port(port).peekable();
        if found.peek().is_none() {
            PortStatus::NoListener
        } else if found.any(|s| s.owners.is_empty()) {
            PortStatus::OwnerHidden
        } else {
            PortStatus::Owned
        }
    }
}

/// Accepts `8000` or `port:8000`; ports are 1–65535.
pub fn parse_port_query(text: &str) -> Result<u16, String> {
    let t = text.trim();
    let digits = t.strip_prefix("port:").unwrap_or(t).trim();
    match digits.parse::<u32>() {
        Ok(p @ 1..=65535) => Ok(p as u16),
        Ok(_) => Err(format!("{digits} is outside 1–65535")),
        Err(_) => Err(format!("{t:?} is not a port number")),
    }
}

/// Kernel sockets for one address family: (local address, uid, inode).
#[cfg(target_os = "linux")]
fn dump(family: u8, protocol: Protocol) -> io::Result<Vec<(SocketAddr, u32, u64)>> {
    let mut socket = NlSocket::new(NETLINK_SOCK_DIAG)?;
    socket.bind_auto()?;
    socket.connect(&NlAddr::new(0, 0))?;
    let mut header = NetlinkHeader::default();
    header.flags = NLM_F_REQUEST | NLM_F_DUMP;
    let (proto, states) = match protocol {
        Protocol::Tcp => (IPPROTO_TCP, StateFlags::LISTEN),
        Protocol::Udp => (IPPROTO_UDP, StateFlags::all()),
    };
    let mut packet = NetlinkMessage::new(
        header,
        SockDiagMessage::InetRequest(InetRequest {
            family,
            protocol: proto,
            extensions: ExtensionFlags::empty(),
            states,
            socket_id: if family == AF_INET {
                SocketId::new_v4()
            } else {
                SocketId::new_v6()
            },
        })
        .into(),
    );
    packet.finalize();
    let mut buf = vec![0; packet.buffer_len()];
    packet.serialize(&mut buf);
    socket.send(&buf, 0)?;

    let mut out = Vec::new();
    let mut rx = vec![0u8; 1 << 16];
    loop {
        let size = socket.recv(&mut &mut rx[..], 0)?;
        let mut offset = 0;
        while offset < size {
            let msg = NetlinkMessage::<SockDiagMessage>::deserialize(&rx[offset..size])
                .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e.to_string()))?;
            let len = msg.header.length as usize;
            match msg.payload {
                NetlinkPayload::InnerMessage(SockDiagMessage::InetResponse(r)) => {
                    let h = &r.header;
                    out.push((
                        SocketAddr::new(h.socket_id.source_address, h.socket_id.source_port),
                        h.uid,
                        h.inode as u64,
                    ));
                }
                NetlinkPayload::Done(_) => return Ok(out),
                NetlinkPayload::Error(e) => {
                    return Err(io::Error::other(format!("sock_diag error: {e:?}")));
                }
                _ => {}
            }
            if len == 0 {
                break;
            }
            offset += len;
        }
    }
}

/// `socket:[12345]` → 12345.
#[cfg(target_os = "linux")]
fn socket_inode(link: &std::path::Path) -> Option<u64> {
    link.to_str()?
        .strip_prefix("socket:[")?
        .strip_suffix(']')?
        .parse()
        .ok()
}

/// Port discovery has no adapter on this platform yet (Windows TCP/UDP tables, macOS later).
#[cfg(not(target_os = "linux"))]
pub fn scan(_: Protocol) -> io::Result<PortScan> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "port discovery is not available on this platform yet",
    ))
}

/// Scans sockets of `protocol` (TCP: listeners; UDP: all bound sockets) and their owners.
#[cfg(target_os = "linux")]
pub fn scan(protocol: Protocol) -> io::Result<PortScan> {
    let users = fs::read_to_string("/etc/passwd")
        .map(|t| parse::passwd(&t))
        .unwrap_or_default();
    let mut sockets: Vec<Socket> = [AF_INET, AF_INET6]
        .into_iter()
        .map(|f| dump(f, protocol))
        .collect::<io::Result<Vec<_>>>()?
        .into_iter()
        .flatten()
        .map(|(local, uid, inode)| Socket {
            protocol,
            local,
            uid,
            user: users
                .get(&uid)
                .map_or_else(|| uid.to_string().into(), |n| n.as_str().into()),
            inode,
            owners: Vec::new(),
        })
        .collect();
    let by_inode: HashMap<u64, usize> = sockets
        .iter()
        .enumerate()
        .map(|(i, s)| (s.inode, i))
        .collect();

    let mut hidden = 0;
    for entry in fs::read_dir("/proc")?.flatten() {
        let Some(pid) = entry
            .file_name()
            .to_str()
            .and_then(|s| s.parse::<u32>().ok())
        else {
            continue;
        };
        let fds = match fs::read_dir(entry.path().join("fd")) {
            Ok(fds) => fds,
            Err(e) if e.kind() == io::ErrorKind::PermissionDenied => {
                hidden += 1;
                continue;
            }
            Err(_) => continue, // exited
        };
        let mut owner: Option<Owner> = None;
        for fd in fds.flatten() {
            let Some(i) = fs::read_link(fd.path())
                .ok()
                .and_then(|l| socket_inode(&l))
                .and_then(|inode| by_inode.get(&inode).copied())
            else {
                continue;
            };
            if owner.is_none() {
                let Some(stat) = fs::read_to_string(entry.path().join("stat"))
                    .ok()
                    .and_then(|t| parse::pid_stat(&t))
                else {
                    break;
                };
                owner = Some(Owner {
                    id: ProcessId {
                        pid,
                        start_ticks: stat.start_ticks,
                    },
                    name: stat.comm.into(),
                });
            }
            let o = owner.clone().expect("set above");
            if !sockets[i].owners.contains(&o) {
                sockets[i].owners.push(o);
            }
        }
    }
    sockets.sort_by_key(|s| (s.local.port(), s.local.is_ipv6(), s.local.ip()));
    let namespace = match fs::read_link("/proc/self/ns/net") {
        Ok(l) => Reading::Value(l.to_string_lossy().into()),
        Err(e) if e.kind() == io::ErrorKind::PermissionDenied => Reading::Denied,
        Err(_) => Reading::Unavailable,
    };
    Ok(PortScan {
        protocol,
        sockets,
        hidden_processes: hidden,
        namespace,
    })
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use std::net::{TcpListener, UdpSocket};

    fn me() -> u32 {
        std::process::id()
    }

    fn owned_by_me(scan: &PortScan, port: u16) -> bool {
        scan.on_port(port)
            .any(|s| s.owners.iter().any(|o| o.id.pid == me()))
    }

    #[test]
    fn query_parsing_and_validation() {
        assert_eq!(parse_port_query("8000"), Ok(8000));
        assert_eq!(parse_port_query(" port:443 "), Ok(443));
        assert!(parse_port_query("0").unwrap_err().contains("outside"));
        assert!(parse_port_query("65536").unwrap_err().contains("outside"));
        assert!(parse_port_query("port:http").is_err());
    }

    #[test]
    fn finds_tcp_listeners_on_ipv4_ipv6_and_wildcard() {
        let v4 = TcpListener::bind("127.0.0.1:0").unwrap();
        let v6 = TcpListener::bind("[::1]:0").ok(); // IPv6 may be disabled
        let any = TcpListener::bind("0.0.0.0:0").unwrap();
        let scan = scan(Protocol::Tcp).expect("sock_diag available");
        let p4 = v4.local_addr().unwrap().port();
        assert!(owned_by_me(&scan, p4));
        assert_eq!(scan.status(p4), PortStatus::Owned);
        if let Some(v6) = v6 {
            let p6 = v6.local_addr().unwrap().port();
            assert!(
                scan.on_port(p6)
                    .any(|s| s.local.is_ipv6() && !s.owners.is_empty())
            );
        }
        let pa = any.local_addr().unwrap().port();
        assert!(scan.on_port(pa).all(Socket::wildcard));
        assert!(matches!(scan.namespace, Reading::Value(ref n) if n.starts_with("net:[")));
    }

    #[test]
    fn finds_udp_sockets_separately() {
        let udp = UdpSocket::bind("127.0.0.1:0").unwrap();
        let port = udp.local_addr().unwrap().port();
        assert!(owned_by_me(&scan(Protocol::Udp).unwrap(), port));
        assert_eq!(
            scan(Protocol::Tcp).unwrap().status(port),
            PortStatus::NoListener
        );
    }

    #[test]
    fn closed_listener_reports_no_listener() {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        drop(l);
        assert_eq!(
            scan(Protocol::Tcp).unwrap().status(port),
            PortStatus::NoListener
        );
    }

    /// Two processes sharing a port through SO_REUSEPORT appear as two owned sockets.
    #[test]
    fn multiple_owners_on_one_port() {
        let script = "import socket,sys,time\ns=socket.socket()\ns.setsockopt(socket.SOL_SOCKET,socket.SO_REUSEPORT,1)\ns.bind(('127.0.0.1',int(sys.argv[1])))\ns.listen()\nprint(s.getsockname()[1],flush=True)\ntime.sleep(30)";
        let spawn = |port: u16| {
            std::process::Command::new("python3")
                .args(["-c", script, &port.to_string()])
                .stdout(std::process::Stdio::piped())
                .spawn()
        };
        let Ok(mut first) = spawn(0) else {
            eprintln!("skipped: python3 not available");
            return;
        };
        let mut line = String::new();
        use std::io::BufRead;
        std::io::BufReader::new(first.stdout.take().unwrap())
            .read_line(&mut line)
            .unwrap();
        let port: u16 = line.trim().parse().unwrap();
        let mut second = spawn(port).unwrap();
        let mut line2 = String::new();
        std::io::BufReader::new(second.stdout.take().unwrap())
            .read_line(&mut line2)
            .unwrap();

        let scan = scan(Protocol::Tcp).unwrap();
        let pids: Vec<u32> = scan
            .on_port(port)
            .flat_map(|s| s.owners.iter().map(|o| o.id.pid))
            .collect();
        let _ = (first.kill(), second.kill(), first.wait(), second.wait());
        assert!(
            pids.contains(&first.id()) && pids.contains(&second.id()),
            "owners {pids:?}"
        );
    }
}
