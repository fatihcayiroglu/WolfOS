//! What a TPM 2.0 is told so that it keeps a secret and gives it back for a
//! password alone (ADR-0525): the commands, one after the other, and what
//! their answers say. The caller carries them to the TPM.
//!
//! The secret is a sealed object below a storage key the TPM makes anew each
//! time from its own seed (the ECC P-256 template of the TCG's profile). What
//! the TPM hands out of the object can be kept anywhere; only this TPM opens
//! it. The object counts for the TPM's guard against trying many passwords.
//!
//! Numbers and layouts: TCG TPM 2.0 Library, parts 2 and 3; checked against
//! libtpms in `make desktop-hibernate-smoke`. No allocation.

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
const OWNER: u32 = 0x4000_0001;
const PASSWORD: u32 = 0x4000_0009;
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

/// Why there is no answer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refused {
    /// Not the password.
    Password,
    /// Too many wrong ones: the TPM takes none for a while.
    Guard,
    /// It is not this TPM's, or the TPM was cleared.
    Stranger,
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
}

/// A length of two bytes and so much, and what is behind it.
fn sized(bytes: &[u8]) -> Option<(&[u8], &[u8])> {
    let (len, rest) = bytes.split_first_chunk::<2>()?;
    rest.split_at_checked(usize::from(u16::from_be_bytes(*len)))
}

