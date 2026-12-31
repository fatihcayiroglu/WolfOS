//! The network service's backend over one NIC (ADR-0431): `net_stack` fed
//! from the driver's rings, polled by the desktop's loop on the boot CPU.
//! The clock wakes that loop 100 times a second; while the device's own
//! interrupt does (ADR-0508) and the stack waits for nothing but frames, once.

use wolfos_model::net_policy::{Mask, Policy};
use wolfos_model::net_service::{Address, Backend, Error, Kind, Network, Phase};

use crate::entropy::Generator;
use crate::net::{self, IpAddr, Ipv4Addr, Ipv6Addr, Mac};
use crate::net_stack::{self, Buffers, Failure, Stack};
use crate::nic::{Nic, TX_BUFFERS};
use crate::{hpet_clock, serial};

/// Frames taken in one poll, so that a flood cannot stop the desktop.
const RECEIVE_BUDGET: usize = 32;
/// So long after the link came up the stack's own steps are not kept waiting:
/// it asks for addresses and tries them out.
const SETTLING_MS: u64 = 10_000;
/// How long `stop` lets connections say goodbye.
const STOP_MS: u64 = 1000;
/// And how long it takes to send resets for those that did not.
const RESET_MS: u64 = 100;

/// Too large for a kernel stack.
static mut STACK: Stack = Stack::new();
static mut BUFFERS: Buffers = Buffers::new();

struct Online<'a, N: Nic> {
    nic: &'a mut N,
    stack: &'a mut Stack,
    random: &'a mut Generator,
    /// The clock at the last poll, and the number drawn for its second.
    now: u64,
    spread: u32,
    /// The user switched the network off: for the stack, no cable.
    off: bool,
    /// Why the device is no longer used.
    fault: Option<&'static str>,
    /// The last poll ended at its budget, and no more than frames may be
    /// waited for from this time on.
    more: bool,
    /// Bytes of the frames that came and went.
    moved: (u64, u64),
    settled: u64,
    /// How many frames came.
    news: u64,
}

fn error(failure: Failure) -> Error {
    match failure {
        Failure::NoName => Error::NoName,
        Failure::NoAnswer | Failure::TimedOut => Error::TimedOut,
        Failure::Offline => Error::Offline,
        Failure::Unreachable => Error::Unreachable,
        Failure::Reset => Error::Reset,
        Failure::Busy => Error::Busy,
        Failure::Blocked => Error::Denied,
    }
}

fn kind(kind: Kind) -> net_stack::Kind {
    match kind {
        Kind::Stream => net_stack::Kind::Stream,
        Kind::Datagram => net_stack::Kind::Datagram,
    }
}

fn address((ip, port): net_stack::End) -> Address {
    match ip {
        IpAddr::V4(ip) => Address::V4(ip.0, port),
        IpAddr::V6(ip) => Address::V6(ip.0, port),
    }
}

impl<N: Nic> Online<'_, N> {
    /// New random numbers for those used.
    fn fill(&mut self) -> Result<(), &'static str> {
        for _ in 0..self.stack.wants_random() {
            let mut half = || self.random.u32().map(u64::from).map_err(|_| "entropy_failed");
            let random = half()? << 32 | half()?;
            self.stack.give_random(random);
        }
        Ok(())
    }

    fn send(&mut self, frame: &[u8]) -> Result<(), &'static str> {
        self.nic.send(|out| {
            out.get_mut(..frame.len()).ok_or(net::Error::NoRoom)?.copy_from_slice(frame);
            Ok(frame.len())
        })?;
        self.moved.1 += frame.len() as u64;
        Ok(())
    }

    fn step(&mut self) -> Result<(), &'static str> {
        let now = hpet_clock::now_ms().ok_or("network_clock_stopped")?;
        if now / 1000 != self.now / 1000 {
            self.spread = self.random.u32().map_err(|_| "entropy_failed")?;
        }
        self.now = now;
        self.fill()?;
        #[cfg(protected_desktop)]
        if let Some(mac) = self.nic.moved() {
            let number = self.random.u32().map_err(|_| "entropy_failed")?;
            if self.stack.link() {
                serial::write_line("WOLFOS_NET_LINK up=0");
            }
            self.stack.reopen(now, mac, number);
        }
        let (link, address) = (self.stack.link(), self.stack.lease().map(|lease| lease.address));
        let global = self.stack.six().global();
        if let Some(up) = self.nic.link_up() {
            self.stack.set_link(now, up && !self.off);
        }
        let (mut frame, mut out) = ([0; net::ETH_MAX_FRAME], [0; net::ETH_MAX_FRAME]);
        self.nic.look();
        self.nic.reclaim()?;
        let mut came = 0;
        while came < RECEIVE_BUDGET {
            let Some(length) = self.nic.receive(&mut frame)? else { break };
            came += 1;
            self.moved.0 += length as u64;
            if !self.stack.link() {
                continue;
            }
            if let Some(length) = self.stack.input(now, &frame[..length], &mut out) {
                self.send(&out[..length])?;
            }
        }
        self.nic.looked(came != 0);
        self.news += came as u64;
        self.more = came == RECEIVE_BUDGET;
        while self.nic.in_flight() < TX_BUFFERS {
            let Some(length) = self.stack.output(now, self.spread, &mut out) else { break };
            self.send(&out[..length])?;
        }
        if self.stack.link() != link {
            self.settled = now + SETTLING_MS;
            serial::write_fmt(format_args!("WOLFOS_NET_LINK up={}\n", u8::from(!link)));
        }
        let lease = self.stack.lease();
        if lease.map(|lease| lease.address) != address {
            match lease {
                Some(lease) => serial::write_fmt(format_args!(
                    "WOLFOS_NET_ONLINE address={} seconds={}\n", lease.address, lease.seconds
                )),
                None => serial::write_line("WOLFOS_NET_OFFLINE"),
            }
        }
        if self.stack.six().global() != global {
            match self.stack.six().global() {
                Some(ip) => serial::write_fmt(format_args!("WOLFOS_NET_ONLINE6 address={ip}\n")),
                None => serial::write_line("WOLFOS_NET_OFFLINE6"),
            }
        }
        Ok(())
    }

    fn working(&self) -> Result<(), Error> {
        if self.fault.is_none() && self.nic.present() { Ok(()) } else { Err(Error::NoDevice) }
    }
}

