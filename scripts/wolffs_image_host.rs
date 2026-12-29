//! Files in and out of a disk image that holds a WolfFS volume, through the
//! kernel's own `wolffs.rs` (ADR-0456). For the desktop's smokes, which put
//! pictures on a disk and look at the ones the desktop saved.
//!
//!     wolffs_image_host IMAGE format | mkdir PATH | put PATH FILE | get PATH FILE
//!                              | many FOLDER COUNT | check
//!
//! Blocks are 512 bytes, as on the emulated disks. Built and run by
//! `wolffs_image.py`.
use std::fs::{self, File, OpenOptions};
use std::os::unix::fs::FileExt;
use wolffs::{Disk, IoError, PATH_BYTES, VolumeOf, format};

/// As large as the kernel's own data volume.
type Volume = VolumeOf<16384>;

const BLOCK: usize = 512;

struct Image(File);

impl Disk for Image {
    fn block_size(&self) -> usize {
        BLOCK
    }
    fn blocks(&self) -> u64 {
        self.0.metadata().map_or(0, |data| data.len() / BLOCK as u64)
    }
    fn read(&mut self, lba: u64, block: &mut [u8]) -> Result<(), IoError> {
        self.0.read_exact_at(block, lba * BLOCK as u64).map_err(|_| IoError)
    }
    fn write(&mut self, lba: u64, block: &[u8]) -> Result<(), IoError> {
        self.0.write_all_at(block, lba * BLOCK as u64).map_err(|_| IoError)
    }
    fn flush(&mut self) -> Result<(), IoError> {
        self.0.sync_data().map_err(|_| IoError)
    }
}

fn main() {
    let words: Vec<String> = std::env::args().skip(1).collect();
    let words: Vec<&str> = words.iter().map(String::as_str).collect();
    let (image, words) = words.split_first().expect("an image");
    let mut disk = Image(OpenOptions::new().read(true).write(true).open(image).expect("the image opens"));
    let mut scratch = [0; BLOCK];
    if words == ["format"] {
        return format(&mut disk, &mut scratch).expect("format");
    }
    let mut volume = None;
    Volume::mount_into(&mut volume, &mut disk, &mut scratch).expect("the image has a volume");
    let volume = volume.as_mut().expect("mounted");
    match words {
        ["mkdir", path] => volume.mkdir(&mut disk, &mut scratch, path).expect("mkdir"),
        ["put", path, file] => {
            volume.write(&mut disk, &mut scratch, path, &fs::read(file).expect("the file reads")).expect("put");
        }
        ["get", path, file] => {
            let entry = volume.find(path).expect("no such file on the volume");
            let mut bytes = vec![0; entry.size as usize];
            // The contents' checksum is checked too.
            volume.read(&mut disk, &mut scratch, path, &mut bytes).expect("get");
            fs::write(file, bytes).expect("the file is written");
        }
        // So many files in one folder, each holding its own name.
        ["many", folder, count] => {
            for n in 0..count.parse::<u32>().expect("a count") {
                let name = format!("file{n:05}");
                volume.write(&mut disk, &mut scratch, &format!("{folder}/{name}"), name.as_bytes()).expect("many");
            }
        }
        // Every file is whole; how many entries there are.
        ["check"] => {
            let mut path = [0; PATH_BYTES];
            for entry in volume.files() {
                let path = volume.path(&entry, &mut path).expect("a path");
                volume.read(&mut disk, &mut scratch, path, &mut vec![0; entry.size as usize]).expect(path);
            }
            println!("{}", volume.entries().count());
        }
        _ => panic!("format | mkdir PATH | put PATH FILE | get PATH FILE | many FOLDER COUNT | check"),
    }
}
