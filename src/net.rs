//! User-mode NAT between the emulated NE2000 and the host network.
//!
//! The guest sees a small private network: itself at 10.0.2.15, a gateway at
//! 10.0.2.2 and a DNS server at 10.0.2.3. Everything is answered here:
//! ARP for the gateway and DNS addresses, DHCP, DNS (through the host
//! resolver), ICMP echo, and UDP/TCP, which are carried over ordinary host
//! sockets (`std::net`), so no administrator rights or TAP devices are needed.
//! Traffic to 10.0.2.2 goes to the host itself (127.0.0.1).

use std::collections::{HashMap, VecDeque};
use std::io::{ErrorKind, Read, Write};
use std::net::{
    Ipv4Addr, Shutdown, SocketAddr, SocketAddrV4, TcpListener, TcpStream, ToSocketAddrs, UdpSocket,
};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

pub const GUEST_IP: Ipv4Addr = Ipv4Addr::new(10, 0, 2, 15);
pub const GATEWAY_IP: Ipv4Addr = Ipv4Addr::new(10, 0, 2, 2);
pub const DNS_IP: Ipv4Addr = Ipv4Addr::new(10, 0, 2, 3);
pub const NETMASK: Ipv4Addr = Ipv4Addr::new(255, 255, 255, 0);
pub const GATEWAY_MAC: [u8; 6] = [0x52, 0x54, 0x00, 0x12, 0x35, 0x02];

const MAX_QUEUE: usize = 512;
const TCP_BUF: usize = 64 * 1024;
const OUR_WINDOW: usize = 32 * 1024;
const RTO: Duration = Duration::from_millis(800);
const UDP_IDLE: Duration = Duration::from_secs(90);

/// Parse a MAC address such as "52:54:00:12:34:56".
pub fn parse_mac(s: &str) -> Option<[u8; 6]> {
    let parts: Vec<&str> = s.split([':', '-']).collect();
    if parts.len() != 6 {
        return None;
    }
    let mut m = [0u8; 6];
    for (i, p) in parts.iter().enumerate() {
        m[i] = u8::from_str_radix(p, 16).ok()?;
    }
    Some(m)
}

/// One-line description of a frame (diagnostics).
pub fn describe(f: &[u8]) -> String {
    if f.len() < 14 {
        return format!("runt {}", f.len());
    }
    let t = be16(f, 12);
    let p = &f[14..];
    match t {
        0x0806 if p.len() >= 28 => {
            format!("ARP op {} {} -> {}", be16(p, 6), ip_at(p, 14), ip_at(p, 24))
        }
        0x0800 if p.len() >= 20 => {
            let ihl = (p[0] & 15) as usize * 4;
            let (s, d) = (ip_at(p, 12), ip_at(p, 16));
            let b = &p[ihl.min(p.len())..];
            match p[9] {
                1 if !b.is_empty() => format!("ICMP {} -> {} type {}", s, d, b[0]),
                6 if b.len() >= 20 => format!(
                    "TCP {}:{} -> {}:{} flags {:02X} seq {} ack {} len {}",
                    s,
                    be16(b, 0),
                    d,
                    be16(b, 2),
                    b[13],
                    be32(b, 4),
                    be32(b, 8),
                    b.len() - (b[12] >> 4) as usize * 4
                ),
                17 if b.len() >= 8 => format!(
                    "UDP {}:{} -> {}:{} len {}",
                    s,
                    be16(b, 0),
                    d,
                    be16(b, 2),
                    b.len() - 8
                ),
                x => format!("IP {} -> {} proto {}", s, d, x),
            }
        }
        _ => format!("type {:04X} len {}", t, f.len()),
    }
}

// ------------------------------------------------------------ packet helpers

fn csum_add(mut sum: u32, data: &[u8]) -> u32 {
    let mut i = 0;
    while i + 1 < data.len() {
        sum += u16::from_be_bytes([data[i], data[i + 1]]) as u32;
        i += 2;
    }
    if i < data.len() {
        sum += (data[i] as u32) << 8;
    }
    sum
}

fn csum_fold(mut sum: u32) -> u16 {
    while sum >> 16 != 0 {
        sum = (sum & 0xFFFF) + (sum >> 16);
    }
    !(sum as u16)
}

fn checksum(data: &[u8]) -> u16 {
    csum_fold(csum_add(0, data))
}

fn l4_checksum(src: Ipv4Addr, dst: Ipv4Addr, proto: u8, seg: &[u8]) -> u16 {
    let mut s = csum_add(0, &src.octets());
    s = csum_add(s, &dst.octets());
    s += proto as u32;
    s += seg.len() as u32;
    csum_fold(csum_add(s, seg))
}

fn be16(d: &[u8], i: usize) -> u16 {
    u16::from_be_bytes([d[i], d[i + 1]])
}

fn be32(d: &[u8], i: usize) -> u32 {
    u32::from_be_bytes([d[i], d[i + 1], d[i + 2], d[i + 3]])
}

fn ip_at(d: &[u8], i: usize) -> Ipv4Addr {
    Ipv4Addr::new(d[i], d[i + 1], d[i + 2], d[i + 3])
}

const TCP_FIN: u8 = 0x01;
const TCP_SYN: u8 = 0x02;
const TCP_RST: u8 = 0x04;
const TCP_PSH: u8 = 0x08;
const TCP_ACK: u8 = 0x10;

/// Sequence number comparison: a < b
fn seq_lt(a: u32, b: u32) -> bool {
    (a.wrapping_sub(b) as i32) < 0
}

struct Seg<'a> {
    src: Ipv4Addr,
    dst: Ipv4Addr,
    sport: u16,
    dport: u16,
    seq: u32,
    ack: u32,
    flags: u8,
    wnd: u16,
    mss: Option<u16>,
    data: &'a [u8],
}

// ------------------------------------------------------------ connections

#[derive(Clone, Copy, PartialEq, Debug)]
enum TcpState {
    /// guest sent SYN, host connect in progress
    Connecting,
    /// port forward: we sent SYN to the guest
    SynSent,
    Established,
}

