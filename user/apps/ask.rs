//! WolfOS desktop application "ask" (ADR-0431), in Rust: sends a line to a
//! host's TCP port and prints the line that comes back.
//!
//!     ask HOST PORT WORDS
//!
//! It waits up to 30 s for `net allow PID` and exits 0, or with the step
//! that went wrong.
#![no_std]
#![no_main]

#[macro_use]
extern crate wolfos;

use wolfos::net::{self, Stream};

fn main(args: wolfos::Args) -> i32 {
    let port = args.get(2).and_then(|port| port.parse::<u16>().ok()).filter(|&port| port != 0);
    let (Some(host), Some(port), Some(_)) = (args.get(1), port, args.get(3)) else {
        println!("ask: ask HOST PORT WORDS");
        return 2;
    };
    if net::ask("ask", 3000).is_err() {
        println!("ask: not allowed");
        return 3;
    }
    let mut stream = match Stream::open(host, port) {
        Ok(stream) => stream,
        Err(why) => {
            println!("ask: {}", net::error(why));
            return 4;
        }
    };
    for n in 3..args.len() {
        let end = if n + 1 == args.len() { "\n" } else { " " };
        for part in [args.get(n).unwrap_or("?"), end] {
            if let Err(why) = stream.write(part.as_bytes()) {
                println!("ask: {}", net::error(why));
                return 5;
            }
        }
    }
    let mut line = [0u8; 256];
    let mut at = 0;
    while at < line.len() && !line[..at].contains(&b'\n') {
        match stream.read(&mut line[at..]) {
            Ok(0) => break,
            Ok(n) => at += n,
            Err(why) => {
                println!("ask: {}", net::error(why));
                return 6;
            }
        }
    }
    let end = line[..at].iter().position(|&b| b == b'\n').unwrap_or(at);
    println!("ask: {}", core::str::from_utf8(&line[..end]).unwrap_or("?"));
    0
}

entry!(main);
