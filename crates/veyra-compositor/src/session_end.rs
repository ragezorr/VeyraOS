//! Scoped demo actions. No host power or login service is consulted.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Action {
    Shutdown,
    Restart,
    Logout,
}

/// Only the checked nested launcher handles this specific child outcome.
pub(crate) const RESTART_EXIT_CODE: u8 = 75;

/// Root-managed passwordless console restarts only for this deliberate logout.
pub(crate) const NATIVE_LOGOUT_EXIT_CODE:u8=76;
