//! Fusion's own address on the mesh, in userspace: IP packets from the tunnel go into smoltcp (0BSD), which answers
//! pings and takes TCP connections on the served ports; each connection is carried to the same port on this
//! machine's loopback, where Fusion's web app and API listen. No TUN device, no root, nothing for the user to set up.

use std::collections::VecDeque;
use std::io::{ErrorKind, Read, Write};
use std::net::{Ipv4Addr, Ipv6Addr, Shutdown, SocketAddr, TcpStream};
use std::time::Duration;

use smoltcp::iface::{Config, Interface, SocketHandle, SocketSet};
use smoltcp::phy::{Device, DeviceCapabilities, Medium, RxToken, TxToken};
use smoltcp::socket::tcp;
use smoltcp::time::Instant;
use smoltcp::wire::{HardwareAddress, IpAddress, IpCidr, Ipv4Address, Ipv6Address};

/// The mesh's MTU (what Fusion's configs give devices).
pub const MTU: usize = 1300;
/// Listening sockets kept open per port, so a browser's parallel connections each find one.
const LISTENERS: usize = 6;
const BUFFER: usize = 64 * 1024;

/// Packets in and out of the stack.
#[derive(Default)]
struct Queue {
    rx: VecDeque<Vec<u8>>,
    tx: VecDeque<Vec<u8>>,
}

struct Rx(Vec<u8>);
struct Tx<'a>(&'a mut VecDeque<Vec<u8>>);

impl RxToken for Rx {
    fn consume<R, F: FnOnce(&[u8]) -> R>(self, f: F) -> R {
        f(&self.0)
    }
}

impl TxToken for Tx<'_> {
    fn consume<R, F: FnOnce(&mut [u8]) -> R>(self, len: usize, f: F) -> R {
        let mut b = vec![0u8; len];
        let r = f(&mut b);
        self.0.push_back(b);
        r
    }
}

impl Device for Queue {
    type RxToken<'a> = Rx;
    type TxToken<'a> = Tx<'a>;

    fn receive(&mut self, _: Instant) -> Option<(Rx, Tx<'_>)> {
        let p = self.rx.pop_front()?;
        Some((Rx(p), Tx(&mut self.tx)))
    }

    fn transmit(&mut self, _: Instant) -> Option<Tx<'_>> {
        Some(Tx(&mut self.tx))
    }

    fn capabilities(&self) -> DeviceCapabilities {
        let mut c = DeviceCapabilities::default();
        c.medium = Medium::Ip;
        c.max_transmission_unit = MTU;
        c
    }
}

/// A connection from a device carried to loopback, or one this machine opened to a peer (`Stack::open`).
struct Carried {
    socket: SocketHandle,
    local: Option<TcpStream>,
    /// Bytes read from loopback not yet taken by the tunnel side.
    pending: Vec<u8>,
    local_done: bool,
    /// An opened connection's caller, told once it's up or has failed.
    opened: Option<std::sync::mpsc::Sender<std::io::Result<()>>>,
}

pub struct Stack {
    iface: Interface,
    device: Queue,
    sockets: SocketSet<'static>,
    ports: Vec<u16>,
    listening: Vec<(u16, SocketHandle)>,
    carried: Vec<Carried>,
    started: std::time::Instant,
}

fn tcp_socket() -> tcp::Socket<'static> {
    let mut s = tcp::Socket::new(
        tcp::SocketBuffer::new(vec![0; BUFFER]),
        tcp::SocketBuffer::new(vec![0; BUFFER]),
    );
    s.set_timeout(Some(smoltcp::time::Duration::from_secs(120)));
    s.set_keep_alive(Some(smoltcp::time::Duration::from_secs(30)));
    s
}

impl Stack {
    /// The stack at `address` in a network of `prefix` bits serving `ports`.
    pub fn new(address: Ipv4Addr, prefix: u8, ports: Vec<u16>) -> Stack {
        let mut device = Queue::default();
        let mut config = Config::new(HardwareAddress::Ip);
        let mut seed = [0u8; 8];
        let _ = getrandom::fill(&mut seed);
        config.random_seed = u64::from_le_bytes(seed);
        let started = std::time::Instant::now();
        let mut iface = Interface::new(config, &mut device, Instant::from_millis(0));
        iface.update_ip_addrs(|addrs| {
            let o = address.octets();
            let _ = addrs.push(IpCidr::new(
                IpAddress::Ipv4(Ipv4Address::new(o[0], o[1], o[2], o[3])),
                prefix,
            ));
        });
        let mut s = Stack {
            iface,
            device,
            sockets: SocketSet::new(vec![]),
            ports,
            listening: Vec::new(),
            carried: Vec::new(),
            started,
        };
        s.listen();
        s
    }

    /// The IPv6 address it's at too (ADR-168), or none.
    pub fn set_six(&mut self, six: Option<(Ipv6Addr, u8)>) {
        self.iface.update_ip_addrs(|addrs| {
            addrs.retain(|a| matches!(a.address(), IpAddress::Ipv4(_)));
            if let Some((a, bits)) = six {
                let _ = addrs.push(IpCidr::new(
                    IpAddress::Ipv6(Ipv6Address::from(a.octets())),
                    bits,
                ));
            }
        });
    }

    fn now(&self) -> Instant {
        Instant::from_millis(self.started.elapsed().as_millis() as i64)
    }