impl<N: Nic> Backend for Online<'_, N> {
    fn network(&self) -> Network {
        if self.working().is_err() {
            return Network::default();
        }
        let link = self.stack.link();
        let lease = self.stack.lease().filter(|_| link);
        let six = self.stack.six();
        let address6 = six.global().filter(|_| link);
        let dns6 = self.stack.servers().find_map(|ip| if let IpAddr::V6(ip) = ip { Some(ip.0) } else { None });
        Network {
            device: true,
            moved: self.moved,
            link,
            address: lease.map(|lease| lease.address.0),
            gateway: lease.and_then(|lease| lease.router).map(|ip| ip.0),
            dns: lease.and_then(|lease| lease.dns).map(|ip| ip.0),
            address6: address6.map(|ip| ip.0),
            gateway6: address6.and_then(|_| six.router()).map(|ip| ip.0),
            dns6: dns6.filter(|_| address6.is_some()),
        }
    }

    fn news(&self) -> u64 {
        self.news
    }

    fn poll(&mut self) {
        if self.fault.is_none()
            && let Err(why) = self.step()
        {
            self.fault = Some(why);
            serial::write_fmt(format_args!("WOLFOS_NET_DEVICE_FAILED reason={why}\n"));
        }
    }

    fn polled(&self) -> bool {
        let rests = self.nic.tells() && !self.more && self.now >= self.settled && !self.stack.hurries(self.now);
        self.fault.is_none() && !rests
    }

    fn decide(&mut self, policy: &Policy, mask: &dyn Fn(usize) -> Option<Mask>) {
        self.stack.set_filters(policy.filters(), mask);
        if !self.off && policy.off {
            // The last words of what was open; then silence.
            self.stack.hush();
            self.poll();
        }
        self.off = policy.off;
    }

    fn connect(&mut self, mask: Mask, to: Kind, host: &str, port: u16) -> Result<usize, Error> {
        self.working()?;
        self.fill().map_err(|_| Error::Io)?;
        self.stack.connect(self.now, mask, kind(to), host, port).map_err(error)
    }

    fn listen(&mut self, mask: Mask, of: Kind, port: u16, all: bool) -> Result<usize, Error> {
        self.working()?;
        self.stack.listen(mask, kind(of), port, all).map_err(error)
    }

    fn accept(&mut self, listener: usize) -> Result<Option<(usize, Address)>, Error> {
        self.working()?;
        let caller = self.stack.accept(listener).map_err(error)?;
        Ok(caller.and_then(|at| Some((at, address(self.stack.partner(at)?)))))
    }

    fn send_to(&mut self, socket: usize, to: Address, data: &[u8]) -> Result<usize, Error> {
        self.working()?;
        let to = match to {
            Address::V4(ip, port) => (IpAddr::V4(Ipv4Addr(ip)), port),
            Address::V6(ip, port) => (IpAddr::V6(Ipv6Addr(ip)), port),
        };
        self.stack.send_to(socket, to, data).map_err(error)
    }

    fn peek_from(&self, socket: usize, data: &mut [u8]) -> Result<Option<(Address, usize)>, Error> {
        self.working()?;
        let Some((from, letter)) = self.stack.letter(socket) else { return Ok(None) };
        data.get_mut(..letter.len()).ok_or(Error::Invalid)?.copy_from_slice(letter);
        Ok(Some((address(from), letter.len())))
    }

    fn other(&self, connection: usize, n: usize) -> Result<Option<Address>, Error> {
        self.phase(connection)?;
        Ok(self.stack.known_as(connection, n).map(address))
    }

    fn own(&self, connection: usize) -> Result<Option<Address>, Error> {
        self.phase(connection)?;
        Ok(self.stack.own(connection).map(address))
    }

    fn phase(&self, connection: usize) -> Result<Phase, Error> {
        self.working()?;
        match self.stack.phase(connection).map_err(error)? {
            net_stack::Phase::Connecting => Ok(Phase::Connecting),
            net_stack::Phase::Open => Ok(Phase::Open),
            net_stack::Phase::Finished => Ok(Phase::Finished),
        }
    }

    fn unsent(&self, connection: usize) -> usize {
        self.stack.unsent(connection)
    }

    fn send(&mut self, connection: usize, data: &[u8]) -> Result<usize, Error> {
        self.working()?;
        self.stack.send(connection, data).map_err(error)
    }

    fn peek(&self, connection: usize, data: &mut [u8]) -> Result<usize, Error> {
        let received = self.stack.received(connection);
        if received.is_empty() {
            self.phase(connection)?;
        }
        let length = received.len().min(data.len());
        data[..length].copy_from_slice(&received[..length]);
        Ok(length)
    }

    fn consume(&mut self, connection: usize, bytes: usize) {
        self.stack.consume(connection, bytes);
    }

    fn finish(&mut self, connection: usize) -> Result<(), Error> {
        self.phase(connection)?;
        self.stack.finish(connection);
        Ok(())
    }

    fn close(&mut self, connection: usize) {
        self.stack.close(self.now, connection);
    }

    fn reset(&mut self, connection: usize) {
        self.stack.reset(connection);
    }

    fn stop(&mut self) {
        let start = self.now;
        while self.fault.is_none() && self.now - start < STOP_MS && self.stack.busy() {
            self.poll();
            core::hint::spin_loop();
        }
        // Whoever did not answer in that time is told that it is over.
        self.stack.reset_all();
        let start = self.now;
        while self.fault.is_none() && self.now - start < RESET_MS && self.stack.refusing() {
            self.poll();
            core::hint::spin_loop();
        }
    }
}

