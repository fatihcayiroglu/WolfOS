//! What a TPM 2.0 is told so that it keeps a secret and gives it back for a
//! password alone (ADR-0525): the commands, one after the other, and what
//! their answers say. The caller carries them to the TPM.
//!
//! The secret is a sealed object below a storage key the TPM makes anew each
//! time from its own seed (the ECC P-256 template of the TCG's profile). What
//! the TPM hands out of the object can be kept anywhere; only this TPM opens
//! it. The object counts for the TPM's guard against trying many passwords.
//!
//! It can also be bound to how the machine started (ADR-0539): the TPM keeps
//! digests of all that ran, in registers that only grow, and gives the secret
//! while those of the firmware, its options, what it started and its rules
//! for that are what they were at the sealing.
//!
//! Numbers and layouts: TCG TPM 2.0 Library, parts 2 and 3; checked against
//! libtpms in `make desktop-hibernate-smoke`. No allocation.

use crate::sha256::Sha256;
use crate::vault::wipe;

pub const SECRET: usize = 32;
/// The longest command here, and the longest answer that is taken.
pub const LONGEST: usize = 512;
/// The longest sealed object, as it is kept.
pub const SEALED: usize = 320;

const PLAIN: u16 = 0x8001;
const WITH_SESSION: u16 = 0x8002;
const STARTUP: u32 = 0x144;
const CREATE_PRIMARY: u32 = 0x131;
const CREATE: u32 = 0x153;
const LOAD: u32 = 0x157;
const UNSEAL: u32 = 0x15e;
const FLUSH: u32 = 0x165;
const PCR_READ: u32 = 0x17e;
const START_SESSION: u32 = 0x176;
const POLICY_PCR: u32 = 0x17f;
const POLICY_PASSWORD: u32 = 0x18c;
/// What a policy with a password says it is, whichever way that is given.
const POLICY_AUTH: u32 = 0x16b;
/// One selection of registers: SHA-256, and 0, 2, 4 and 7 of the first 24.
const REGISTERS: [u8; 10] = [0, 0, 0, 1, 0x00, 0x0b, 3, 0b1001_0101, 0, 0];
const CHOSEN: usize = 4;
/// Among those, the one for what the firmware started.
const STARTED: usize = 2;
const OWNER: u32 = 0x4000_0001;
const PASSWORD: u32 = 0x4000_0009;
const NOBODY: u32 = 0x4000_0007;
const HEADER: usize = 10;
/// The whole command that ends it in order, `TPM2_Shutdown(CLEAR)`.
pub const SHUTDOWN: [u8; 12] = [0x80, 0x01, 0, 0, 0, 12, 0, 0, 0x01, 0x45, 0, 0];

/// The storage key: ECC P-256, AES-128 in CFB, made by this TPM, for keeping
/// other things only, without a password and so without a guard.
const STORAGE: [u8; 26] = [
    0x00, 0x23, 0x00, 0x0b, 0x00, 0x03, 0x04, 0x72, 0, 0, 0x00, 0x06, 0x00, 0x80, 0x00, 0x43, 0x00, 0x10, 0x00, 0x03, 0x00, 0x10, 0, 0, 0, 0,
];
/// The sealed object: data, bound to this TPM and that key, opened by its
/// password, and guarded.
const OBJECT: [u8; 14] = [0x00, 0x08, 0x00, 0x0b, 0x00, 0x00, 0x00, 0x52, 0, 0, 0x00, 0x10, 0, 0];

/// The same, but opened by its policy only, whose digest goes between.
const BOUND: [&[u8]; 2] = [&[0x00, 0x08, 0x00, 0x0b, 0x00, 0x00, 0x00, 0x12, 0, 32], &[0x00, 0x10, 0, 0]];

/// Why there is no answer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refused {
    /// Not the password.
    Password,
    /// Too many wrong ones: the TPM takes none for a while.
    Guard,
    /// It is not this TPM's, or the TPM was cleared.
    Stranger,
    /// The machine started in another way than when it was sealed.
    Changed,
    /// The firmware tells the TPM nothing of what it starts.
    Unmeasured,
    /// Somebody owns the TPM and has set a password for that.
    Owned,
    /// The answer to this command makes no sense, or says this.
    Broken(u32, u32),
}

