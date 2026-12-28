//! WolfOS desktop application "ask" (ADR-0431), in Rust: sends a line to a
//! host's TCP port, or with `-u` a datagram to its UDP port, and prints the
//! line that comes back.
//!
//!     ask [-u] HOST PORT WORDS
//!
//! It waits up to 30 s for `net allow PID` and exits 0, or with the step
//! that went wrong.
#![no_std]
#![no_main]

#[macro_use]
extern crate wolfos;

use wolfos::net::{self, Letters, Stream};

/// Up to a line's end, as text.
fn line(bytes: &[u8]) -> &str {
    let end = bytes.iter().position(|&b| b == b'\n').unwrap_or(bytes.len());
    core::str::from_utf8(&bytes[..end]).unwrap_or("?")
}

/// Send `words` and wait for the answer; datagrams may be lost, so it is
/// tried three times.
fn datagram(host: &str, port: u16, words: &[u8]) -> Result<i32, u64> {
    let mut letters = Letters::connect(host, port)?;
    let mut data = [0; net::DATAGRAM];
    for _ in 0..3 {
        letters.send(words)?;
        if let Some(length) = letters.receive(&mut data, 200)? {
            println!("ask: {}", line(&data[..length]));
            return Ok(0);
        }
    }
    println!("ask: no answer in time");
    Ok(6)
}

fn main(args: wolfos::Args) -> i32 {
    let datagrams = args.get(1) == Some("-u");
    let first = if datagrams { 2 } else { 1 };
    let port = args.get(first + 1).and_then(|port| port.parse::<u16>().ok()).filter(|&port| port != 0);
    let (Some(host), Some(port), Some(_)) = (args.get(first), port, args.get(first + 2)) else {
        println!("ask: ask [-u] HOST PORT WORDS");
        return 2;
    };
    if net::ask("ask", 3000).is_err() {
        println!("ask: not allowed");
        return 3;
    }
    if datagrams {
        let mut words = [0; 256];
        let mut length = 0;
        for n in first + 2..args.len() {
            let end = if n + 1 == args.len() { "\n" } else { " " };
            for part in [args.get(n).unwrap_or("?"), end] {
                let part = &part.as_bytes()[..part.len().min(words.len() - length)];
                words[length..length + part.len()].copy_from_slice(part);
                length += part.len();
            }
        }
        return datagram(host, port, &words[..length]).unwrap_or_else(|why| {
            println!("ask: {}", net::error(why));
            4
        });
    }
    let mut stream = match Stream::open(host, port) {
        Ok(stream) => stream,
        Err(why) => {
            println!("ask: {}", net::error(why));
            return 4;
        }
    };
    for n in first + 2..args.len() {
        let end = if n + 1 == args.len() { "\n" } else { " " };
        for part in [args.get(n).unwrap_or("?"), end] {
            if let Err(why) = stream.write(part.as_bytes()) {
                println!("ask: {}", net::error(why));
                return 5;
            }
        }
    }
    let mut reply = [0u8; 256];
    let mut at = 0;
    while at < reply.len() && !reply[..at].contains(&b'\n') {
        match stream.read(&mut reply[at..]) {
            Ok(0) => break,
            Ok(n) => at += n,
            Err(why) => {
                println!("ask: {}", net::error(why));
                return 6;
            }
        }
    }
    println!("ask: {}", line(&reply[..at]));
    0
}

entry!(main);
