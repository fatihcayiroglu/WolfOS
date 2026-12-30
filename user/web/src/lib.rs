//! HTTPS for WolfOS programs (ADR-0462).
//!
//! TLS runs in the program that uses it, in Ring 3: the kernel carries
//! bytes, never a key or a certificate. [`tls`] drives rustls, whose
//! cryptography is ring's, and [`http`] speaks HTTP/1.1 over it.
#![cfg_attr(target_os = "none", no_std)]

extern crate alloc;

pub mod catalog;
pub mod cookies;
pub mod http;
pub mod tls;

/// Whom a connection trusts and which ciphers it takes, from [`tls::Trust`].
pub use rustls::ClientConfig;

#[cfg(target_os = "none")]
mod system;
