//! Build an actual standalone x86-64 ELF application for the isolated
//! Ring3 QEMU test, never for the normal kernel flavor.
//!
//! Uses GNU binutils from the CI toolchain. The checked independent ELF is
//! embedded as a file blob by include_bytes!(OUT_DIR), NOT as hand-copied
//! machine opcodes inside the kernel. All ELF headers and segment bytes
//! are checked again by the real WolfOS ELF preflight at runtime.
use std::{env, fs, path::PathBuf, process::Command};

#[path = "build/pack.rs"]
mod pack;
#[path = "model/src/packed.rs"]
mod packed;

fn checked(program: &str, args: &[&str]) {
    let status = Command::new(program).args(args).status()
        .unwrap_or_else(|e| panic!("unable to invoke {program}: {e}"));
    assert!(status.success(), "{program} returned {status}");
}
/// The desktop's Ring 3 applications (ADR-0340): ordinary static ELF
/// programs assembled and linked here, then checked by the kernel's ELF
/// loader at run time like any other image.
fn desktop_apps() {
    let path = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    fs::create_dir_all(&path).expect("make OUT_DIR");
    println!("cargo:rerun-if-changed=user/hello.ld");
    println!("cargo:rerun-if-changed=user/sdk/wolfos.inc");
    for name in ["hello", "fault", "count", "spin", "reader", "note", "paint", "heap", "pingd", "ping", "simd"] {
        let source = format!("user/apps/{name}.S");
        println!("cargo:rerun-if-changed={source}");
        let obj = path.join(format!("wolfos-app-{name}.o"));
        let elf = path.join(format!("wolfos-app-{name}.elf"));
        // The SDK's include (ADR-0347) is on the include path.
        checked("as", &["--64", "-I", "user/sdk", "-o", obj.to_str().unwrap(), &source]);
        checked("ld", &["-m", "elf_x86_64", "-nostdlib", "-static",
            "-T", "user/hello.ld", "-o", elf.to_str().unwrap(),
            obj.to_str().unwrap()]);
    }
    c_apps(&path);
    packages(&path);
    rust_apps(&path);
    web_app(&path);
    windows_app(&path);
    linux_app(&path);
}

/// `ring`'s assembly for x86-64 ELF: its build script assembles none for a
/// target without an operating system. The files are the ones its authors
/// generated and ship, unchanged, from the version Cargo.lock names.
fn ring_objects(path: &std::path::Path, cargo: &str) -> Vec<PathBuf> {
    let out = Command::new(cargo).args(["metadata", "--locked", "--format-version", "1"]).output().expect("run cargo metadata");
    assert!(out.status.success(), "cargo metadata: {}", String::from_utf8_lossy(&out.stderr));
    let metadata = String::from_utf8(out.stdout).expect("cargo metadata output");
    let manifests: Vec<&str> = metadata.split("\"manifest_path\":\"").skip(1).filter_map(|rest| rest.split('"').next())
        .filter(|at| at.contains("/ring-") && at.ends_with("/Cargo.toml")).collect();
    assert_eq!(manifests.len(), 1, "one ring in Cargo.lock");
    let ring = PathBuf::from(manifests[0]).parent().unwrap().to_path_buf();
    let mut sources: Vec<PathBuf> = fs::read_dir(ring.join("pregenerated")).expect("ring's assembly")
        .map(|entry| entry.expect("ring's assembly").path())
        .filter(|file| {
            let name = file.file_name().unwrap().to_string_lossy();
            name.ends_with("-elf.S") && name.contains("x86_64")
        }).collect();
    sources.sort();
    assert!(!sources.is_empty(), "ring's assembly for x86-64 ELF");
    let include = |folder: &str| format!("-I{}", ring.join(folder).display());
    sources.iter().map(|source| {
        let object = path.join(source.file_name().unwrap()).with_extension("o");
        checked("gcc", &["-c", &include("include"), &include("pregenerated"), "-o", object.to_str().unwrap(), source.to_str().unwrap()]);
        object
    }).collect()
}

/// `get`, `store` and `browse`, the desktop's programs that speak HTTPS
/// (ADR-0462, ADR-0537, ADR-0538). rustls and ring are ordinary crates, so Cargo builds them, for a target of ours:
/// `x86_64-unknown-none` has no vector registers, which ring needs and the
/// kernel keeps for each program (ADR-0369). The library is built once for
/// all flavors, in a folder of its own, and linked like every program.
fn web_app(path: &std::path::Path) {
    println!("cargo:rerun-if-changed=user/web/src");
    println!("cargo:rerun-if-changed=user/web/Cargo.toml");
    let objects = ring_objects(path, &env::var("CARGO").expect("Cargo names itself"));
    // The browser's own parts, and the letters and pictures it shows.
    for part in ["user/page/src", "user/page/Cargo.toml", "user/wolfbrowser/navigation.rs", "user/win/src/font.rs", "user/win/src/global.rs"] {
        println!("cargo:rerun-if-changed={part}");
    }
    for name in ["get", "store", "browse"] {
        link_library(path, name, &cargo_app(name), &objects);
    }
    // It speaks to printers, without a secret (ADR-0586).
    println!("cargo:rerun-if-changed=user/ipp");
    link_library(path, "print", &cargo_app("print"), &[]);
}

/// `win`, the desktop's program that runs Windows programs (ADR-0515): built
/// as `get` is, as Windows programs use vector registers.
fn windows_app(path: &std::path::Path) {
    println!("cargo:rerun-if-changed=user/winpe");
    println!("cargo:rerun-if-changed=user/wolfdx/src");
    println!("cargo:rerun-if-changed=user/wolfdx/Cargo.toml");
    println!("cargo:rerun-if-changed=Cargo.toml");
    // The fonts are read as the desktop reads them.
    println!("cargo:rerun-if-changed=model/src/font.rs");
    println!("cargo:rerun-if-changed=model/src/fit.rs");
    link_library(path, "win", &cargo_app("win"), &[]);
    short_windows_app(path);
    windows_library(path, "plus", "x86_64", &[]);
    // Assembly of ours says nothing of handlers for exceptions, and has none.
    windows_library(path, "plus32", "i686", &["-C", "target-cpu=pentium4", "-C", "link-arg=/safeseh:no"]);
}

/// `gdiplus.dll`, a library of Windows' own kind that `win` loads when a program
/// asks for it (ADR-0575): the crate in `user/plus`, linked by Rust's own linker.
fn windows_library(path: &std::path::Path, name: &str, machine: &str, flags: &[&str]) {
    for file in ["user/plus", "user/cocoa/src", "model/src"] {
        println!("cargo:rerun-if-changed={file}");
    }
    let cargo = env::var("CARGO").expect("Cargo names itself");
    let directory = env::current_dir().unwrap().join("target/programs");
    let target = format!("{machine}-pc-windows-msvc");
    let mut build = Command::new(&cargo);
    build.args(["rustc", "--locked", "--release", "-p", "wolfos-plus", "--lib", "--crate-type", "cdylib", "--target", &target,
        "-Z", "build-std=core,alloc", "-Z", "build-std-features=compiler-builtins-mem"])
        .arg("--target-dir").arg(&directory)
        .args(["--", "-C", "linker=rust-lld", "-C", "linker-flavor=lld-link", "-C", "link-arg=/nodefaultlib", "-C", "link-arg=/entry:DllMain",
            "-C", "link-arg=/debug:none", "-C", "link-arg=/Brepro"])
        .args(flags)
        .env_remove("CARGO_ENCODED_RUSTFLAGS").env_remove("RUSTFLAGS").env_remove("RUSTC_WRAPPER")
        .env_remove("RUSTC_WORKSPACE_WRAPPER").env_remove("CARGO_BUILD_TARGET");
    let status = build.status().unwrap_or_else(|e| panic!("run cargo for {name}: {e}"));
    assert!(status.success(), "cargo rustc wolfos-plus for {machine} returned {status}");
    fs::copy(directory.join(format!("{target}/release/wolfos_plus.dll")), path.join(format!("wolfos-part-{name}.dll"))).expect("keep a library");
}

/// `win32`, which runs programs of 32-bit Windows (ADR-0545): a program like
/// the others that has another one in it, `win` built for the processors'
/// 32-bit mode, and puts it into the low window.
fn short_windows_app(path: &std::path::Path) {
    println!("cargo:rerun-if-changed=user/win/src");
    let library = cargo_app_for("win32", "i686-wolfos");
    let inner = path.join("win32.image");
    fs::write(&inner, short_image(path, &library)).expect("write the program in win32");
    link_rust(path, "win32", &[("WOLFOS_WIN32", inner.to_str().unwrap())]);
}

