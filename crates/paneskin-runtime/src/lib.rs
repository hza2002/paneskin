//! Application-independent transparent PTY foundation.
//!
//! Ordinary sessions currently provide no graphics or application recognition.
//! [`run`] requires stdin and stdout to refer to the controlling terminal.

// Keep each fieldless error and its public diagnostic together.
#[cfg(any(feature = "graphics-lab", all(unix, feature = "assets")))]
macro_rules! static_error {
    ($name:ident { $($variant:ident => $message:literal,)+ }) => {
        #[derive(Clone, Copy, Debug, Eq, PartialEq)]
        pub enum $name {
            $($variant,)+
        }

        impl std::fmt::Display for $name {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str(match self {
                    $(Self::$variant => $message,)+
                })
            }
        }

        impl std::error::Error for $name {}
    };
}

#[cfg(any(feature = "graphics-lab", all(target_os = "macos", feature = "assets")))]
mod graphics_directory;
#[cfg(unix)]
mod monitor;
#[cfg(unix)]
mod session;

#[cfg(unix)]
pub use monitor::monitor_entry;
#[cfg(all(unix, feature = "graphics-lab"))]
pub use session::{
    CellRegion, OverlayFailure, OwnedCopy, OwnedCopyFrame, OwnedCopyLine, OwnedCopySpan,
    OwnedHeroSizing, OwnedMedia, OwnedOverlay, OwnedSummary, OwnedTargetLocator, OwnedTargets,
    OwnedTheme, OwnedThemeCandidate, OwnedThemeChoice, PresentationFailure, TMUX_HIDDEN_SNAPSHOT,
    TMUX_LOCAL_FILE_CLIENT, TMUX_PENDING_SNAPSHOT, TmuxBlankProbe, TmuxBlankRequest,
    TmuxBlankResult, TmuxCapturedCell, TmuxLayout, TmuxObservationRequest, run_local_owned,
    run_owned, run_tmux,
};
#[cfg(unix)]
pub use session::{SessionDiagnostic, SessionError, SessionExit, SessionIoError, run};

/// Experimental protocol fixture API; not enabled in ordinary sessions.
#[cfg(feature = "graphics-lab")]
pub mod graphics;
/// Experimental logical playback core; no terminal I/O.
#[cfg(feature = "graphics-lab")]
pub mod playback;

/// Experimental bounded asset reads; not connected to ordinary sessions.
#[cfg(all(unix, feature = "assets"))]
pub mod assets;

/// Experimental geometry and scene-budget validation; not terminal authorization.
#[cfg(feature = "graphics-lab")]
pub mod presentation;

/// Experimental output observation used by graphics-lab sessions; not write authorization.
#[cfg(feature = "graphics-lab")]
pub mod framing;

/// Experimental bounded prediction and borrowed views for built-in adapters.
/// This is not a stable external adapter ABI or display authorization.
#[cfg(feature = "graphics-lab")]
pub mod observation;
