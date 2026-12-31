//! WolfOS models: pure, allocation-free state machines, ledgers, wire
//! contracts and policies that the kernel's stages check their evidence
//! against (ADR-0379).
//!
//! Nothing here touches hardware: no MMIO, port I/O, inline assembly,
//! page tables, interrupts or global state. The kernel owns every runtime
//! piece, including the locks around these models, and builds the models it
//! needs from this one copy. Every model is built here whole and tested on
//! the host, whatever subset a single kernel stage uses.
// Host tests build with std, as the files did when each was its own test crate.
#![cfg_attr(not(test), no_std)]
#![cfg_attr(not(test), forbid(unsafe_code))]

// Ring-3 processes: ownership, the multi-resident table, the ready queue
// and the event wait gate built on them.
pub mod access_tree;
pub mod acpi_access;
pub mod aml_vm;
pub mod ati_2d;
pub mod comfort;
pub mod clipboard;
pub mod habits;
pub mod console_input;
pub mod device_bell;
pub mod device_manager;
pub mod embedded_controller;
pub mod energy;
pub mod device_profile;
pub mod bluetooth_devices;
pub mod bluetooth_page;
pub mod bond_seal;
pub mod gatt_input;
pub mod packed;
pub mod pairing;
pub mod cpu_speed;
pub mod idle_nap;
pub mod power_policy;
pub mod panel_light;
pub mod part_service;
pub mod power_sensors;
pub mod usb_ledger;
pub mod usb_net;
pub mod usb_video;
pub mod display_features;
pub mod bmp;
pub mod deflate;
pub mod jpeg;
pub mod jpeg_writer;
pub mod picture_edit;
pub mod picture_view;
pub mod png;
pub mod png_writer;
pub mod calculator;
pub mod camera_service;
pub mod civil_time;
pub mod screenshot;
pub mod write_behind;
pub mod process_lifecycle;
pub mod machine_check;
pub mod unit_evidence;
pub mod process_table;
pub mod ring3_event_wait_gate;
pub mod ring3_runqueue;

// Storage proofs: the page patterns host validators write and drivers read.
pub mod disk_pattern;
// Partition tables, and the disk WolfOS is installed on and starts from.
pub mod argon2id;
pub mod blake2b;
pub mod boot_slots;
pub mod file_seal;
pub mod framebuffer_text;
pub mod sha256;
pub mod handoff;
pub mod gpt;
/// WolfStart's way to write a sector of an NVMe or a SATA disk (ADR-0540).
pub mod start_disk;
pub mod system_disk;

// Display selection: policy, EDID parsing, verified mode catalogs,
// mode-change transactions and the multi-output layout.
pub mod display_edid_base;
pub mod display_edid_cta;
pub mod display_layout;
pub mod display_mode_catalog;
pub mod display_mode_policy;
pub mod display_mode_transaction;
pub mod display_multi_connector;
pub mod display_viewport;
pub mod paint;
pub mod pixel_order;
pub mod people;
pub mod bidi;
pub mod fit;
pub mod flac;
pub mod font;
pub mod font_service;
pub mod key_layouts;
mod key_sheets;
pub mod input_method;
pub mod line_edit;
pub mod ot_layout;
pub mod shape;
pub mod syllables;
pub mod typeset;
pub mod unicode_tables;
pub mod words;
pub mod yuv;
pub mod unicode_text;
pub mod motion;
pub mod mp3;
pub mod notices;
pub mod questions;
pub mod overview;
pub mod snap;
pub mod spaces;
pub mod theme;
pub mod trash;
pub mod display_scale;
pub mod ease;
pub mod file_kinds;
pub mod hibernation;
pub mod kept_log;
pub mod formula;
pub mod integers;
pub mod recovery_key;
pub mod real;
pub mod units;
pub mod tpm_seal;
pub mod vault;
pub mod icons;
pub mod lens;
pub mod marks;
pub mod narrator;
pub mod screen_keys;
pub mod screen_modes;
pub mod screen_setup;
pub mod sound_file;
pub mod speech;
pub mod speech_english;
pub mod speech_sounds;
pub mod speech_turkish;
pub mod speech_voice;

// VirtIO-GPU wire and completion contracts, and the desktop presentation
// model with its damage, surface and scene parts.
pub mod virtio_gpu_controlq_ro_contract;
pub mod virtio_gpu_desktop_wire;
pub mod virtio_gpu_heads;
pub mod virtio_gpu_edid_wire;
pub mod virtio_gpu_resource2d_contract;
pub mod virtio_gpu_scanout_contract;

// WolfGPU's device-independent core: resources, owners and fences, and
// where a hardware backend reaches them by DMA.
pub mod wolfgpu;
pub mod wolfgpu_backend;
pub mod wolfgpu_memory;
pub mod wolfgpu_residency;

// Files and permissions: the RAM file system, the VFS over it and the
// default-deny application permissions.
pub mod app_permissions;
pub mod ramfs;
pub mod vfs;
pub mod vfs_path;

// WolfAudio: the PCM service with its consent and volumes, the mixer that
// shares a device, and the cursors of a device's never-stopping buffer.
pub mod arrangement;
pub mod audio_mixer;
pub mod audio_route;
pub mod audio_ring;
pub mod audio_service;
pub mod random_service;
pub mod rest;
// USB Audio Class descriptors, requests and packets.
pub mod usb_audio;
pub mod touchpad;
pub mod touchscreen;
pub mod usb_input;
// Intel 82574L Ethernet: registers and descriptor rings.
pub mod bluetooth;
pub mod e1000e;
pub mod hardware;
pub mod net_policy;
pub mod net_service;
pub mod desk_words;
// Programs that start programs.
pub mod process_calls;
// A program that handles its own faults (ADR-0514).
pub mod program_trap;