/// A 32-bit program as `user/apps/win32.rs` reads it: six words (where it
/// begins, how far it may run, how far it is only read, how long it is in the
/// file and in memory, how many words are to be put right), where those are, and
/// its bytes from address 0 on.
fn short_image(path: &std::path::Path, library: &std::path::Path) -> Vec<u8> {
    let script = std::path::Path::new("user/win32/win32.ld");
    let link = |script: &std::path::Path, name: &str| {
        let elf = path.join(name);
        // Its one segment is only how it is told apart from the linker's own
        // tables: no page of it is ever writable and executable at once.
        checked("ld", &["-m", "elf_i386", "-pie", "--no-dynamic-linker", "-z", "notext", "-z", "noexecstack", "--no-warn-rwx-segments", "-Bsymbolic",
            "--gc-sections", "-T", script.to_str().unwrap(), "-o", elf.to_str().unwrap(), "--start-group", library.to_str().unwrap(), "--end-group"]);
        elf
    };
    let elf = link(script, "wolfos-win32-inner.elf");
    let read = |args: &[&str]| {
        let out = Command::new("readelf").args(args).arg(&elf).output().expect("run readelf");
        assert!(out.status.success(), "readelf {}", elf.display());
        String::from_utf8(out.stdout).expect("readelf output")
    };
    let hex = |word: &str| u32::from_str_radix(word.trim_start_matches("0x"), 16).expect("a number of readelf's");
    let relocations: Vec<u32> = read(&["-rW"]).lines().map(|line| line.split_whitespace().collect::<Vec<_>>())
        .filter(|words| words.get(2).is_some_and(|kind| kind.starts_with("R_386_"))).map(|words| {
            assert_eq!(words[2], "R_386_RELATIVE", "a word of win32 that only a linker could put right");
            hex(words[0])
        }).collect();
    let symbols = read(&["-sW"]);
    let symbol = |name: &str| {
        let line = symbols.lines().map(|line| line.split_whitespace().collect::<Vec<_>>()).find(|words| words.last() == Some(&name));
        hex(line.unwrap_or_else(|| panic!("win32 has no {name}"))[1])
    };
    let (base, bytes) = load_segments(&elf).swap_remove(0);
    assert_eq!(base, 0, "win32 begins at 0");
    // Every address is in the list: elsewhere it is linked as the list makes it.
    let moved_script = path.join("wolfos-win32-moved.ld");
    let text = fs::read_to_string(script).expect("read linker script");
    fs::write(&moved_script, text.replacen("    . = 0;", &format!("    . = {SHIFT:#x};"), 1)).expect("write moved script");
    let (moved_base, there) = load_segments(&link(&moved_script, "wolfos-win32-moved.elf")).swap_remove(0);
    let mut here = bytes.clone();
    for &at in &relocations {
        let word = &mut here[at as usize..at as usize + 4];
        let value = u32::from_le_bytes(word.try_into().unwrap()) + SHIFT as u32;
        word.copy_from_slice(&value.to_le_bytes());
    }
    assert!(moved_base == SHIFT && here == there, "win32 moved by {SHIFT:#x} is not what its list makes it");
    let words = [symbol("wolfos_short_start"), symbol("win32_run_end"), symbol("win32_read_end"), bytes.len() as u32, symbol("win32_end"), relocations.len() as u32];
    let mut image: Vec<u8> = words.iter().chain(&relocations).flat_map(|word| word.to_le_bytes()).collect();
    image.extend(bytes);
    image
}

/// `linux`, the desktop's program that runs Linux programs (ADR-0541), and `mac`.
fn linux_app(path: &std::path::Path) {
    for part in ["user/linuxabi", "user/macho", "user/winpe"] {
        println!("cargo:rerun-if-changed={part}");
    }
    let library = cargo_app("linux");
    let nothing = path.join("no-darwin");
    fs::write(&nothing, []).expect("write an empty file");
    link_library(path, "linux", &library, &[within(path, "linux", &nothing)]);
    // `mac` is the same with what starts programs for macOS in it (ADR-0544):
    // a program for Linux itself, where such a program has its place.
    let starter = path.join("darwin.elf");
    checked("ld", &["-m", "elf_x86_64", "-nostdlib", "-static", "--gc-sections", "-z", "noexecstack", "-Ttext-segment=0x400000", "-e", "_start",
        "--strip-all", "--eh-frame-hdr", "-o", starter.to_str().unwrap(), cargo_app_for("darwin", "x86_64-wolfdarwin").to_str().unwrap()]);
    link_library(path, "mac", &library, &[within(path, "mac", &starter)]);
}

/// An object with the bytes of `file` in it, between two names the program
/// `name` knows.
fn within(path: &std::path::Path, name: &str, file: &std::path::Path) -> PathBuf {
    let (source, object) = (path.join(format!("darwin-in-{name}.S")), path.join(format!("darwin-in-{name}.o")));
    let text = format!(".section .rodata.darwin, \"a\"\n.balign 16\n.global wolfos_darwin_start, wolfos_darwin_end\nwolfos_darwin_start:\n    \
        .incbin \"{}\"\nwolfos_darwin_end:\n.section .note.GNU-stack, \"\", @progbits\n", file.display());
    fs::write(&source, text).expect("write what a program has in it");
    checked("as", &["--64", "-o", object.to_str().unwrap(), source.to_str().unwrap()]);
    object
}

/// Build the crate in `user/NAME` as a static library for our own target.
fn cargo_app(name: &str) -> PathBuf {
    cargo_app_for(name, "x86_64-wolfos")
}
fn cargo_app_for(name: &str, machine: &str) -> PathBuf {
    let machine_file = format!("user/{machine}.json");
    for file in ["Cargo.lock", &machine_file, "user/sdk/rust", &format!("user/{name}")] {
        println!("cargo:rerun-if-changed={file}");
    }
    let cargo = env::var("CARGO").expect("Cargo names itself");
    let target = env::current_dir().unwrap().join("target/programs");
    let package = format!("wolfos-{name}");
    let mut build = Command::new(&cargo);
    build.args(["build", "--locked", "--release", "-p", &package, "--target", &machine_file,
        "-Z", "json-target-spec", "-Z", "build-std=core,alloc,compiler_builtins", "-Z", "build-std-features=compiler-builtins-mem"])
        .arg("--target-dir").arg(&target)
        // The kernel's own flags and wrappers are not for a program.
        .env_remove("CARGO_ENCODED_RUSTFLAGS").env_remove("RUSTFLAGS").env_remove("RUSTC_WRAPPER")
        .env_remove("RUSTC_WORKSPACE_WRAPPER").env_remove("CARGO_BUILD_TARGET")
        .env("TARGET_CFLAGS", "-ffreestanding -fno-stack-protector -fno-asynchronous-unwind-tables -mno-red-zone -Os \
-ffunction-sections -fdata-sections");
    let status = build.status().unwrap_or_else(|e| panic!("run cargo for {package}: {e}"));
    assert!(status.success(), "cargo build {package} returned {status}");
    target.join(format!("{machine}/release/libwolfos_{name}.a"))
}

/// Link such a library, and what it needs besides, like every program.
fn link_library(path: &std::path::Path, name: &str, library: &std::path::Path, objects: &[PathBuf]) {
    let elf = path.join(format!("wolfos-app-{name}.elf"));
    link_movable(path, name, &elf, &|script, table, out, emit| {
        let mut args = vec!["-m", "elf_x86_64", "-nostdlib", "-static", "--gc-sections", "-T", script.to_str().unwrap(),
            "-o", out.to_str().unwrap(), table.to_str().unwrap(), "--start-group", library.to_str().unwrap()];
        args.extend(objects.iter().map(|object| object.to_str().unwrap()));
        args.push("--end-group");
        args.push(if emit { "--emit-relocs" } else { "--strip-all" });
        checked("ld", &args);
    });
}