    /// Keeps `LISTENERS` sockets listening on each port; a socket that took a connection is carried to loopback.
    fn listen(&mut self) {
        let mut still = Vec::new();
        for (port, h) in std::mem::take(&mut self.listening) {
            let s = self.sockets.get_mut::<tcp::Socket>(h);
            if s.is_listening() {
                still.push((port, h));
            } else {
                let local = TcpStream::connect_timeout(
                    &SocketAddr::from((Ipv4Addr::LOCALHOST, port)),
                    Duration::from_secs(2),
                )
                .ok()
                .and_then(|t| t.set_nonblocking(true).ok().map(|_| t));
                if local.is_none() {
                    s.abort();
                }
                let _ = local.as_ref().map(|t| t.set_nodelay(true));
                self.carried.push(Carried {
                    socket: h,
                    local_done: local.is_none(),
                    local,
                    pending: Vec::new(),
                    opened: None,
                });
            }
        }
        self.listening = still;
        for &port in &self.ports {
            let have = self.listening.iter().filter(|(p, _)| *p == port).count();
            for _ in have..LISTENERS {
                let mut s = tcp_socket();
                if s.listen(port).is_ok() {
                    let h = self.sockets.add(s);
                    self.listening.push((port, h));
                }
            }
        }
    }

    /// Opens a TCP connection from this machine's mesh address to `to:port` and carries it to `local` (the dial
    /// API's end of a loopback pair); `opened` hears whether it came up.
    pub fn open(
        &mut self,
        local: TcpStream,
        to: Ipv4Addr,
        port: u16,
        opened: std::sync::mpsc::Sender<std::io::Result<()>>,
    ) {
        let mut s = tcp_socket();
        let mut b = [0u8; 2];
        let _ = getrandom::fill(&mut b);
        let from = 49152 + (u16::from_le_bytes(b) % 16384);
        let o = to.octets();
        let remote = (
            IpAddress::Ipv4(Ipv4Address::new(o[0], o[1], o[2], o[3])),
            port,
        );
        if let Err(e) = s.connect(self.iface.context(), remote, from) {
            let _ = opened.send(Err(std::io::Error::other(format!(
                "can't open {to}:{port}: {e}"
            ))));
            return;
        }
        let _ = local.set_nonblocking(true);
        let _ = local.set_nodelay(true);
        let h = self.sockets.add(s);
        self.carried.push(Carried {
            socket: h,
            local: Some(local),
            pending: Vec::new(),
            local_done: false,
            opened: Some(opened),
        });
    }

    /// An IP packet that came through the tunnel.
    pub fn input(&mut self, packet: Vec<u8>) {
        self.device.rx.push_back(packet);
    }

    /// Runs the stack and the loopback connections; returns the packets to send back through the tunnel.
    pub fn poll(&mut self) -> Vec<Vec<u8>> {
        let now = self.now();
        self.iface.poll(now, &mut self.device, &mut self.sockets);
        self.listen();
        self.pump();
        let now = self.now();
        self.iface.poll(now, &mut self.device, &mut self.sockets);
        self.device.tx.drain(..).collect()
    }

    /// Whether anything is in flight (the caller polls sooner then).
    pub fn busy(&self) -> bool {
        !self.carried.is_empty()
    }

    /// Moves bytes both ways between each tunnel socket and its loopback connection, and ends what has ended.
    fn pump(&mut self) {
        let mut buf = vec![0u8; BUFFER];
        let mut gone = Vec::new();
        for (i, c) in self.carried.iter_mut().enumerate() {
            let s = self.sockets.get_mut::<tcp::Socket>(c.socket);
            if c.opened.is_some() {
                match s.state() {
                    tcp::State::SynSent => continue,
                    tcp::State::Established => {
                        if let Some(o) = c.opened.take() {
                            let _ = o.send(Ok(()));
                        }
                    }
                    _ => {
                        if let Some(o) = c.opened.take() {
                            let _ = o.send(Err(ErrorKind::ConnectionRefused.into()));
                        }
                        c.local_done = true;
                    }
                }
            }
            if let Some(local) = c.local.as_mut() {
                // device -> Fusion
                while s.can_recv() {
                    match s.recv_slice(&mut buf) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => {
                            if write_all_nonblocking(local, &buf[..n]).is_err() {
                                c.local_done = true;
                                break;
                            }
                        }
                    }
                }
                if !s.may_recv() && s.state() != tcp::State::SynReceived {
                    let _ = local.shutdown(Shutdown::Write);
                }
                // Fusion -> device
                if c.pending.is_empty() && !c.local_done {
                    match local.read(&mut buf) {
                        Ok(0) => c.local_done = true,
                        Ok(n) => c.pending.extend_from_slice(&buf[..n]),
                        Err(e) if e.kind() == ErrorKind::WouldBlock => {}
                        Err(_) => c.local_done = true,
                    }
                }
            }
            if !c.pending.is_empty()
                && s.can_send()
                && let Ok(n) = s.send_slice(&c.pending)
            {
                c.pending.drain(..n);
            }
            if c.local_done && c.pending.is_empty() && s.is_open() {
                s.close();
            }
            if s.state() == tcp::State::Closed {
                gone.push(i);
            }
        }
        for i in gone.into_iter().rev() {
            let c = self.carried.remove(i);
            self.sockets.remove(c.socket);
        }
    }
}

/// Writes all of `b` to a non-blocking stream, waiting briefly while it's full.
fn write_all_nonblocking(t: &mut TcpStream, mut b: &[u8]) -> std::io::Result<()> {
    let mut tries = 0;
    while !b.is_empty() {
        match t.write(b) {
            Ok(0) => return Err(ErrorKind::WriteZero.into()),
            Ok(n) => b = &b[n..],
            Err(e) if e.kind() == ErrorKind::WouldBlock && tries < 200 => {
                tries += 1;
                std::thread::sleep(Duration::from_millis(5));
            }
            Err(e) => return Err(e),
        }
    }
    Ok(())
}