/// A sealed object as it is kept: the private and the public part, each with
/// its length before it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Sealed {
    bytes: [u8; SEALED],
    len: usize,
}

impl Sealed {
    pub fn read(bytes: &[u8]) -> Option<Self> {
        let (_, rest) = sized(bytes)?;
        let (_, rest) = sized(rest)?;
        if !rest.is_empty() || bytes.len() > SEALED {
            return None;
        }
        let mut own = Self { bytes: [0; SEALED], len: bytes.len() };
        own.bytes[..bytes.len()].copy_from_slice(bytes);
        Some(own)
    }
    pub fn bytes(&self) -> &[u8] {
        &self.bytes[..self.len]
    }
    /// Whether it opens only for a machine that started as it did then.
    pub fn bound(&self) -> bool {
        // Kind, digest and attributes, then the policy's digest.
        sized(self.bytes()).and_then(|(_, public)| sized(public)).and_then(|(public, _)| sized(public.get(8..)?)).is_some_and(|(policy, _)| !policy.is_empty())
    }
}

/// A length of two bytes and so much, and what is behind it.
fn sized(bytes: &[u8]) -> Option<(&[u8], &[u8])> {
    let (len, rest) = bytes.split_first_chunk::<2>()?;
    rest.split_at_checked(usize::from(u16::from_be_bytes(*len)))
}

/// What the TPM is to do.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Job {
    /// With the digest of a policy, once that is known.
    Seal(Option<[u8; 32]>),
    Bind,
    Open(Sealed),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Stage {
    Storage,
    /// The TPM was not started by the firmware; then the first command again.
    Start,
    Registers,
    Create,
    Load,
    Session,
    PolicyPcr,
    PolicyPassword,
    Unseal,
    /// Take back what it holds for us, the last first.
    Flush,
    Done,
}

/// What comes of a job.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Outcome {
    Sealed(Sealed),
    Secret([u8; SECRET]),
}

/// One job on its way. After `seal` or `open` there is a `command`; its
/// answer goes to `answer`, and so on until that gives an outcome.
pub struct Talk {
    job: Job,
    stage: Stage,
    password: [u8; SECRET],
    secret: [u8; SECRET],
    /// What the TPM holds for us: the storage key, the object, a session.
    held: [u32; 3],
    count: usize,
    out: Option<Result<Outcome, Refused>>,
    command: [u8; LONGEST],
    len: usize,
}

impl Drop for Talk {
    fn drop(&mut self) {
        self.forget();
    }
}

impl Talk {
    pub const fn idle() -> Self {
        Self { job: Job::Bind, stage: Stage::Done, password: [0; SECRET], secret: [0; SECRET], held: [0; 3], count: 0, out: None, command: [0; LONGEST], len: 0 }
    }

    /// Have `secret` kept, for whoever has `password`.
    pub fn seal(&mut self, password: &[u8; SECRET], secret: &[u8; SECRET]) {
        self.begin(Job::Seal(None), password);
        self.secret = *secret;
    }

    /// The same, for a machine that started as it did now.
    pub fn bind(&mut self, password: &[u8; SECRET], secret: &[u8; SECRET]) {
        self.begin(Job::Bind, password);
        self.secret = *secret;
    }

    /// Ask for what is in `sealed`.
    pub fn open(&mut self, password: &[u8; SECRET], sealed: Sealed) {
        self.begin(Job::Open(sealed), password);
    }

    fn begin(&mut self, job: Job, password: &[u8; SECRET]) {
        self.forget();
        (self.job, self.password) = (job, *password);
        self.first();
    }

    fn first(&mut self) {
        if self.job == Job::Bind {
            self.stage = Stage::Registers;
            self.write(PLAIN, PCR_READ, |out| out.put(&REGISTERS));
        } else {
            self.make_storage();
        }
    }

    /// Overwrite what is secret here.
    pub fn forget(&mut self) {
        wipe(&mut self.password);
        wipe(&mut self.secret);
        wipe(&mut self.command);
        (self.stage, self.count, self.out, self.len) = (Stage::Done, 0, None, 0);
    }