struct TcpConn {
    state: TcpState,
    sock: Option<TcpStream>,
    guest_ip: Ipv4Addr,
    guest_port: u16,
    /// remote address as the guest sees it
    rip: Ipv4Addr,
    rport: u16,
    isn: u32,
    snd_una: u32,
    snd_nxt: u32,
    rcv_nxt: u32,
    guest_wnd: u32,
    mss: usize,
    /// data from the host; byte 0 has sequence number snd_una
    sendbuf: VecDeque<u8>,
    /// data from the guest not yet written to the host
    to_host: Vec<u8>,
    host_eof: bool,
    fin_sent: bool,
    fin_acked: bool,
    guest_fin: bool,
    host_shut: bool,
    last_progress: Instant,
    last_activity: Instant,
    dead: bool,
}

type TcpKey = (u16, Ipv4Addr, u16);

struct UdpFlow {
    sock: UdpSocket,
    guest_ip: Ipv4Addr,
    last: Instant,
}

enum Job {
    /// a finished host connect for a TCP connection
    Connected(TcpKey, std::io::Result<TcpStream>),
    /// a ready-made frame for the guest (DNS answer, ping reply)
    Frame(Vec<u8>),
}

enum Forward {
    Tcp {
        listener: TcpListener,
        guest_port: u16,
    },
    Udp {
        sock: UdpSocket,
        host_port: u16,
        guest_port: u16,
        peer: Option<SocketAddr>,
    },
}

pub struct Nat {
    pub guest_mac: [u8; 6],
    /// frames waiting for the guest
    pub out: VecDeque<Vec<u8>>,
    tcp: HashMap<TcpKey, TcpConn>,
    udp: HashMap<(u16, SocketAddrV4), UdpFlow>,
    forwards: Vec<Forward>,
    jobs_tx: Sender<Job>,
    jobs_rx: Receiver<Job>,
    ip_id: u16,
    next_port: u16,
    isn_seed: u32,
    /// messages about forwards that could not be opened
    pub warnings: Vec<String>,
}