/// The desktop's programs in Rust (ADR-0356): `no_std` on the
/// `x86_64-unknown-none` target, which uses no floating point or vector
/// registers, statically linked at 0x401000 with the SDK's script.
/// WolfPkg packages (ADR-0417) of two built programs, for the desktop's
/// read-only `/system/packages`: unsigned, so the kernel treats them as
/// from an unverified publisher. The layout is the one `wolfpkg.rs` reads;
/// its tests check that both agree. The hash comes from coreutils'
/// sha256sum, like the other tools this script runs.
fn packages(path: &std::path::Path) {
    println!("cargo:rerun-if-changed=kernel/src/wolfpkg.rs");
    // (name, program, version, permissions requested)
    for (name, program, version, requested) in [("hello", "hello", 0x01_00_00u32, 0u32), ("reader", "reader", 0x01_01_00, 0b1)] {
        let elf = path.join(format!("wolfos-app-{program}.elf"));
        let payload = fs::read(&elf).expect("read program for its package");
        assert!(payload.len() <= 1024 * 1024, "{program} does not fit a package");
        let out = Command::new("sha256sum").arg(&elf).output().expect("run sha256sum");
        assert!(out.status.success(), "sha256sum failed");
        let hex = String::from_utf8(out.stdout).expect("sha256sum output");
        let hex = hex.split_whitespace().next().expect("sha256sum digest");
        assert_eq!(hex.len(), 64);
        let mut bytes = vec![0u8; 168];
        bytes[..4].copy_from_slice(b"WPKG");
        bytes[4..6].copy_from_slice(&1u16.to_le_bytes());
        bytes[8..8 + name.len()].copy_from_slice(name.as_bytes());
        bytes[24..28].copy_from_slice(&version.to_le_bytes());
        bytes[28..32].copy_from_slice(&requested.to_le_bytes());
        bytes[32..36].copy_from_slice(&(payload.len() as u32).to_le_bytes());
        for i in 0..32 {
            bytes[40 + i] = u8::from_str_radix(&hex[2 * i..2 * i + 2], 16).expect("hex digest");
        }
        bytes.extend_from_slice(&payload);
        fs::write(path.join(format!("{name}.wpkg")), bytes).expect("write package");
    }
}

fn rust_apps(path: &std::path::Path) {
    println!("cargo:rerun-if-changed=user/sdk/rust/wolfos.rs");
    println!("cargo:rerun-if-changed=user/sdk/rust/access.rs");
    println!("cargo:rerun-if-changed=user/sdk/rust/wolfshader.rs");
    println!("cargo:rerun-if-changed=user/sdk/rust/heap.rs");
    let rustc = env::var("RUSTC").unwrap_or_else(|_| "rustc".into());
    let sdk = path.join("libwolfos.rlib");
    let mut args = RUST_FLAGS.to_vec();
    args.extend(["--crate-type", "rlib", "--crate-name", "wolfos", "-o", sdk.to_str().unwrap(),
        "user/sdk/rust/wolfos.rs"]);
    checked(&rustc, &args);
    for shared in ["bmp", "calculator", "deflate", "flac", "formula", "integers", "jpeg", "jpeg_writer", "mp3", "picture_edit", "picture_view", "png", "png_writer", "real", "sound_file", "units", "yuv"].map(|name| format!("model/src/{name}.rs")) {
        println!("cargo:rerun-if-changed={shared}");
    }
    println!("cargo:rerun-if-changed=user/apps/picture.rs");
    for name in ["rinfo", "peek", "cube", "gallery", "ask", "serve", "family", "calc", "view", "camera", "media"] {
        link_rust(path, name, &[]);
    }
}

/// How `user/apps`' Rust programs and their SDK are built: position independent
/// (ADR-0358), as the target's prebuilt core is.
const RUST_FLAGS: [&str; 15] = ["--edition=2024", "--target", "x86_64-unknown-none", "-D", "warnings",
    "-C", "opt-level=s", "-C", "panic=abort", "-C", "code-model=small", "-C", "relocation-model=pie",
    "-C", "debuginfo=0"];

/// One of them, with what `variables` tell its source.
fn link_rust(path: &std::path::Path, name: &str, variables: &[(&str, &str)]) {
    let rustc = env::var("RUSTC").unwrap_or_else(|_| "rustc".into());
    let extern_sdk = format!("wolfos={}", path.join("libwolfos.rlib").display());
    let source = format!("user/apps/{name}.rs");
    println!("cargo:rerun-if-changed={source}");
    let elf = path.join(format!("wolfos-app-{name}.elf"));
    link_movable(path, name, &elf, &|script, table, out, emit| {
        let table = format!("link-arg={}", table.display());
        let script = format!("link-arg=-T{}", script.display());
        let mut args = RUST_FLAGS.to_vec();
        // A plain executable, not a static PIE: the kernel takes ET_EXEC.
        args.extend(["-C", &script, "-C", "link-arg=--no-pie", "-C", &table,
            "--extern", &extern_sdk, "-o", out.to_str().unwrap(), &source]);
        if emit {
            args.extend(["-C", "link-arg=--emit-relocs"]);
        } else {
            args.extend(["-C", "strip=symbols"]);
        }
        let status = Command::new(&rustc).args(&args).envs(variables.iter().copied()).status().expect("run rustc");
        assert!(status.success(), "{name}: rustc returned {status}");
    });
}

/// Words a program's start-up code must add its load offset to (ADR-0358):
/// the link-time addresses of every R_X86_64_64 relocation `elf` (linked
/// with --emit-relocs) has in its data segment. The kernel places a
/// program at an offset it chooses and applies no relocation, so code may
/// only use RIP-relative addressing: any other absolute relocation, or one
/// outside `.data`, fails the build.
fn data_relocations(elf: &std::path::Path) -> Vec<u64> {
    let out = Command::new("readelf").args(["-rW", elf.to_str().unwrap()]).output().expect("run readelf");
    assert!(out.status.success(), "readelf -r {}", elf.display());
    let text = String::from_utf8(out.stdout).expect("readelf output");
    let mut section = String::new();
    let mut words = Vec::new();
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("Relocation section '") {
            section = rest.split('\'').next().unwrap_or("").to_string();
            continue;
        }
        let pieces: Vec<&str> = line.split_whitespace().collect();
        if pieces.len() < 3 || !pieces[2].starts_with("R_X86_64_") || section.starts_with(".rela.debug") {
            continue;
        }
        let kind = pieces[2];
        let pc_relative = matches!(kind, "R_X86_64_PC32" | "R_X86_64_PLT32" | "R_X86_64_PC64");
        if pc_relative && section == ".rela.text" {
            continue;
        }
        // A load through the GOT reads one of its words, adjusted below.
        if matches!(kind, "R_X86_64_GOTPCREL" | "R_X86_64_GOTPCRELX" | "R_X86_64_REX_GOTPCRELX") && section == ".rela.text" {
            continue;
        }
        assert!(kind == "R_X86_64_64" && matches!(section.as_str(), ".rela.data" | ".rela.wolfos_relocs"),
            "{}: {kind} in {section} would be wrong wherever the kernel places the program", elf.display());
        words.push(u64::from_str_radix(pieces[0], 16).expect("relocation offset"));
    }
    // Every GOT word holds an address the linker resolved, but for the three
    // at its beginning that are a dynamic linker's, of which there is none:
    // those are 0 and stay so.
    let segments = load_segments(elf);
    let filled = |word: &u64| {
        let inside = |(vaddr, bytes): &(u64, Vec<u8>)| {
            let at = word.checked_sub(*vaddr)? as usize;
            Some(bytes.get(at..at + 8)?.iter().any(|&b| b != 0))
        };
        segments.iter().find_map(inside).expect("a GOT word is in the file")
    };
    let out = Command::new("readelf").args(["-SW", elf.to_str().unwrap()]).output().expect("run readelf");
    let text = String::from_utf8(out.stdout).expect("readelf output");
    for line in text.lines() {
        let pieces: Vec<&str> = line.split_whitespace().collect();
        let Some(at) = pieces.iter().position(|p| p.starts_with(".got") || p.starts_with(".plt")) else { continue };
        assert_eq!(pieces[at], ".got", "{}: {} has no place in a program the kernel loads", elf.display(), pieces[at]);
        let address = u64::from_str_radix(pieces[at + 2], 16).expect("GOT address");
        let size = u64::from_str_radix(pieces[at + 4], 16).expect("GOT size");
        assert_eq!(size % 8, 0);
        words.extend((0..size / 8).map(|i| address + 8 * i).filter(filled));
    }
    words.sort_unstable();
    words
}

