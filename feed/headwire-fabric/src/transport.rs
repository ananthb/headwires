//! Layer-2 raw `0x8899` transport (`AfPacketTransport` for Linux and
//! `SimTransport` for `--sim-bus` host E2E tests).

use std::collections::BTreeMap;
use std::ffi::CString;
use std::fs;
use std::io::ErrorKind;
use std::mem::{size_of, zeroed};
use std::os::fd::{AsRawFd, RawFd};
use std::os::unix::fs::MetadataExt;
use std::os::unix::net::UnixDatagram;
use std::path::PathBuf;
use std::time::SystemTime;

use anyhow::{bail, Context, Result};
use headwire_proto::fabric::{FABRIC_ETHERTYPE, FABRIC_MCAST_MAC, MAX_LINK_FRAME_LEN};
use serde::Deserialize;

/// Minimum Ethernet payload length (60-byte frame minus 14-byte header).
const ETH_MIN_PAYLOAD_LEN: usize = 46;
const ETH_HDR_LEN: usize = 14;

/// One decoded Ethernet-layer frame received on a fabric port.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IncomingFrame {
    pub port: String,
    pub src_mac: [u8; 6],
    pub payload: Vec<u8>,
}

/// Abstract L2 transport for raw `0x8899` fabric announcements and Noise link frames.
pub trait L2Transport {
    fn send(&self, port: &str, frame: &[u8]) -> Result<()>;
    fn recv(&mut self) -> Result<Option<IncomingFrame>>;
    fn carrier_up(&self, port: &str) -> bool;
    fn watch_ports(&mut self, ports: &[String]) -> Result<()>;
    fn poll_fds(&self) -> Vec<RawFd>;
}

struct PortSocket {
    fd: RawFd,
    ifindex: i32,
    src_mac: [u8; 6],
}

impl Drop for PortSocket {
    fn drop(&mut self) {
        if self.fd >= 0 {
            unsafe {
                libc::close(self.fd);
            }
        }
    }
}

/// Linux `AF_PACKET` `SOCK_RAW` transport bound per port to ethertype `0x8899`
/// and joined to `FABRIC_MCAST_MAC` (`01:80:c2:00:00:0e`).
pub struct AfPacketTransport {
    sockets: BTreeMap<String, PortSocket>,
    rx_order: Vec<String>,
    rx_cursor: usize,
    sys_class_net: PathBuf,
}

impl AfPacketTransport {
    pub fn new(sys_class_net: PathBuf) -> Self {
        Self {
            sockets: BTreeMap::new(),
            rx_order: Vec::new(),
            rx_cursor: 0,
            sys_class_net,
        }
    }