    pub const fn busy(&self) -> bool {
        !matches!(self.stage, Stage::Done)
    }

    /// What the TPM is to be told now.
    pub fn command(&self) -> &[u8] {
        &self.command[..self.len]
    }

    /// The TPM said `bytes`. None while there is another command.
    pub fn answer(&mut self, bytes: &[u8]) -> Option<Result<Outcome, Refused>> {
        let code = self.code();
        let (rc, body) = match read(bytes) {
            Some(read) => read,
            None => (u32::MAX, &[][..]),
        };
        // It has something else to do first: the same once more.
        if matches!(rc, 0x908 | 0x90a | 0x922) {
            return None;
        }
        match self.stage {
            Stage::Done => return None,
            Stage::Storage | Stage::Registers if rc == 0x100 => {
                self.stage = Stage::Start;
                self.write(PLAIN, STARTUP, |out| out.put(&[0, 0]));
                return None;
            }
            // Another one was as quick to start it.
            Stage::Start if matches!(rc, 0 | 0x100) => self.first(),
            Stage::Start => return self.end(Err(Refused::Broken(code, rc))),
            Stage::Registers => match (rc, policy(body)) {
                (0, Ok(digest)) => {
                    self.job = Job::Seal(Some(digest));
                    self.make_storage();
                }
                (0, Err(Some(why))) => return self.end(Err(why)),
                _ => return self.end(Err(Refused::Broken(code, rc))),
            },
            Stage::Storage => match (rc, body.first_chunk::<4>()) {
                (0, Some(handle)) => {
                    self.hold(handle);
                    match self.job {
                        Job::Seal(policy) => self.create(policy),
                        Job::Open(sealed) => self.load(&sealed),
                        Job::Bind => return self.end(Err(Refused::Broken(code, rc))),
                    }
                }
                _ => return self.end(Err(if plain(rc) == PASSWORD_WRONG || plain(rc) == PASSWORD_WRONG_FREE { Refused::Owned } else { Refused::Broken(code, rc) })),
            },
            Stage::Create => {
                let made = (rc == 0).then(|| {
                    let (_, rest) = body.split_first_chunk::<4>()?;
                    let (_, after) = sized(rest)?;
                    let (_, after) = sized(after)?;
                    Sealed::read(&rest[..rest.len() - after.len()])
                });
                self.leave(match made.flatten() {
                    Some(sealed) => Ok(Outcome::Sealed(sealed)),
                    None => Err(Refused::Broken(code, rc)),
                });
            }
            Stage::Load => match (rc, body.first_chunk::<4>()) {
                (0, Some(handle)) => {
                    self.hold(handle);
                    if matches!(self.job, Job::Open(sealed) if sealed.bound()) { self.session() } else { self.unseal() }
                }
                // The integrity check of the private part, or its size.
                _ => self.leave(Err(if matches!(plain(rc), 0x9f | 0x95 | 0x9a) { Refused::Stranger } else { Refused::Broken(code, rc) })),
            },
            Stage::Session => match (rc, body.first_chunk::<4>()) {
                (0, Some(handle)) => {
                    self.hold(handle);
                    self.stage = Stage::PolicyPcr;
                    let session = *handle;
                    self.write(PLAIN, POLICY_PCR, |out| {
                        out.put(&session);
                        out.sized(&[]);
                        out.put(&REGISTERS);
                    });
                }
                _ => self.leave(Err(Refused::Broken(code, rc))),
            },
            Stage::PolicyPcr if rc == 0 => {
                self.stage = Stage::PolicyPassword;
                let session = self.held[2];
                self.write(PLAIN, POLICY_PASSWORD, |out| out.put(&session.to_be_bytes()));
            }
            Stage::PolicyPassword if rc == 0 => self.unseal(),
            Stage::PolicyPcr | Stage::PolicyPassword => self.leave(Err(Refused::Broken(code, rc))),
            Stage::Unseal => {
                let data = (rc == 0).then(|| sized(body.get(4..)?)?.0.try_into().ok()).flatten();
                self.leave(match (data, rc) {
                    (Some(secret), _) => Ok(Outcome::Secret(secret)),
                    (None, 0x921) => Err(Refused::Guard),
                    (None, rc) if plain(rc) == 0x9d => Err(Refused::Changed),
                    (None, rc) if matches!(plain(rc), PASSWORD_WRONG | PASSWORD_WRONG_FREE) => Err(Refused::Password),
                    (None, rc) => Err(Refused::Broken(code, rc)),
                });
            }
            // What was made is made, whether the TPM forgets the key or not:
            // it does at the next start.
            Stage::Flush => {
                let out = self.out.take()?;
                if self.count == 0 {
                    return self.end(out);
                }
                self.leave(out);
            }
        }
        None
    }