/// The start-up code's table (ADR-0358): the link address of `_start`,
/// then how many words to adjust, then their link addresses.
fn relocation_table(path: &std::path::Path, name: &str, words: &[u64]) -> PathBuf {
    let mut asm = String::from(".section .wolfos_relocs, \"aw\"\n.balign 8\n.global __wolfos_link_start\n");
    asm += "__wolfos_link_start:\n    .quad _start\n.global __wolfos_relocs\n__wolfos_relocs:\n";
    asm += &format!("    .quad {}\n", words.len());
    for word in words {
        asm += &format!("    .quad {word:#x}\n");
    }
    asm += ".section .note.GNU-stack, \"\", @progbits\n";
    let source = path.join(format!("wolfos-relocs-{name}.S"));
    let object = path.join(format!("wolfos-relocs-{name}.o"));
    fs::write(&source, asm).expect("write relocation table");
    checked("as", &["--64", "-o", object.to_str().unwrap(), source.to_str().unwrap()]);
    object
}

/// The bytes of `elf`'s LOAD segments as the kernel copies them: each
/// segment's link address and file bytes.
fn load_segments(elf: &std::path::Path) -> Vec<(u64, Vec<u8>)> {
    let out = Command::new("readelf").args(["-lW", elf.to_str().unwrap()]).output().expect("run readelf");
    let text = String::from_utf8(out.stdout).expect("readelf output");
    let file = fs::read(elf).expect("read ELF");
    let hex = |s: &str| u64::from_str_radix(s.trim_start_matches("0x"), 16).expect("readelf number");
    text.lines()
        .filter(|line| line.trim_start().starts_with("LOAD "))
        .map(|line| {
            let pieces: Vec<&str> = line.split_whitespace().collect();
            let (offset, vaddr, filesz) = (hex(pieces[1]) as usize, hex(pieces[2]), hex(pieces[4]) as usize);
            (vaddr, file[offset..offset + filesz].to_vec())
        })
        .collect()
}

/// Where the shifted check links a program: one page table further up,
/// so every address and the page offsets differ.
const SHIFT: u64 = 0x20_1000;

/// Link program `name` with `link(script, table, output, emit_relocs)` so
/// that it runs wherever the kernel places it (ADR-0358): once to find the
/// words to adjust, once more with their table (placed after them, so none
/// of them moves), checked to need exactly those; then a last time without
/// relocation sections. A copy linked `SHIFT` higher must equal the
/// program with its listed words moved by `SHIFT`, byte for byte: what the
/// start-up code does, checked before the program is ever run.
fn link_movable(
    path: &std::path::Path,
    name: &str,
    elf: &std::path::Path,
    link: &dyn Fn(&std::path::Path, &std::path::Path, &std::path::Path, bool),
) {
    let script = std::path::Path::new("user/sdk/c/wolfos.ld");
    let probe = path.join(format!("wolfos-probe-{name}.elf"));
    link(script, &relocation_table(path, name, &[]), &probe, true);
    let words = data_relocations(&probe);
    // The table's own `.quad _start` is one of them, and stays one.
    let table = relocation_table(path, name, &words);
    link(script, &table, &probe, true);
    assert_eq!(data_relocations(&probe), words, "{name}: the table moved a relocated word");
    link(script, &table, elf, false);

    let source = fs::read_to_string(script).expect("read linker script");
    let base = format!("{:#x}", 0x40_1000 + SHIFT);
    let shifted_script = path.join("wolfos-shifted.ld");
    fs::write(&shifted_script, source.replace("0x401000", &base)).expect("write shifted script");
    let shifted = path.join(format!("wolfos-shifted-{name}.elf"));
    link(&shifted_script, &table, &shifted, false);
    let (mut here, there) = (load_segments(elf), load_segments(&shifted));
    assert_eq!(here.len(), there.len(), "{name}: segments differ when shifted");
    for (vaddr, bytes) in &mut here {
        for &word in &words {
            if let Some(at) = word.checked_sub(*vaddr).map(|at| at as usize).filter(|&at| at + 8 <= bytes.len()) {
                let value = u64::from_le_bytes(bytes[at..at + 8].try_into().unwrap()) + SHIFT;
                bytes[at..at + 8].copy_from_slice(&value.to_le_bytes());
            }
        }
        *vaddr += SHIFT;
    }
    for ((a, x), (b, y)) in here.iter().zip(&there) {
        assert!(a == b && x == y, "{name}: moved {SHIFT:#x}, the segment at {b:#x} is not what its table makes it");
    }
}

/// Flags every C program and the C runtime are built with (ADR-0353):
/// freestanding, no floating point or vector registers (the kernel keeps
/// them per program since ADR-0369, but the SDK does not use them yet), no
/// hidden calls back into a libc; and
/// position independent, every reference RIP-relative (ADR-0358).
const C_FLAGS: &[&str] = &[
    "-std=c11", "-Os", "-ffreestanding", "-fno-builtin", "-fPIE", "-fvisibility=hidden",
    "-fno-stack-protector", "-fno-asynchronous-unwind-tables", "-fno-unwind-tables",
    "-fno-tree-loop-distribute-patterns", "-mgeneral-regs-only", "-mno-red-zone",
    "-Wall", "-Wextra", "-Werror", "-I", "user/sdk/c",
];

/// The desktop's programs in C, with the SDK's crt0 and runtime.
fn c_apps(path: &std::path::Path) {
    for file in ["user/sdk/c/wolfos.ld", "user/sdk/c/wolfos.h", "user/sdk/c/crt0.S", "user/sdk/c/wolfos.c"] {
        println!("cargo:rerun-if-changed={file}");
    }
    let compile = |source: &str, obj: &PathBuf| {
        let mut args: Vec<&str> = C_FLAGS.to_vec();
        args.extend(["-c", source, "-o", obj.to_str().unwrap()]);
        checked("gcc", &args);
    };
    let crt0 = path.join("wolfos-sdk-crt0.o");
    let runtime = path.join("wolfos-sdk-runtime.o");
    compile("user/sdk/c/crt0.S", &crt0);
    compile("user/sdk/c/wolfos.c", &runtime);
    for name in ["cinfo", "ls", "plot", "board", "audiocheck", "play", "record", "fetch", "today", "disktest"] {
        let source = format!("user/apps/{name}.c");
        println!("cargo:rerun-if-changed={source}");
        let obj = path.join(format!("wolfos-app-{name}.o"));
        let elf = path.join(format!("wolfos-app-{name}.elf"));
        compile(&source, &obj);
        link_movable(path, name, &elf, &|script, table, out, emit| {
            let mut args = vec!["-m", "elf_x86_64", "-nostdlib", "-static", "-T", script.to_str().unwrap(),
                "-o", out.to_str().unwrap(), crt0.to_str().unwrap(), obj.to_str().unwrap(),
                runtime.to_str().unwrap(), table.to_str().unwrap()];
            if emit {
                args.push("--emit-relocs");
            }
            checked("ld", &args);
        });
    }
}

fn nm_symbol(output: &str, name: &str) -> u64 {
    let matches: Vec<u64> = output.lines().filter_map(|line| {
        let pieces: Vec<&str> = line.split_whitespace().collect();
        if pieces.len() == 3 && pieces[2] == name {
            u64::from_str_radix(pieces[0], 16).ok()
        } else { None }
    }).collect();
    assert_eq!(matches.len(), 1, "missing or ambiguous ELF symbol {name}");
    matches[0]
}

/// Pack every application for the kernel, and the parts some of them ask for, and
/// look that each comes back (ADR-0562, ADR-0575).
fn pack_apps() {
    for source in ["build/pack.rs", "model/src/packed.rs"] {
        println!("cargo:rerun-if-changed={source}");
    }
    let mut all: Vec<_> = fs::read_dir(env::var_os("OUT_DIR").unwrap()).expect("OUT_DIR").map(|entry| entry.expect("a file of OUT_DIR").path()).collect();
    all.retain(|path| path.file_name().and_then(|name| name.to_str()).is_some_and(|name| name.starts_with("wolfos-app-") && name.ends_with(".elf") || name.starts_with("wolfos-part-") && name.ends_with(".dll")));
    // The largest first: each processor takes the next one.
    all.sort_by_cached_key(|path| std::cmp::Reverse(fs::metadata(path).expect("an application").len()));
    let next = std::sync::atomic::AtomicUsize::new(0);
    std::thread::scope(|scope| {
        for _ in 0..std::thread::available_parallelism().map_or(1, usize::from) {
            scope.spawn(|| {
                while let Some(elf) = all.get(next.fetch_add(1, std::sync::atomic::Ordering::Relaxed)) {
                    let whole = fs::read(elf).expect("an application");
                    let small = pack::pack(&whole);
                    let mut back = vec![0; packed::length(&small)];
                    let is_whole = packed::unpack(&small, &mut back, &mut packed::Models::new()).is_some() && back == whole;
                    assert!(is_whole, "{} does not come back", elf.display());
                    fs::write(elf.with_extension("packed"), small).expect("a packed application");
                }
            });
        }
    });
}