    fn open_port_socket(port: &str) -> Result<PortSocket> {
        let name_bytes = port.as_bytes();
        if name_bytes.is_empty() || name_bytes.len() >= libc::IFNAMSIZ {
            bail!("invalid interface name {port:?}");
        }

        let proto = u16::to_be(FABRIC_ETHERTYPE);
        let fd = unsafe {
            libc::socket(
                libc::AF_PACKET,
                libc::SOCK_RAW | libc::SOCK_NONBLOCK | libc::SOCK_CLOEXEC,
                proto as libc::c_int,
            )
        };
        if fd < 0 {
            return Err(std::io::Error::last_os_error())
                .with_context(|| format!("socket(AF_PACKET) for {port}"));
        }

        let setup = (|| -> Result<(i32, [u8; 6])> {
            let mut ifr: libc::ifreq = unsafe { zeroed() };
            for (dst, &b) in ifr.ifr_name.iter_mut().zip(name_bytes.iter()) {
                *dst = b as libc::c_char;
            }

            #[allow(clippy::unnecessary_cast)]
            let rc_idx = unsafe { libc::ioctl(fd, libc::SIOCGIFINDEX as libc::Ioctl, &mut ifr) };
            if rc_idx < 0 {
                return Err(std::io::Error::last_os_error())
                    .with_context(|| format!("SIOCGIFINDEX {port}"));
            }
            let ifindex = unsafe { ifr.ifr_ifru.ifru_ifindex };

            #[allow(clippy::unnecessary_cast)]
            let rc_mac = unsafe { libc::ioctl(fd, libc::SIOCGIFHWADDR as libc::Ioctl, &mut ifr) };
            if rc_mac < 0 {
                return Err(std::io::Error::last_os_error())
                    .with_context(|| format!("SIOCGIFHWADDR {port}"));
            }
            let mut src_mac = [0u8; 6];
            unsafe {
                let sa = &ifr.ifr_ifru.ifru_hwaddr.sa_data;
                for (i, slot) in src_mac.iter_mut().enumerate() {
                    *slot = sa[i] as u8;
                }
            }

            let mut sll: libc::sockaddr_ll = unsafe { zeroed() };
            sll.sll_family = libc::AF_PACKET as u16;
            sll.sll_protocol = proto;
            sll.sll_ifindex = ifindex;
            let rc_bind = unsafe {
                libc::bind(
                    fd,
                    (&sll as *const libc::sockaddr_ll).cast::<libc::sockaddr>(),
                    size_of::<libc::sockaddr_ll>() as libc::socklen_t,
                )
            };
            if rc_bind < 0 {
                return Err(std::io::Error::last_os_error())
                    .with_context(|| format!("bind(AF_PACKET) {port}"));
            }

            let mut mreq: libc::packet_mreq = unsafe { zeroed() };
            mreq.mr_ifindex = ifindex;
            mreq.mr_type = libc::PACKET_MR_MULTICAST as u16;
            mreq.mr_alen = 6;
            mreq.mr_address[..6].copy_from_slice(&FABRIC_MCAST_MAC);
            let rc_mreq = unsafe {
                libc::setsockopt(
                    fd,
                    libc::SOL_PACKET,
                    libc::PACKET_ADD_MEMBERSHIP,
                    (&mreq as *const libc::packet_mreq).cast::<libc::c_void>(),
                    size_of::<libc::packet_mreq>() as libc::socklen_t,
                )
            };
            if rc_mreq < 0 {
                return Err(std::io::Error::last_os_error())
                    .with_context(|| format!("PACKET_ADD_MEMBERSHIP {port}"));
            }

            Ok((ifindex, src_mac))
        })();

        match setup {
            Ok((ifindex, src_mac)) => Ok(PortSocket {
                fd,
                ifindex,
                src_mac,
            }),
            Err(e) => {
                unsafe {
                    libc::close(fd);
                }
                Err(e)
            }
        }
    }

    #[allow(dead_code)]
    pub fn if_exists(port: &str) -> bool {
        CString::new(port)
            .ok()
            .is_some_and(|c| unsafe { libc::if_nametoindex(c.as_ptr()) } != 0)
    }
}

impl L2Transport for AfPacketTransport {
    fn send(&self, port: &str, payload: &[u8]) -> Result<()> {
        if payload.len() > MAX_LINK_FRAME_LEN {
            bail!(
                "fabric payload {} bytes exceeds MTU {}",
                payload.len(),
                MAX_LINK_FRAME_LEN
            );
        }
        let Some(sock) = self.sockets.get(port) else {
            bail!("port {port} is not bound on AfPacketTransport");
        };

        let padded_len = payload.len().max(ETH_MIN_PAYLOAD_LEN);
        let mut eth = Vec::with_capacity(ETH_HDR_LEN + padded_len);
        eth.extend_from_slice(&FABRIC_MCAST_MAC);
        eth.extend_from_slice(&sock.src_mac);
        eth.extend_from_slice(&FABRIC_ETHERTYPE.to_be_bytes());
        eth.extend_from_slice(payload);
        eth.resize(ETH_HDR_LEN + padded_len, 0);

        let mut sll: libc::sockaddr_ll = unsafe { zeroed() };
        sll.sll_family = libc::AF_PACKET as u16;
        sll.sll_protocol = u16::to_be(FABRIC_ETHERTYPE);
        sll.sll_ifindex = sock.ifindex;
        sll.sll_halen = 6;
        sll.sll_addr[..6].copy_from_slice(&FABRIC_MCAST_MAC);

        let sent = unsafe {
            libc::sendto(
                sock.fd,
                eth.as_ptr().cast::<libc::c_void>(),
                eth.len(),
                0,
                (&sll as *const libc::sockaddr_ll).cast::<libc::sockaddr>(),
                size_of::<libc::sockaddr_ll>() as libc::socklen_t,
            )
        };
        if sent < 0 {
            let err = std::io::Error::last_os_error();
            if err.kind() == ErrorKind::NetworkDown || err.kind() == ErrorKind::WouldBlock {
                return Ok(());
            }
            return Err(err).with_context(|| format!("sendto {port}"));
        }
        Ok(())
    }

