//! Printing over the network without a driver (ADR-0586): the Internet Printing Protocol
//! (RFC 8010, RFC 8011) as printers speak it since "IPP Everywhere", over plain HTTP.
//!
//! `message` reads and writes what is asked and answered, `http` what it comes in, `media`
//! knows sheets, and `relay` stands between programs for Linux, which speak to CUPS, and the
//! printers. Nothing here opens a file or a connection: who uses it does.
#![no_std]

extern crate alloc;

pub mod http;
pub mod media;
pub mod message;
pub mod ppd;
pub mod printer;
pub mod relay;
#[cfg(test)]
mod tests;
