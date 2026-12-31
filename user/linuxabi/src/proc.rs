//! `/proc`: what programs read about the machine and themselves (ADR-0563). Only what
//! is known is there; a program that asks for more is told that there is no such file.

use alloc::{format, string::String, vec::Vec};

use crate::{PAGE, record, theme};

/// One of the files there.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Told {
    Mounts,
    MountInfo,
    Processor,
    Memory,
    Uptime,
    Version,
    Release,
    Volumes,
    Words,
    Name,
    Status,
    Stat,
    Pages,
    Regions,
    /// `/etc/passwd` and `/etc/group`, where a volume has none.
    People,
    Groups,
    /// How the desktop looks, for GTK and Qt (ADR-0629), where a volume has none.
    Theme(theme::File),
}

const FILES: [(&str, Told); 15] = [
    ("mounts", Told::Mounts),
    ("cpuinfo", Told::Processor),
    ("meminfo", Told::Memory),
    ("uptime", Told::Uptime),
    ("version", Told::Version),
    ("filesystems", Told::Volumes),
    ("sys/kernel/osrelease", Told::Release),
    ("self/mounts", Told::Mounts),
    ("self/mountinfo", Told::MountInfo),
    ("self/cmdline", Told::Words),
    ("self/comm", Told::Name),
    ("self/status", Told::Status),
    ("self/stat", Told::Stat),
    ("self/statm", Told::Pages),
    ("self/maps", Told::Regions),
];
/// The link to the program.
pub const PROGRAM: &str = "self/exe";

/// The file `name`, a path from `/proc` on.
pub fn file(name: &str) -> Option<Told> {
    FILES.iter().find(|(known, _)| *known == name).map(|(_, told)| *told)
}
/// What is in a folder there: names, and whether each is a folder too. None: there is
/// no such folder.
pub fn folder(name: &str) -> Option<Vec<(String, bool)>> {
    let mut all: Vec<(String, bool)> = Vec::new();
    for path in FILES.iter().map(|(path, _)| *path).chain([PROGRAM]) {
        let rest = if name.is_empty() { Some(path) } else { path.strip_prefix(name).and_then(|rest| rest.strip_prefix('/')) };
        let Some(rest) = rest else { continue };
        let one = rest.split_once('/').map_or((rest, false), |(folder, _)| (folder, true));
        if !all.iter().any(|(known, _)| known == one.0) {
            all.push((one.0.into(), one.1));
        }
    }
    (!all.is_empty()).then_some(all)
}

/// What the processor says of itself.
#[derive(Clone, Debug, Default)]
pub struct Processor {
    pub maker: String,
    pub name: String,
    pub family: u32,
    pub model: u32,
    pub stepping: u32,
    /// `cpuid`'s registers: 1 in edx and ecx, 7 in ebx.
    pub can: [u32; 3],
}

/// What a processor can, by the names Linux has for the bits.
const CAN: [&[(u32, &str)]; 3] = [
    &[(0, "fpu"), (4, "tsc"), (8, "cx8"), (15, "cmov"), (19, "clflush"), (23, "mmx"), (24, "fxsr"), (25, "sse"), (26, "sse2")],
    &[
        (0, "pni"), (1, "pclmulqdq"), (9, "ssse3"), (12, "fma"), (13, "cx16"), (19, "sse4_1"), (20, "sse4_2"), (22, "movbe"), (23, "popcnt"), (25, "aes"),
        (26, "xsave"), (28, "avx"), (29, "f16c"), (30, "rdrand"),
    ],
    &[(3, "bmi1"), (5, "avx2"), (8, "bmi2"), (9, "erms"), (16, "avx512f"), (18, "rdseed"), (19, "adx"), (29, "sha_ni")],
];

/// What is known when a file is opened.
pub struct Facts<'a> {
    pub processor: Processor,
    /// Hundredths of a second since the machine started.
    pub running: u64,
    pub process: u64,
    pub parent: u64,
    pub threads: usize,
    /// The program's path, and the words it was started with.
    pub program: &'a str,
    pub words: &'a [Vec<u8>],
    /// Pages this process may have, and those it has.
    pub most: u64,
    pub used: u64,
    /// Where each region begins and ends, and what for: 1 read, 2 write, 4 run.
    pub regions: &'a [(u64, u64, u8)],
    pub look: theme::Look,
}

