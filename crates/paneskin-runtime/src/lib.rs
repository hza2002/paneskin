//! Application-independent transparent PTY foundation.
//!
//! This module currently provides no graphics or application recognition.
//! [`run`] requires stdin and stdout to refer to the controlling terminal.

#[cfg(unix)]
mod monitor;
#[cfg(unix)]
mod session;

#[cfg(unix)]
pub use monitor::monitor_entry;
#[cfg(unix)]
pub use session::{SessionDiagnostic, SessionError, SessionExit, run};
