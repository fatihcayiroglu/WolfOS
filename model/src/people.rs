//! Who uses this machine (ADR-0531). The owner sees the whole volume; anyone
//! else has the folder `people/NAME` and nothing outside it. Who there is, is
//! what folders there are; `people.conf` keeps who was here last and what the
//! owner is called:
//!
//! ```text
//! owner=Ada
//! last=bora
//! ```

pub const FILE: &str = "people.conf";
pub const FOLDER: &str = "people";
/// The most people, the owner among them.
pub const MOST: usize = 8;
/// The most bytes of a name.
pub const NAME: usize = 24;
/// The longest text `store` makes.
pub const FILE_BYTES: usize = 2 * (6 + NAME + 1);
/// The longest `path` there is.
pub const PATH: usize = FOLDER.len() + 1 + NAME;

/// The owner's place among the people.
pub const OWNER: usize = 0;

/// Letters and digits, of any script: a name is a folder's too.
pub fn valid(name: &str) -> bool {
    !name.is_empty() && name.len() <= NAME && name.chars().all(char::is_alphanumeric)
}

/// Whether two names are one to who reads them.
fn same(a: &str, b: &str) -> bool {
    a.chars().flat_map(char::to_lowercase).eq(b.chars().flat_map(char::to_lowercase))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Name {
    text: [u8; NAME],
    len: u8,
}

impl Name {
    const fn owner() -> Self {
        let mut text = [0; NAME];
        let owner = b"Owner";
        let mut n = 0;
        while n < owner.len() {
            text[n] = owner[n];
            n += 1;
        }
        Self { text, len: owner.len() as u8 }
    }
    fn new(name: &str) -> Option<Self> {
        if !valid(name) {
            return None;
        }
        let mut text = [0; NAME];
        text[..name.len()].copy_from_slice(name.as_bytes());
        Some(Self { text, len: name.len() as u8 })
    }
    fn as_str(&self) -> &str {
        core::str::from_utf8(&self.text[..usize::from(self.len)]).unwrap_or("")
    }
}

/// How often somebody's passphrase was wrong, and until when the next try
/// waits: who looks at another person's name meanwhile does not shorten it.
pub type Tries = (u32, u64);

/// The people, and which of them is here.
pub struct People {
    names: [Name; MOST],
    count: usize,
    now: usize,
    tries: [Tries; MOST],
}

impl Default for People {
    fn default() -> Self {
        Self::new()
    }
}

impl People {
    pub const fn new() -> Self {
        Self { names: [Name::owner(); MOST], count: 1, now: OWNER, tries: [(0, 0); MOST] }
    }

    /// The owner alone, with the name `text` gives. More are `found`. How often
    /// passphrases were wrong stays known.
    pub fn load(&mut self, text: &str) {
        *self = Self { tries: self.tries, ..Self::new() };
        if let Some(name) = value(text, "owner").and_then(Name::new) {
            self.names[OWNER] = name;
        }
    }

    /// There is a folder of this name. False if it can't be a person's.
    pub fn found(&mut self, name: &str) -> bool {
        let Some(new) = Name::new(name).filter(|_| self.count < MOST && !self.is_one(name)) else { return false };
        self.names[self.count] = new;
        self.count += 1;
        true
    }

    /// Who was here last, as `text` has it: the owner if they are gone.
    pub fn last(&self, text: &str) -> usize {
        value(text, "last").and_then(|last| (1..self.count).find(|&n| self.name(n) == last)).unwrap_or(OWNER)
    }

    /// Whether somebody is called that, however it is written.
    pub fn is_one(&self, name: &str) -> bool {
        (0..self.count).any(|n| same(self.name(n), name))
    }

    /// Whose folder is called that.
    pub fn find(&self, name: &str) -> Option<usize> {
        (1..self.count).find(|&n| same(self.name(n), name))
    }

    pub fn call_owner(&mut self, name: &str) -> bool {
        let taken = self.find(name).is_some();
        let Some(name) = Name::new(name).filter(|_| !taken) else { return false };
        self.names[OWNER] = name;
        true
    }

    pub const fn count(&self) -> usize {
        self.count
    }
    /// Whether the machine is not one person's alone.
    pub const fn several(&self) -> bool {
        self.count > 1
    }
    pub const fn now(&self) -> usize {
        self.now
    }
    pub fn come(&mut self, person: usize) {
        self.now = if person < self.count { person } else { OWNER };
    }
    pub fn name(&self, person: usize) -> &str {
        self.names[..self.count].get(person).map_or("", Name::as_str)
    }

    /// The next one, or the one before.
    pub fn beside(&self, person: usize, back: bool) -> usize {
        (person + if back { self.count - 1 } else { 1 }) % self.count
    }

    /// Where `person`'s files are: the owner's are the whole volume.
    pub fn path<'a>(&self, person: usize, out: &'a mut [u8; PATH]) -> &'a str {
        let name = self.name(person);
        if person == OWNER || name.is_empty() {
            return "";
        }
        let len = FOLDER.len() + 1 + name.len();
        out[..FOLDER.len()].copy_from_slice(FOLDER.as_bytes());
        out[FOLDER.len()] = b'/';
        out[FOLDER.len() + 1..len].copy_from_slice(name.as_bytes());
        core::str::from_utf8(&out[..len]).unwrap_or("")
    }

    /// What `load` and `last` read.
    pub fn store(&self, out: &mut [u8; FILE_BYTES]) -> usize {
        let mut len = 0;
        let last = if self.now == OWNER { "" } else { self.name(self.now) };
        for part in ["owner=", self.name(OWNER), "\nlast=", last, "\n"] {
            out[len..len + part.len()].copy_from_slice(part.as_bytes());
            len += part.len();
        }
        len
    }

    pub fn tries(&self, person: usize) -> Tries {
        self.tries.get(person).copied().unwrap_or_default()
    }
    pub fn tried(&mut self, person: usize, tries: Tries) {
        if let Some(kept) = self.tries.get_mut(person) {
            *kept = tries;
        }
    }
}

