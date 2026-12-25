//! One host test crate for the kernel's user file I/O modules. Each module is
//! compiled here once and both contracts link that one build.
#[path = "../kernel/src/user_copy.rs"]
mod user_copy;
#[path = "../kernel/src/user_file_io.rs"]
mod user_file_io;
#[path = "../kernel/src/vfs_data.rs"]
mod vfs_data;
#[path = "../kernel/src/data_file_io.rs"]
mod data_file_io;

#[path = "user_file_io_contract.rs"]
mod user_file_io_contract;
#[path = "data_file_io_contract.rs"]
mod data_file_io_contract;
