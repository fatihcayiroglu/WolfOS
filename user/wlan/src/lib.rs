//! The part of a Wi-Fi station that needs no radio (ADR-0465): what an access
//! point's beacon offers, which offer is safe enough to take, and the proof
//! of the password with the keys that come of it. It runs in Ring 3, takes
//! bytes and gives bytes, and keeps no list that a stranger could fill.
#![cfg_attr(not(test), no_std)]
#![forbid(unsafe_code)]

pub mod beacon;
pub mod handshake;
pub mod psk;

/// A hardware address.
pub type Mac = [u8; 6];