fn value<'a>(text: &'a str, key: &str) -> Option<&'a str> {
    text.lines().find_map(|line| line.strip_prefix(key)?.strip_prefix('=')).map(str::trim)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn people(text: &str, folders: &[&str]) -> People {
        let mut people = People::new();
        people.load(text);
        for folder in folders {
            people.found(folder);
        }
        people
    }

    #[test]
    fn a_machine_is_its_owner_s_until_there_are_others() {
        let mut alone = people("", &[]);
        assert_eq!((alone.count(), alone.several(), alone.name(0), alone.last("last=ada"), alone.beside(0, true)), (1, false, "Owner", 0, 0));
        alone.come(3);
        assert_eq!((alone.now(), alone.path(0, &mut [0; PATH]), alone.path(1, &mut [0; PATH])), (0, "", ""));
    }

    #[test]
    fn who_there_is_comes_from_the_folders_and_who_was_here_from_the_file() {
        let text = "owner=Ayşe\nlast=bora\nlater=1\n";
        let mut some = people(text, &["bora", "Çağla7"]);
        assert_eq!((some.name(0), some.name(1), some.name(2), some.name(3)), ("Ayşe", "bora", "Çağla7", ""));
        assert_eq!((some.last(text), some.last("last=Ayşe"), some.last("last=nobody"), some.last("junk")), (1, 0, 0, 0));
        assert_eq!((some.path(2, &mut [0; PATH]), some.find("BORA"), some.find("ayşe")), ("people/Çağla7", Some(1), None));
        assert_eq!([some.beside(0, true), some.beside(2, false), some.beside(1, false)], [2, 0, 2]);
        some.come(2);
        let mut out = [0; FILE_BYTES];
        let len = some.store(&mut out);
        let kept = core::str::from_utf8(&out[..len]).unwrap();
        assert_eq!(kept, "owner=Ayşe\nlast=Çağla7\n");
        assert_eq!(people(kept, &["bora", "Çağla7"]).last(kept), 2);
    }

    #[test]
    fn names_that_are_no_folder_s_or_another_s_are_refused() {
        for name in ["", "a b", "../x", "a/b", ".", "x\n", "a=b", "1234567890123456789012345", "ne\u{301}"] {
            assert!(!valid(name), "{name:?}");
        }
        let mut some = people("owner=Ada", &["bora", "BORA", "ada", "no body", "1234567890123456789012345"]);
        assert_eq!(some.count(), 2);
        assert!(!some.call_owner("Bora") && !some.call_owner("a b") && some.call_owner("ADA") && some.call_owner("Can"));
        assert_eq!(some.name(0), "Can");
        for n in 0..MOST {
            some.found(["c", "d", "e", "f", "g", "h", "i", "j"][n]);
        }
        assert_eq!(some.count(), MOST);
        let longest = people("owner=123456789012345678901234", &["abcdefghijklmnopqrstuvwx"]);
        let mut longest = longest;
        longest.come(1);
        assert_eq!(longest.store(&mut [0; FILE_BYTES]), FILE_BYTES - 1);
        assert_eq!(longest.path(1, &mut [0; PATH]).len(), PATH);
    }

    #[test]
    fn a_pause_is_kept_for_whom_it_is() {
        let mut some = people("", &["bora"]);
        some.tried(1, (3, 90));
        some.tried(9, (1, 1));
        assert_eq!((some.tries(0), some.tries(1), some.tries(9)), ((0, 0), (3, 90), (0, 0)));
    }
}
