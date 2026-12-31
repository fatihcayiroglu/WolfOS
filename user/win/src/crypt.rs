//! CryptoAPI as far as programs use it to tell files apart: digests and random
//! numbers (ADR-0573). There are no keys and no certificates.

use alloc::{collections::BTreeMap, vec::Vec};

use crate::{Unread, Word};
use crate::files::error::INVALID_HANDLE;
use crate::global::Global;
use crate::io::answer;
use crate::raw::{bytes, get, put, room};
use wolfos_winpe::digest::{Digest, Kind};

/// NTE_BAD_ALGID, NTE_BAD_TYPE, NTE_BAD_HASH_STATE
const BAD_KIND: u32 = 0x8009_0008;
const BAD_TYPE: u32 = 0x8009_000a;
const BAD_STATE: u32 = 0x8009_000c;

/// The one provider there is.
const PROVIDER: Word = 0x5700_0000;
struct State {
    last: Word,
    all: BTreeMap<Word, (Kind, Result<Digest, Vec<u8>>)>,
}
static STATE: Global<State> = Global::new(State { last: PROVIDER, all: BTreeMap::new() });

pub extern "win64" fn acquire(to: *mut Word, _keys: Word, _provider: Word, _kind: u32, _flags: u32) -> u32 {
    put(to, PROVIDER);
    1
}
pub extern "win64" fn release(provider: Word, _flags: u32) -> u32 {
    answer(if provider == PROVIDER { Ok(()) } else { Err(INVALID_HANDLE) })
}
pub extern "win64" fn random(_provider: Word, count: u32, to: *mut u8) -> u32 {
    crate::kernel::random_bytes(to, count).into()
}
pub extern "win64" fn new_digest(_provider: Word, kind: u32, _key: Word, _flags: u32, to: *mut Word) -> u32 {
    let kind = match kind {
        0x8003 => Kind::Md5,
        0x8004 => Kind::Sha1,
        0x800c => Kind::Sha256,
        _ => return answer(Err(BAD_KIND)),
    };
    let mut state = STATE.get();
    state.last += 4;
    let handle = state.last;
    state.all.insert(handle, (kind, Ok(Digest::new(kind))));
    put(to, handle);
    1
}
pub extern "win64" fn add(handle: Word, from: *const u8, count: u32, _flags: u32) -> u32 {
    answer(match STATE.get().all.get_mut(&handle) {
        Some((_, Ok(digest))) => {
            digest.add(bytes(from, count as usize));
            Ok(())
        }
        Some(_) => Err(BAD_STATE),
        None => Err(INVALID_HANDLE),
    })
}
/// `CryptGetHashParam`: once the digest is asked for nothing can be added.
pub extern "win64" fn ask(handle: Word, what: u32, to: *mut u8, size: *mut u32, _flags: u32) -> u32 {
    let mut state = STATE.get();
    let Some((kind, digest)) = state.all.get_mut(&handle) else { return answer(Err(INVALID_HANDLE)) };
    let value = match what {
        1 => Vec::from(match kind { Kind::Md5 => 0x8003u32, Kind::Sha1 => 0x8004, Kind::Sha256 => 0x800c }.to_le_bytes()),
        4 => Vec::from((kind.bytes() as u32).to_le_bytes()),
        2 if to.is_null() => alloc::vec![0; kind.bytes()],
        2 => match digest {
            Err(done) => done.clone(),
            Ok(sum) => {
                let done = sum.clone().end();
                *digest = Err(done.clone());
                done
            }
        },
        _ => return answer(Err(BAD_TYPE)),
    };
    let most = get(size) as usize;
    put(size, value.len() as u32);
    if to.is_null() {
        return 1;
    }
    if most < value.len() {
        // ERROR_MORE_DATA
        return answer(Err(234));
    }
    room(to, value.len()).copy_from_slice(&value);
    1
}
pub extern "win64" fn end(handle: Word) -> u32 {
    answer(STATE.get().all.remove(&handle).map(drop).ok_or(INVALID_HANDLE))
}

/// Certificates: CRYPT_E_NO_MATCH, there are none.
pub extern "win64" fn no_certificate<const N: usize>(_: Unread<N>) -> Word {
    crate::thread::set_error(0x8009_2009);
    0
}
/// `WinVerifyTrust`: TRUST_E_PROVIDER_UNKNOWN, nobody can say who made a file.
pub extern "win64" fn no_trust(_window: Word, _action: Word, _data: Word) -> u32 {
    0x800b_0001
}
