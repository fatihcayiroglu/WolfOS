//! Sealing the files of whoever is here (ADR-0534): the small file with their
//! key, and the work of turning what is there, a little at a time.

use super::*;
use wolfos_model::file_seal::{Cipher, Kept, Kind, Stage};
use wolfos_model::vault::Record;

/// The endings of the file and of its copy, for one damaged block is not to
/// cost all files; before them stands the passphrase's salt.
const ENDINGS: [[u8; 3]; 2] = [*b"fil", *b"fi2"];
const BYTES: usize = Kept::BYTES + Record::BYTES;

/// The work under way.
pub struct Sealing {
    work: Turning,
    ids: (u64, u64),
    /// How far what lay there before is erased, once all is turned.
    erased: Option<u64>,
    opening: bool,
    /// It came to its end, or to what stopped it; and somebody was told.
    done: Option<Result<(), Error>>,
    told: bool,
}

/// Whether `path` is a file with a key: only the vault changes those, for
/// without it nobody ever reads the files again.
pub(super) fn is_key(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or("");
    name.starts_with("vault-") && name.len() == 18 && ENDINGS.iter().any(|ending| name.as_bytes().ends_with(ending))
}

impl Files<'_> {
    /// Until the keys are given nothing is written that would lie there to be
    /// read, if whoever is here has sealed files.
    pub(super) fn lock_files(&mut self) {
        let locked = self.volume.as_ref().is_some_and(|volume| volume.children(0).any(|entry| !entry.is_dir() && is_key(entry.name())));
        self.sealing = None;
        if let Some(volume) = &mut self.volume {
            volume.set_seal(if locked { Seal::Locked } else { Seal::None });
        }
        self.sealed = locked.then_some(false);
    }

    /// Whether there are sealed files here whose keys were not given.
    pub fn files_locked(&self) -> bool {
        self.sealed == Some(false)
    }

    /// The key as it is kept, and the passphrase's record beside it: for
    /// `record`, or for whichever there is.
    pub fn read_key(&mut self, record: Option<&Record>) -> Option<(Kept, Record)> {
        let (kept, mut own) = match record {
            Some(record) => ENDINGS.iter().find_map(|&ending| self.read_kept(record.file(ending).as_str()))?,
            None => {
                let mut names = [None; 4];
                for (name, entry) in names.iter_mut().zip(self.volume.as_ref()?.children(0).filter(|entry| !entry.is_dir() && is_key(entry.name()))) {
                    *name = Some(Held::of(entry.name()));
                }
                names.iter().flatten().find_map(|name| self.read_kept(name.as_str()))?
            }
        };
        // That is a file of its own, made later.
        own.spare = self.exists(own.file(*b"key").as_str());
        Some((kept, own))
    }

    fn read_kept(&mut self, path: &str) -> Option<(Kept, Record)> {
        let mut bytes = [0; BYTES];
        if self.read_file(path, &mut bytes) != Ok(BYTES) {
            return None;
        }
        let (kept, own) = bytes.split_at(Kept::BYTES);
        Some((Kept::decode(kept)?, Record::decode(own)?))
    }

    /// Keep the key for the passphrase of `record`.
    pub fn keep_key(&mut self, record: &Record, kept: &Kept) -> Result<(), Error> {
        let mut bytes = [0; BYTES];
        let (first, last) = bytes.split_at_mut(Kept::BYTES);
        first.copy_from_slice(&kept.encode());
        last.copy_from_slice(&record.encode());
        ENDINGS.iter().try_for_each(|&ending| self.write_whole(record.file(ending).as_str(), &bytes))
    }

    /// The key kept for any other passphrase than `record`'s is of no more
    /// use.
    #[cfg(wolfos_desktop)]
    pub fn drop_other_keys(&mut self, record: &Record) {
        self.drop_keys_but(Some(record));
    }

    /// No key is kept any more.
    pub fn drop_keys(&mut self) {
        self.drop_keys_but(None);
    }

    fn drop_keys_but(&mut self, record: Option<&Record>) {
        let own = ENDINGS.map(|ending| record.map(|record| record.file(ending)));
        while let Some(volume) = &mut self.volume {
            let other = volume.children(0).find(|entry| !entry.is_dir() && is_key(entry.name()) && own.iter().flatten().all(|own| own.as_str() != entry.name()));
            let Some(name) = other.map(|entry| Held::of(entry.name())) else { return };
            if volume.remove(&mut self.disk, &mut self.scratch, name.as_str()).is_err() {
                return;
            }
        }
    }

    /// These are the keys, until somebody else is here. With `opening`
    /// nothing is sealed any more. `work`: what is there is to be turned, or
    /// what lay there before erased.
    pub fn give_keys(&mut self, cipher: &'static dyn Cipher, opening: bool, work: bool) {
        self.stop_sealing();
        let Some(volume) = &mut self.volume else { return };
        volume.set_seal(Seal::Keys { cipher, new: !opening });
        self.sealed = Some(true);
        if work || volume.to_turn() {
            self.holds += 2;
            self.sealing = Some(Sealing { work: Turning::default(), ids: (self.holds - 1, self.holds), erased: None, opening, done: None, told: false });
        }
    }

    /// Open what is sealed with the keys that were given, or seal it.
    #[cfg(wolfos_desktop)]
    pub fn turn_to(&mut self, opening: bool) {
        if let Some(cipher) = self.volume.as_ref().and_then(|volume| volume.cipher()) {
            self.give_keys(cipher, opening, true);
        }
    }

    /// Nothing is sealed any more, and no key is needed.
    pub fn take_keys(&mut self) {
        self.stop_sealing();
        if let Some(volume) = &mut self.volume {
            volume.set_seal(Seal::None);
        }
        self.sealed = None;
    }

    pub(super) fn stop_sealing(&mut self) {
        if let (Some(mut sealing), Some(volume)) = (self.sealing.take(), &mut self.volume) {
            volume.stop_turning(sealing.ids, &mut sealing.work);
        }
    }

    /// Go on with the work, without waiting for the disk.
    #[inline(never)]
    pub fn step_seal(&mut self) -> Step {
        let (Some(sealing), Some(volume)) = (&mut self.sealing, &mut self.volume) else { return Step::Done };
        if sealing.done.is_some() {
            return Step::Done;
        }
        let step = match &mut sealing.erased {
            None => volume.turn(&mut self.disk, &mut self.scratch, BY_SEALING, sealing.ids, &mut sealing.work),
            Some(from) => volume.erase(&mut self.disk, &mut self.scratch, BY_SEALING, from),
        };
        match step {
            Ok(Step::Done) if sealing.erased.is_none() && !sealing.opening => {
                sealing.erased = Some(0);
                return Step::Went;
            }
            Ok(Step::Done) => sealing.done = Some(Ok(())),
            Ok(step) => return step,
            Err(why) => sealing.done = Some(Err(why)),
        }
        Step::Done
    }

    /// What came of the work, once it has ended: whether it was opening, and
    /// how many entries could not be turned. Told once.
    pub fn sealing_ended(&mut self) -> Option<(bool, Result<u32, Error>)> {
        let sealing = self.sealing.as_mut().filter(|sealing| !sealing.told)?;
        let came = (sealing.opening, sealing.done?.map(|()| sealing.work.left));
        sealing.told = true;
        // What is not done is remembered: the next start tries again.
        if came == (false, Ok(0)) {
            self.sealing = None;
        }
        Some(came)
    }

    /// The stage the kept key should name now.
    pub fn seal_stage(&self) -> Option<Stage> {
        Some(match &self.sealing {
            Some(Sealing { opening: true, .. }) => Stage::Opening,
            Some(_) => Stage::Sealing,
            None if self.sealed == Some(true) => Stage::Sealed,
            None => return None,
        })
    }

    pub fn seal_kind(&self) -> Kind {
        match (&self.sealing, self.sealed) {
            (_, None) => Kind::Open,
            (_, Some(false)) => Kind::Locked,
            (Some(Sealing { erased: Some(from), done: None, .. }), _) => Kind::Erasing((from.saturating_mul(100) / self.disk.blocks().max(1)).min(99) as u8),
            (Some(sealing), _) => Kind::Turning { opening: sealing.opening, turned: sealing.work.turned, left: sealing.work.left },
            (None, _) => Kind::Sealed,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wolfos_model::argon2id::Cost;
    use wolfos_model::file_seal::{NAME, PIECE};

    struct Turned;
    impl Cipher for Turned {
        fn block(&self, lba: u64, bytes: &mut [u8], _seal: bool) {
            bytes.iter_mut().for_each(|byte| *byte ^= 0x80 | lba as u8);
        }
        fn name(&self, parent: u16, name: &mut [u8; NAME], _seal: bool) {
            name.iter_mut().for_each(|byte| *byte ^= 0x80 | parent as u8);
        }
        fn mix_text(&self, parent: u16, place: u8, text: &[u8], into: &mut [u8; PIECE]) {
            let sum = text.iter().fold(parent as u8 ^ place, |sum, &byte| sum.wrapping_mul(31).wrapping_add(byte));
            into.iter_mut().for_each(|byte| *byte ^= sum);
        }
    }

    fn record(salt: u8) -> Record {
        Record { cost: Cost { blocks: 19 << 10, passes: 3 }, salt: [salt; 16], public: [2; 32], chip: false, spare: false }
    }

    fn work(files: &mut Files<'_>) -> Result<u32, Error> {
        for _ in 0..100_000 {
            files.step_seal();
            if let Some((_, ended)) = files.sealing_ended() {
                return ended;
            }
        }
        panic!("it never ends");
    }

    #[test]
    fn files_are_sealed_locked_and_opened_with_the_key_beside_them() {
        let mut bytes = vec![0; 256 * BLOCK];
        let mut files = Files::start(&mut bytes);
        assert_eq!((files.seal_kind(), files.seal_stage()), (Kind::Open, None));
        let kept = Kept::new(&[7; 32], Stage::Sealing, [1; 32], &[2; 32], &[3; 32]).unwrap();
        files.keep_key(&record(9), &kept).unwrap();
        files.give_keys(&Turned, false, true);
        assert_eq!((files.seal_kind(), files.seal_stage()), (Kind::Turning { opening: false, turned: 0, left: 0 }, Some(Stage::Sealing)));
        assert_eq!(work(&mut files), Ok(0));
        assert_eq!((files.seal_kind(), files.seal_stage()), (Kind::Sealed, Some(Stage::Sealed)));
        let mut out = [0; 4096];
        let len = files.read_file("hello.txt", &mut out).unwrap();
        let text = out[..len].to_vec();
        assert!(!files.disk_bytes().windows(9).any(|part| part == b"hello.txt" || *part == text[..9]));

        // Nobody but the vault touches the key.
        // One of the two may be damaged.
        let name = "vault-09090909.fil";
        let at = files.volume.as_ref().unwrap().find(name).unwrap().size;
        assert_eq!(at, BYTES as u64);
        assert!(files.exists("vault-09090909.fi2"));
        files.write_whole(name, b"damaged").unwrap();
        assert_eq!(files.read_key(Some(&record(9))), Some((kept, record(9))));
        assert_eq!(files.remove(name), Err(Error::ReadOnly));
        assert_eq!(files.trash(name), Err(Error::ReadOnly));
        assert_eq!(files.rename(name, "x"), Err(Error::ReadOnly));
        assert_eq!(files.rename("hello.txt", name), Err(Error::ReadOnly));
        assert_eq!(files.write_file(name, b"1"), Err(Error::ReadOnly));
        assert_eq!(files.copy_file("hello.txt", name), Err(Error::ReadOnly));

        // Whoever comes next has to give the keys.
        assert_eq!(files.come(0), Ok(0));
        assert!(files.files_locked() && files.seal_kind() == Kind::Locked);
        assert_eq!((files.exists("hello.txt"), files.write_file("new", b"1")), (false, Err(Error::Locked)));
        files.write_file("settings.conf", b"layout=us\n").unwrap();
        assert_eq!(files.read_key(None), Some((kept, record(9))));
        assert_eq!(files.read_key(Some(&record(8))), None);
        files.write_file("vault-09090909.key", b"for the recovery key").unwrap();
        assert!(files.read_key(None).unwrap().1.spare);

        files.give_keys(&Turned, true, true);
        assert_eq!(files.seal_stage(), Some(Stage::Opening));
        assert_eq!(work(&mut files), Ok(0));
        files.take_keys();
        files.drop_keys();
        assert!(files.exists("vault-09090909.key"));
        assert_eq!(files.come(0), Ok(0));
        assert_eq!(files.seal_kind(), Kind::Open);
        assert_eq!(files.read_file("hello.txt", &mut out), Ok(len));
        assert!(out[..len] == text);
    }

    #[test]
    fn who_was_let_in_stays_when_the_desktop_begins_again() {
        let mut bytes = vec![0; 256 * BLOCK];
        let mut files = Files::start(&mut bytes);
        files.keep_key(&record(9), &Kept::new(&[7; 32], Stage::Sealing, [1; 32], &[2; 32], &[3; 32]).unwrap()).unwrap();
        files.come(0).unwrap();
        files.give_keys(&Turned, false, true);
        files.let_in = true;
        assert_eq!(files.come(0), Ok(0));
        assert!(files.let_in && !files.files_locked() && files.seal_stage() == Some(Stage::Sealing));
        files.let_in = false;
        files.come(0).unwrap();
        assert!(files.files_locked());
    }
}