    fn end(&mut self, out: Result<Outcome, Refused>) -> Option<Result<Outcome, Refused>> {
        self.forget();
        Some(out)
    }

    fn code(&self) -> u32 {
        u32::from_be_bytes([self.command[6], self.command[7], self.command[8], self.command[9]])
    }

    fn make_storage(&mut self) {
        self.stage = Stage::Storage;
        self.write(WITH_SESSION, CREATE_PRIMARY, |out| {
            out.put(&OWNER.to_be_bytes());
            out.password(&[]);
            // Neither a password nor data of ours.
            out.put(&[0, 4, 0, 0, 0, 0]);
            out.sized(&STORAGE);
            out.put(&[0; 6]);
        });
    }

    fn hold(&mut self, handle: &[u8; 4]) {
        self.held[self.count] = u32::from_be_bytes(*handle);
        self.count += 1;
    }

    fn create(&mut self, policy: Option<[u8; 32]>) {
        self.stage = Stage::Create;
        let (storage, password, mut secret) = (self.held[0], self.password, self.secret);
        self.write(WITH_SESSION, CREATE, |out| {
            out.put(&storage.to_be_bytes());
            out.password(&[]);
            out.put(&(2 * (2 + SECRET) as u16).to_be_bytes());
            out.sized(&password);
            out.sized(&secret);
            match policy {
                None => out.sized(&OBJECT),
                Some(digest) => {
                    out.put(&((BOUND[0].len() + digest.len() + BOUND[1].len()) as u16).to_be_bytes());
                    [BOUND[0], &digest, BOUND[1]].iter().for_each(|part| out.put(part));
                }
            }
            out.put(&[0; 6]);
        });
        wipe(&mut secret);
    }

    fn load(&mut self, sealed: &Sealed) {
        self.stage = Stage::Load;
        let storage = self.held[0];
        self.write(WITH_SESSION, LOAD, |out| {
            out.put(&storage.to_be_bytes());
            out.password(&[]);
            out.put(sealed.bytes());
        });
    }

    /// A session that says what holds: nobody's nonces are needed, since
    /// nothing in it is a proof for later.
    fn session(&mut self) {
        self.stage = Stage::Session;
        self.write(PLAIN, START_SESSION, |out| {
            // Bound to no key and to no object.
            out.put(&NOBODY.to_be_bytes());
            out.put(&NOBODY.to_be_bytes());
            out.sized(&[0; 16]);
            out.sized(&[]);
            // A policy, without encryption, with SHA-256.
            out.put(&[1, 0x00, 0x10, 0x00, 0x0b]);
        });
    }

    fn unseal(&mut self) {
        self.stage = Stage::Unseal;
        let (password, object) = (self.password, self.held[1]);
        let session = if self.count == 3 { self.held[2] } else { PASSWORD };
        self.write(WITH_SESSION, UNSEAL, |out| {
            out.put(&object.to_be_bytes());
            // It is taken back as everything else is.
            out.session(session, u8::from(session != PASSWORD), &password);
        });
    }

    /// Take back the last thing the TPM holds, on the way to `out`.
    fn leave(&mut self, out: Result<Outcome, Refused>) {
        self.count -= 1;
        let last = self.held[self.count];
        (self.stage, self.out) = (Stage::Flush, Some(out));
        self.write(PLAIN, FLUSH, |out| out.put(&last.to_be_bytes()));
    }

