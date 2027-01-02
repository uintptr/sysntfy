//! Everything the program does, without its user interface.
//!
//! A user interface only needs a [`Session`]: it shows what the session holds, and tells it what
//! the user did. Nothing in here may depend on a user interface toolkit.

// The modules are private, so a user interface cannot reach the database or the network itself.
mod actions;
mod clock;
mod config;
mod deletions;
mod images;
mod message;
mod old_config;
mod quiet_hours;
mod session;
mod store;
mod stream;
mod topic_icons;

pub use self::{
    actions::ActionStatus,
    config::{Config, ConfigError, Server, ServerId, Topic, TopicId},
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
    session::tests::session_with_icons,
};
