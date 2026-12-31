//! Addresses of the web taken apart (WININET), and whether there is a network
//! (SENSAPI) (ADR-0573).

use alloc::vec::Vec;

use crate::Word;
use crate::io::answer;
use crate::raw::{get, give, maybe, put};
use crate::text;

/// URL_COMPONENTSW: of each part where it goes, or where it is, and how long it is.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct Parts {
    size: u32,
    scheme: Word,
    scheme_count: u32,
    kind: i32,
    host: Word,
    host_count: u32,
    port: u16,
    user: Word,
    user_count: u32,
    password: Word,
    password_count: u32,
    path: Word,
    path_count: u32,
    extra: Word,
    extra_count: u32,
}
as_large!(Parts: 60, 104);

/// ERROR_INTERNET_UNRECOGNIZED_SCHEME, ERROR_INTERNET_INVALID_URL
const NO_SCHEME: u32 = 12006;
const INVALID_URL: u32 = 12005;

fn crack(from: *const u16, count: u32, to: *mut Parts) -> Result<(), u32> {
    let all: Vec<u16> = if count == 0 { text::units(from) } else { (0..count as usize).map(|n| get(from.wrapping_add(n))).collect() };
    let find = |from: usize, any: &str| all[from..].iter().position(|&u| u8::try_from(u).is_ok_and(|u| any.as_bytes().contains(&u))).map(|n| from + n);
    let colon = find(0, ":").filter(|&n| n > 0).ok_or(NO_SCHEME)?;
    let scheme = alloc::string::String::from_utf16_lossy(&all[..colon]).to_ascii_lowercase();
    // INTERNET_SCHEME_* and its usual port
    let (kind, usual) = match scheme.as_str() {
        "ftp" => (1, 21),
        "http" => (3, 80),
        "https" => (4, 443),
        "file" => (5, 0),
        "mailto" => (7, 0),
        _ => (-1, 0),
    };
    let slashes = all[colon + 1..].starts_with(&[47, 47]);
    let start = colon + 1 + if slashes { 2 } else { 0 };
    let end = if slashes { find(start, "/?#").unwrap_or(all.len()) } else { start };
    let extra = find(end, "?#").unwrap_or(all.len());
    // user:password@host:port
    let at = all[start..end].iter().rposition(|&u| u == 64).map(|n| start + n);
    let host = at.map_or(start, |at| at + 1);
    let split = |from: usize, to: usize| all[from..to].iter().position(|&u| u == 58).map_or(to, |n| from + n);
    let user_end = at.map_or(start, |at| split(start, at));
    let host_end = if all.get(host) == Some(&91) { find(host, "]").map_or(end, |n| (n + 1).min(end)) } else { split(host, end) };
    let port = match all.get(host_end + 1..end).filter(|digits| !digits.is_empty()) {
        None => usual,
        Some(digits) => alloc::string::String::from_utf16_lossy(digits).parse().map_err(|_| INVALID_URL)?,
    };
    let mut parts = get(to);
    let put_part = |to: &mut Word, count: &mut u32, start: usize, end: usize| {
        if *count == 0 {
            return Ok(());
        }
        if *to == 0 {
            *to = from.wrapping_add(start) as Word;
        } else {
            if *count as usize <= end - start {
                return Err(crate::files::error::INSUFFICIENT_BUFFER);
            }
            give(*to as *mut u16, &all[start..end]);
        }
        *count = (end - start) as u32;
        Ok(())
    };
    put_part(&mut parts.scheme, &mut parts.scheme_count, 0, colon)?;
    put_part(&mut parts.user, &mut parts.user_count, start, user_end)?;
    put_part(&mut parts.password, &mut parts.password_count, (user_end + 1).min(at.unwrap_or(start).max(user_end)), at.unwrap_or(user_end))?;
    put_part(&mut parts.host, &mut parts.host_count, host, host_end)?;
    // Without a place of its own for it, what follows belongs to the path.
    put_part(&mut parts.path, &mut parts.path_count, end, if parts.extra_count == 0 { all.len() } else { extra })?;
    put_part(&mut parts.extra, &mut parts.extra_count, extra, all.len())?;
    (parts.kind, parts.port) = (kind, port);
    put(to, parts);
    Ok(())
}
pub extern "win64" fn crack_url_w(from: *const u16, count: u32, _flags: u32, to: *mut Parts) -> u32 {
    answer(crack(from, count, to))
}

/// `IsNetworkAlive`: 1 is a local network.
pub extern "win64" fn is_alive(kind: *mut u32) -> u32 {
    let is = crate::socket::has_network();
    maybe(kind, is.into());
    is.into()
}