    fn recv(&mut self) -> Result<Option<IncomingFrame>> {
        let count = self.rx_order.len();
        if count == 0 {
            return Ok(None);
        }
        let mut buf = [0u8; 2048];
        for offset in 0..count {
            let idx = (self.rx_cursor + offset) % count;
            let port = &self.rx_order[idx];
            let Some(sock) = self.sockets.get(port) else {
                continue;
            };
            let n = unsafe {
                libc::recvfrom(
                    sock.fd,
                    buf.as_mut_ptr().cast::<libc::c_void>(),
                    buf.len(),
                    0,
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                )
            };
            if n < 0 {
                continue;
            }
            let n = n as usize;
            if n < ETH_HDR_LEN {
                continue;
            }
            let ethertype = u16::from_be_bytes([buf[12], buf[13]]);
            if ethertype != FABRIC_ETHERTYPE {
                continue;
            }
            let mut src_mac = [0u8; 6];
            src_mac.copy_from_slice(&buf[6..12]);
            if src_mac == sock.src_mac {
                continue;
            }
            self.rx_cursor = (idx + 1) % count;
            return Ok(Some(IncomingFrame {
                port: port.clone(),
                src_mac,
                payload: buf[ETH_HDR_LEN..n].to_vec(),
            }));
        }
        Ok(None)
    }

    fn carrier_up(&self, port: &str) -> bool {
        let path = self.sys_class_net.join(port).join("carrier");
        fs::read_to_string(path)
            .map(|s| s.trim() == "1")
            .unwrap_or(false)
    }

    fn watch_ports(&mut self, ports: &[String]) -> Result<()> {
        let keep: std::collections::BTreeSet<&str> = ports.iter().map(String::as_str).collect();
        self.sockets.retain(|p, _| keep.contains(p.as_str()));
        for p in ports {
            if self.sockets.contains_key(p) {
                continue;
            }
            match Self::open_port_socket(p) {
                Ok(sock) => {
                    self.sockets.insert(p.clone(), sock);
                }
                Err(e) => {
                    eprintln!("headwire-fabric: warning: cannot open raw socket on {p}: {e:#}");
                }
            }
        }
        self.rx_order = self.sockets.keys().cloned().collect();
        if self.rx_cursor >= self.rx_order.len() {
            self.rx_cursor = 0;
        }
        Ok(())
    }

    fn poll_fds(&self) -> Vec<RawFd> {
        self.sockets.values().map(|s| s.fd).collect()
    }
}

#[derive(Debug, Default, Deserialize)]
struct LinksFile {
    #[serde(default)]
    links: Vec<LinkEntry>,
}

#[derive(Debug, Clone, Deserialize)]
struct LinkEntry {
    a: String,
    b: String,
    #[serde(default)]
    up: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct FileStamp {
    ino: u64,
    mtime: Option<SystemTime>,
    len: u64,
}

struct SimSocket {
    sock: UnixDatagram,
    path: PathBuf,
}

impl Drop for SimSocket {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

/// Host E2E simulated L2 transport backed by Unix datagram sockets in `<dir>`
/// and a dynamically reloaded `<dir>/links.json`.
pub struct SimTransport {
    dir: PathBuf,
    wire_id_hex: String,
    src_mac: [u8; 6],
    sockets: BTreeMap<String, SimSocket>,
    rx_order: Vec<String>,
    rx_cursor: usize,
    links_stamp: Option<FileStamp>,
    links: Vec<LinkEntry>,
}

impl SimTransport {
    pub fn new(dir: PathBuf, wire_id: [u8; 6]) -> Result<Self> {
        fs::create_dir_all(&dir)
            .with_context(|| format!("create sim-bus dir {}", dir.display()))?;
        let mut src_mac = [0u8; 6];
        src_mac[0] = 0x02;
        src_mac[1..6].copy_from_slice(&wire_id[1..6]);
        let mut this = Self {
            dir,
            wire_id_hex: hex::encode(wire_id),
            src_mac,
            sockets: BTreeMap::new(),
            rx_order: Vec::new(),
            rx_cursor: 0,
            links_stamp: None,
            links: Vec::new(),
        };
        this.reload_links_if_changed();
        Ok(this)
    }