impl Nat {
    /// `forwards` uses the config syntax "tcp:HOSTPORT:GUESTPORT" / "udp:...".
    pub fn new(guest_mac: [u8; 6], forwards: &[String]) -> Nat {
        let (jobs_tx, jobs_rx) = channel();
        let seed = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.subsec_nanos())
            .unwrap_or(1);
        let mut n = Nat {
            guest_mac,
            out: VecDeque::new(),
            tcp: HashMap::new(),
            udp: HashMap::new(),
            forwards: Vec::new(),
            jobs_tx,
            jobs_rx,
            ip_id: 1,
            next_port: 40000,
            isn_seed: seed,
            warnings: Vec::new(),
        };
        for f in forwards {
            n.add_forward(f);
        }
        n
    }

    fn add_forward(&mut self, spec: &str) {
        let p: Vec<&str> = spec.trim().split(':').collect();
        let parsed = if p.len() == 3 {
            p[1].parse::<u16>().ok().zip(p[2].parse::<u16>().ok())
        } else {
            None
        };
        let Some((hp, gp)) = parsed else {
            self.warnings.push(format!(
                "port_forward \"{spec}\": expected tcp:HOSTPORT:GUESTPORT"
            ));
            return;
        };
        let addr = SocketAddr::from(([0, 0, 0, 0], hp));
        match p[0].to_ascii_lowercase().as_str() {
            "tcp" => match TcpListener::bind(addr) {
                Ok(l) => {
                    let _ = l.set_nonblocking(true);
                    self.forwards.push(Forward::Tcp {
                        listener: l,
                        guest_port: gp,
                    });
                }
                Err(e) => self.warnings.push(format!("port_forward {spec}: {e}")),
            },
            "udp" => match UdpSocket::bind(addr) {
                Ok(s) => {
                    let _ = s.set_nonblocking(true);
                    self.forwards.push(Forward::Udp {
                        sock: s,
                        host_port: hp,
                        guest_port: gp,
                        peer: None,
                    });
                }
                Err(e) => self.warnings.push(format!("port_forward {spec}: {e}")),
            },
            _ => self
                .warnings
                .push(format!("port_forward \"{spec}\": unknown protocol")),
        }
    }

    fn push(&mut self, f: Vec<u8>) {
        if self.out.len() >= MAX_QUEUE {
            self.out.pop_front();
        }
        self.out.push_back(f);
    }

    fn new_isn(&mut self) -> u32 {
        self.isn_seed = self
            .isn_seed
            .wrapping_mul(1_103_515_245)
            .wrapping_add(12345);
        self.isn_seed
    }

    fn eth(&self, ethertype: u16, payload: &[u8]) -> Vec<u8> {
        let mut f = Vec::with_capacity(14 + payload.len());
        f.extend_from_slice(&self.guest_mac);
        f.extend_from_slice(&GATEWAY_MAC);
        f.extend_from_slice(&ethertype.to_be_bytes());
        f.extend_from_slice(payload);
        f
    }

    fn ipv4(&mut self, src: Ipv4Addr, dst: Ipv4Addr, proto: u8, payload: &[u8]) -> Vec<u8> {
        let id = self.ip_id;
        self.ip_id = self.ip_id.wrapping_add(1);
        ipv4_packet(id, src, dst, proto, payload)
    }

    fn send_ip(&mut self, src: Ipv4Addr, dst: Ipv4Addr, proto: u8, payload: &[u8]) {
        let p = self.ipv4(src, dst, proto, payload);
        let f = self.eth(0x0800, &p);
        self.push(f);
    }

    fn send_udp(&mut self, src: Ipv4Addr, sport: u16, dst: Ipv4Addr, dport: u16, data: &[u8]) {
        let seg = udp_segment(src, sport, dst, dport, data);
        self.send_ip(src, dst, 17, &seg);
    }

    fn send_tcp(&mut self, s: Seg) {
        let seg = tcp_segment(&s);
        self.send_ip(s.src, s.dst, 6, &seg);
    }

    // -------------------------------------------------------- from the guest

    /// A frame sent by the guest.
    pub fn input(&mut self, f: &[u8]) {
        if f.len() < 14 {
            return;
        }
        if f[6] & 1 == 0 {
            self.guest_mac.copy_from_slice(&f[6..12]);
        }
        match be16(f, 12) {
            0x0806 => self.arp(&f[14..]),
            0x0800 => self.ip(&f[14..]),
            _ => {}
        }
    }

    fn arp(&mut self, a: &[u8]) {
        if a.len() < 28 || be16(a, 0) != 1 || be16(a, 2) != 0x0800 || be16(a, 6) != 1 {
            return;
        }
        let target = ip_at(a, 24);
        if target != GATEWAY_IP && target != DNS_IP {
            return;
        }
        let mut r = Vec::with_capacity(28);
        r.extend_from_slice(&[0, 1, 8, 0, 6, 4, 0, 2]);
        r.extend_from_slice(&GATEWAY_MAC);
        r.extend_from_slice(&target.octets());
        r.extend_from_slice(&a[8..14]);
        r.extend_from_slice(&a[14..18]);
        let mut f = Vec::with_capacity(42);
        f.extend_from_slice(&a[8..14]);
        f.extend_from_slice(&GATEWAY_MAC);
        f.extend_from_slice(&[8, 6]);
        f.extend_from_slice(&r);
        self.push(f);
    }

    fn ip(&mut self, p: &[u8]) {
        if p.len() < 20 || p[0] >> 4 != 4 {
            return;
        }
        let ihl = (p[0] & 15) as usize * 4;
        let total = (be16(p, 2) as usize).min(p.len());
        if ihl < 20 || total < ihl {
            return;
        }
        // fragments are not reassembled
        if be16(p, 6) & 0x3FFF != 0 {
            return;
        }
        let src = ip_at(p, 12);
        let dst = ip_at(p, 16);
        let body = &p[ihl..total];
        match p[9] {
            1 => self.icmp(src, dst, body),
            6 => self.tcp_in(src, dst, body),
            17 => self.udp_in(src, dst, body),
            _ => {}
        }
    }

    fn icmp(&mut self, src: Ipv4Addr, dst: Ipv4Addr, b: &[u8]) {
        if b.len() < 8 || b[0] != 8 {
            return;
        }
        let mut reply = b.to_vec();
        reply[0] = 0;
        reply[2] = 0;
        reply[3] = 0;
        let c = checksum(&reply);
        reply[2..4].copy_from_slice(&c.to_be_bytes());
        if dst == GATEWAY_IP || dst == DNS_IP {
            self.send_ip(dst, src, 1, &reply);
            return;
        }
        if dst.is_broadcast() || dst.is_multicast() || dst.is_unspecified() {
            return;
        }
        // The host cannot send ICMP without privileges: the destination is
        // tried with a TCP connect (a refusal also proves that it is there)
        // and the echo is answered after that round trip.
        let id = self.ip_id;
        self.ip_id = self.ip_id.wrapping_add(1);
        let mac = self.guest_mac;
        let tx = self.jobs_tx.clone();
        let target = map_dst(dst);
        std::thread::spawn(move || {
            let mut alive = false;
            for port in [80u16, 443, 53] {
                match TcpStream::connect_timeout(
                    &SocketAddr::from((target, port)),
                    Duration::from_millis(1500),
                ) {
                    Ok(_) => alive = true,
                    Err(e) if e.kind() == ErrorKind::ConnectionRefused => alive = true,
                    Err(_) => {}
                }
                if alive {
                    break;
                }
            }
            if alive {
                let p = ipv4_packet(id, dst, src, 1, &reply);
                let _ = tx.send(Job::Frame(eth_frame(mac, 0x0800, &p)));
            }
        });
    }

    fn udp_in(&mut self, src: Ipv4Addr, dst: Ipv4Addr, b: &[u8]) {
        if b.len() < 8 {
            return;
        }
        let sport = be16(b, 0);
        let dport = be16(b, 2);
        let len = (be16(b, 4) as usize).clamp(8, b.len());
        let data = &b[8..len];
        if dport == 67 {
            return self.dhcp(data);
        }
        if dst == DNS_IP {
            if dport == 53 {
                self.dns(src, sport, data);
            }
            return;
        }
        if dst.is_broadcast() || dst.is_multicast() || dst == Ipv4Addr::new(10, 0, 2, 255) {
            return;
        }
        // replies to a forwarded UDP port
        if dst == GATEWAY_IP {
            for fw in self.forwards.iter_mut() {
                if let Forward::Udp {
                    sock,
                    host_port,
                    guest_port,
                    peer: Some(peer),
                } = fw
                {
                    if *host_port == dport && *guest_port == sport {
                        let _ = sock.send_to(data, *peer);
                        return;
                    }
                }
            }
        }
        let target = SocketAddrV4::new(map_dst(dst), dport);
        let key = (sport, SocketAddrV4::new(dst, dport));
        if !self.udp.contains_key(&key) {
            let Ok(sock) = UdpSocket::bind("0.0.0.0:0") else {
                return;
            };
            let _ = sock.set_nonblocking(true);
            self.udp.insert(
                key,
                UdpFlow {
                    sock,
                    guest_ip: src,
                    last: Instant::now(),
                },
            );
        }
        let flow = self.udp.get_mut(&key).unwrap();
        flow.last = Instant::now();
        let _ = flow.sock.send_to(data, target);
    }

    fn dhcp(&mut self, d: &[u8]) {
        if d.len() < 240 || d[0] != 1 || be32(d, 236) != 0x6382_5363 {
            return;
        }
        let mut msg = 0u8;
        let mut i = 240;
        while i < d.len() && d[i] != 255 {
            if d[i] == 0 {
                i += 1;
                continue;
            }
            if i + 1 >= d.len() {
                break;
            }
            let l = d[i + 1] as usize;
            if d[i] == 53 && l >= 1 && i + 2 < d.len() {
                msg = d[i + 2];
            }
            i += 2 + l;
        }
        let reply_type = match msg {
            1 => 2, // discover -> offer
            3 => 5, // request -> ack
            _ => return,
        };
        let mut r = vec![0u8; 240];
        r[0] = 2;
        r[1] = 1;
        r[2] = 6;
        r[4..8].copy_from_slice(&d[4..8]); // xid
        r[10..12].copy_from_slice(&d[10..12]); // flags
        r[16..20].copy_from_slice(&GUEST_IP.octets());
        r[20..24].copy_from_slice(&GATEWAY_IP.octets());
        r[28..44].copy_from_slice(&d[28..44]); // chaddr
        r[236..240].copy_from_slice(&[0x63, 0x82, 0x53, 0x63]);
        let mut opt = |code: u8, v: &[u8]| {
            r.push(code);
            r.push(v.len() as u8);
            r.extend_from_slice(v);
        };
        opt(53, &[reply_type]);
        opt(54, &GATEWAY_IP.octets());
        opt(51, &86400u32.to_be_bytes());
        opt(58, &43200u32.to_be_bytes());
        opt(59, &75600u32.to_be_bytes());
        opt(1, &NETMASK.octets());
        opt(3, &GATEWAY_IP.octets());
        opt(6, &DNS_IP.octets());
        opt(28, &[10, 0, 2, 255]);
        opt(15, b"local");
        r.push(255);
        while r.len() < 300 {
            r.push(0);
        }
        let seg = udp_segment(GATEWAY_IP, 67, Ipv4Addr::BROADCAST, 68, &r);
        let p = self.ipv4(GATEWAY_IP, Ipv4Addr::BROADCAST, 17, &seg);
        let mut f = Vec::with_capacity(14 + p.len());
        f.extend_from_slice(&[0xFF; 6]);
        f.extend_from_slice(&GATEWAY_MAC);
        f.extend_from_slice(&[8, 0]);
        f.extend_from_slice(&p);
        self.push(f);
    }

    fn dns(&mut self, src: Ipv4Addr, sport: u16, q: &[u8]) {
        if q.len() < 12 || q[2] & 0x80 != 0 || be16(q, 4) != 1 {
            return;
        }
        // question name
        let mut i = 12;
        let mut name = String::new();
        while i < q.len() && q[i] != 0 {
            let l = q[i] as usize;
            if l & 0xC0 != 0 || i + 1 + l > q.len() {
                return;
            }
            if !name.is_empty() {
                name.push('.');
            }
            name.push_str(&String::from_utf8_lossy(&q[i + 1..i + 1 + l]));
            i += 1 + l;
        }
        if i + 5 > q.len() {
            return;
        }
        let qtype = be16(q, i + 1);
        let qend = i + 5;
        let question = q[12..qend].to_vec();
        let header = q[..12].to_vec();
        let mac = self.guest_mac;
        let id = self.ip_id;
        self.ip_id = self.ip_id.wrapping_add(1);
        let tx = self.jobs_tx.clone();
        std::thread::spawn(move || {
            let mut addrs: Vec<Ipv4Addr> = Vec::new();
            let mut found = false;
            if qtype == 1 || qtype == 255 || qtype == 28 {
                if let Ok(it) = (name.as_str(), 0u16).to_socket_addrs() {
                    for a in it {
                        found = true;
                        if let SocketAddr::V4(v) = a {
                            if !addrs.contains(v.ip()) {
                                addrs.push(*v.ip());
                            }
                        }
                    }
                }
            } else {
                found = true;
            }
            if qtype == 28 {
                addrs.clear();
            }
            let mut r = header;
            r[2] = 0x80 | (r[2] & 0x01); // response, recursion desired copied
            r[3] = 0x80 | if found { 0 } else { 3 };
            r[6..8].copy_from_slice(&(addrs.len() as u16).to_be_bytes());
            r[8..12].fill(0);
            r.extend_from_slice(&question);
            for a in &addrs {
                r.extend_from_slice(&[0xC0, 0x0C, 0, 1, 0, 1]);
                r.extend_from_slice(&300u32.to_be_bytes());
                r.extend_from_slice(&[0, 4]);
                r.extend_from_slice(&a.octets());
            }
            let seg = udp_segment(DNS_IP, 53, src, sport, &r);
            let p = ipv4_packet(id, DNS_IP, src, 17, &seg);
            let _ = tx.send(Job::Frame(eth_frame(mac, 0x0800, &p)));
        });
    }

    fn reset_reply(
        &mut self,
        src: Ipv4Addr,
        dst: Ipv4Addr,
        b: &[u8],
        flags: u8,
        seq: u32,
        len: u32,
    ) {
        if flags & TCP_RST != 0 {
            return;
        }
        let (rseq, rack, rflags) = if flags & TCP_ACK != 0 {
            (be32(b, 8), 0, TCP_RST)
        } else {
            (
                0,
                seq.wrapping_add(len)
                    .wrapping_add((flags & (TCP_SYN | TCP_FIN) != 0) as u32),
                TCP_RST | TCP_ACK,
            )
        };
        self.send_tcp(Seg {
            src: dst,
            dst: src,
            sport: be16(b, 2),
            dport: be16(b, 0),
            seq: rseq,
            ack: rack,
            flags: rflags,
            wnd: 0,
            mss: None,
            data: &[],
        });
    }

    fn tcp_in(&mut self, src: Ipv4Addr, dst: Ipv4Addr, b: &[u8]) {
        if b.len() < 20 {
            return;
        }
        let sport = be16(b, 0);
        let dport = be16(b, 2);
        let seq = be32(b, 4);
        let ack = be32(b, 8);
        let off = ((b[12] >> 4) as usize * 4).clamp(20, b.len());
        let flags = b[13];
        let wnd = be16(b, 14) as u32;
        let data = &b[off..];
        let mut mss = None;
        let mut i = 20;
        while i < off {
            match b[i] {
                0 => break,
                1 => i += 1,
                k => {
                    if i + 1 >= off {
                        break;
                    }
                    let l = (b[i + 1] as usize).max(2);
                    if k == 2 && l == 4 && i + 4 <= off {
                        mss = Some(be16(b, i + 2));
                    }
                    i += l;
                }
            }
        }
        let key = (sport, dst, dport);
        if !self.tcp.contains_key(&key) {
            if flags & TCP_SYN != 0 && flags & TCP_ACK == 0 && !dst.is_broadcast() && dst != DNS_IP
            {
                let isn = self.new_isn();
                let now = Instant::now();
                self.tcp.insert(
                    key,
                    TcpConn {
                        state: TcpState::Connecting,
                        sock: None,
                        guest_ip: src,
                        guest_port: sport,
                        rip: dst,
                        rport: dport,
                        isn,
                        snd_una: isn.wrapping_add(1),
                        snd_nxt: isn.wrapping_add(1),
                        rcv_nxt: seq.wrapping_add(1),
                        guest_wnd: wnd,
                        mss: mss.unwrap_or(536).clamp(64, 1460) as usize,
                        sendbuf: VecDeque::new(),
                        to_host: Vec::new(),
                        host_eof: false,
                        fin_sent: false,
                        fin_acked: false,
                        guest_fin: false,
                        host_shut: false,
                        last_progress: now,
                        last_activity: now,
                        dead: false,
                    },
                );
                let tx = self.jobs_tx.clone();
                let target = SocketAddr::from((map_dst(dst), dport));
                std::thread::spawn(move || {
                    let r = TcpStream::connect_timeout(&target, Duration::from_secs(15));
                    let _ = tx.send(Job::Connected(key, r));
                });
            } else {
                self.reset_reply(src, dst, b, flags, seq, data.len() as u32);
            }
            return;
        }
        let mut out: Vec<(u8, u32)> = Vec::new(); // (flags, seq) of segments to send
        {
            let c = self.tcp.get_mut(&key).unwrap();
            c.last_activity = Instant::now();
            if flags & TCP_RST != 0 {
                c.dead = true;
                if let Some(s) = &c.sock {
                    let _ = s.shutdown(Shutdown::Both);
                }
                self.tcp.remove(&key);
                return;
            }
            match c.state {
                TcpState::Connecting => return,
                TcpState::SynSent => {
                    if flags & (TCP_SYN | TCP_ACK) == TCP_SYN | TCP_ACK
                        && ack == c.isn.wrapping_add(1)
                    {
                        c.rcv_nxt = seq.wrapping_add(1);
                        c.guest_wnd = wnd;
                        if let Some(m) = mss {
                            c.mss = (m as usize).clamp(64, 1460);
                        }
                        c.state = TcpState::Established;
                        c.last_progress = Instant::now();
                        out.push((TCP_ACK, c.snd_nxt));
                    }
                }
                TcpState::Established => {
                    if flags & TCP_SYN != 0 {
                        // our SYN-ACK got lost
                        out.push((TCP_SYN | TCP_ACK, c.isn));
                    } else {
                        if flags & TCP_ACK != 0 {
                            let fin_seq = c.snd_una.wrapping_add(c.sendbuf.len() as u32);
                            let limit = if c.fin_sent {
                                fin_seq.wrapping_add(1)
                            } else {
                                fin_seq
                            };
                            if seq_lt(c.snd_una, ack) && !seq_lt(limit, ack) {
                                let n = ack.wrapping_sub(c.snd_una) as usize;
                                let data_n = n.min(c.sendbuf.len());
                                c.sendbuf.drain(..data_n);
                                c.snd_una = c.snd_una.wrapping_add(data_n as u32);
                                if n > data_n {
                                    c.fin_acked = true;
                                    c.snd_una = c.snd_una.wrapping_add(1);
                                }
                                if seq_lt(c.snd_nxt, c.snd_una) {
                                    c.snd_nxt = c.snd_una;
                                }
                                c.last_progress = Instant::now();
                            }
                            c.guest_wnd = wnd;
                        }
                        // data and FIN from the guest
                        let len = data.len() as u32;
                        let fin = flags & TCP_FIN != 0;
                        if len > 0 || fin {
                            let rel = seq.wrapping_sub(c.rcv_nxt) as i32;
                            if rel <= 0 && (rel as i64 + len as i64) >= 0 && !c.guest_fin {
                                let skip = (-rel) as usize;
                                let new = &data[skip.min(data.len())..];
                                let room = TCP_BUF.saturating_sub(c.to_host.len());
                                let take = new.len().min(room);
                                c.to_host.extend_from_slice(&new[..take]);
                                c.rcv_nxt = c.rcv_nxt.wrapping_add(take as u32);
                                if fin && take == new.len() {
                                    c.guest_fin = true;
                                    c.rcv_nxt = c.rcv_nxt.wrapping_add(1);
                                }
                            }
                            out.push((TCP_ACK, c.snd_nxt));
                        }
                    }
                }
            }
        }
        for (f, s) in out {
            self.send_ctl(key, f, s);
        }
        self.flush_to_host(key);
        self.pump(key);
    }

    /// Send a segment without data for a connection.
    fn send_ctl(&mut self, key: TcpKey, flags: u8, seq: u32) {
        let Some(c) = self.tcp.get(&key) else { return };
        let wnd = OUR_WINDOW.saturating_sub(c.to_host.len()) as u16;
        let s = Seg {
            src: c.rip,
            dst: c.guest_ip,
            sport: c.rport,
            dport: c.guest_port,
            seq,
            ack: if flags & TCP_ACK != 0 { c.rcv_nxt } else { 0 },
            flags,
            wnd,
            mss: if flags & TCP_SYN != 0 {
                Some(1460)
            } else {
                None
            },
            data: &[],
        };
        self.send_tcp(s);
    }

    fn flush_to_host(&mut self, key: TcpKey) {
        let Some(c) = self.tcp.get_mut(&key) else {
            return;
        };
        let Some(sock) = c.sock.as_mut() else { return };
        let before = c.to_host.len();
        while !c.to_host.is_empty() {
            match sock.write(&c.to_host) {
                Ok(0) => break,
                Ok(n) => {
                    c.to_host.drain(..n);
                }
                Err(e) if e.kind() == ErrorKind::WouldBlock => break,
                Err(e) if e.kind() == ErrorKind::Interrupted => continue,
                Err(_) => {
                    c.dead = true;
                    break;
                }
            }
        }
        if c.guest_fin && c.to_host.is_empty() && !c.host_shut {
            let _ = sock.shutdown(Shutdown::Write);
            c.host_shut = true;
        }
        // a window update when the buffer drained from (nearly) full
        let opened = before >= OUR_WINDOW / 2 && c.to_host.len() < OUR_WINDOW / 2;
        if opened {
            let s = c.snd_nxt;
            self.send_ctl(key, TCP_ACK, s);
        }
    }

    /// Read from the host and send what the guest window allows.
    fn pump(&mut self, key: TcpKey) {
        let mut segs: Vec<(u32, Vec<u8>, u8)> = Vec::new();
        let (rip, gip, rport, gport, rcv_nxt, wnd) = {
            let Some(c) = self.tcp.get_mut(&key) else {
                return;
            };
            if c.state != TcpState::Established {
                return;
            }
            if let Some(sock) = c.sock.as_mut() {
                let mut buf = [0u8; 8192];
                while !c.host_eof && c.sendbuf.len() < TCP_BUF {
                    let want = buf.len().min(TCP_BUF - c.sendbuf.len());
                    match sock.read(&mut buf[..want]) {
                        Ok(0) => c.host_eof = true,
                        Ok(n) => c.sendbuf.extend(&buf[..n]),
                        Err(e) if e.kind() == ErrorKind::WouldBlock => break,
                        Err(e) if e.kind() == ErrorKind::Interrupted => continue,
                        Err(_) => {
                            c.host_eof = true;
                            c.dead = true;
                        }
                    }
                }
            }
            // retransmission: go back to the oldest unacknowledged byte
            let in_flight =
                c.snd_nxt.wrapping_sub(c.snd_una) as usize + (c.fin_sent && !c.fin_acked) as usize;
            if in_flight > 0 && c.last_progress.elapsed() > RTO {
                c.snd_nxt = c.snd_una;
                c.fin_sent = c.fin_sent && c.fin_acked;
                c.last_progress = Instant::now();
            }
            let wnd = (c.guest_wnd as usize).max(if c.snd_nxt == c.snd_una { 1 } else { 0 });
            loop {
                let sent = c.snd_nxt.wrapping_sub(c.snd_una) as usize;
                if sent >= c.sendbuf.len() || sent >= wnd {
                    break;
                }
                let n = (c.sendbuf.len() - sent).min(c.mss).min(wnd - sent);
                let chunk: Vec<u8> = c.sendbuf.range(sent..sent + n).copied().collect();
                segs.push((c.snd_nxt, chunk, TCP_ACK | TCP_PSH));
                c.snd_nxt = c.snd_nxt.wrapping_add(n as u32);
            }
            let sent = c.snd_nxt.wrapping_sub(c.snd_una) as usize;
            if c.host_eof && !c.fin_sent && sent == c.sendbuf.len() {
                segs.push((c.snd_nxt, Vec::new(), TCP_FIN | TCP_ACK));
                c.fin_sent = true;
            }
            (
                c.rip,
                c.guest_ip,
                c.rport,
                c.guest_port,
                c.rcv_nxt,
                OUR_WINDOW.saturating_sub(c.to_host.len()) as u16,
            )
        };
        for (seq, data, flags) in segs {
            self.send_tcp(Seg {
                src: rip,
                dst: gip,
                sport: rport,
                dport: gport,
                seq,
                ack: rcv_nxt,
                flags,
                wnd,
                mss: None,
                data: &data,
            });
        }
    }

    // -------------------------------------------------------- polling

    /// Exchange data with the host sockets. Call regularly (about every ms).
    pub fn poll(&mut self) {
        while let Ok(job) = self.jobs_rx.try_recv() {
            match job {
                Job::Frame(f) => {
                    let mut f = f;
                    f[0..6].copy_from_slice(&self.guest_mac);
                    self.push(f);
                }
                Job::Connected(key, r) => {
                    let ok = match (self.tcp.get_mut(&key), r) {
                        (Some(c), Ok(s)) if c.state == TcpState::Connecting => {
                            let _ = s.set_nonblocking(true);
                            let _ = s.set_nodelay(true);
                            c.sock = Some(s);
                            c.state = TcpState::Established;
                            c.last_progress = Instant::now();
                            Some(c.isn)
                        }
                        _ => None,
                    };
                    match ok {
                        Some(isn) => self.send_ctl(key, TCP_SYN | TCP_ACK, isn),
                        None => {
                            if let Some(c) = self.tcp.remove(&key) {
                                let s = Seg {
                                    src: c.rip,
                                    dst: c.guest_ip,
                                    sport: c.rport,
                                    dport: c.guest_port,
                                    seq: 0,
                                    ack: c.rcv_nxt,
                                    flags: TCP_RST | TCP_ACK,
                                    wnd: 0,
                                    mss: None,
                                    data: &[],
                                };
                                self.send_tcp(s);
                            }
                        }
                    }
                }
            }
        }
        // port forwards
        let mut accepted: Vec<(TcpStream, u16, SocketAddr)> = Vec::new();
        let mut udp_in: Vec<(u16, u16, Vec<u8>)> = Vec::new();
        for fw in self.forwards.iter_mut() {
            match fw {
                Forward::Tcp {
                    listener,
                    guest_port,
                } => {
                    while let Ok((s, a)) = listener.accept() {
                        accepted.push((s, *guest_port, a));
                    }
                }
                Forward::Udp {
                    sock,
                    host_port,
                    guest_port,
                    peer,
                } => {
                    let mut buf = [0u8; 2048];
                    while let Ok((n, a)) = sock.recv_from(&mut buf) {
                        *peer = Some(a);
                        udp_in.push((*host_port, *guest_port, buf[..n].to_vec()));
                    }
                }
            }
        }
        for (hp, gp, d) in udp_in {
            self.send_udp(GATEWAY_IP, hp, GUEST_IP, gp, &d);
        }
        for (s, gp, _) in accepted {
            let _ = s.set_nonblocking(true);
            let _ = s.set_nodelay(true);
            let port = self.next_port;
            self.next_port = if self.next_port >= 60000 {
                40000
            } else {
                self.next_port + 1
            };
            let key = (gp, GATEWAY_IP, port);
            let isn = self.new_isn();
            let now = Instant::now();
            self.tcp.insert(
                key,
                TcpConn {
                    state: TcpState::SynSent,
                    sock: Some(s),
                    guest_ip: GUEST_IP,
                    guest_port: gp,
                    rip: GATEWAY_IP,
                    rport: port,
                    isn,
                    snd_una: isn.wrapping_add(1),
                    snd_nxt: isn.wrapping_add(1),
                    rcv_nxt: 0,
                    guest_wnd: 0,
                    mss: 536,
                    sendbuf: VecDeque::new(),
                    to_host: Vec::new(),
                    host_eof: false,
                    fin_sent: false,
                    fin_acked: false,
                    guest_fin: false,
                    host_shut: false,
                    last_progress: now,
                    last_activity: now,
                    dead: false,
                },
            );
            self.send_ctl(key, TCP_SYN, isn);
        }
        // TCP connections
        let keys: Vec<TcpKey> = self.tcp.keys().copied().collect();
        for key in keys {
            let resend_syn = match self.tcp.get_mut(&key) {
                Some(c)
                    if c.state == TcpState::SynSent
                        && c.last_progress.elapsed() > Duration::from_secs(1) =>
                {
                    c.last_progress = Instant::now();
                    Some(c.isn)
                }
                _ => None,
            };
            if let Some(isn) = resend_syn {
                self.send_ctl(key, TCP_SYN, isn);
            }
            self.flush_to_host(key);
            self.pump(key);
            let remove = match self.tcp.get(&key) {
                Some(c) => {
                    let done = c.fin_acked && c.guest_fin && c.to_host.is_empty();
                    let stale = c.last_activity.elapsed()
                        > Duration::from_secs(if c.state == TcpState::Established {
                            7200
                        } else {
                            60
                        });
                    done || stale || c.dead
                }
                None => false,
            };
            if remove {
                if let Some(c) = self.tcp.remove(&key) {
                    if c.dead && !(c.fin_acked && c.guest_fin) {
                        let s = Seg {
                            src: c.rip,
                            dst: c.guest_ip,
                            sport: c.rport,
                            dport: c.guest_port,
                            seq: c.snd_nxt,
                            ack: c.rcv_nxt,
                            flags: TCP_RST | TCP_ACK,
                            wnd: 0,
                            mss: None,
                            data: &[],
                        };
                        self.send_tcp(s);
                    }
                }
            }
        }
        // UDP flows
        let mut replies: Vec<(Ipv4Addr, u16, Ipv4Addr, u16, Vec<u8>)> = Vec::new();
        self.udp.retain(|(gport, dst), flow| {
            let mut buf = [0u8; 2048];
            while let Ok((n, from)) = flow.sock.recv_from(&mut buf) {
                // answers appear to come from the address the guest used
                let src = match from {
                    SocketAddr::V4(v) if v.port() == dst.port() => *dst.ip(),
                    SocketAddr::V4(v) => *v.ip(),
                    _ => continue,
                };
                replies.push((src, from.port(), flow.guest_ip, *gport, buf[..n].to_vec()));
                flow.last = Instant::now();
            }
            flow.last.elapsed() < UDP_IDLE
        });
        for (s, sp, d, dp, data) in replies {
            self.send_udp(s, sp, d, dp, &data);
        }
    }
}

