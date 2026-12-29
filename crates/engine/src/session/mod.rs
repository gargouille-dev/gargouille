//! What the engine reads of a stored session, whoever works with it: its agent (`agents`), the
//! place it works in (`workspace`), the items it is about (`items`) or a round. It reads the store and imports none
//! of them.
//!
//! - `home`: where the session's bare references (`#12`) are read;
//! - `said`: what its agent said since the user's last message.

pub(crate) mod home;
pub(crate) mod said;
