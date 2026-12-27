//! The network service's backend over one NIC (ADR-0431): `net_stack` fed
//! from the driver's rings, polled by the desktop's loop on the boot CPU.
//! No interrupt is used; the clock wakes that loop 100 times a second.

use wolfos_model::net_service::{Backend, Error, Network, Phase};

use crate::entropy::Generator;
use crate::net::{self, Ipv4Addr, Mac};
use crate::net_stack::{self, Failure, Stack};
use crate::nic::{Nic, TX_BUFFERS};
use crate::{hpet_clock, serial};

/// Frames taken in one poll, so that a flood cannot stop the desktop.
const RECEIVE_BUDGET: usize = 32;
/// How long `stop` lets connections say goodbye.
const STOP_MS: u64 = 1000;
/// And how long it takes to send resets for those that did not.
const RESET_MS: u64 = 100;

/// Too large for a kernel stack.
static mut STACK: Stack = Stack::new();

struct Online<'a, N: Nic> {
    nic: &'a mut N,
    stack: &'a mut Stack,
    random: &'a mut Generator,
    /// The clock at the last poll, and the number drawn for its second.
    now: u64,
    spread: u32,
    /// Why the device is no longer used.
    fault: Option<&'static str>,
}

fn error(failure: Failure) -> Error {
    match failure {
        Failure::NoName => Error::NoName,
        Failure::NoAnswer | Failure::TimedOut => Error::TimedOut,
        Failure::Offline => Error::Offline,
        Failure::Unreachable => Error::Unreachable,
        Failure::Reset => Error::Reset,
        Failure::Busy => Error::Busy,
    }
}

impl<N: Nic> Online<'_, N> {
    fn send(&mut self, frame: &[u8]) -> Result<(), &'static str> {
        self.nic.send(|out| {
            out.get_mut(..frame.len()).ok_or(net::Error::NoRoom)?.copy_from_slice(frame);
            Ok(frame.len())
        })
    }

    fn step(&mut self) -> Result<(), &'static str> {
        let now = hpet_clock::now_ms().ok_or("network_clock_stopped")?;
        if now / 1000 != self.now / 1000 {
            self.spread = self.random.u32().map_err(|_| "entropy_failed")?;
        }
        self.now = now;
        let (link, address) = (self.stack.link(), self.stack.lease().map(|lease| lease.address));
        if let Some(up) = self.nic.link_up() {
            self.stack.set_link(up);
        }
        let (mut frame, mut out) = ([0; net::ETH_MAX_FRAME], [0; net::ETH_MAX_FRAME]);
        self.nic.reclaim()?;
        for _ in 0..RECEIVE_BUDGET {
            let Some(length) = self.nic.receive(&mut frame)? else { break };
            if !self.stack.link() {
                continue;
            }
            if let Some(length) = self.stack.input(now, &frame[..length], &mut out) {
                self.send(&out[..length])?;
            }
        }
        while self.nic.in_flight() < TX_BUFFERS {
            let Some(length) = self.stack.output(now, self.spread, &mut out) else { break };
            self.send(&out[..length])?;
        }
        if self.stack.link() != link {
            serial::write_fmt(format_args!("WOLFOS_NET_LINK up={}\n", u8::from(!link)));
        }
        let lease = self.stack.lease();
        if lease.map(|lease| lease.address) != address {
            match lease {
                Some(lease) => serial::write_fmt(format_args!(
                    "WOLFOS_NET_ONLINE address={} seconds={}\n", Dotted(lease.address), lease.seconds
                )),
                None => serial::write_line("WOLFOS_NET_OFFLINE"),
            }
        }
        Ok(())
    }

    fn working(&self) -> Result<(), Error> {
        if self.fault.is_none() { Ok(()) } else { Err(Error::NoDevice) }
    }
}

struct Dotted(Ipv4Addr);
impl core::fmt::Display for Dotted {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        let [a, b, c, d] = self.0.0;
        write!(f, "{a}.{b}.{c}.{d}")
    }
}

impl<N: Nic> Backend for Online<'_, N> {
    fn network(&self) -> Network {
        if self.fault.is_some() {
            return Network::default();
        }
        let link = self.stack.link();
        let lease = self.stack.lease().filter(|_| link);
        Network {
            device: true,
            link,
            address: lease.map(|lease| lease.address.0),
            gateway: lease.and_then(|lease| lease.router).map(|ip| ip.0),
            dns: lease.and_then(|lease| lease.dns).map(|ip| ip.0),
        }
    }

    fn poll(&mut self) {
        if self.fault.is_none()
            && let Err(why) = self.step()
        {
            self.fault = Some(why);
            serial::write_fmt(format_args!("WOLFOS_NET_DEVICE_FAILED reason={why}\n"));
        }
    }

    fn connect(&mut self, host: &str, port: u16) -> Result<usize, Error> {
        self.working()?;
        let mut draw = || self.random.u32().map_err(|_| Error::Io);
        let random = [draw()?, draw()?];
        self.stack.connect(self.now, host, port, random).map_err(error)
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
pub(crate) fn run<N: Nic>(
    nic: &mut N,
    mac: Mac,
    random: &mut Generator,
    desktop: impl FnOnce(&mut dyn Backend) -> Result<(), &'static str>,
) -> Result<(), &'static str> {
    // SAFETY: boot CPU only, called once; nothing else names STACK.
    let stack = unsafe { &mut *(&raw mut STACK) };
    stack.start(mac, random.u32().map_err(|_| "entropy_failed")?);
    let now = hpet_clock::now_ms().ok_or("network_clock_stopped")?;
    let mut online = Online { nic, stack, random, now, spread: 0, fault: None };
    desktop(&mut online)?;
    if let Some(why) = online.fault {
        return Err(why);
    }
    let counts = online.stack.counts;
    serial::write_fmt(format_args!(
        "WOLFOS_NET_DESKTOP_OK received={} sent={} dropped={} refused={} leases={} links_lost={}\n",
        counts.received, counts.sent, counts.dropped, counts.refused, counts.leases, counts.links_lost,
    ));
    Ok(())
}