    fn write(&mut self, tag: u16, code: u32, body: impl FnOnce(&mut Writer<'_>)) {
        wipe(&mut self.command);
        let mut out = Writer { bytes: &mut self.command, len: HEADER };
        body(&mut out);
        self.len = out.len;
        self.command[..2].copy_from_slice(&tag.to_be_bytes());
        self.command[2..6].copy_from_slice(&(self.len as u32).to_be_bytes());
        self.command[6..10].copy_from_slice(&code.to_be_bytes());
    }
}

const PASSWORD_WRONG: u32 = 0x8e;
/// The same for an object without a guard.
const PASSWORD_WRONG_FREE: u32 = 0xa2;

/// An error without the number of what it is about.
const fn plain(rc: u32) -> u32 {
    if rc & 0x80 != 0 { rc & 0xbf } else { rc }
}

/// The digest of the policy that the registers are as this answer has them and
/// that the password is given. Else why not, if the answer makes sense.
fn policy(body: &[u8]) -> Result<[u8; 32], Option<Refused>> {
    // How often a register changed; that does not matter.
    let rest = body.get(4..).ok_or(None)?;
    let (chosen, rest) = rest.split_first_chunk::<{ REGISTERS.len() }>().ok_or(Some(Refused::Unmeasured))?;
    if *chosen != REGISTERS {
        // It has none with SHA-256.
        return Err(Some(Refused::Unmeasured));
    }
    let (count, mut rest) = rest.split_first_chunk::<4>().ok_or(None)?;
    if u32::from_be_bytes(*count) != CHOSEN as u32 {
        return Err(None);
    }
    let mut all = Sha256::new();
    for which in 0..CHOSEN {
        let (register, after) = sized(rest).filter(|(register, _)| register.len() == 32).ok_or(None)?;
        if which == STARTED && register.iter().all(|byte| *byte == 0) {
            return Err(Some(Refused::Unmeasured));
        }
        all.update(register);
        rest = after;
    }
    let mut first = Sha256::new();
    [&[0; 32][..], &POLICY_PCR.to_be_bytes(), &REGISTERS, &all.finish()].iter().for_each(|part| first.update(part));
    let mut whole = Sha256::new();
    whole.update(&first.finish());
    whole.update(&POLICY_AUTH.to_be_bytes());
    rest.is_empty().then(|| whole.finish()).ok_or(None)
}

/// The code of an answer and what is behind its header.
fn read(bytes: &[u8]) -> Option<(u32, &[u8])> {
    let (head, body) = bytes.split_first_chunk::<HEADER>()?;
    let tag = u16::from_be_bytes([head[0], head[1]]);
    let len = u32::from_be_bytes([head[2], head[3], head[4], head[5]]);
    (matches!(tag, PLAIN | WITH_SESSION) && len as usize == bytes.len())
        .then(|| (u32::from_be_bytes([head[6], head[7], head[8], head[9]]), body))
}

struct Writer<'a> {
    bytes: &'a mut [u8; LONGEST],
    len: usize,
}

impl Writer<'_> {
    fn put(&mut self, bytes: &[u8]) {
        self.bytes[self.len..self.len + bytes.len()].copy_from_slice(bytes);
        self.len += bytes.len();
    }
    fn sized(&mut self, bytes: &[u8]) {
        self.put(&(bytes.len() as u16).to_be_bytes());
        self.put(bytes);
    }
    /// The one session there is: a password.
    fn password(&mut self, password: &[u8]) {
        self.session(PASSWORD, 0, password);
    }
    fn session(&mut self, handle: u32, attributes: u8, password: &[u8]) {
        self.put(&(9 + password.len() as u32).to_be_bytes());
        self.put(&handle.to_be_bytes());
        self.put(&[0, 0, attributes]);
        self.sized(password);
    }
}

#[cfg(test)]
mod tests {
    extern crate std;
    use super::*;
    use std::vec::Vec;

    /// A TPM that knows as much as is needed here. Objects are handles from
    /// 0x80000000; the private part is the password and the secret, turned.
    struct Model {
        started: bool,
        seed: u8,
        loaded: Vec<Option<Vec<u8>>>,
        wrong: u32,
        owned: bool,
        busy: u32,
        registers: Vec<[u8; 32]>,
        /// The digest of a session's policy, and whether it has a password.
        policy: Option<(Vec<u8>, bool)>,
    }

