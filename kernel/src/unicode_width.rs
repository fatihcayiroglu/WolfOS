//! How many terminal cells characters take (ADR-0338, ADR-0449). Shared by
//! WolfTerminal's grid, the shell's line and WolfEditor's columns, so that
//! all agree on where the cursor is.

pub use wolfos_model::unicode_text::is_wide;
