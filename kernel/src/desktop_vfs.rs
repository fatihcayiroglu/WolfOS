//! Normal desktop application VFS: the existing WolfFS volume and a
//! separate, immutable filesystem backed by the kernel's own ELF archive.
//! This is a component mount, not a string-prefix alias or another copy
//! of the application images. AppFiles keeps the PID-owned snapshots.
use super::{Fail, Parts, Store};

pub const ROOT: &str = "system";
const APPS: &str = "system/apps";
/// Packages that come with the system (ADR-0417), when there are any.
const PACKAGES: &str = "system/packages";
const README: &[u8] = b"WolfOS boot files are read-only. Built-in applications: /system/apps.\n";

pub struct BootFiles {
    programs: &'static [(&'static str, &'static str)],
    image: fn(&str) -> Option<&'static [u8]>,
    packages: &'static [(&'static str, &'static [u8])],
}

impl BootFiles {
    pub const fn new(
        programs: &'static [(&'static str, &'static str)],
        image: fn(&str) -> Option<&'static [u8]>,
    ) -> Self {
        Self { programs, image, packages: &[] }
    }

    /// Also show these packages, as `system/packages/NAME.wpkg`.
    pub const fn with_packages(self, packages: &'static [(&'static str, &'static [u8])]) -> Self {
        Self { packages, ..self }
    }

    fn package(&self, path: &str) -> Option<&'static [u8]> {
        let name = path.strip_prefix("system/packages/")?.strip_suffix(".wpkg")?;
        self.packages.iter().find(|(known, _)| *known == name).map(|(_, bytes)| *bytes)
    }

    pub fn bytes(&self, path: &str) -> Result<&'static [u8], Fail> {
        match path {
            ROOT | APPS => Err(Fail::Folder),
            PACKAGES if !self.packages.is_empty() => Err(Fail::Folder),
            "system/readme.txt" => Ok(README),
            _ if path.starts_with("system/packages/") => self.package(path).ok_or(Fail::NotFound),
            _ => {
                let name = path.strip_prefix("system/apps/").and_then(|n| n.strip_suffix(".elf"))
                    .ok_or(Fail::NotFound)?;
                if !self.programs.iter().any(|(p, _)| *p == name) {
                    return Err(Fail::NotFound);
                }
                (self.image)(name).ok_or(Fail::Io)
            }
        }
    }

    pub fn list(&self, path: &str, each: &mut dyn FnMut(&str, bool, u64)) -> Result<(), Fail> {
        match path {
            ROOT => {
                each("apps", true, 0);
                if !self.packages.is_empty() {
                    each("packages", true, 0);
                }
                each("readme.txt", false, README.len() as u64);
            }
            PACKAGES if !self.packages.is_empty() => {
                // In the order given, which the build keeps alphabetical.
                for (name, bytes) in self.packages {
                    let mut full = [0u8; wolfos_model::vfs_path::WOLF_NAME_BYTES];
                    let end = name.len().checked_add(5).filter(|&n| n <= full.len()).ok_or(Fail::Io)?;
                    full[..name.len()].copy_from_slice(name.as_bytes());
                    full[name.len()..end].copy_from_slice(b".wpkg");
                    each(core::str::from_utf8(&full[..end]).map_err(|_| Fail::Io)?, false, bytes.len() as u64);
                }
            }
            APPS => {
                // Deterministic alphabetical pagination, independent of
                // the boot archive's launch order. No heap or image copies.
                let mut previous = "";
                while let Some(name) = self.programs.iter().map(|(name, _)| *name)
                    .filter(|name| *name > previous).min()
                {
                    let mut full = [0u8; wolfos_model::vfs_path::WOLF_NAME_BYTES];
                    let end = name.len().checked_add(4).filter(|&n| n <= full.len()).ok_or(Fail::Io)?;
                    if name.contains('/') || !name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_') {
                        return Err(Fail::Io);
                    }
                    full[..name.len()].copy_from_slice(name.as_bytes());
                    full[name.len()..end].copy_from_slice(b".elf");
                    let size = (self.image)(name).ok_or(Fail::Io)?.len() as u64;
                    each(core::str::from_utf8(&full[..end]).map_err(|_| Fail::Io)?, false, size);
                    previous = name;
                }
            }
            _ => return Err(match self.bytes(path) {
                Ok(_) => Fail::Folder,
                Err(e) => e,
            }),
        }
        Ok(())
    }
}