    const REGISTERS_NOW: [[u8; 32]; 4] = [[1; 32], [2; 32], [4; 32], [7; 32]];

    fn model() -> Model {
        Model { started: true, seed: 0x5a, loaded: Vec::new(), wrong: 0, owned: false, busy: 0, registers: REGISTERS_NOW.to_vec(), policy: None }
    }

    fn said(rc: u32, body: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend(if rc == 0 { WITH_SESSION } else { PLAIN }.to_be_bytes());
        out.extend((10 + body.len() as u32).to_be_bytes());
        out.extend(rc.to_be_bytes());
        out.extend(body);
        out
    }

    fn two(bytes: &[u8]) -> Vec<u8> {
        [&(bytes.len() as u16).to_be_bytes(), bytes].concat()
    }

    fn sha256(parts: &[&[u8]]) -> Vec<u8> {
        crate::sha256::sha256(&parts.concat()).to_vec()
    }

    const SESSION: u32 = 0x0300_0000;

    impl Model {
        fn keep(&mut self, object: Vec<u8>) -> [u8; 4] {
            assert!(self.loaded.iter().flatten().count() < 3, "objects are left in the TPM");
            self.loaded.push(Some(object));
            (0x8000_0000 + self.loaded.len() as u32 - 1).to_be_bytes()
        }
        fn at(&mut self, handle: &[u8]) -> &mut Option<Vec<u8>> {
            &mut self.loaded[(u32::from_be_bytes(handle.try_into().unwrap()) - 0x8000_0000) as usize]
        }
        fn hear(&mut self, command: &[u8]) -> Vec<u8> {
            assert_eq!(u32::from_be_bytes(command[2..6].try_into().unwrap()) as usize, command.len());
            let code = u32::from_be_bytes(command[6..10].try_into().unwrap());
            let body = &command[10..];
            if self.busy != 0 {
                self.busy -= 1;
                return said(0x922, &[]);
            }
            if code == STARTUP {
                self.started = true;
                return said(0, &[]);
            }
            if !self.started {
                return said(0x100, &[]);
            }
            if code == FLUSH && body == SESSION.to_be_bytes() {
                assert!(self.policy.take().is_some());
                return said(0, &[]);
            }
            if code == PCR_READ {
                assert_eq!(body, REGISTERS);
                let mut out = [&[0, 0, 0, 9], &REGISTERS[..], &(self.registers.len() as u32).to_be_bytes()].concat();
                self.registers.iter().for_each(|register| out.extend(two(register)));
                return said(0, &out);
            }
            if code == START_SESSION {
                assert_eq!(body, [&NOBODY.to_be_bytes()[..], &NOBODY.to_be_bytes(), &two(&[0; 16]), &[0, 0, 1, 0, 0x10, 0, 0x0b]].concat());
                assert!(self.policy.replace((std::vec![0; 32], false)).is_none());
                return said(0, &[&SESSION.to_be_bytes()[..], &two(&[5; 16])].concat());
            }
            if let (POLICY_PCR | POLICY_PASSWORD, Some((digest, password))) = (code, &mut self.policy) {
                assert_eq!(body[..4], SESSION.to_be_bytes());
                *digest = if code == POLICY_PCR {
                    assert_eq!(body[4..], [&[0, 0], &REGISTERS[..]].concat());
                    sha256(&[digest, &code.to_be_bytes(), &REGISTERS, &sha256(&self.registers.iter().map(|register| &register[..]).collect::<Vec<_>>())])
                } else {
                    *password = true;
                    sha256(&[digest, &POLICY_AUTH.to_be_bytes()])
                };
                return said(0, &[]);
            }
            if code == FLUSH {
                assert!(self.at(body).take().is_some());
                return said(0, &[]);
            }
            let session = 4 + u32::from_be_bytes(body[4..8].try_into().unwrap()) as usize;
            let (password, rest) = (&body[4 + 13..4 + session], &body[4 + session..]);
            match code {
                CREATE_PRIMARY if self.owned => said(0x9a2, &[]),
                CREATE_PRIMARY => {
                    assert_eq!(rest, [&[0u8, 4, 0, 0, 0, 0][..], &two(&STORAGE), &[0; 6]].concat());
                    let handle = self.keep(Vec::new());
                    said(0, &[&handle[..], &[0; 8]].concat())
                }
                CREATE => {
                    let (sensitive, rest) = sized(rest).unwrap();
                    let public = sized(rest).unwrap().0;
                    assert_eq!(rest, [&two(public)[..], &[0; 6]].concat());
                    // Either anybody with the password, or the policy alone.
                    assert!(public == OBJECT || public.len() == 46 && public[..10] == *BOUND[0] && public[42..] == *BOUND[1]);
                    let private: Vec<u8> = sensitive.iter().map(|byte| byte ^ self.seed).chain([self.seed]).collect();
                    let body = [two(&private), two(public), two(b"creation")].concat();
                    said(0, &[&(body.len() as u32).to_be_bytes(), &body[..]].concat())
                }
                LOAD => {
                    let (private, public) = sized(rest).unwrap();
                    if private.last() != Some(&self.seed) {
                        return said(0x1df, &[]);
                    }
                    let policy = two(sized(&sized(public).unwrap().0[8..]).unwrap().0);
                    let open: Vec<u8> = private[..private.len() - 1].iter().map(|byte| byte ^ self.seed).collect();
                    let object = [open, policy].concat();
                    let handle = self.keep(object);
                    said(0, &handle)
                }
                UNSEAL => {
                    if self.wrong == 3 {
                        return said(0x921, &[]);
                    }
                    let object = self.at(&body[..4]).clone().unwrap();
                    let (own, rest) = sized(&object).unwrap();
                    let policy = sized(sized(rest).unwrap().1).unwrap().0;
                    let mut by = [&PASSWORD.to_be_bytes()[..], &[0; 3]].concat();
                    if !policy.is_empty() {
                        by = [&SESSION.to_be_bytes()[..], &[0, 0, 1]].concat();
                        let (digest, password) = self.policy.as_ref().unwrap();
                        assert!(password);
                        if digest != policy {
                            return said(0x99d, &[]);
                        }
                    }
                    assert_eq!(body[8..15], by);
                    if own != password {
                        self.wrong += 1;
                        return said(0x98e, &[]);
                    }
                    let data = two(sized(rest).unwrap().0);
                    said(0, &[&(data.len() as u32).to_be_bytes(), &data[..], &[0; 5]].concat())
                }
                _ => panic!("{code:x}"),
            }
        }
        fn run(&mut self, talk: &mut Talk) -> Result<Outcome, Refused> {
            for _ in 0..20 {
                let answer = self.hear(talk.command());
                if let Some(out) = talk.answer(&answer) {
                    assert!(!talk.busy() && talk.command.iter().chain(&talk.secret).chain(&talk.password).all(|byte| *byte == 0));
                    assert!(self.loaded.iter().all(Option::is_none) && self.policy.is_none(), "nothing stays in the TPM");
                    return out;
                }
            }
            panic!("it does not end")
        }
    }

