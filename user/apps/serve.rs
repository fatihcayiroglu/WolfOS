//! WolfOS desktop application "serve" (ADR-0463), in Rust: is called by
//! other machines.
//!
//!     serve PORT FILE     gives FILE to each who asks, by HTTP
//!     serve -u PORT       sends every datagram back to where it came from
//!
//! It waits up to 30 s for `net serve PID`, which lets this network in, or
//! `net serve PID all`, and then goes on until it is ended.
#![no_std]
#![no_main]

#[macro_use]
extern crate wolfos;

use wolfos::net::{self, Datagrams, Listener, Stream};

/// How long a caller has to say what it wants, in ticks.
const PATIENCE: u64 = 1000;

fn echo(port: u16) -> Result<(), u64> {
    let mut socket = Datagrams::listen(port)?;
    println!("serve: datagrams on port {}", port);
    let mut data = [0; net::DATAGRAM];
    loop {
        let (from, length) = socket.receive(&mut data)?;
        // One without a way back is not worth ending for.
        let _ = socket.send(&from, &data[..length]);
    }
}

/// Read a request's head and give the file, whatever was asked for.
fn answer(caller: &mut Stream, path: &str) -> Result<(), u64> {
    let mut head = [0; 1024];
    let mut length = 0;
    let start = wolfos::ticks();
    while !head[..length].ends_with(b"\r\n\r\n") {
        if length == head.len() || wolfos::ticks() - start > PATIENCE { return Err(110); }
        match caller.try_read(&mut head[length..])? {
            Some(0) => return Ok(()),
            Some(n) => length += n,
            None => { wolfos::sleep(1); }
        }
    }
    let mut buffer = [0; 1024];
    let Ok(mut file) = wolfos::File::open(path) else {
        return caller.write(b"HTTP/1.0 404 Not Found\r\nContent-Length: 0\r\n\r\n");
    };
    caller.write(b"HTTP/1.0 200 OK\r\nContent-Type: application/octet-stream\r\n\r\n")?;
    if head.starts_with(b"HEAD ") { return Ok(()); }
    loop {
        match file.read(&mut buffer)? {
            0 => return Ok(()),
            n => caller.write(&buffer[..n])?,
        }
    }
}

fn files(port: u16, path: &str) -> Result<(), u64> {
    let listener = Listener::open(port)?;
    println!("serve: {} on port {}", path, port);
    loop {
        let (mut caller, who) = listener.accept()?;
        match answer(&mut caller, path) {
            Ok(()) => println!("serve: gave it to {}", who),
            Err(why) => println!("serve: {}: {}", who, net::error(why)),
        }
    }
}

fn main(args: wolfos::Args) -> i32 {
    let datagrams = args.get(1) == Some("-u");
    let port = args.get(if datagrams { 2 } else { 1 }).and_then(|port| port.parse::<u16>().ok()).filter(|&port| port != 0);
    let (Some(port), path) = (port, args.get(2)) else {
        println!("serve: serve PORT FILE | serve -u PORT");
        return 2;
    };
    let Some(path) = path else {
        println!("serve: which file?");
        return 2;
    };
    if net::ask_to_serve("serve", 3000).is_err() {
        println!("serve: not allowed");
        return 3;
    }
    match if datagrams { echo(port) } else { files(port, path) } {
        Ok(()) => 0,
        Err(why) => {
            println!("serve: {}", net::error(why));
            4
        }
    }
}

entry!(main);