/// 10.0.2.2 is the host itself.
fn map_dst(ip: Ipv4Addr) -> Ipv4Addr {
    if ip == GATEWAY_IP {
        Ipv4Addr::LOCALHOST
    } else {
        ip
    }
}

fn eth_frame(dst: [u8; 6], ethertype: u16, payload: &[u8]) -> Vec<u8> {
    let mut f = Vec::with_capacity(14 + payload.len());
    f.extend_from_slice(&dst);
    f.extend_from_slice(&GATEWAY_MAC);
    f.extend_from_slice(&ethertype.to_be_bytes());
    f.extend_from_slice(payload);
    f
}

fn ipv4_packet(id: u16, src: Ipv4Addr, dst: Ipv4Addr, proto: u8, payload: &[u8]) -> Vec<u8> {
    let total = 20 + payload.len();
    let mut p = Vec::with_capacity(total);
    p.extend_from_slice(&[0x45, 0]);
    p.extend_from_slice(&(total as u16).to_be_bytes());
    p.extend_from_slice(&id.to_be_bytes());
    p.extend_from_slice(&[0x40, 0, 64, proto, 0, 0]);
    p.extend_from_slice(&src.octets());
    p.extend_from_slice(&dst.octets());
    let c = checksum(&p);
    p[10..12].copy_from_slice(&c.to_be_bytes());
    p.extend_from_slice(payload);
    p
}

