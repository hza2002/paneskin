//! Application-independent transparent PTY foundation.
//!
//! This module currently provides no graphics or application recognition.
//! [`run`] requires stdin and stdout to refer to the controlling terminal.

#[cfg(unix)]
mod session;

#[cfg(unix)]
pub use session::{SessionError, SessionExit, run};
