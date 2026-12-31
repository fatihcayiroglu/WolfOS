//! Maximum path length accepted by the WolfRecovery serial protocol.
//! Independent of runtime command handlers so WolfFS can always verify that
//! its on-disk path geometry fits the protocol.

pub(super) const MAX_PATH_BYTES: usize = 1023;