fn udp_segment(src: Ipv4Addr, sport: u16, dst: Ipv4Addr, dport: u16, data: &[u8]) -> Vec<u8> {
    let mut s = Vec::with_capacity(8 + data.len());
    s.extend_from_slice(&sport.to_be_bytes());
    s.extend_from_slice(&dport.to_be_bytes());
    s.extend_from_slice(&((8 + data.len()) as u16).to_be_bytes());
    s.extend_from_slice(&[0, 0]);
    s.extend_from_slice(data);
    let mut c = l4_checksum(src, dst, 17, &s);
    if c == 0 {
        c = 0xFFFF;
    }
    s[6..8].copy_from_slice(&c.to_be_bytes());
    s
}

fn tcp_segment(t: &Seg) -> Vec<u8> {
    let opt_len = if t.mss.is_some() { 4 } else { 0 };
    let mut s = Vec::with_capacity(20 + opt_len + t.data.len());
    s.extend_from_slice(&t.sport.to_be_bytes());
    s.extend_from_slice(&t.dport.to_be_bytes());
    s.extend_from_slice(&t.seq.to_be_bytes());
    s.extend_from_slice(&t.ack.to_be_bytes());
    s.push((((20 + opt_len) / 4) as u8) << 4);
    s.push(t.flags);
    s.extend_from_slice(&t.wnd.to_be_bytes());
    s.extend_from_slice(&[0, 0, 0, 0]);
    if let Some(m) = t.mss {
        s.extend_from_slice(&[2, 4]);
        s.extend_from_slice(&m.to_be_bytes());
    }
    s.extend_from_slice(t.data);
    let c = l4_checksum(t.src, t.dst, 6, &s);
    s[16..18].copy_from_slice(&c.to_be_bytes());
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    const GMAC: [u8; 6] = [0x52, 0x54, 0, 0x12, 0x34, 0x56];

    fn guest_eth(payload: &[u8], ethertype: u16) -> Vec<u8> {
        let mut f = Vec::new();
        f.extend_from_slice(&GATEWAY_MAC);
        f.extend_from_slice(&GMAC);
        f.extend_from_slice(&ethertype.to_be_bytes());
        f.extend_from_slice(payload);
        f
    }

    fn guest_tcp(
        n: &mut Nat,
        dst: Ipv4Addr,
        sport: u16,
        dport: u16,
        seq: u32,
        ack: u32,
        flags: u8,
        data: &[u8],
    ) {
        let s = tcp_segment(&Seg {
            src: GUEST_IP,
            dst,
            sport,
            dport,
            seq,
            ack,
            flags,
            wnd: 8192,
            mss: if flags & TCP_SYN != 0 {
                Some(1460)
            } else {
                None
            },
            data,
        });
        let p = ipv4_packet(1, GUEST_IP, dst, 6, &s);
        n.input(&guest_eth(&p, 0x0800));
    }

    /// Wait for a frame from the NAT, polling.
    fn next(n: &mut Nat) -> Vec<u8> {
        let t = Instant::now();
        loop {
            n.poll();
            if let Some(f) = n.out.pop_front() {
                return f;
            }
            assert!(t.elapsed() < Duration::from_secs(10), "no frame");
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    fn tcp_of(f: &[u8]) -> (u32, u32, u8, Vec<u8>) {
        let ip = &f[14..];
        let ihl = (ip[0] & 15) as usize * 4;
        let total = be16(ip, 2) as usize;
        let t = &ip[ihl..total];
        assert_eq!(l4_checksum(ip_at(ip, 12), ip_at(ip, 16), 6, t), 0);
        let off = (t[12] >> 4) as usize * 4;
        (be32(t, 4), be32(t, 8), t[13], t[off..].to_vec())
    }

    #[test]
    fn arp_and_dhcp() {
        let mut n = Nat::new(GMAC, &[]);
        let mut a = vec![0, 1, 8, 0, 6, 4, 0, 1];
        a.extend_from_slice(&GMAC);
        a.extend_from_slice(&GUEST_IP.octets());
        a.extend_from_slice(&[0; 6]);
        a.extend_from_slice(&GATEWAY_IP.octets());
        let mut f = vec![0xFF; 6];
        f.extend_from_slice(&GMAC);
        f.extend_from_slice(&[8, 6]);
        f.extend_from_slice(&a);
        n.input(&f);
        let r = n.out.pop_front().unwrap();
        assert_eq!(&r[22..28], &GATEWAY_MAC);
        assert_eq!(be16(&r, 20), 2);

        let mut d = vec![0u8; 240];
        d[0] = 1;
        d[4..8].copy_from_slice(&[1, 2, 3, 4]);
        d[28..34].copy_from_slice(&GMAC);
        d[236..240].copy_from_slice(&[0x63, 0x82, 0x53, 0x63]);
        d.extend_from_slice(&[53, 1, 1, 255]);
        let u = udp_segment(Ipv4Addr::UNSPECIFIED, 68, Ipv4Addr::BROADCAST, 67, &d);
        let p = ipv4_packet(1, Ipv4Addr::UNSPECIFIED, Ipv4Addr::BROADCAST, 17, &u);
        n.input(&guest_eth(&p, 0x0800));
        let r = n.out.pop_front().unwrap();
        let ip = &r[14..];
        assert_eq!(checksum(&ip[..20]), 0);
        let bootp = &ip[28..];
        assert_eq!(bootp[0], 2);
        assert_eq!(ip_at(bootp, 16), GUEST_IP);
        assert_eq!(&bootp[240..243], &[53, 1, 2]);
    }

    #[test]
    fn tcp_to_host() {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            let (mut s, _) = l.accept().unwrap();
            let mut buf = [0u8; 5];
            s.read_exact(&mut buf).unwrap();
            assert_eq!(&buf, b"hello");
            let big: Vec<u8> = (0..5000u32).map(|i| i as u8).collect();
            s.write_all(&big).unwrap();
        });
        let mut n = Nat::new(GMAC, &[]);
        guest_tcp(&mut n, GATEWAY_IP, 1025, port, 1000, 0, TCP_SYN, &[]);
        let (isn, ack, fl, _) = tcp_of(&next(&mut n));
        assert_eq!(fl, TCP_SYN | TCP_ACK);
        assert_eq!(ack, 1001);
        guest_tcp(&mut n, GATEWAY_IP, 1025, port, 1001, isn + 1, TCP_ACK, &[]);
        guest_tcp(
            &mut n,
            GATEWAY_IP,
            1025,
            port,
            1001,
            isn + 1,
            TCP_ACK | TCP_PSH,
            b"hello",
        );
        let (_, ack, _, _) = tcp_of(&next(&mut n));
        assert_eq!(ack, 1006);
        let mut got = Vec::new();
        let mut fin = false;
        let mut expect = isn + 1;
        while !fin {
            let (seq, _, fl, data) = tcp_of(&next(&mut n));
            assert_eq!(seq, expect);
            expect = expect.wrapping_add(data.len() as u32);
            got.extend_from_slice(&data);
            if fl & TCP_FIN != 0 {
                fin = true;
                expect += 1;
            }
            guest_tcp(&mut n, GATEWAY_IP, 1025, port, 1006, expect, TCP_ACK, &[]);
        }
        assert_eq!(got.len(), 5000);
        assert!(got.iter().enumerate().all(|(i, &b)| b == i as u8));
        guest_tcp(
            &mut n,
            GATEWAY_IP,
            1025,
            port,
            1006,
            expect,
            TCP_ACK | TCP_FIN,
            &[],
        );
        let (_, ack, _, _) = tcp_of(&next(&mut n));
        assert_eq!(ack, 1007);
        n.poll();
        assert!(n.tcp.is_empty());
        server.join().unwrap();
    }

    #[test]
    fn refused_connection_resets() {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        drop(l);
        let mut n = Nat::new(GMAC, &[]);
        guest_tcp(&mut n, GATEWAY_IP, 1026, port, 5, 0, TCP_SYN, &[]);
        let (_, ack, fl, _) = tcp_of(&next(&mut n));
        assert_eq!(fl, TCP_RST | TCP_ACK);
        assert_eq!(ack, 6);
    }

    #[test]
    fn dns_localhost() {
        let mut n = Nat::new(GMAC, &[]);
        let mut q = vec![0x12, 0x34, 1, 0, 0, 1, 0, 0, 0, 0, 0, 0];
        q.extend_from_slice(b"\x09localhost\x00\x00\x01\x00\x01");
        let u = udp_segment(GUEST_IP, 3000, DNS_IP, 53, &q);
        let p = ipv4_packet(1, GUEST_IP, DNS_IP, 17, &u);
        n.input(&guest_eth(&p, 0x0800));
        let r = next(&mut n);
        let d = &r[14 + 28..];
        assert_eq!(&d[0..2], &[0x12, 0x34]);
        assert!(d[2] & 0x80 != 0);
        assert!(be16(d, 6) >= 1);
        assert_eq!(&d[d.len() - 4..], &[127, 0, 0, 1]);
    }

    #[test]
    fn udp_echo() {
        let s = UdpSocket::bind("127.0.0.1:0").unwrap();
        let port = s.local_addr().unwrap().port();
        let t = std::thread::spawn(move || {
            let mut b = [0u8; 64];
            let (n, a) = s.recv_from(&mut b).unwrap();
            s.send_to(&b[..n], a).unwrap();
        });
        let mut n = Nat::new(GMAC, &[]);
        let u = udp_segment(GUEST_IP, 4000, GATEWAY_IP, port, b"ping");
        let p = ipv4_packet(1, GUEST_IP, GATEWAY_IP, 17, &u);
        n.input(&guest_eth(&p, 0x0800));
        let r = next(&mut n);
        assert_eq!(ip_at(&r, 14 + 12), GATEWAY_IP);
        assert_eq!(&r[14 + 28..], b"ping");
        t.join().unwrap();
    }
}
