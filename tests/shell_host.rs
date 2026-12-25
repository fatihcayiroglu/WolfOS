//! One host test crate for the kernel's line shells: the shared command
//! parser is compiled here once, beside the serial shell and the graphical
//! line editor and diagnostics that use it.
#[path = "../kernel/src/shell_command.rs"]
mod shell_command;
#[path = "../kernel/src/graphical_line_editor.rs"]
mod graphical_line_editor;
#[path = "../kernel/src/graphical_diagnostics.rs"]
mod graphical_diagnostics;
#[path = "../kernel/src/serial_shell.rs"]
mod serial_shell;