/// What the TPM is to do.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Job {
    Seal,
    Open(Sealed),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Stage {
    Storage,
    /// The TPM was not started by the firmware; then the command again.
    Start(u32),
    Create,
    Load,
    Unseal,
    /// Take an object back; the other one after it.
    Flush(Option<u32>),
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
    storage: u32,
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
        Self { job: Job::Seal, stage: Stage::Done, password: [0; SECRET], secret: [0; SECRET], storage: 0, out: None, command: [0; LONGEST], len: 0 }
    }

    /// Have `secret` kept, for whoever has `password`.
    pub fn seal(&mut self, password: &[u8; SECRET], secret: &[u8; SECRET]) {
        self.begin(Job::Seal, password);
        self.secret = *secret;
    }

    /// Ask for what is in `sealed`.
    pub fn open(&mut self, password: &[u8; SECRET], sealed: Sealed) {
        self.begin(Job::Open(sealed), password);
    }

    fn begin(&mut self, job: Job, password: &[u8; SECRET]) {
        self.forget();
        (self.job, self.password) = (job, *password);
        self.make_storage();
    }

    /// Overwrite what is secret here.
    pub fn forget(&mut self) {
        wipe(&mut self.password);
        wipe(&mut self.secret);
        wipe(&mut self.command);
        (self.stage, self.storage, self.out, self.len) = (Stage::Done, 0, None, 0);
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
            Stage::Storage if rc == 0x100 => {
                self.stage = Stage::Start(CREATE_PRIMARY);
                self.write(PLAIN, STARTUP, |out| out.put(&[0, 0]));
                return None;
            }
            // Another one was as quick to start it.
            Stage::Start(_) if matches!(rc, 0 | 0x100) => self.make_storage(),
            Stage::Start(_) => return self.end(Err(Refused::Broken(code, rc))),
            Stage::Storage => match (rc, body.first_chunk::<4>()) {
                (0, Some(handle)) => {
                    self.storage = u32::from_be_bytes(*handle);
                    match self.job {
                        Job::Seal => self.create(),
                        Job::Open(sealed) => self.load(&sealed),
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
                self.flush(self.storage, None, match made.flatten() {
                    Some(sealed) => Ok(Outcome::Sealed(sealed)),
                    None => Err(Refused::Broken(code, rc)),
                });
            }
            Stage::Load => match (rc, body.first_chunk::<4>()) {
                (0, Some(handle)) => self.unseal(u32::from_be_bytes(*handle)),
                // The integrity check of the private part, or its size.
                _ => self.flush(self.storage, None, Err(if matches!(plain(rc), 0x9f | 0x95 | 0x9a) { Refused::Stranger } else { Refused::Broken(code, rc) })),
            },
            Stage::Unseal => {
                let data = (rc == 0).then(|| sized(body.get(4..)?)?.0.try_into().ok()).flatten();
                let object = u32::from_be_bytes([self.command[10], self.command[11], self.command[12], self.command[13]]);
                self.flush(object, Some(self.storage), match (data, rc) {
                    (Some(secret), _) => Ok(Outcome::Secret(secret)),
                    (None, 0x921) => Err(Refused::Guard),
                    (None, rc) if matches!(plain(rc), PASSWORD_WRONG | PASSWORD_WRONG_FREE) => Err(Refused::Password),
                    (None, rc) => Err(Refused::Broken(code, rc)),
                });
            }
            // What was made is made, whether the TPM forgets the key or not:
            // it does at the next start.
            Stage::Flush(Some(next)) => {
                let out = self.out.take()?;
                self.flush(next, None, out);
            }
            Stage::Flush(None) => {
                let out = self.out.take()?;
                return self.end(out);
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

    fn create(&mut self) {
        self.stage = Stage::Create;
        let (storage, password, mut secret) = (self.storage, self.password, self.secret);
        self.write(WITH_SESSION, CREATE, |out| {
            out.put(&storage.to_be_bytes());
            out.password(&[]);
            out.put(&(2 * (2 + SECRET) as u16).to_be_bytes());
            out.sized(&password);
            out.sized(&secret);
            out.sized(&OBJECT);
            out.put(&[0; 6]);
        });
        wipe(&mut secret);
    }

    fn load(&mut self, sealed: &Sealed) {
        self.stage = Stage::Load;
        let storage = self.storage;
        self.write(WITH_SESSION, LOAD, |out| {
            out.put(&storage.to_be_bytes());
            out.password(&[]);
            out.put(sealed.bytes());
        });
    }

    fn unseal(&mut self, object: u32) {
        self.stage = Stage::Unseal;
        let password = self.password;
        self.write(WITH_SESSION, UNSEAL, |out| {
            out.put(&object.to_be_bytes());
            out.password(&password);
        });
    }

    fn flush(&mut self, object: u32, next: Option<u32>, out: Result<Outcome, Refused>) {
        (self.stage, self.out) = (Stage::Flush(next), Some(out));
        self.write(PLAIN, FLUSH, |out| out.put(&object.to_be_bytes()));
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
        self.put(&(9 + password.len() as u32).to_be_bytes());
        self.put(&PASSWORD.to_be_bytes());
        self.put(&[0, 0, 0]);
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
    }

    fn model() -> Model {
        Model { started: true, seed: 0x5a, loaded: Vec::new(), wrong: 0, owned: false, busy: 0 }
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
                    assert_eq!(rest, [&two(&OBJECT)[..], &[0; 6]].concat());
                    let private: Vec<u8> = sensitive.iter().map(|byte| byte ^ self.seed).chain([self.seed]).collect();
                    let body = [two(&private), two(&OBJECT), two(b"creation")].concat();
                    said(0, &[&(body.len() as u32).to_be_bytes(), &body[..]].concat())
                }
                LOAD => {
                    let private = sized(rest).unwrap().0;
                    if private.last() != Some(&self.seed) {
                        return said(0x1df, &[]);
                    }
                    let object = private.iter().map(|byte| byte ^ self.seed).collect();
                    let handle = self.keep(object);
                    said(0, &handle)
                }
                UNSEAL => {
                    if self.wrong == 3 {
                        return said(0x921, &[]);
                    }
                    let object = self.at(&body[..4]).clone().unwrap();
                    let (own, rest) = sized(&object).unwrap();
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
                    assert!(self.loaded.iter().all(Option::is_none), "nothing stays in the TPM");
                    return out;
                }
            }
            panic!("it does not end")
        }
    }

    fn sealed(tpm: &mut Model) -> Sealed {
        let mut talk = Talk::idle();
        talk.seal(&[1; SECRET], &[7; SECRET]);
        let Ok(Outcome::Sealed(sealed)) = tpm.run(&mut talk) else { panic!() };
        assert_eq!(Sealed::read(sealed.bytes()), Some(sealed));
        sealed
    }

    #[test]
    fn a_secret_comes_back_for_its_password_only() {
        let mut tpm = Model { started: false, busy: 2, ..model() };
        let sealed = sealed(&mut tpm);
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
    fn no_answer_is_believed_that_makes_no_sense() {
        let mut tpm = model();
        let good = sealed(&mut tpm);
        for job in [None, Some(good)] {
            for cut in 0..3 {
                for step in 0..5 {
                    let (mut tpm, mut talk) = (model(), Talk::idle());
                    match job {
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
                            assert!(right == (step >= if job.is_none() { 2 } else { 3 }), "{step} {cut} {out:?}");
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
