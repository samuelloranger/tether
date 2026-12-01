//! The ACP chat client's rules (port of the iOS client's pure logic): the wire decoder, the
//! transcript reducer, the journal, a sans-IO client, and the host commands the chat speaks.

pub mod agent;
pub mod auth;
pub mod cards;
pub mod client;
pub mod defaults;
pub mod diff;
pub mod echo;
pub mod files;
pub mod folders;
pub mod format;
pub mod grouping;
pub mod host;
pub mod images;
pub mod journal;
pub mod lines;
pub mod mention;
pub mod message;
pub mod options;
pub mod organization;
pub mod question;
pub mod reducer;
pub mod replay_end;
pub mod session_setup;
pub mod slash;
pub mod tooldetail;
pub mod turns;
pub mod verbs;
pub mod versions;
pub mod workflows;

#[cfg(test)]
pub(crate) mod fixture;

#[cfg(test)]
mod capabilities;
