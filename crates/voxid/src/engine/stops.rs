//! Room that the command queue keeps for stops (root ADR 0287).

/// Places in the command queue that only stops may take.
pub const STOP_COMMAND_RESERVE: usize = 512;