/// Where a volume is, what it is, and whether it can be written.
const MOUNTS: [(&str, &str, bool); 4] = [("/", "wolffs", true), ("/wolfos", "wolffs", false), ("/proc", "proc", false), ("/dev", "devtmpfs", true)];
const fn may(writes: bool) -> &'static str {
    if writes { "rw" } else { "ro" }
}

impl Facts<'_> {
    fn name(&self) -> &str {
        let name = crate::path::split(self.program).1;
        // Linux keeps 15 bytes of it.
        &name[..name.floor_char_boundary(15)]
    }
    /// All pages of its regions.
    fn wide(&self) -> u64 {
        self.regions.iter().map(|(from, to, _)| (to - from) / PAGE).sum()
    }
    fn release() -> String {
        // The third of `uname`'s names.
        record::names()[130..195].iter().take_while(|&&b| b != 0).map(|&b| char::from(b)).collect()
    }

    pub fn text(&self, told: Told) -> Vec<u8> {
        let kib = |pages: u64| pages * (PAGE / 1024);
        let mut out = String::new();
        match told {
            Told::Mounts => MOUNTS.iter().for_each(|(at, kind, writes)| out += &format!("{kind} {at} {kind} {} 0 0\n", may(*writes))),
            Told::MountInfo => {
                for (n, (at, kind, writes)) in (1..).zip(MOUNTS) {
                    // The first holds the others. The volume's number is `stat`'s.
                    let (above, volume) = (u32::from(n > 1), if kind == "wolffs" { 1 } else { n });
                    out += &format!("{n} {above} 0:{volume} / {at} {writes} - {kind} {kind} {writes}\n", writes = may(writes));
                }
            }
            Told::Processor => {
                let cpu = &self.processor;
                let can: Vec<&str> = CAN.iter().zip(cpu.can).flat_map(|(names, bits)| names.iter().filter(move |(bit, _)| bits >> bit & 1 != 0).map(|(_, name)| *name)).collect();
                // One runs all threads of a program, in turn.
                out += &format!(
                    "processor\t: 0\nvendor_id\t: {}\ncpu family\t: {}\nmodel\t\t: {}\nmodel name\t: {}\nstepping\t: {}\nflags\t\t: {}\n\n",
                    cpu.maker, cpu.family, cpu.model, cpu.name, cpu.stepping, can.join(" ")
                );
            }
            // What this process may have, as `sysinfo` says it.
            Told::Memory => {
                let free = kib(self.most.saturating_sub(self.used));
                for (name, value) in [("MemTotal", kib(self.most)), ("MemFree", free), ("MemAvailable", free), ("Buffers", 0), ("Cached", 0), ("SwapTotal", 0), ("SwapFree", 0)] {
                    out += &format!("{:<15} {value:>8} kB\n", format!("{name}:"));
                }
            }
            // How long processors had nothing to do is not told.
            Told::Uptime => out += &format!("{}.{:02} 0.00\n", self.running / 100, self.running % 100),
            Told::Version => out += &format!("Linux version {} (WolfLinux on WolfOS)\n", Self::release()),
            Told::Release => out += &format!("{}\n", Self::release()),
            Told::Volumes => out += "nodev\tproc\nnodev\tdevtmpfs\n\twolffs\n",
            Told::Words => return self.words.iter().flat_map(|word| word.iter().copied().chain([0])).collect(),
            Told::Name => out += &format!("{}\n", self.name()),
            Told::Status => {
                let person = record::PERSON;
                let four = format!("{person}\t{person}\t{person}\t{person}");
                out += &format!("Name:\t{}\nUmask:\t0022\nState:\tR (running)\nTgid:\t{}\nPid:\t{}\nPPid:\t{}\nUid:\t{four}\nGid:\t{four}\n", self.name(), self.process, self.process, self.parent);
                out += &format!("VmSize:\t{:>8} kB\nVmRSS:\t{:>8} kB\nThreads:\t{}\n", kib(self.wide()), kib(self.used), self.threads);
            }
            Told::Stat => {
                // From the state on: field 3 of 52. What isn't known is 0.
                let mut fields = [0u64; 50];
                for (at, value) in [(4, self.parent), (5, self.process), (6, self.process), (18, 20), (20, self.threads as u64), (23, self.wide() * PAGE), (24, self.used), (25, u64::MAX), (38, 17)] {
                    fields[at - 3] = value;
                }
                out += &format!("{} ({}) R", self.process, self.name());
                fields[1..].iter().for_each(|field| out += &format!(" {field}"));
                out.push('\n');
            }
            Told::Pages => out += &format!("{} {} 0 0 0 {} 0\n", self.wide(), self.used, self.wide()),
            Told::People => out += &format!("wolf:x:{0}:{0}:wolf:/home:/bin/sh\n", record::PERSON),
            Told::Groups => out += &format!("wolf:x:{}:\n", record::PERSON),
            Told::Theme(file) => out += &file.text(self.look),
            Told::Regions => {
                for &(from, to, what) in self.regions {
                    let can = |bit: u8, name: char| if what & bit != 0 { name } else { '-' };
                    out += &format!("{from:08x}-{to:08x} {}{}{}p 00000000 00:00 0 \n", can(1, 'r'), can(2, 'w'), can(4, 'x'));
                }
            }
        }
        out.into_bytes()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn say(told: Told) -> String {
        let words = [b"/bin/a-long-program-name".to_vec(), b"two words".to_vec()];
        let facts = Facts {
            processor: Processor { maker: "GenuineWolf".into(), name: "A wolf".into(), family: 6, model: 158, stepping: 9, can: [1 | 1 << 26, 1 << 20, 1 << 5] },
            running: 12_345, process: 7, parent: 3, threads: 2, program: "/bin/a-long-program-name", words: &words,
            most: 1000, used: 250, regions: &[(0x40_0000, 0x40_3000, 5), (0x50_0000, 0x50_1000, 3)], look: theme::Look::default(),
        };
        String::from_utf8(facts.text(told)).unwrap()
    }

    #[test]
    fn folders_have_what_is_in_them() {
        let names = |path| folder(path).unwrap().into_iter().map(|(name, folder)| if folder { name + "/" } else { name }).collect::<Vec<_>>();
        assert_eq!(names(""), ["mounts", "cpuinfo", "meminfo", "uptime", "version", "filesystems", "sys/", "self/"]);
        assert_eq!(names("sys"), ["kernel/"]);
        assert!(names("self").contains(&"exe".into()) && names("self").contains(&"maps".into()));
        assert_eq!((folder("sel"), folder("self/maps"), file("self"), file("self/maps")), (None, None, None, Some(Told::Regions)));
        assert!(FILES.iter().all(|(name, told)| file(name) == Some(*told) && !say(*told).is_empty()));
    }

    #[test]
    fn each_file_is_as_programs_read_it() {
        assert_eq!(say(Told::Mounts).lines().next(), Some("wolffs / wolffs rw 0 0"));
        assert_eq!(say(Told::MountInfo).lines().nth(1), Some("2 1 0:1 / /wolfos ro - wolffs wolffs ro"));
        assert!(say(Told::Processor).contains("\nflags\t\t: fpu sse2 sse4_2 avx2\n"));
        assert!(say(Told::Memory).starts_with("MemTotal:           4000 kB\nMemFree:            3000 kB\n"));
        assert_eq!(say(Told::Uptime), "123.45 0.00\n");
        assert_eq!(say(Told::Release), "5.10.0-wolfos\n");
        assert_eq!(say(Told::Name), "a-long-program-\n");
        assert_eq!(say(Told::Words), "/bin/a-long-program-name\0two words\0");
        assert!(say(Told::Status).contains("\nVmSize:\t      16 kB\nVmRSS:\t    1000 kB\nThreads:\t2\n"));
        assert_eq!((&*say(Told::People), &*say(Told::Groups)), ("wolf:x:1000:1000:wolf:/home:/bin/sh\n", "wolf:x:1000:\n"));
        assert_eq!(say(Told::Pages), "4 250 0 0 0 4 0\n");
        assert_eq!(say(Told::Regions), "00400000-00403000 r-xp 00000000 00:00 0 \n00500000-00501000 rw-p 00000000 00:00 0 \n");
    }

    /// On Linux itself: as many fields as it has, and the same ones where they count.
    #[test]
    #[cfg(target_os = "linux")]
    fn a_stat_has_linux_fields() {
        let real = std::fs::read_to_string("/proc/self/stat").unwrap();
        let after = |text: &str| text.rsplit_once(") ").unwrap().1.split_whitespace().map(String::from).collect::<Vec<_>>();
        let (real, ours) = (after(&real), after(&say(Told::Stat)));
        assert_eq!(real.len(), ours.len());
        assert_eq!((&ours[1][..], &ours[17][..], &ours[20][..], &ours[21][..]), ("3", "2", "16384", "250"));
        let threads: usize = std::fs::read_dir("/proc/self/task").unwrap().count();
        assert!(real[17].parse::<usize>().unwrap().abs_diff(threads) < 64);
    }
}