/// `desktop`, which runs until `halt`, with `nic` behind its network service.
/// Without an address there is no device yet.
pub(crate) fn run<N: Nic>(
    nic: &mut N,
    mac: Option<Mac>,
    random: &mut Generator,
    desktop: impl FnOnce(&mut dyn Backend) -> Result<(), &'static str>,
) -> Result<(), &'static str> {
    // SAFETY: boot CPU only, one call after the other; nothing else names it.
    let stack = unsafe { &mut *(&raw mut STACK) };
    let now = hpet_clock::now_ms().ok_or("network_clock_stopped")?;
    let number = random.u32().map_err(|_| "entropy_failed")?;
    #[cfg(protected_desktop)]
    static STARTED: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);
    #[cfg(protected_desktop)]
    let again = STARTED.swap(true, core::sync::atomic::Ordering::Relaxed);
    #[cfg(not(protected_desktop))]
    let again = false;
    if again {
        #[cfg(protected_desktop)]
        stack.reopen(now, mac.unwrap_or(stack.mac()), number);
    } else {
        // SAFETY: as above, and only the first call takes them.
        stack.start(mac.unwrap_or(Mac([0; 6])), number, unsafe { &mut *(&raw mut BUFFERS) });
    }
    let mut online = Online { nic, stack, random, now, spread: 0, off: false, fault: None, more: false, settled: now + SETTLING_MS, news: 0, moved: (0, 0) };
    desktop(&mut online)?;
    if let Some(why) = online.fault {
        return Err(why);
    }
    let counts = online.stack.counts;
    if !online.nic.present() && counts.sent == 0 {
        return Ok(());
    }
    serial::write_fmt(format_args!(
        "WOLFOS_NET_DESKTOP_OK received={} sent={} dropped={} refused={} leases={} links_lost={}\n",
        counts.received, counts.sent, counts.dropped, counts.refused, counts.leases, counts.links_lost,
    ));
    Ok(())
}