    fn sealed(tpm: &mut Model, bound: bool) -> Sealed {
        let mut talk = Talk::idle();
        if bound { talk.bind(&[1; SECRET], &[7; SECRET]) } else { talk.seal(&[1; SECRET], &[7; SECRET]) };
        let Ok(Outcome::Sealed(sealed)) = tpm.run(&mut talk) else { panic!() };
        assert_eq!((Sealed::read(sealed.bytes()), sealed.bound()), (Some(sealed), bound));
        sealed
    }

    #[test]
    fn a_secret_comes_back_for_its_password_only() {
        let mut tpm = Model { started: false, busy: 2, ..model() };
        let sealed = sealed(&mut tpm, false);
        let open = |tpm: &mut Model, password: u8| {
            let mut talk = Talk::idle();
            talk.open(&[password; SECRET], sealed);
            tpm.run(&mut talk)
        };
        assert_eq!(open(&mut tpm, 1), Ok(Outcome::Secret([7; SECRET])));
        assert_eq!(open(&mut tpm, 2), Err(Refused::Password));
        assert_eq!(open(&mut tpm, 1), Ok(Outcome::Secret([7; SECRET])));
        assert_eq!([open(&mut tpm, 3), open(&mut tpm, 4)], [Err(Refused::Password); 2]);
        // The guard is up, for the right one too.
        assert_eq!(open(&mut tpm, 1), Err(Refused::Guard));
        // A TPM that was cleared, or another machine's.
        assert_eq!(open(&mut Model { seed: 9, ..model() }, 1), Err(Refused::Stranger));
        assert_eq!(open(&mut Model { owned: true, ..model() }, 1), Err(Refused::Owned));
    }