fn main() {
    // The normal flavor, built without features, ends its boot in the
    // desktop; every feature flavor keeps its own ending.
    // Each audio proof owns controller reset, stream registers and bus
    // mastering. A translated proof also owns the remapping unit; the
    // AMD-Vi flavor alone inherits its required preceding EDU proof.
    let audio_vtd = env::var_os("CARGO_FEATURE_WOLFAUDIO_HDA_IOMMU_SMOKE").is_some();
    let audio_amd = env::var_os("CARGO_FEATURE_WOLFAUDIO_HDA_AMDVI_SMOKE").is_some();
    let audio_discover = env::var_os("CARGO_FEATURE_WOLFAUDIO_HDA_SMOKE").is_some();
    // The desktop with that device: the same VT-d proof around it.
    let audio_desktop = env::var_os("CARGO_FEATURE_WOLFAUDIO_DESKTOP_SMOKE").is_some();
    if audio_vtd || audio_amd || audio_discover || audio_desktop {
        assert!([audio_vtd, audio_amd, audio_discover, audio_desktop].into_iter().filter(|&on| on).count() == 1,
            "select exactly one WolfAudio proof");
        for (name, _) in env::vars_os() {
            let name = name.to_string_lossy();
            if !name.starts_with("CARGO_FEATURE_") { continue; }
            let allowed = matches!(name.as_ref(), "CARGO_FEATURE_DEFAULT" | "CARGO_FEATURE_SMOKE_EXIT")
                || (audio_discover && matches!(name.as_ref(), "CARGO_FEATURE_WOLFAUDIO_HDA_SMOKE" | "CARGO_FEATURE_WOLFAUDIO_HDA_PLAYBACK_SMOKE"))
                || (audio_desktop && name == "CARGO_FEATURE_WOLFAUDIO_DESKTOP_SMOKE")
                || (audio_vtd && name == "CARGO_FEATURE_WOLFAUDIO_HDA_IOMMU_SMOKE")
                || (audio_amd && matches!(name.as_ref(), "CARGO_FEATURE_WOLFAUDIO_HDA_AMDVI_SMOKE" | "CARGO_FEATURE_QEMU_AMDVI_SMOKE"));
            assert!(allowed, "WolfAudio proof must be exclusive; conflicting {name}");
        }
    }
    println!("cargo::rustc-check-cfg=cfg(wolfos_desktop)");
    // Set only for the no_std launch-contract library that `make test`
    // builds; it keeps the contract's whole public API (ADR-0374).
    println!("cargo::rustc-check-cfg=cfg(wolfos_contract)");
    // The AP stall test (ADR-0367) is the desktop with one fault added.
    let flavor = env::vars_os().any(|(name, _)| {
        let name = name.to_string_lossy();
        name.starts_with("CARGO_FEATURE_") && name != "CARGO_FEATURE_DEFAULT" && name != "CARGO_FEATURE_DESKTOP_AP_STALL"
            && name != "CARGO_FEATURE_WOLFAUDIO_DESKTOP_SMOKE" && name != "CARGO_FEATURE_E1000E_DESKTOP_SMOKE"
            && name != "CARGO_FEATURE_NVME_DESKTOP_SMOKE" && name != "CARGO_FEATURE_AHCI_DESKTOP_SMOKE"
            && name != "CARGO_FEATURE_PROTECTED_DESKTOP_SMOKE" && name != "CARGO_FEATURE_X2APIC_HANDOVER"
            && name != "CARGO_FEATURE_LIVE_USB"
    });
    if !flavor {
        println!("cargo::rustc-cfg=wolfos_desktop");
        desktop_apps();
        pack_apps();
    }
    // WolfFS's write path: the desktop's volume and the disk proofs that
    // format and change a volume.
    println!("cargo::rustc-check-cfg=cfg(wolffs_writer)");
    if !flavor
        || env::var_os("CARGO_FEATURE_NVME_WOLFFS_SMOKE").is_some()
        || env::var_os("CARGO_FEATURE_AHCI_WOLFFS_SMOKE").is_some()
    {
        println!("cargo::rustc-cfg=wolffs_writer");
    }
    // The xHCI driver and its USB audio on translated addresses, behind VT-d
    // or AMD-Vi (ADR-0427).
    let usb_vtd = env::var_os("CARGO_FEATURE_USB_AUDIO_IOMMU_SMOKE").is_some();
    let usb_amd = env::var_os("CARGO_FEATURE_USB_AUDIO_AMDVI_SMOKE").is_some();
    // A Bluetooth controller on the same driver, only translated (ADR-0430).
    let bluetooth_vtd = env::var_os("CARGO_FEATURE_BLUETOOTH_IOMMU_SMOKE").is_some();
    let bluetooth_amd = env::var_os("CARGO_FEATURE_BLUETOOTH_AMDVI_SMOKE").is_some();
    let (usb_vtd, usb_amd) = (usb_vtd || bluetooth_vtd, usb_amd || bluetooth_amd);
    println!("cargo::rustc-check-cfg=cfg(xhci_translated, bluetooth)");
    if bluetooth_vtd || bluetooth_amd {
        println!("cargo::rustc-cfg=bluetooth");
    }
    if usb_vtd || usb_amd {
        println!("cargo::rustc-cfg=xhci_translated");
    }
    // The desktop with its files on a disk behind VT-d (ADR-0434), or with all of its devices, each in a domain of its own (ADR-0435).
    // A normal boot is the latter too (ADR-0473); the feature adds the writes
    // each device is made to try and the unit has to refuse.
    let refused = env::var_os("CARGO_FEATURE_PROTECTED_DESKTOP_SMOKE").is_some();
    let nvme_alone = env::var_os("CARGO_FEATURE_NVME_DESKTOP_SMOKE").is_some();
    let ahci_alone = env::var_os("CARGO_FEATURE_AHCI_DESKTOP_SMOKE").is_some();
    let nic_alone = env::var_os("CARGO_FEATURE_E1000E_DESKTOP_SMOKE").is_some();
    let protected = !flavor && !(nvme_alone || ahci_alone || nic_alone || audio_desktop);
    assert!(protected || !refused, "the devices together must be built alone");
    let (nvme_desktop, ahci_desktop) = (nvme_alone || protected, ahci_alone || protected);
    println!("cargo::rustc-check-cfg=cfg(nvme_desktop, ahci_desktop, desktop_device, protected_desktop)");
    if nvme_desktop {
        println!("cargo::rustc-cfg=nvme_desktop");
    }
    if ahci_desktop {
        println!("cargo::rustc-cfg=ahci_desktop");
    }
    // The Intel 82574L driver, behind VT-d or AMD-Vi only (ADR-0428); the
    // network session every NIC's proof runs; and its cable test.
    let nic_vtd = env::var_os("CARGO_FEATURE_E1000E_IOMMU_SMOKE").is_some();
    let nic_amd = env::var_os("CARGO_FEATURE_E1000E_AMDVI_SMOKE").is_some();
    println!("cargo::rustc-check-cfg=cfg(e1000e, net_session, net_link, net_stack)");
    // The desktop over that driver (ADR-0431), and nothing else beside it.
    let nic_desktop = nic_alone || protected;
    // One device's proof runs the desktop: each owns the remapping unit.
    let devices = [nic_alone, audio_desktop, nvme_alone, ahci_alone, protected].into_iter().filter(|&on| on).count();
    if devices != 0 {
        assert!(devices == 1 && !flavor, "a desktop with a device behind VT-d must be built alone");
        println!("cargo::rustc-cfg=desktop_device");
        if protected {
            println!("cargo::rustc-cfg=protected_desktop");
        }
    }
    // The AMD-Vi unit's producers: the EDU proof and those after it, and the
    // desktop's devices behind either maker's unit (ADR-0475).
    println!("cargo::rustc-check-cfg=cfg(amdvi_unit)");
    if protected || env::var_os("CARGO_FEATURE_QEMU_AMDVI_SMOKE").is_some() {
        println!("cargo::rustc-cfg=amdvi_unit");
    }
    if nic_desktop {
        println!("cargo::rustc-cfg=net_stack");
    }
    if nic_vtd || nic_amd || nic_desktop {
        println!("cargo::rustc-cfg=e1000e");
    }
    if nic_vtd || nic_amd || env::var_os("CARGO_FEATURE_VIRTIO_NET_SMOKE").is_some() {
        println!("cargo::rustc-cfg=net_session");
    }
    if nic_vtd || nic_amd || nic_desktop || env::var_os("CARGO_FEATURE_VIRTIO_NET_LINK_SMOKE").is_some() {
        println!("cargo::rustc-cfg=net_link");
    }
    // The VT-d translation proof (ADR-0395): one driver behind the unit.
    println!("cargo::rustc-check-cfg=cfg(vtd_driver_proof)");
    if env::var_os("CARGO_FEATURE_NVME_IOMMU_SMOKE").is_some() || env::var_os("CARGO_FEATURE_AHCI_IOMMU_SMOKE").is_some() || usb_vtd || nic_vtd || nic_desktop || audio_vtd || audio_desktop || protected || nvme_desktop || ahci_desktop {
        println!("cargo::rustc-cfg=vtd_driver_proof");
    }
    // The AMD-Vi translation proof (ADR-0399): one driver behind the unit,
    // after the EDU proof.
    println!("cargo::rustc-check-cfg=cfg(amdvi_driver_proof)");
    if env::var_os("CARGO_FEATURE_NVME_AMDVI_SMOKE").is_some() || env::var_os("CARGO_FEATURE_AHCI_AMDVI_SMOKE").is_some() || env::var_os("CARGO_FEATURE_WOLFAUDIO_HDA_AMDVI_SMOKE").is_some() || usb_amd || nic_amd {
        println!("cargo::rustc-cfg=amdvi_driver_proof");
    }
    println!("cargo::rustc-check-cfg=cfg(wolfaudio_translated)");
    if audio_vtd || audio_amd || audio_desktop || protected {
        println!("cargo::rustc-cfg=wolfaudio_translated");
    }
    // The AHCI driver core on translated addresses, behind VT-d
    // (ADR-0395) or AMD-Vi (ADR-0399).
    println!("cargo::rustc-check-cfg=cfg(ahci_translated)");
    let ahci_proof = env::var_os("CARGO_FEATURE_AHCI_IOMMU_SMOKE").is_some() || env::var_os("CARGO_FEATURE_AHCI_AMDVI_SMOKE").is_some();
    if ahci_proof || ahci_desktop {
        println!("cargo::rustc-cfg=ahci_translated");
    }
    // The NVMe driver core on translated addresses, behind VT-d
    // (ADR-0200) or AMD-Vi (ADR-0399).
    println!("cargo::rustc-check-cfg=cfg(nvme_translated)");
    let nvme_proof = env::var_os("CARGO_FEATURE_NVME_IOMMU_SMOKE").is_some() || env::var_os("CARGO_FEATURE_NVME_AMDVI_SMOKE").is_some();
    if nvme_proof || nvme_desktop {
        println!("cargo::rustc-cfg=nvme_translated");
    }
    if env::var_os("CARGO_FEATURE_AP_RING3_ELF_SMOKE").is_some() {
        // Separate, independently linked secondary-CPU Ring3 guest.
        // Do not silently reuse the BSP's multi-syscall hello workload.
        println!("cargo:rerun-if-changed=user/ap_ring3.S");
        println!("cargo:rerun-if-changed=user/ap_ring3.ld");
        let out_dir = PathBuf::from(env::var_os("OUT_DIR").unwrap());
        fs::create_dir_all(&out_dir).expect("create AP ELF output");
        let obj = out_dir.join("wolfos-ap-ring3.o");
        let elf = out_dir.join("wolfos-ap-ring3.elf");
        checked("as", &["--64", "-o", obj.to_str().unwrap(),
                         "user/ap_ring3.S"]);
        checked("ld", &["-m", "elf_x86_64", "-nostdlib", "-static",
                         "-T", "user/ap_ring3.ld", "-o",
                         elf.to_str().unwrap(), obj.to_str().unwrap()]);
        let nm = Command::new("nm").arg("-n").arg(&elf).output()
            .expect("nm required for AP Ring3 ELF");
        assert!(nm.status.success(), "AP Ring3 ELF nm failed");
        let map = String::from_utf8(nm.stdout).expect("AP ELF nm not UTF-8");
        for (name, expected) in [
            ("_start", 0x401000),
            ("_after_first_int80", 0x401009),
            ("_after_second_int80", 0x401012),
            ("ap_nonce", 0x402000),
        ] {
            assert_eq!(nm_symbol(&map, name), expected,
                       "AP independently linked ELF symbol mismatch: {name}");
        }
        assert!(fs::metadata(&elf).unwrap().len() < 16384,
                "AP ELF unexpectedly large");
        if env::var_os("CARGO_FEATURE_AP_RING3_DUAL_ELF_SMOKE").is_some() {
            let obj2 = out_dir.join("wolfos-ap-ring3-peer.o");
            let elf2 = out_dir.join("wolfos-ap-ring3-peer.elf");
            checked("as", &["--64", "--defsym", "WOLFOS_FIRST_NONCE=0x33",
                            "--defsym", "WOLFOS_SECOND_NONCE=0x44", "-o",
                            obj2.to_str().unwrap(), "user/ap_ring3.S"]);
            checked("ld", &["-m", "elf_x86_64", "-nostdlib", "-static",
                             "-T", "user/ap_ring3.ld", "-o",
                             elf2.to_str().unwrap(), obj2.to_str().unwrap()]);
            let nm = Command::new("nm").arg("-n").arg(&elf2).output()
                .expect("nm required for second AP ELF");
            assert!(nm.status.success(), "peer AP ELF nm failed");
            let map = String::from_utf8(nm.stdout).expect("peer AP ELF nm not UTF-8");
            for (name, expected) in [
                ("_start", 0x401000), ("_after_first_int80", 0x401009),
                ("_after_second_int80", 0x401012), ("ap_nonce", 0x402000),
            ] {
                assert_eq!(nm_symbol(&map, name), expected, "peer AP ELF symbol mismatch");
            }
            assert!(fs::metadata(&elf2).unwrap().len() < 16384);
            assert_ne!(fs::read(&elf).unwrap(), fs::read(&elf2).unwrap());
        }
        if env::var_os("CARGO_FEATURE_AP_RING3_CONTEXT_MIGRATION_SMOKE").is_some() {
            println!("cargo:rerun-if-changed=user/ap_ring3_migrate.S");
            for (slot, first, second) in [(0, 0x11, 0x22), (1, 0x33, 0x44)] {
                let obj = out_dir.join(format!("wolfos-ap-migrate-{slot}.o"));
                let elf = out_dir.join(format!("wolfos-ap-migrate-{slot}.elf"));
                let timer = env::var_os("CARGO_FEATURE_AP_RING3_TIMER_MIGRATION_SMOKE").is_some();
                let fx = env::var_os("CARGO_FEATURE_AP_RING3_FX_MIGRATION_SMOKE").is_some();
                let repeat = env::var_os("CARGO_FEATURE_AP_RING3_REPEATED_SCHEDULER_SMOKE").is_some();
                let first_def = format!("WOLFOS_FIRST_NONCE={first}");
                let second_def = format!("WOLFOS_SECOND_NONCE={second}");
                let mut args = vec!["--64", "--defsym", &first_def, "--defsym", &second_def];
                if timer { args.extend(["--defsym", "WOLFOS_TIMER_MIGRATION=1"]); }
                if fx { args.extend(["--defsym", "WOLFOS_FX_MIGRATION=1"]); }
                if repeat { args.extend(["--defsym", "WOLFOS_REPEAT_MIGRATION=1"]); }
                args.extend(["-o", obj.to_str().unwrap(), "user/ap_ring3_migrate.S"]);
                checked("as", &args);
                checked("ld", &["-m", "elf_x86_64", "-nostdlib", "-static",
                    "-T", "user/ap_ring3.ld", "-o", elf.to_str().unwrap(), obj.to_str().unwrap()]);
                let nm = Command::new("nm").arg("-n").arg(&elf).output().expect("migration ELF nm");
                assert!(nm.status.success());
                let map = String::from_utf8(nm.stdout).unwrap();
                for (name, expected) in [
                    ("_start", 0x401000), ("ap_nonce", 0x402000),
                    ("_after_first_int80", if fx { 0x401129 } else { 0x401062 }),
                    ("_after_second_int80", if repeat { 0x401145 } else if fx { 0x40113e } else if timer { 0x401077 } else { 0x40106b }),
                    ("_text_end", if repeat { 0x401147 } else if fx { 0x401140 } else if timer { 0x401079 } else { 0x40106d }),
                ] {
                    assert_eq!(nm_symbol(&map, name), expected, "migration symbol {name}");
                }
                if timer {
                    for (name, expected) in [("_timer_cmp", if repeat { 0x401132 } else if fx { 0x40112b } else { 0x401064 }),
                        ("_timer_branch", if repeat { 0x401139 } else if fx { 0x401132 } else { 0x40106b }), ("ap_release", 0x402001)] {
                        assert_eq!(nm_symbol(&map, name), expected, "timer migration symbol {name}");
                    }
                }
                if fx {
                    for (name, expected) in [("fx_cw", 0x402002), ("fx_mxcsr", 0x402004), ("fx_data_end", 0x402158)] {
                        assert_eq!(nm_symbol(&map, name), expected, "FX migration symbol {name}");
                    }
                }
                if repeat {
                    for (name, expected) in [("_timer_pause", 0x401130),
                        ("ap_progress", 0x402158), ("repeat_data_end", 0x402159)] {
                        assert_eq!(nm_symbol(&map, name), expected, "repeated scheduler symbol {name}");
                    }
                }
            }
        }
        return;
    }
    println!("cargo:rerun-if-changed=user/yield.S");
    println!("cargo:rerun-if-changed=user/event_wait.S");
    if env::var_os("CARGO_FEATURE_P2_RING3_YIELD_SMOKE").is_some()
        || env::var_os("CARGO_FEATURE_P3_RING3_EVENT_WAIT_HARDWARE_SMOKE").is_some()
        || env::var_os("CARGO_FEATURE_P2_RING3_IRQ_READY_SMOKE").is_some()
        || env::var_os("CARGO_FEATURE_P2_RING3_TIMER_OBSERVE_SMOKE").is_some() || env::var_os("CARGO_FEATURE_P2_RING3_TIMER_PREEMPT_SMOKE").is_some() {
        println!("cargo:rerun-if-changed=user/hello.ld");
        let path=PathBuf::from(env::var_os("OUT_DIR").unwrap());
        fs::create_dir_all(&path).expect("make yield OUT_DIR");
        let mut symbols=String::new();
        let event_wait=env::var_os("CARGO_FEATURE_P3_RING3_EVENT_WAIT_HARDWARE_SMOKE").is_some();
        let irq_event_wake=env::var_os("CARGO_FEATURE_P3_RING3_IRQ_EVENT_WAKE_SMOKE").is_some();
        let asm_source=if event_wait {"user/event_wait.S"}else{"user/yield.S"};
        for pid in [1usize,2] {
            let obj=path.join(format!("wolfos-yield-{pid}.o"));
            let elf=path.join(format!("wolfos-yield-{pid}.elf"));
            let def=format!("WOLFOS_PID={pid}");
            if irq_event_wake {
                checked("as",&["--64","--defsym",&def,
                    "--defsym","WOLFOS_TIMER_IRQ_PROBE=1",
                    "--defsym","WOLFOS_IRQ_EVENT_WAKE=1","-o",
                    obj.to_str().unwrap(),asm_source]);
            } else if env::var_os("CARGO_FEATURE_P2_RING3_TIMER_OBSERVE_SMOKE").is_some() || env::var_os("CARGO_FEATURE_P2_RING3_TIMER_PREEMPT_SMOKE").is_some() {
                checked("as",&["--64","--defsym",&def,
                    "--defsym","WOLFOS_TIMER_IRQ_PROBE=1","-o",
                    obj.to_str().unwrap(),asm_source]);
            } else {
                checked("as",&["--64","--defsym",&def,"-o",
                    obj.to_str().unwrap(),asm_source]);
            }
            checked("ld",&["-m","elf_x86_64","-nostdlib","-static",
                "-T","user/hello.ld","-o",elf.to_str().unwrap(),
                obj.to_str().unwrap()]);
            let out=Command::new("nm").arg("-n").arg(&elf)
                .output().expect("missing nm for yield ELF");
            assert!(out.status.success(),"yield nm failed");
            let map=String::from_utf8(out.stdout).expect("yield nm not utf8");
            for (name,suffix) in [
                ("_start","ENTRY"),("_yield_return","AFTER_YIELD"),
                ("_exit_return","AFTER_EXIT"),("progress","PROGRESS"),
            ] {
                let addr=nm_symbol(&map,name);
                symbols+=&format!("pub const PID{pid}_{suffix}: u64 = {addr:#x};\n");
            }
            if event_wait && pid==2 && !irq_event_wake {
                let addr=nm_symbol(&map,"_bad_signal_return");
                symbols+=&format!("pub const PID2_BAD_SIGNAL_RETURN:u64={addr:#x};\n");
            }
            if env::var_os("CARGO_FEATURE_P2_RING3_TIMER_OBSERVE_SMOKE").is_some() || env::var_os("CARGO_FEATURE_P2_RING3_TIMER_PREEMPT_SMOKE").is_some(){
                for (name,suffix) in [("_busy_begin","BUSY_BEGIN"),("_busy_end","BUSY_END")] {
                    let addr=nm_symbol(&map,name);
                    symbols+=&format!("pub const PID{pid}_{suffix}: u64 = {addr:#x};\n");
                }
            }
            assert!(fs::metadata(&elf).unwrap().len()<32768,
                "unexpectedly large second ELF");
        }
        if env::var_os("CARGO_FEATURE_P2_RING3_TIMER_PREEMPT_SMOKE").is_some() {
            // Build both no-yield native ELFs for *admission only* in the
            // existing real-QEMU gate. They are never executed by this
            // two-switch smoke and cannot alter its historical workload.
            println!("cargo:rerun-if-changed=user/timer_no_yield.S");
            let mut attest=String::new();
            let count=if env::var_os("CARGO_FEATURE_P3_RING3_FOUR_ELF_PREFLIGHT_SMOKE").is_some() {4usize} else {2usize};
            for pid in 1usize..=count {
                let obj=path.join(format!("wolfos-nonyield-{pid}.o"));
                let elf=path.join(format!("wolfos-nonyield-{pid}.elf"));
                let def=format!("WOLFOS_PID={pid}");
                checked("as",&["--64","--defsym",&def,
                    "-o",obj.to_str().unwrap(),"user/timer_no_yield.S"]);
                checked("ld",&["-m","elf_x86_64","-nostdlib",
                    "-static","-T","user/hello.ld","-o",
                    elf.to_str().unwrap(),obj.to_str().unwrap()]);
                let output=Command::new("nm").arg("-n").arg(&elf)
                    .output().expect("nonyield nm missing");
                assert!(output.status.success(),"nonyield nm failed");
                let map=String::from_utf8(output.stdout)
                    .expect("nonyield nm not utf8");
                for (name,suffix) in [
                    ("_start","ENTRY"),("_work_begin","WORK_BEGIN"),
                    ("_work_end","WORK_END"),("_exit_return","AFTER_EXIT"),
                    ("progress","PROGRESS"),
                ] {
                    let address=nm_symbol(&map,name);
                    attest+=&format!("pub const PID{pid}_{suffix}:u64={address:#x};\n");
                }
                assert!(fs::metadata(&elf).unwrap().len()<32768,
                    "unexpectedly large no-yield ELF");
            }
            fs::write(path.join("wolfos_nonyield_symbols.rs"),attest)
                .expect("write independent no-yield ELF symbols");
        }
        fs::write(path.join("wolfos_yield_symbols.rs"),symbols)
            .expect("write separately linked ELF symbol table");
        return;
    }
    println!("cargo:rerun-if-changed=user/hello.S");
    println!("cargo:rerun-if-changed=user/hello.ld");
    println!("cargo:rerun-if-changed=user/hello-two-pt.ld");
    println!("cargo:rerun-if-changed=user/hello-three-load.ld");
    println!("cargo:rerun-if-changed=user/hello-one-load.ld");
    if env::var_os("CARGO_FEATURE_USER_ELF_RUN_SMOKE").is_none()
        && env::var_os("CARGO_FEATURE_USER_PROCESS_SMOKE").is_none()
        && env::var_os("CARGO_FEATURE_USER_RAMFS_SMOKE").is_none()
        && env::var_os("CARGO_FEATURE_USER_VFS_SMOKE").is_none()
        && env::var_os("CARGO_FEATURE_USER_COPY_SMOKE").is_none()
        && env::var_os("CARGO_FEATURE_USER_FILE_IO_SMOKE").is_none() {
        return;
    }
    let path = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    fs::create_dir_all(&path).expect("make OUT_DIR");
    let obj = path.join("wolfos-user-hello.o");
    let elf = path.join("wolfos-user-hello.elf");
    if env::var_os("CARGO_FEATURE_USER_ELF_THREE_LOAD_RUN_SMOKE").is_some() {
        checked("as", &["--64", "--defsym", "WOLFOS_THREE_LOAD_SMOKE=1",
            "-o", obj.to_str().unwrap(), "user/hello.S"]);
    } else if env::var_os("CARGO_FEATURE_USER_FILE_IO_SMOKE").is_some() {
        checked("as", &["--64", "--defsym", "WOLFOS_FILE_IO_SMOKE=1",
            "-o", obj.to_str().unwrap(), "user/hello.S"]);
    } else if env::var_os("CARGO_FEATURE_USER_SURFACE_WRITER_SMOKE").is_some() {
        checked("as", &["--64", "--defsym", "WOLFOS_USERCOPY_SMOKE=1",
            "--defsym", "WOLFOS_USER_SURFACE_WRITER=1",
            "-o", obj.to_str().unwrap(), "user/hello.S"]);
    } else if env::var_os("CARGO_FEATURE_USER_COPY_SMOKE").is_some() {
        checked("as", &["--64", "--defsym", "WOLFOS_USERCOPY_SMOKE=1",
            "-o", obj.to_str().unwrap(), "user/hello.S"]);
    } else if env::var_os("CARGO_FEATURE_USER_PAGE_FAULT_RETIRE_SMOKE").is_some() {
        checked("as", &["--64", "--defsym", "WOLFOS_USER_PF_FAULT_SMOKE=1",
            "-o", obj.to_str().unwrap(), "user/hello.S"]);
    } else if env::var_os("CARGO_FEATURE_USER_INVALID_OPCODE_RETIRE_SMOKE").is_some() {
        checked("as", &["--64", "--defsym", "WOLFOS_USER_UD_FAULT_SMOKE=1",
            "-o", obj.to_str().unwrap(), "user/hello.S"]);
    } else if env::var_os("CARGO_FEATURE_USER_EXIT_STATUS_SMOKE").is_some() {
        checked("as", &["--64", "--defsym", "WOLFOS_EXIT_STATUS_SMOKE=1",
            "-o", obj.to_str().unwrap(), "user/hello.S"]);
    } else {
        checked("as", &["--64", "-o", obj.to_str().unwrap(), "user/hello.S"]);
    }
    let linker = if env::var_os("CARGO_FEATURE_USER_ELF_THREE_LOAD_RUN_SMOKE").is_some() {
        "user/hello-three-load.ld"
    } else if env::var_os("CARGO_FEATURE_USER_ELF_TWO_PT_RUN_SMOKE").is_some() {
        "user/hello-two-pt.ld"
    } else if env::var_os("CARGO_FEATURE_USER_ELF_ONE_LOAD_RUN_SMOKE").is_some() {
        "user/hello-one-load.ld"
    } else { "user/hello.ld" };
    checked("ld", &["-m", "elf_x86_64", "-nostdlib", "-static",
        "-T", linker, "-o", elf.to_str().unwrap(),
        obj.to_str().unwrap()]);
    let out = Command::new("nm").arg("-n").arg(&elf)
        .output().expect("nm missing");
    assert!(out.status.success(), "nm ELF symbol scan failed");
    let output = String::from_utf8(out.stdout).expect("bad nm output");
    let mut symbols = vec![
        ("_start", "ENTRY"), ("_after_id", "AFTER_ID"),
        ("_after_add", "AFTER_ADD"),
        ("_after_write", "AFTER_WRITE"),
        ("_after_putc", "AFTER_PUTC"),
        ("_after_exit", "AFTER_EXIT"),
        ("hello_text", "HELLO_TEXT"),
        ("hello_end", "HELLO_END"),
        ("fixture_magic", "FIXTURE_MAGIC"),
        ("uninitialized", "BSS_START"),
    ];
    if env::var_os("CARGO_FEATURE_USER_ELF_THREE_LOAD_RUN_SMOKE").is_some() {
        symbols.push(("_second_rx_page_probe", "SECOND_RX_PROBE"));
    }
    if env::var_os("CARGO_FEATURE_USER_FILE_IO_SMOKE").is_some() {
        symbols.extend_from_slice(&[
            ("_after_file_policy_denied_open", "FILE_POLICY_DENIED_OPEN"),
            ("_after_file_bad_open", "FILE_BAD_OPEN"),
            ("_after_file_private_denied_open", "FILE_PRIVATE_DENIED_OPEN"),
            ("_after_file_open", "FILE_OPEN"),
            ("_after_file_bad_read", "FILE_BAD_READ"),
            ("_after_file_read", "FILE_READ"),
            ("_after_file_policy_revoked_read", "FILE_POLICY_REVOKED_READ"),
            ("_after_file_wrong_scope_read", "FILE_WRONG_SCOPE_READ"),
            ("_after_file_eof", "FILE_EOF"),
            ("_after_file_close", "FILE_CLOSE"),
            ("_after_file_stale_close", "FILE_STALE_CLOSE"),
            ("file_path", "FILE_PATH"),
            ("file_path_end", "FILE_PATH_END"),
            ("private_file_path", "PRIVATE_FILE_PATH"),
            ("private_file_path_end", "PRIVATE_FILE_PATH_END"),
        ]);
    }
    if env::var_os("CARGO_FEATURE_USER_INVALID_OPCODE_RETIRE_SMOKE").is_some() {
        symbols.push(("_user_fault_ud", "FAULT_UD"));
    }
    if env::var_os("CARGO_FEATURE_USER_PAGE_FAULT_RETIRE_SMOKE").is_some() {
        symbols.push(("_user_fault_pf", "FAULT_PF"));
    }
    let mut generated = String::new();
    for (symbol, var) in symbols {
        let value = nm_symbol(&output, symbol);
        generated += &format!("pub const {var}: u64 = {value:#x};\n");
    }
    // The recovery flavor launches TWO distinct independently linked ELFs:
    // PID1 deliberately #PFs; PID2 exits normally. Assert ELF symbol parity,
    // including the trap return RIP and user text/BSS layout. No runtime
    // code path can silently use PID1 offsets for an incompatible PID2 ELF.
    if env::var_os("CARGO_FEATURE_USER_PROCESS_FAULT_RECOVERY_SMOKE").is_some() {
        let second_obj = path.join("wolfos-user-recovery.o");
        let second_elf = path.join("wolfos-user-recovery.elf");
        checked("as", &["--64", "--defsym", "WOLFOS_USER_PROCESS_RECOVERY_SECOND=1",
            "-o", second_obj.to_str().unwrap(), "user/hello.S"]);
        checked("ld", &["-m", "elf_x86_64", "-nostdlib", "-static",
            "-T", "user/hello.ld", "-o", second_elf.to_str().unwrap(),
            second_obj.to_str().unwrap()]);
        let second_output = Command::new("nm").arg("-n").arg(&second_elf)
            .output().expect("missing nm for recovery ELF");
        assert!(second_output.status.success(), "recovery ELF nm failed");
        let second_map = String::from_utf8(second_output.stdout)
            .expect("recovery ELF symbol map not utf8");
        for name in [
            "_start", "_after_id", "_after_add", "_after_write",
            "_after_putc", "_after_exit", "hello_text", "hello_end",
            "fixture_magic", "uninitialized",
        ] {
            assert_eq!(nm_symbol(&output, name), nm_symbol(&second_map, name),
                "PID1 fault ELF / PID2 recovery ELF symbol mismatch: {name}");
        }
        assert!(fs::metadata(&second_elf).unwrap().len() < 32768,
            "unexpectedly large recovery ELF");
    }
    fs::write(path.join("wolfos_elf_symbols.rs"), generated)
        .expect("cannot persist checked independent ELF symbol addresses");
    assert!(fs::metadata(&elf).unwrap().len() < 32768,
        "unexpectedly large user executable");
}
