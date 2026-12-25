//! One host test crate for the kernel's ELF launch and address-space
//! modules. Each kernel module is compiled here once, and every contract that
//! exercises it links against that one build, so an item counts as used when
//! any of these contracts uses it.
#[path = "../kernel/src/elf64_preflight.rs"]
mod elf64_preflight;
#[path = "../kernel/src/elf64_page_image.rs"]
mod elf64_page_image;
#[path = "../kernel/src/pmm_frame_batch.rs"]
mod pmm_frame_batch;
#[path = "../kernel/src/tlb_shootdown.rs"]
mod tlb_shootdown;
#[path = "../kernel/src/address_space_retirement.rs"]
mod address_space_retirement;
#[path = "../kernel/src/retirement_tlb_round.rs"]
mod retirement_tlb_round;
#[path = "../kernel/src/saved_context_retirement.rs"]
mod saved_context_retirement;
#[path = "../kernel/src/ring3_context_retirement.rs"]
mod ring3_context_retirement;
#[path = "../kernel/src/active_address_space.rs"]
mod active_address_space;
#[path = "../kernel/src/user_elf_launch_layout.rs"]
mod user_elf_launch_layout;
#[path = "../kernel/src/user_elf_page_tables.rs"]
mod user_elf_page_tables;
#[path = "../kernel/src/elf_launch_transaction.rs"]
mod elf_launch_transaction;
#[path = "../kernel/src/user_vm_layout.rs"]
mod user_vm_layout;
#[path = "../kernel/src/user_vm_multi.rs"]
mod user_vm_multi;
#[path = "../kernel/src/user_vm_two_pt.rs"]
mod user_vm_two_pt;
#[path = "../kernel/src/user_elf_two_pt_stager.rs"]
mod user_elf_two_pt_stager;
#[path = "../kernel/src/user_image_admission.rs"]
mod user_image_admission;

#[path = "active_address_space.rs"]
mod active_address_space_contract;
#[path = "elf64_page_image.rs"]
mod elf64_page_image_contract;
#[path = "elf_launch_transaction.rs"]
mod elf_launch_transaction_contract;
#[path = "elf_user_app.rs"]
mod elf_user_app_contract;
#[path = "pmm_frame_batch.rs"]
mod pmm_frame_batch_contract;
#[path = "retirement_tlb_round.rs"]
mod retirement_tlb_round_contract;
#[path = "user_elf_launch_layout.rs"]
mod user_elf_launch_layout_contract;
#[path = "user_elf_page_tables.rs"]
mod user_elf_page_tables_contract;
#[path = "user_image_admission.rs"]
mod user_image_admission_contract;
#[path = "user_vm_layout.rs"]
mod user_vm_layout_contract;
#[path = "user_vm_two_pt.rs"]
mod user_vm_two_pt_contract;
