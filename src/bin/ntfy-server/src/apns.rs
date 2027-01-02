//! Notifications on iPhones, through Apple's push service (APNs).
//!
//! Apple never sees what a message says: a notification only tells the app which message to get from
//! this server. Messages that were deleted or read disappear from the phone as well.

mod client;
mod payload;
mod service;

pub use client::{Client, Settings};
pub use payload::hash;
pub use service::start;