    fn links_path(&self) -> PathBuf {
        self.dir.join("links.json")
    }

    fn sock_path(&self, wire_id_hex: &str, port: &str) -> PathBuf {
        self.dir.join(format!("{wire_id_hex}.{port}.sock"))
    }

    fn reload_links_if_changed(&mut self) {
        let path = self.links_path();
        let Ok(meta) = fs::metadata(&path) else {
            self.links_stamp = None;
            self.links.clear();
            return;
        };
        let stamp = FileStamp {
            ino: meta.ino(),
            mtime: meta.modified().ok(),
            len: meta.len(),
        };
        if self.links_stamp == Some(stamp) {
            return;
        }
        if let Ok(raw) = fs::read_to_string(&path) {
            if let Ok(parsed) = serde_json::from_str::<LinksFile>(&raw) {
                self.links = parsed.links;
                self.links_stamp = Some(stamp);
            }
        }
    }

    fn peers_for_port(&self, port: &str) -> Vec<(String, String)> {
        let me = format!("{}:{port}", self.wire_id_hex);
        let mut peers = Vec::new();
        for link in &self.links {
            if !link.up {
                continue;
            }
            let other = if link.a == me {
                Some(&link.b)
            } else if link.b == me {
                Some(&link.a)
            } else {
                None
            };
            if let Some(ep) = other {
                if let Some((wid, p)) = ep.split_once(':') {
                    peers.push((wid.to_string(), p.to_string()));
                }
            }
        }
        peers
    }

    /// Reads `links.json` directly so `carrier_up(&self, ...)` reflects live link toggles.
    fn current_links(&self) -> Vec<LinkEntry> {
        let path = self.links_path();
        let Ok(meta) = fs::metadata(&path) else {
            return Vec::new();
        };
        let stamp = FileStamp {
            ino: meta.ino(),
            mtime: meta.modified().ok(),
            len: meta.len(),
        };
        if self.links_stamp == Some(stamp) {
            return self.links.clone();
        }
        fs::read_to_string(&path)
            .ok()
            .and_then(|raw| serde_json::from_str::<LinksFile>(&raw).ok())
            .map(|p| p.links)
            .unwrap_or_default()
    }

    pub fn refresh_links(&mut self) {
        self.reload_links_if_changed();
    }

    pub fn endpoint_for(&self, port: &str) -> PathBuf {
        self.sock_path(&self.wire_id_hex, port)
    }

    #[allow(dead_code)]
    fn parse_dgram(port: &str, buf: &[u8]) -> Option<IncomingFrame> {
        if buf.len() < 6 {
            return None;
        }
        let mut src_mac = [0u8; 6];
        src_mac.copy_from_slice(&buf[..6]);
        Some(IncomingFrame {
            port: port.to_string(),
            src_mac,
            payload: buf[6..].to_vec(),
        })
    }
}

impl L2Transport for SimTransport {
    fn send(&self, port: &str, payload: &[u8]) -> Result<()> {
        if payload.len() > MAX_LINK_FRAME_LEN {
            bail!(
                "fabric payload {} bytes exceeds MTU {}",
                payload.len(),
                MAX_LINK_FRAME_LEN
            );
        }
        let Some(sim_sock) = self.sockets.get(port) else {
            bail!("port {port} is not bound on SimTransport");
        };
        let me = format!("{}:{port}", self.wire_id_hex);
        let links = self.current_links();
        let mut buf = Vec::with_capacity(6 + payload.len());
        buf.extend_from_slice(&self.src_mac);
        buf.extend_from_slice(payload);

        for link in links {
            if !link.up {
                continue;
            }
            let other = if link.a == me {
                Some(&link.b)
            } else if link.b == me {
                Some(&link.a)
            } else {
                None
            };
            let Some(ep) = other else {
                continue;
            };
            let Some((peer_wid, peer_port)) = ep.split_once(':') else {
                continue;
            };
            let target = self.sock_path(peer_wid, peer_port);
            if !target.exists() {
                continue;
            }
            // Peer may be restarting or busy; drop silently like Ethernet.
            let _ = sim_sock.sock.send_to(&buf, &target);
        }
        Ok(())
    }

