//! The built-in network device, if there is one, and what is plugged into USB
//! (ADR-0548), as one device for the network service. What was plugged in goes
//! first while its cable is in: someone put it there for that.

use crate::net::{self, Mac};
use crate::nic::Nic;
use crate::usb_host::network::{self as usb, Plugged};

/// No built-in device.
pub(crate) struct Nothing;

impl Nic for Nothing {
    fn send(&mut self, _: impl FnOnce(&mut [u8]) -> Result<usize, net::Error>) -> Result<(), &'static str> {
        Ok(())
    }
    fn receive(&mut self, _: &mut [u8; net::ETH_MAX_FRAME]) -> Result<Option<usize>, &'static str> {
        Ok(None)
    }
    fn reclaim(&mut self) -> Result<(), &'static str> {
        Ok(())
    }
    fn in_flight(&self) -> usize {
        0
    }
    fn link_up(&self) -> Option<bool> {
        Some(false)
    }
    fn tells(&self) -> bool {
        true
    }
    fn present(&self) -> bool {
        false
    }
}

pub(crate) struct Route<'a, N: Nic> {
    built_in: &'a mut N,
    address: Option<Mac>,
    /// What frames go over now, if that is not the built-in one.
    usb: Option<Plugged>,
}

impl<'a, N: Nic> Route<'a, N> {
    pub(crate) fn new(built_in: &'a mut N, address: Option<Mac>) -> Self {
        Self { built_in, address, usb: None }
    }
}

/// Whether `plugged` is to be used instead of a built-in device.
fn goes_first(plugged: Plugged, built_in: bool, up: bool) -> bool {
    plugged.cable || !built_in || !up
}

impl<N: Nic> Nic for Route<'_, N> {
    fn send(&mut self, build: impl FnOnce(&mut [u8]) -> Result<usize, net::Error>) -> Result<(), &'static str> {
        if self.usb.is_none() {
            return self.built_in.send(build);
        }
        let mut frame = [0; net::ETH_MAX_FRAME];
        let length = build(&mut frame).map_err(|_| "tx_build")?;
        // One that is lost is sent again by whoever misses it.
        usb::send(&frame[..length]);
        Ok(())
    }

    fn receive(&mut self, frame: &mut [u8; net::ETH_MAX_FRAME]) -> Result<Option<usize>, &'static str> {
        if self.usb.is_none() { self.built_in.receive(frame) } else { Ok(usb::receive(frame)) }
    }

    fn reclaim(&mut self) -> Result<(), &'static str> {
        self.built_in.reclaim()
    }

    fn in_flight(&self) -> usize {
        if self.usb.is_none() { self.built_in.in_flight() } else { usb::in_flight() }
    }

    fn link_up(&self) -> Option<bool> {
        self.usb.map_or_else(|| self.built_in.link_up(), |usb| Some(usb.cable))
    }

    fn look(&mut self) {
        self.built_in.look();
        // What the controller has for us, before it is asked for.
        crate::usb_host::poll();
    }

    fn looked(&mut self, found: bool) {
        self.built_in.looked(found && self.usb.is_none());
    }

    fn tells(&self) -> bool {
        self.built_in.tells() && (self.usb.is_none() || usb::tells())
    }

    fn present(&self) -> bool {
        self.usb.is_some() || self.built_in.present()
    }

    fn moved(&mut self) -> Option<Mac> {
        let now = usb::plugged().filter(|&plugged| goes_first(plugged, self.address.is_some(), self.built_in.link_up() == Some(true)));
        let before = core::mem::replace(&mut self.usb, now);
        if before.map(|usb| usb.count) == now.map(|usb| usb.count) {
            return None;
        }
        // What comes in for the built-in one meanwhile is of no use later.
        let mut frame = [0; net::ETH_MAX_FRAME];
        while now.is_none() && matches!(self.built_in.receive(&mut frame), Ok(Some(_))) {}
        now.map_or(self.address, |usb| Some(Mac(usb.address)))
    }
}
