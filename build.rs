//! Build an actual standalone x86-64 ELF application for the isolated
//! Ring3 QEMU test, never for the normal kernel flavor.
//!
//! Uses GNU binutils from the CI toolchain. The checked independent ELF is
//! embedded as a file blob by include_bytes!(OUT_DIR), NOT as hand-copied
//! machine opcodes inside the kernel. All ELF headers and segment bytes
//! are checked again by the real WolfOS ELF preflight at runtime.
use std::{env, fs, path::PathBuf, process::Command};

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
    for name in ["hello", "fault", "count", "spin", "reader", "note", "paint", "heap", "pingd", "ping"] {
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
    rust_apps(&path);
}

/// The desktop's programs in Rust (ADR-0356): `no_std` on the
/// `x86_64-unknown-none` target, which uses no floating point or vector
/// registers, statically linked at 0x401000 with the SDK's script.
fn rust_apps(path: &std::path::Path) {
    println!("cargo:rerun-if-changed=user/sdk/rust/wolfos.rs");
    let rustc = env::var("RUSTC").unwrap_or_else(|_| "rustc".into());
    let flags = ["--edition=2024", "--target", "x86_64-unknown-none", "-D", "warnings",
        "-C", "opt-level=s", "-C", "panic=abort", "-C", "code-model=small",
        "-C", "relocation-model=static", "-C", "debuginfo=0"];
    let sdk = path.join("libwolfos.rlib");
    let mut args = flags.to_vec();
    args.extend(["--crate-type", "rlib", "--crate-name", "wolfos", "-o", sdk.to_str().unwrap(),
        "user/sdk/rust/wolfos.rs"]);
    checked(&rustc, &args);
    let extern_sdk = format!("wolfos={}", sdk.display());
    for name in ["rinfo"] {
        let source = format!("user/apps/{name}.rs");
        println!("cargo:rerun-if-changed={source}");
        let elf = path.join(format!("wolfos-app-{name}.elf"));
        let mut args = flags.to_vec();
        args.extend(["-C", "strip=symbols", "-C", "link-arg=-Tuser/sdk/c/wolfos.ld",
            "--extern", &extern_sdk, "-o", elf.to_str().unwrap(), &source]);
        checked(&rustc, &args);
    }
}

/// Flags every C program and the C runtime are built with (ADR-0353):
/// freestanding, no floating point or vector registers (the kernel does
/// not keep them for a program), no hidden calls back into a libc.
const C_FLAGS: &[&str] = &[
    "-std=c11", "-Os", "-ffreestanding", "-fno-builtin", "-fno-pic", "-fno-pie",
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
    for name in ["cinfo", "ls", "plot"] {
        let source = format!("user/apps/{name}.c");
        println!("cargo:rerun-if-changed={source}");
        let obj = path.join(format!("wolfos-app-{name}.o"));
        let elf = path.join(format!("wolfos-app-{name}.elf"));
        compile(&source, &obj);
        checked("ld", &["-m", "elf_x86_64", "-nostdlib", "-static",
            "-T", "user/sdk/c/wolfos.ld", "-o", elf.to_str().unwrap(),
            crt0.to_str().unwrap(), obj.to_str().unwrap(), runtime.to_str().unwrap()]);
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

fn main() {
    // The normal flavor, built without features, ends its boot in the
    // desktop; every feature flavor keeps its own ending.
    println!("cargo::rustc-check-cfg=cfg(wolfos_desktop)");
    let flavor = env::vars_os().any(|(name, _)| {
        let name = name.to_string_lossy();
        name.starts_with("CARGO_FEATURE_") && name != "CARGO_FEATURE_DEFAULT"
    });
    if !flavor {
        println!("cargo::rustc-cfg=wolfos_desktop");
        desktop_apps();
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