    #[test]
    fn a_bound_secret_comes_back_only_after_the_same_start() {
        let mut tpm = Model { started: false, busy: 1, ..model() };
        let sealed = sealed(&mut tpm, true);
        let open = |tpm: &mut Model, password: u8| {
            let mut talk = Talk::idle();
            talk.open(&[password; SECRET], sealed);
            tpm.run(&mut talk)
        };
        assert_eq!(open(&mut tpm, 1), Ok(Outcome::Secret([7; SECRET])));
        assert_eq!(open(&mut tpm, 2), Err(Refused::Password));
        for which in 0..4 {
            tpm.registers[which][31] ^= 1;
            assert_eq!(open(&mut tpm, 1), Err(Refused::Changed), "{which}");
            tpm.registers[which][31] ^= 1;
        }
        assert_eq!((open(&mut tpm, 1), tpm.wrong), (Ok(Outcome::Secret([7; SECRET])), 1));
        // Nothing is bound to registers that say nothing.
        let mut bind = |registers: &[[u8; 32]]| {
            tpm.registers = registers.to_vec();
            let mut talk = Talk::idle();
            talk.bind(&[1; SECRET], &[7; SECRET]);
            tpm.run(&mut talk)
        };
        assert_eq!(bind(&[[1; 32], [2; 32], [0; 32], [7; 32]]), Err(Refused::Unmeasured));
        assert!(matches!(bind(&[[1; 32]; 3]), Err(Refused::Broken(PCR_READ, 0))));
        assert!(matches!(bind(&[[1; 32]; 5]), Err(Refused::Broken(PCR_READ, 0))));
    }

    #[test]
    fn no_answer_is_believed_that_makes_no_sense() {
        let mut tpm = model();
        let (good, bound) = (sealed(&mut tpm, false), sealed(&mut tpm, true));
        // And how many of its answers matter.
        for (job, bind, matter) in [(None, false, 2), (None, true, 3), (Some(good), false, 3), (Some(bound), true, 6)] {
            for cut in 0..3 {
                for step in 0..9 {
                    let (mut tpm, mut talk) = (model(), Talk::idle());
                    match job {
                        None if bind => talk.bind(&[1; SECRET], &[7; SECRET]),
                        None => talk.seal(&[1; SECRET], &[7; SECRET]),
                        Some(sealed) => talk.open(&[1; SECRET], sealed),
                    }
                    for n in 0..20 {
                        let mut answer = tpm.hear(talk.command());
                        if n == step {
                            match cut {
                                0 => answer.truncate(9),
                                1 => answer.push(0),
                                _ => {
                                    answer.truncate(10);
                                    answer[5] = 10;
                                }
                            }
                        }
                        if let Some(out) = talk.answer(&answer) {
                            let right = match job { None => matches!(out, Ok(Outcome::Sealed(_))), Some(_) => out == Ok(Outcome::Secret([7; SECRET])) };
                            // Of the policy's two commands only the code is an answer.
                            let whole = cut == 2 && matter == 6 && matches!(step, 3 | 4);
                            assert!(right == (step >= matter || whole), "{step} {cut} {out:?}");
                            break;
                        }
                        assert!(n < 19);
                    }
                }
            }
        }
        for bytes in [&[][..], &[0], &[0, 1], &[0, 1, 5], &[0, 1, 5, 0, 2, 1], &[0, 0, 0, 0, 0]] {
            assert_eq!(Sealed::read(bytes), None);
        }
        assert_eq!(Sealed::read(&two(&[1; SEALED])), None);
        assert_eq!(Sealed::read(&[two(&[1; SEALED - 4]), two(&[1])].concat()), None);
    }
}
