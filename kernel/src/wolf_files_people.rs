//! Whose files WolfFiles' volume shows (ADR-0531): the owner's are all of
//! them, and anyone else's are the folder `people/NAME`, which is the root of
//! every path until somebody else is here.

use super::*;
use wolfos_model::people::{self, FILE, FILE_BYTES, FOLDER, OWNER, PATH};

/// Room for the file, and for what a person wrote into it by hand.
const TEXT: usize = 4 * FILE_BYTES;

impl Files<'_> {
    /// The files below the folder at `path` of the volume, and no others, from
    /// now on; with `""` all of them. Nothing of whoever was here before is
    /// left in the window.
    fn enter(&mut self, path: &str) -> Result<(), Error> {
        self.stop_sealing();
        self.volume.as_mut().ok_or(Error::NotFormatted)?.enter(path)?;
        self.sealed = None;
        self.forget_rows();
        self.home();
        self.view.fill(0);
        self.origins.fill(0);
        (self.undo, self.last, self.work, self.marks, self.tabs) = (None, None, None, Marks::NEW, Tabs::NEW);
        (self.edit, self.waits, self.copied, self.order) = (None, None, None, Order::Name);
        (self.trail, self.peek) = (Trail::NEW, None);
        Ok(())
    }

    /// Whether everything is seen, which is the owner's alone.
    pub fn all_seen(&self) -> bool {
        self.people.now() == OWNER
    }

    /// See who there is, and who was here last. For the owner, or before
    /// anybody is here.
    pub fn read_people(&mut self) -> usize {
        let mut bytes = [0; TEXT];
        let len = self.read_file(FILE, &mut bytes).unwrap_or(0);
        let text = core::str::from_utf8(&bytes[..len]).unwrap_or("");
        let now = self.people.now();
        self.people.load(text);
        if let Some(volume) = &self.volume
            && let Some(id) = volume.find(FOLDER).and_then(|folder| folder.id())
        {
            for entry in volume.children(id).filter(|entry| entry.is_dir()) {
                self.people.found(entry.name());
            }
        }
        self.people.come(now);
        self.people.last(text)
    }

    fn keep_people(&mut self) -> Result<(), Error> {
        let mut text = [0; FILE_BYTES];
        let len = self.people.store(&mut text);
        self.write_file(FILE, &text[..len])
    }

    /// `person` is here from now on, or the owner if their folder is gone.
    /// Who that is.
    pub fn come(&mut self, person: usize) -> Result<usize, Error> {
        if self.let_in && person == self.people.now() {
            return Ok(person);
        }
        self.let_in = false;
        self.enter("")?;
        let last = self.read_people();
        let mut path = [0; PATH];
        let there = self.people.path(person, &mut path);
        let person = if self.entry(there).is_some_and(|entry| entry.is_dir()) { person } else { OWNER };
        self.people.come(person);
        // Should that not be kept, the machine starts with somebody else's name.
        let kept = if person == last { Ok(()) } else { self.keep_people() };
        let mut path = [0; PATH];
        if let Err(why) = self.enter(self.people.path(person, &mut path)) {
            // Everything is seen still: that is the owner's alone.
            self.people.come(OWNER);
            return Err(why);
        }
        self.lock_files();
        kept.map(|()| person)
    }

    /// Give somebody a folder of their own.
    pub fn add_person(&mut self, name: &str) -> Result<(), Error> {
        self.for_the_owner()?;
        if !people::valid(name) {
            return Err(Error::BadName);
        }
        if self.people.is_one(name) {
            return Err(Error::AlreadyExists);
        }
        if self.people.count() == people::MOST {
            return Err(Error::DirectoryFull);
        }
        if !self.exists(FOLDER) {
            self.make_folder(FOLDER)?;
        }
        let path = join(FOLDER, name).ok_or(Error::BadName)?;
        self.make_folder(path.as_str())?;
        self.read_people();
        Ok(())
    }

    /// Move somebody's folder to the owner's trash: they are gone, and can be
    /// put back until it is emptied.
    pub fn remove_person(&mut self, name: &str) -> Result<(), Error> {
        self.for_the_owner()?;
        let person = self.people.find(name).ok_or(Error::NotFound)?;
        let mut path = [0; PATH];
        let path = Held::of(self.people.path(person, &mut path));
        self.trash(path.as_str())?;
        self.read_people();
        Ok(())
    }

    /// What the owner is called.
    pub fn name_owner(&mut self, name: &str) -> Result<(), Error> {
        self.for_the_owner()?;
        if !people::valid(name) {
            return Err(Error::BadName);
        }
        if !self.people.call_owner(name) {
            return Err(Error::AlreadyExists);
        }
        self.keep_people()
    }

    fn for_the_owner(&mut self) -> Result<(), Error> {
        if !self.all_seen() {
            return Err(Error::ReadOnly);
        }
        self.read_people();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::names;
    use super::*;

    #[test]
    fn a_person_s_files_are_all_there_are() {
        let mut ram = vec![0u8; RAM_BYTES];
        let mut files = Files::start(&mut ram);
        files.make_folder("people").unwrap();
        files.make_folder("people/ada").unwrap();
        files.write_file("secret.txt", b"the owner's").unwrap();
        files.go_to("docs");
        files.enter("people/ada").unwrap();
        assert!(names(&files).is_empty());
        let mut out = [0; 64];
        for path in ["secret.txt", "hello.txt", "people", "people/ada", "docs/readme.txt"] {
            assert_eq!(files.read_file(path, &mut out), Err(Error::NotFound), "{path}");
            assert!(!files.exists(path));
        }
        files.make_folder("docs").unwrap();
        files.write_file("docs/a.txt", b"hers").unwrap();
        files.write_file("secret.txt", b"hers").unwrap();
        assert_eq!(names(&files), ["docs/", "secret.txt"]);
        files.go_to("docs");
        let mut path = [0; PATH_BYTES];
        assert_eq!((files.path(&mut path), names(&files)), ("docs", vec!["a.txt".to_string()]));
        // Back from the first folder is her root, not the people's folder.
        files.key(BACKSPACE, true, b"");
        assert_eq!((files.path(&mut path), names(&files)), ("", vec!["docs/".to_string(), "secret.txt".into()]));
        assert_eq!(files.enter("people/nobody"), Err(Error::NotFound));
        files.enter("").unwrap();
        assert_eq!(files.read_file("secret.txt", &mut out), Ok(11));
        assert_eq!(files.read_file("people/ada/docs/a.txt", &mut out), Ok(4));
    }

    #[test]
    fn people_come_and_go_and_are_known_at_the_next_start() {
        let mut ram = vec![0u8; RAM_BYTES];
        let mut files = Files::start(&mut ram);
        assert_eq!((files.read_people(), files.people.count(), files.come(3)), (0, 1, Ok(0)));
        assert!(!files.exists(FILE) && files.all_seen());
        files.name_owner("Ayşe").unwrap();
        files.add_person("bora").unwrap();
        files.add_person("Çağla").unwrap();
        for (name, why) in [("BORA", Error::AlreadyExists), ("ayşe", Error::AlreadyExists), ("a/b", Error::BadName), ("", Error::BadName)] {
            assert_eq!(files.add_person(name), Err(why), "{name}");
        }
        let bora = files.people.find("bora").unwrap();
        assert_eq!(files.come(bora), Ok(bora));
        assert!(!files.all_seen() && names(&files).is_empty() && !files.exists(FILE));
        files.write_file("mine.txt", b"bora's").unwrap();
        // Only the owner says who there is.
        assert_eq!([files.add_person("dede"), files.remove_person("Çağla"), files.name_owner("x")], [Err(Error::ReadOnly); 3]);
        // As the next start finds it.
        files.enter("").unwrap();
        files.people = People::new();
        assert_eq!((files.read_people(), files.people.name(0)), (bora, "Ayşe"));
        assert_eq!(files.come(bora), Ok(bora));
        assert!(files.exists("mine.txt"));
        assert_eq!(files.come(OWNER), Ok(OWNER));
        assert_eq!(files.read_people(), OWNER);
        files.remove_person("Bora").unwrap();
        assert_eq!((files.people.count(), files.exists("people/bora"), files.remove_person("bora")), (2, false, Err(Error::NotFound)));
        // Put back from the trash they are there again, with what they had.
        files.put_back("bora").unwrap();
        files.read_people();
        assert!(files.people.find("bora").is_some() && files.exists("people/bora/mine.txt"));
        // Someone whose folder went away meanwhile is not here: the owner is.
        let gone = files.people.find("bora").unwrap();
        files.trash("people/bora").unwrap();
        assert_eq!(files.come(gone + 5), Ok(OWNER));
    }

    #[test]
    fn a_pause_is_not_shortened_by_a_look_at_somebody_else() {
        let mut ram = vec![0u8; RAM_BYTES];
        let mut files = Files::start(&mut ram);
        files.add_person("bora").unwrap();
        files.people.tried(0, (4, 90));
        files.come(1).unwrap();
        files.come(0).unwrap();
        assert_eq!(files.people.tries(0), (4, 90));
    }
}