pub fn is_system_path(path: &str) -> bool {
    path == ROOT || path.strip_prefix(ROOT).is_some_and(|rest| rest.starts_with('/'))
}

pub fn read_boot(boot: &BootFiles, path: &str, out: &mut [u8]) -> Result<usize, Fail> {
    let bytes = boot.bytes(path)?;
    let dest = out.get_mut(..bytes.len()).ok_or(Fail::TooLarge)?;
    dest.copy_from_slice(bytes);
    Ok(bytes.len())
}

/// The primary volume is never silently shadowed. If it already owns a
/// file or directory named `system`, the caller selects primary-only
/// routing. This also preserves files on older, already populated disks.
pub struct MountedStore<'a> {
    primary: &'a mut dyn Store,
    boot: &'a BootFiles,
    mounted: bool,
}

impl<'a> MountedStore<'a> {
    pub fn new(primary: &'a mut dyn Store, boot: &'a BootFiles, mounted: bool) -> Self {
        Self { primary, boot, mounted }
    }

    fn system(&self, path: &str) -> bool {
        self.mounted && is_system_path(path)
    }
}

impl Store for MountedStore<'_> {
    fn read_file(&mut self, path: &str, out: &mut [u8]) -> Result<usize, Fail> {
        if !self.system(path) { return self.primary.read_file(path, out); }
        read_boot(self.boot, path, out)
    }

    fn make_folder(&mut self, path: &str) -> Result<(), Fail> {
        if self.system(path) { return Err(Fail::Permission); }
        self.primary.make_folder(path)
    }

    fn write_file(&mut self, path: &str, data: &[u8]) -> Result<(), Fail> {
        if self.system(path) { return Err(Fail::Permission); }
        self.primary.write_file(path, data)
    }

    fn list(&mut self, path: &str, each: &mut dyn FnMut(&str, bool)) -> Result<(), Fail> {
        if self.system(path) { return self.boot.list(path, &mut |name, folder, _| each(name, folder)); }
        if path != "" || !self.mounted { return self.primary.list(path, each); }
        // Merge the mount directory into an already sorted WolfFS root:
        // directories first, then regular files. Maintain LIST pagination.
        let mut added = false;
        self.primary.list(path, &mut |name, folder| {
            if !added && (!folder || name > ROOT) {
                each(ROOT, true);
                added = true;
            }
            each(name, folder);
        })?;
        if !added { each(ROOT, true); }
        Ok(())
    }

    fn remove(&mut self, path: &str) -> Result<(), Fail> {
        if self.system(path) { return Err(Fail::Permission); }
        self.primary.remove(path)
    }

    fn rename(&mut self, from: &str, to: &str) -> Result<(), Fail> {
        if self.system(from) || self.system(to) { return Err(Fail::Permission); }
        self.primary.rename(from, to)
    }

    fn volume_room(&mut self) -> Option<(u64, u64)> {
        self.primary.volume_room()
    }

    fn changed(&mut self, path: &str) -> Option<u64> {
        if self.system(path) { None } else { self.primary.changed(path) }
    }

    fn ready(&mut self, who: u64, path: &str) -> bool {
        self.system(path) || self.primary.ready(who, path)
    }

    fn room(&mut self, who: u64, bytes: usize) -> bool {
        self.primary.room(who, bytes)
    }

    fn parts(&mut self, path: Option<&str>) -> Option<&mut dyn Parts> {
        if path.is_some_and(|path| self.system(path)) { None } else { self.primary.parts(path) }
    }

    fn info(&mut self, path: &str) -> Result<(u64, bool), Fail> {
        if !self.system(path) { return self.primary.info(path); }
        match self.boot.bytes(path) {
            Ok(bytes) => Ok((bytes.len() as u64, false)),
            Err(Fail::Folder) => Ok((0, true)),
            Err(fail) => Err(fail),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{collections::BTreeMap, string::String, vec::Vec};
    const PROGRAMS: &[(&str, &str)] = &[("z", ""), ("hello", ""), ("a", "")];

    fn image(name: &str) -> Option<&'static [u8]> {
        match name { "hello" => Some(b"\x7fELFhello"), "a" => Some(b"a"), "z" => Some(b"z"), _ => None }
    }

    #[derive(Default)]
    struct Primary {
        files: BTreeMap<String, Vec<u8>>,
        writes: usize,
    }

    impl Store for Primary {
        fn volume_room(&mut self) -> Option<(u64, u64)> { None }
        fn read_file(&mut self, path: &str, out: &mut [u8]) -> Result<usize, Fail> {
            let b = self.files.get(path).ok_or(Fail::NotFound)?;
            out.get_mut(..b.len()).ok_or(Fail::TooLarge)?.copy_from_slice(b);
            Ok(b.len())
        }
        fn make_folder(&mut self, _: &str) -> Result<(), Fail> { self.writes += 1; Ok(()) }
        fn write_file(&mut self, path: &str, bytes: &[u8]) -> Result<(), Fail> {
            self.writes += 1;
            self.files.insert(path.into(), bytes.to_vec());
            Ok(())
        }
        fn list(&mut self, path: &str, each: &mut dyn FnMut(&str, bool)) -> Result<(), Fail> {
            if path != "" { return Err(Fail::NotFound); }
            each("docs", true);
            each("zdir", true);
            for name in self.files.keys().filter(|name| !name.contains('/')) { each(name, false); }
            Ok(())
        }
        fn remove(&mut self, _: &str) -> Result<(), Fail> { self.writes += 1; Ok(()) }
        fn rename(&mut self, _: &str, _: &str) -> Result<(), Fail> { self.writes += 1; Ok(()) }
        fn info(&mut self, path: &str) -> Result<(u64, bool), Fail> {
            self.files.get(path).map(|b| (b.len() as u64, false)).ok_or(Fail::NotFound)
        }
    }

    #[test]
    fn the_boot_archive_is_described_but_never_changed() {
        let boot = BootFiles::new(PROGRAMS, image);
        let mut primary = Primary::default();
        primary.files.insert("n".into(), b"abc".to_vec());
        let mut store = MountedStore::new(&mut primary, &boot, true);
        assert_eq!(store.info("system/apps/hello.elf"), Ok((9, false)));
        assert_eq!(store.info("system/apps"), Ok((0, true)));
        assert_eq!(store.info("system/none"), Err(Fail::NotFound));
        assert_eq!(store.info("n"), Ok((3, false)));
        assert_eq!(store.remove("system/readme.txt"), Err(Fail::Permission));
        assert_eq!(store.rename("system/readme.txt", "x"), Err(Fail::Permission));
        assert_eq!(store.rename("n", "system/x"), Err(Fail::Permission));
        assert_eq!(store.remove("n"), Ok(()));
        assert_eq!(primary.writes, 1);
    }

    #[test]
    fn packages_show_only_when_the_system_has_some() {
        let bare = BootFiles::new(PROGRAMS, image);
        let mut root = Vec::new();
        bare.list(ROOT, &mut |name, folder, _| root.push((name.to_string(), folder))).unwrap();
        assert_eq!(root, [("apps".into(), true), ("readme.txt".into(), false)]);
        assert_eq!(bare.bytes("system/packages"), Err(Fail::NotFound));
        const PKGS: &[(&str, &[u8])] = &[("hello", b"WPKG hello"), ("plot", b"WPKG plot")];
        let boot = BootFiles::new(PROGRAMS, image).with_packages(PKGS);
        root.clear();
        boot.list(ROOT, &mut |name, folder, _| root.push((name.to_string(), folder))).unwrap();
        assert_eq!(root, [("apps".into(), true), ("packages".into(), true), ("readme.txt".into(), false)]);
        let mut listed = Vec::new();
        boot.list(PACKAGES, &mut |name, folder, size| listed.push((name.to_string(), folder, size))).unwrap();
        assert_eq!(listed, [("hello.wpkg".into(), false, 10), ("plot.wpkg".into(), false, 9)]);
        assert_eq!(boot.bytes("system/packages/plot.wpkg"), Ok(&b"WPKG plot"[..]));
        assert_eq!(boot.bytes("system/packages/plot"), Err(Fail::NotFound));
        assert_eq!(boot.bytes("system/packages/other.wpkg"), Err(Fail::NotFound));
        assert_eq!(boot.bytes("system/packages"), Err(Fail::Folder));
        let mut primary = Primary::default();
        let mut store = MountedStore::new(&mut primary, &boot, true);
        assert_eq!(store.write_file("system/packages/plot.wpkg", b"changed"), Err(Fail::Permission));
        assert_eq!(primary.writes, 0);
    }

    #[test]
    fn archive_is_readable_but_cannot_be_mutated_or_fall_back() {
        let mut primary = Primary::default();
        primary.files.insert("systemx".into(), b"primary".to_vec());
        primary.files.insert("system/apps/missing.elf".into(), b"not boot archive".to_vec());
        let boot = BootFiles::new(PROGRAMS, image);
        let mut store = MountedStore::new(&mut primary, &boot, true);
        let mut out = [0; 16];
        assert_eq!(store.read_file("system/apps/hello.elf", &mut out), Ok(9));
        assert_eq!(&out[..9], b"\x7fELFhello");
        assert_eq!(store.read_file("system/apps/hello.elf", &mut out[..8]), Err(Fail::TooLarge));
        assert_eq!(store.read_file("system", &mut out), Err(Fail::Folder));
        assert_eq!(store.read_file("system/apps/missing.elf", &mut out), Err(Fail::NotFound));
        assert_eq!(store.read_file("systemx", &mut out), Ok(7));
        assert_eq!(&out[..7], b"primary");
        assert_eq!(store.make_folder("system/new"), Err(Fail::Permission));
        assert_eq!(store.write_file("system/apps/hello.elf", b"changed"), Err(Fail::Permission));
        assert_eq!(store.write_file("data/note/local", b"ok"), Ok(()));
        assert_eq!(primary.writes, 1);
    }

    #[test]
    fn mount_root_merges_in_directory_order_and_archive_listing_is_sorted() {
        let mut p = Primary::default();
        p.files.insert("afile".into(), Vec::new());
        let boot = BootFiles::new(PROGRAMS, image);
        let mut s = MountedStore::new(&mut p, &boot, true);
        let mut rows = Vec::new();
        s.list("", &mut |n, d| rows.push((n.to_string(), d))).unwrap();
        assert_eq!(rows, [("docs".into(), true), ("system".into(), true), ("zdir".into(), true), ("afile".into(), false)]);
        rows.clear();
        s.list(APPS, &mut |n, d| rows.push((n.to_string(), d))).unwrap();
        assert_eq!(rows, [("a.elf".into(), false), ("hello.elf".into(), false), ("z.elf".into(), false)]);
        assert_eq!(s.list("system/apps/hello.elf", &mut |_, _| {}), Err(Fail::Folder));
    }

    #[test]
    fn primary_collision_does_not_hide_preexisting_user_data() {
        let mut p = Primary::default();
        p.files.insert("system".into(), b"existing".to_vec());
        let boot = BootFiles::new(PROGRAMS, image);
        let mut s = MountedStore::new(&mut p, &boot, false);
        let mut out = [0; 32];
        assert_eq!(s.read_file(ROOT, &mut out), Ok(8));
        assert_eq!(&out[..8], b"existing");
        assert_eq!(s.read_file("system/apps/hello.elf", &mut out), Err(Fail::NotFound));
        let mut count = 0;
        s.list("", &mut |n, _| { if n == ROOT { count += 1; } }).unwrap();
        assert_eq!(count, 1);
    }
}
