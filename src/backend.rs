//! Everything the program does, without its user interface.
//!
//! A user interface only needs a [`Session`]: it shows what the session holds, and tells it what
//! the user did. Nothing in here may depend on a user interface toolkit.

// The modules are private, so a user interface cannot reach the database or the network itself.
mod actions;
mod clock;
mod config;
mod images;
mod message;
mod old_config;
mod quiet_hours;
mod session;
mod store;
mod stream;

/// The version in `Cargo.toml` and the commit, such as "1.0.2 (da859f2)". The commit ends with
/// "-dirty" if there were changes that were not committed.
///
/// `env!` reads a variable while compiling. Cargo sets the first one, and `build.rs` the second.
pub const VERSION: &str = concat!(env!("CARGO_PKG_VERSION"), " (", env!("GIT_COMMIT"), ")");

pub use self::{
    actions::ActionStatus,
    config::{Config, ConfigError, Server, ServerId, Topic},
    images::ImageLoader,
    message::{Message, MessageButton},
    quiet_hours::{QuietHours, QuietPeriods},
    session::{ConnectionStatus, HISTORY_DAYS, Paths, Session},
    store::StoredMessage,
};
#[cfg(test)]
pub use self::{
    config::tests::{config, line, server},
    message::tests::sample,
    quiet_hours::tests::quiet_period,
};
