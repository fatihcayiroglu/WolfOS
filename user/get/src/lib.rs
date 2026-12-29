//! WolfOS desktop application "get" (ADR-0462), in Rust: gets a page by
//! HTTPS or HTTP, follows where it moved, and saves it as `data/get/last`.
//!
//!     get [--ca FILE] ADDRESS
//!
//! An address without a scheme is an `https` one. The server must prove its
//! name to an authority Mozilla's programs trust, or to one in FILE. It
//! waits up to 30 s for `net allow PID` and exits 0, or with the step that
//! went wrong: 2 the arguments, 3 not allowed, 4 no connection, 5 not
//! secure, 6 no whole answer, 7 not saved, 8 an answer that is an error.
#![no_std]

#[macro_use]
extern crate wolfos;

use wolfos::alloc::{string::String, sync::Arc, vec::Vec};
use wolfos::net::{self, Stream};
use wolfos::{File, NewFile};
use wolfos_web::ClientConfig;
use wolfos_web::http::{Address, Answer, Error, Link};
use wolfos_web::tls::{Secure, Trust};

/// How often a page may say that it moved, and the most of it saved.
const MOVES: usize = 5;
const MOST: usize = 1024 * 1024 * 1024;
const MOST_AUTHORITIES: usize = 256 * 1024;

fn file(path: &str) -> Result<Vec<u8>, u64> {
    let mut file = File::open(path)?;
    let (mut whole, mut part) = (Vec::new(), [0; 1024]);
    loop {
        match file.read(&mut part)? {
            0 => return Ok(whole),
            _ if whole.len() >= MOST_AUTHORITIES => return Err(27),
            n => whole.extend_from_slice(&part[..n]),
        }
    }
}

/// Say what went wrong, and which step it was.
fn failed(address: &Address, why: Error) -> i32 {
    let status = match why {
        Error::Tls(_) => 5,
        _ => 6,
    };
    match why {
        Error::Wire(number) => println!("get: {}: {}", address.host, net::error(number)),
        why => println!("get: {}: {}", address.host, why),
    }
    status
}

fn ask(address: &Address, config: &Arc<ClientConfig>) -> Result<Answer<Stream>, i32> {
    let stream = Stream::open(&address.host, address.port).map_err(|why| {
        println!("get: {}: {}", address.host, net::error(why));
        4
    })?;
    let link = if address.secure {
        let secure = Secure::open(stream, &address.host, config.clone()).map_err(|why| failed(address, why.into()))?;
        let (version, cipher) = secure.agreed();
        println!("get: {} proved its name, {} {}", address.host, version, cipher);
        Link::Secure(secure)
    } else {
        println!("get: {} is not secure: anyone on the way can read and change this", address.host);
        Link::Plain(stream)
    };
    Answer::get(link, address).map_err(|why| failed(address, why))
}

fn save(answer: &mut Answer<Stream>, address: &Address) -> Result<usize, i32> {
    let unsaved = |why: u64| {
        println!("get: not saved, error {}", why);
        7
    };
    let mut page = NewFile::create("new").map_err(unsaved)?;
    let (mut size, mut part) = (0, [0; 4096]);
    let whole = loop {
        match answer.read(&mut part) {
            Ok(0) => break Ok(size),
            Ok(n) if size + n > MOST => {
                println!("get: the page is larger than {} bytes", MOST);
                break Err(6);
            }
            Ok(n) => {
                size += n;
                if let Err(why) = page.write(&part[..n]) {
                    break Err(unsaved(why));
                }
            }
            Err(why) => break Err(failed(address, why)),
        }
    };
    // A page that is not whole never takes the last one's place.
    let kept = page.save().map_err(unsaved);
    if whole.is_err() {
        let _ = wolfos::remove("new");
        return whole;
    }
    kept?;
    wolfos::rename("new", "last").map_err(unsaved)?;
    whole
}

fn main(args: wolfos::Args) -> i32 {
    let (authorities, address) = match args.get(1) {
        Some("--ca") => (args.get(2), args.get(3).filter(|_| args.len() == 4)),
        first => (None, first.filter(|_| args.len() == 2)),
    };
    let Some(mut address) = address.and_then(Address::parse) else {
        println!("get: get [--ca FILE] ADDRESS");
        return 2;
    };
    let mut trust = Trust::web();
    if let Some(path) = authorities {
        match file(path).map_err(|_| ()).and_then(|pem| trust.also(&pem).map_err(|_| ())) {
            Ok(more) => println!("get: trusts {} more from {}", more, path),
            Err(()) => {
                println!("get: no certificate authority in {}", path);
                return 2;
            }
        }
    }
    let config = match trust.config() {
        Ok(config) => config,
        Err(why) => {
            println!("get: {}", why);
            return 5;
        }
    };
    if net::ask("get", 3000).is_err() {
        println!("get: not allowed");
        return 3;
    }
    for _ in 0..=MOVES {
        let mut answer = match ask(&address, &config) {
            Ok(answer) => answer,
            Err(status) => return status,
        };
        if matches!(answer.status, 301 | 302 | 303 | 307 | 308) {
            let to = answer.header("location").map(String::from).unwrap_or_default();
            answer.close();
            let Some(next) = address.follow(&to) else {
                println!("get: moved to where this will not follow");
                return 8;
            };
            println!("get: moved to {}", next);
            address = next;
            continue;
        }
        let status = answer.status;
        let saved = save(&mut answer, &address);
        answer.close();
        return match saved {
            Ok(size) => {
                println!("get: {} bytes, answer {}", size, status);
                if (200..300).contains(&status) { 0 } else { 8 }
            }
            Err(status) => status,
        };
    }
    println!("get: moved too often");
    8
}

entry!(main);
