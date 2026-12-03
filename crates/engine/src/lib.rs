//! termden without a window: workspaces, harnesses, mail and the headless
//! tmux clients that watch them. `termdend` serves it on the control socket;
//! the window and `termdenctl` are its clients.

pub mod actions;
pub mod daemon;
pub mod engine;
pub mod launch;
pub mod mail;
pub mod pty;
pub mod verbs;

pub use engine::{Engine, Mode};
pub use verbs::{HELP, Peer};