    fn recv(&mut self) -> Result<Option<IncomingFrame>> {
        self.reload_links_if_changed();
        let count = self.rx_order.len();
        if count == 0 {
            return Ok(None);
        }
        let mut buf = [0u8; 2048];
        for offset in 0..count {
            let idx = (self.rx_cursor + offset) % count;
            let port = &self.rx_order[idx];
            let Some(sim_sock) = self.sockets.get(port) else {
                continue;
            };
            match sim_sock.sock.recv(&mut buf) {
                Ok(n) => {
                    if let Some(frame) = Self::parse_dgram(port, &buf[..n]) {
                        // Drop frames if this port currently has no up link in links.json.
                        if !self.peers_for_port(port).is_empty() {
                            self.rx_cursor = (idx + 1) % count;
                            return Ok(Some(frame));
                        }
                    }
                }
                Err(e) if e.kind() == ErrorKind::WouldBlock => continue,
                Err(_) => continue,
            }
        }
        Ok(None)
    }

    fn carrier_up(&self, port: &str) -> bool {
        let me = format!("{}:{port}", self.wire_id_hex);
        self.current_links()
            .iter()
            .any(|l| l.up && (l.a == me || l.b == me))
    }

    fn watch_ports(&mut self, ports: &[String]) -> Result<()> {
        let keep: std::collections::BTreeSet<&str> = ports.iter().map(String::as_str).collect();
        self.sockets.retain(|p, _| keep.contains(p.as_str()));
        for p in ports {
            if self.sockets.contains_key(p) {
                continue;
            }
            let path = self.sock_path(&self.wire_id_hex, p);
            let _ = fs::remove_file(&path);
            let sock = UnixDatagram::bind(&path)
                .with_context(|| format!("bind sim socket {}", path.display()))?;
            sock.set_nonblocking(true)
                .context("set sim socket non-blocking")?;
            self.sockets.insert(p.clone(), SimSocket { sock, path });
        }
        self.rx_order = self.sockets.keys().cloned().collect();
        if self.rx_cursor >= self.rx_order.len() {
            self.rx_cursor = 0;
        }
        Ok(())
    }

    fn poll_fds(&self) -> Vec<RawFd> {
        self.sockets.values().map(|s| s.sock.as_raw_fd()).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sim_transport_links_carrier_and_frame_delivery() {
        let dir = tempfile::tempdir().unwrap();
        let id_a = [0x01, 0x02, 0x03, 0x04, 0x05, 0x06];
        let id_b = [0xaa, 0xbb, 0xcc, 0xdd, 0xee, 0xff];

        let mut ta = SimTransport::new(dir.path().to_path_buf(), id_a).unwrap();
        let mut tb = SimTransport::new(dir.path().to_path_buf(), id_b).unwrap();
        ta.watch_ports(&["lan1".to_string()]).unwrap();
        tb.watch_ports(&["lan2".to_string()]).unwrap();

        assert!(!ta.carrier_up("lan1"));
        assert!(!tb.carrier_up("lan2"));

        let links_up = serde_json::json!({
            "links": [{
                "a": format!("{}:lan1", hex::encode(id_a)),
                "b": format!("{}:lan2", hex::encode(id_b)),
                "up": true
            }]
        });
        let tmp = dir.path().join("links.json.tmp");
        fs::write(&tmp, links_up.to_string()).unwrap();
        fs::rename(&tmp, dir.path().join("links.json")).unwrap();

        assert!(ta.carrier_up("lan1"));
        assert!(tb.carrier_up("lan2"));

        ta.send("lan1", b"HWFA-test-payload").unwrap();
        let rx = tb.recv().unwrap().expect("expected frame");
        assert_eq!(rx.port, "lan2");
        assert_eq!(rx.payload, b"HWFA-test-payload");
        assert_eq!(rx.src_mac[0], 0x02);

        // Bring link down atomically via rename (changes inode even inside same tick).
        let links_down = serde_json::json!({
            "links": [{
                "a": format!("{}:lan1", hex::encode(id_a)),
                "b": format!("{}:lan2", hex::encode(id_b)),
                "up": false
            }]
        });
        fs::write(&tmp, links_down.to_string()).unwrap();
        fs::rename(&tmp, dir.path().join("links.json")).unwrap();

        assert!(!ta.carrier_up("lan1"));
        assert!(!tb.carrier_up("lan2"));
        ta.send("lan1", b"dropped").unwrap();
        assert!(tb.recv().unwrap().is_none());
    }
}
