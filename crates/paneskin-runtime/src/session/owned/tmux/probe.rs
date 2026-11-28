//! Initial pane blank-cell proof requested after a recognized application redraw.

use std::sync::mpsc::{Receiver, SyncSender, sync_channel};

use crate::presentation::CellRegion;

#[derive(Debug, Copy, Clone, Eq, PartialEq)]
pub struct TmuxBlankRequest {
    pub version: u64,
    pub rows: u16,
    pub columns: u16,
    pub cursor_row: u16,
    pub cursor_column: u16,
    pub region: CellRegion,
    pub witness_row: u16,
    pub witness_column: u16,
    pub witness: char,
    pub overlay: Option<CellRegion>,
}

/// A bounded style observation from the pane's own tmux grid. The SGR
/// parameters are interpreted against a default pen and checked again by
/// the renderer's strict rendition parser.
#[derive(Debug, Clone, Eq, PartialEq)]
pub struct TmuxCapturedCell {
    pub glyph: char,
    pub sgr: Vec<u16>,
}

#[derive(Debug, Clone, Eq, PartialEq)]
pub struct TmuxBlankResult {
    pub request: TmuxBlankRequest,
    pub default_blank: bool,
    pub overlay: Option<Vec<TmuxCapturedCell>>,
}

pub struct TmuxBlankProbe {
    pub(super) request: SyncSender<TmuxBlankRequest>,
    pub(super) result: Receiver<TmuxBlankResult>,
}

impl TmuxBlankProbe {
    /// One outstanding request and result per session. The observer uses its
    /// existing worker and forwards only the proof, never the captured cells.
    pub fn pair() -> (
        Self,
        Receiver<TmuxBlankRequest>,
        SyncSender<TmuxBlankResult>,
    ) {
        let (request, request_rx) = sync_channel(1);
        let (result_tx, result) = sync_channel(1);
        (Self { request, result }, request_rx, result_tx)
    }
}
