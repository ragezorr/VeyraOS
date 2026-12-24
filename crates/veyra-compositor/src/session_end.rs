//! Scoped demo actions. No host power or login service is consulted.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Action {
    Shutdown,
    Restart,
    Logout,
}

/// Only the checked nested launcher handles this specific child outcome.
pub(crate) const RESTART_EXIT_CODE: u8 = 75;
