//! Local cell provenance for the explicitly reset, exclusively owned direct screen.

use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::ops::RangeInclusive;
use std::sync::Arc;

use crate::framing::{StreamBoundary, SynchronizedUpdate};
use crate::observation::{MAX_CELLS, MAX_FEED, MAX_ROWS, PARSE_CHUNK, PredictionView};
use vte::{Params, Perform};

pub(super) use crate::presentation::CellRegion;
mod badge_cells;
pub(super) use badge_cells::Backup;

const QUERY_BODY: &[u8] = b"s=1,v=1,a=q,t=d,f=24;AAAA\x1b\\";
// Reserve at most one full observation batch of distinct application probes.
const MAX_QUERY_IDS: usize = MAX_FEED / (b"\x1b_Gi=1,".len() + QUERY_BODY.len());

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Anchor {
    pub row: u16,
    pub column: u16,
}

pub(super) struct CopyCursor {
    pub anchor: Anchor,
    pub previous_print: char,
    pub rendition: Rendition,
}

pub(crate) struct OwnedTrust {
    parser: vte::Parser,
    boundary: StreamBoundary,
    state: Screen,
    observed_bytes: u64,
    epoch: u64,
    syntax: Syntax,
    // A delayed reply has no generation. Never evict a live session's IDs.
    // None means the budget was exceeded and no bare reply is exclusive.
    application_queries: Option<BTreeSet<u32>>,
    utf8: [u8; 4],
    utf8_len: usize,
    recovery: Option<Box<OwnedTrust>>,
    captured_header: Option<CellRegion>,
}

#[derive(Default)]
enum Syntax {
    #[default]
    Ground,
    Escape,
    EscapeIntermediate,
    Csi {
        phase: u8,
        bytes: u8,
        digits: u8,
    },
    Osc {
        bytes: usize,
    },
    OscEscape,
    CapabilityPlus,
    CapabilityQuery,
    CapabilityHex(u8),
    CapabilityEnd,
    ApcPrefix(usize),
    ApcId(u32),
    ApcQuery {
        id: u32,
        index: usize,
    },
}

impl OwnedTrust {
    /// Requires an exclusive direct Ghostty surface after a completed reset.
    /// The surface must start cleared in primary mode with ASCII G0 selected,
    /// full margins, absolute origin, default rendition, and normal autowrap.
    /// Insert, automatic newlines and reverse autowrap must be disabled.
    pub fn new(rows: u16, columns: u16) -> Self {
        Self {
            parser: vte::Parser::new(),
            boundary: StreamBoundary::new(),
            state: Screen {
                rows,
                columns,
                valid: crate::observation::geometry(rows, columns).is_some(),
                dirty_end: [0; MAX_ROWS as usize],
                wide_rows: [false; MAX_ROWS as usize],
                alternate: false,
                nested_screen: false,
                restricted_scroll: false,
                tmux: false,
                pen_proof: PenProof::FULL,
                position_known: true,
                column_is_bound: false,
                badge_cells: None,
                replacement: 0,
                startup_blank: None,
                cursor: Anchor { row: 0, column: 0 },
                saved: None,
                rendition: Rendition::default(),
                wrap: false,
                recovered_charset: false,
                witness: None,
                previous_print: None,
                hyperlink: false,
                anchor: None,
                protected: None,
            },
            observed_bytes: 0,
            epoch: 0,
            syntax: Syntax::Ground,
            application_queries: Some(BTreeSet::new()),
            utf8: [0; 4],
            utf8_len: 0,
            recovery: None,
            captured_header: None,
        }
    }

    /// The initial pane has standard cursor addressing (checked out of band),
    /// but its inherited rendition and cell contents are unknown.
    pub fn new_tmux(rows: u16, columns: u16) -> Self {
        let mut trust = Self::new(rows, columns);
        trust.state.tmux = true;
        trust.state.startup_blank = Some(StartupBlank {
            printed: false,
            unknown_erase: false,
            written_end: [0; MAX_ROWS as usize],
        });
        trust.state.pen_proof = PenProof::default();
        trust.boundary = StreamBoundary::with_sync_disabled();
        trust.state.position_known = false;
        trust.state.dirty_end.fill(columns);
        trust
    }

    pub fn enable_tmux_badge_backup(&mut self) {
        let state = &mut self.state;
        if state.valid && state.tmux && !state.alternate {
            state.badge_cells = Some(Arc::new(badge_cells::Grid::new(state.rows, state.columns)));
        }
    }

    pub fn tmux_backup(&self, view: &PredictionView<'_>, area: CellRegion) -> Option<Backup> {
        self.tmux_cursor()?;
        self.address(view, area)?;
        if area.column.checked_add(area.width)? >= self.state.columns
            || !self.captured_header.is_some_and(|h| {
                area.row >= h.row
                    && area.column >= h.column
                    && area.row + area.height <= h.row + h.height
                    && area.column + area.width <= h.column + h.width
            }) && (area.row..area.row.checked_add(area.height)?)
                .any(|row| self.state.wide_rows[usize::from(row)])
        {
            return None;
        }
        self.state
            .badge_cells
            .as_ref()?
            .snapshot(view, area, self.state.pen_proof)
    }

    pub fn tmux_badge_backup(&self, view: &PredictionView<'_>, area: CellRegion) -> Option<Backup> {
        let mut backup = self.tmux_backup(view, area)?;
        self.state
            .badge_cells
            .as_ref()?
            .use_panel_background(view, &mut backup);
        if self.address(view, backup.protected_area()).is_none() {
            backup.ignore_ambient();
        }
        Some(backup)
    }

    pub fn adopt_tmux_overlay_capture(
        &mut self,
        view: &PredictionView<'_>,
        area: CellRegion,
        captured: &[super::TmuxCapturedCell],
    ) -> bool {
        if self.address(view, area).is_none() {
            return false;
        }
        let Some(grid) = self.state.badge_cells.as_mut().and_then(Arc::get_mut) else {
            return false;
        };
        if self.state.recovered_charset
            && self.state.pen_proof == PenProof::FULL
            && grid.import_capture(view, area, captured)
        {
            self.captured_header = Some(area);
            return true;
        }
        grid.merge_capture(view, area, captured)
    }

    pub fn tmux_restore_cursor(&self, backup: &Backup) -> Option<(Anchor, Rendition)> {
        (backup.matches_pen(self.state.pen_proof))
            .then(|| self.tmux_cursor())
            .flatten()
    }

    pub fn preserves_tmux_backup(&self, backup: &Backup, bytes: &[u8]) -> bool {
        self.preserves_region(backup.protected_area(), bytes, false, true, Some(backup))
    }

    pub fn resize_tmux(&mut self, rows: u16, columns: u16) {
        self.epoch = self.epoch.saturating_add(1);
        if crate::observation::geometry(rows, columns).is_none() {
            self.invalidate();
            return;
        }
        self.state.rows = rows;
        self.state.columns = columns;
        self.forget_tmux_cells();
    }

    /// Several server resizes can produce one SIGWINCH. If the child
    /// repainted before the observer caught up, keep only a candidate for
    /// the normal pane capture. No cell is authorized by this candidate.
    pub fn recheck_tmux_repaint(&mut self) {
        if self.tmux_cursor().is_none() || self.state.witness.is_none() {
            self.forget_tmux_cells();
            return;
        }
        let mut probe = Self::new_tmux(self.state.rows, self.state.columns);
        probe.epoch = self.epoch;
        probe.observed_bytes = self.observed_bytes;
        probe.state = self.state.clone();
        probe.state.badge_cells = None;
        // No application bytes were missed. Keep parser validity for
        // image ID ownership while the cells are independently checked.
        self.forget_tmux_cells();
        self.recovery = Some(Box::new(probe));
    }

    pub fn needs_tmux_recovery(&self) -> bool {
        !self.state.valid || self.recovery.is_some()
    }

    /// A width change invalidates coordinates just like a resize, but
    /// must not advance the application observation's resize epoch.
    pub fn forget_tmux_cells(&mut self) {
        self.recovery = None;
        self.captured_header = None;
        self.state.witness = None;
        self.state.startup_blank = None;
        let (rows, columns) = (self.state.rows, self.state.columns);
        if !self.state.valid {
            return;
        }
        self.state
            .reposition(self.state.cursor.row, self.state.cursor.column);
        self.state.dirty_end.fill(columns);
        self.state.wide_rows.fill(true);
        self.state.position_known = false;
        if self.state.badge_cells.is_some() {
            self.state.badge_cells = Some(Arc::new(badge_cells::Grid::new(rows, columns)));
        }
    }

    pub fn needs_tmux_blank_probe(&self) -> bool {
        self.state
            .startup_blank
            .as_ref()
            .is_some_and(|startup| startup.unknown_erase)
            && self.tmux_cursor().is_some()
    }

    // The capture worker verifies full rows are physically blank. Local proof
    // also requires that their only possibly unmodeled write was the opening
    // ED2, before the first glyph that can witness that screen to the worker.
    pub fn adopt_tmux_blank(&mut self, view: &PredictionView<'_>, area: CellRegion) -> bool {
        let Some(startup) = &self.state.startup_blank else {
            return false;
        };
        if !self.needs_tmux_blank_probe() || self.address(view, area).is_none() {
            return false;
        }
        let rows = area.row..area.row + area.height;
        let cols = area.column..area.column + area.width;
        if !rows.clone().all(|row| {
            startup.written_end[usize::from(row)] == 0
                && cols.clone().all(|column| view.plain_blank(row, column))
        }) {
            return false;
        }
        for row in rows {
            self.state.dirty_end[usize::from(row)] = 0;
            self.state.wide_rows[usize::from(row)] = false;
        }
        self.state.startup_blank = None;
        true
    }

    pub fn tmux_replacement(&self) -> u64 {
        self.state.replacement
    }

    pub fn tmux_recovery_pen_observed(&self, view: &PredictionView<'_>) -> bool {
        self.recovery.as_ref().is_some_and(|probe| {
            probe.observed_bytes == view.status().observed_bytes
                && probe.epoch == view.status().epoch
                && (probe.state.rows, probe.state.columns) == (view.rows(), view.columns())
                && probe.state.pen_proof.covers_copy()
                && probe
                    .tmux_cursor()
                    .is_some_and(|(anchor, _)| (anchor.row, anchor.column) == view.cursor())
        })
    }

    pub fn recovery_witness(&self) -> Option<(u16, u16, char)> {
        let (at, glyph) = self.recovery.as_ref()?.state.witness?;
        Some((at.row, at.column, glyph))
    }

    /// Called only after tmux confirmed this exact version's addressing modes,
    /// cursor, attributed witness glyph and complete default-blank rows.
    pub fn recover_tmux_region(
        &mut self,
        view: &PredictionView<'_>,
        area: Option<CellRegion>,
        witness: (u16, u16, char),
    ) -> bool {
        if self.tmux_probe_cursor(view).is_none()
            || !self.tmux_recovery_pen_observed(view)
            || self.recovery_witness() != Some(witness)
        {
            return false;
        }
        let probe = self.recovery.as_ref().unwrap();
        if let Some(area) = area
            && (probe.address(view, area).is_none()
                || !(area.row..area.row + area.height).all(|row| {
                    (area.column..area.column + area.width).all(|col| view.plain_blank(row, col))
                }))
        {
            return false;
        }
        let mut probe = self.recovery.take().unwrap();
        probe.state.saved = None;
        probe.state.previous_print = None;
        probe.state.startup_blank = area.is_none().then_some(StartupBlank {
            printed: true,
            unknown_erase: true,
            written_end: [0; MAX_ROWS as usize],
        });
        probe.state.replacement = self.state.replacement;
        probe.state.dirty_end.fill(probe.state.columns);
        probe.state.wide_rows.fill(true);
        if let Some(area) = area {
            for row in area.row..area.row + area.height {
                probe.state.dirty_end[usize::from(row)] = 0;
                probe.state.wide_rows[usize::from(row)] = false;
            }
        }
        probe.state.recovered_charset = true;
        if self.state.badge_cells.is_some() {
            probe.state.badge_cells = Some(Arc::new(badge_cells::Grid::new(
                view.rows(),
                view.columns(),
            )));
        }
        *self = *probe;
        true
    }

    /// A predicted cursor may address a read-only host probe after proof loss.
    /// A match is evidence about the pane grid, never a cursor write permit.
    pub fn tmux_probe_cursor(&self, view: &PredictionView<'_>) -> Option<Anchor> {
        if !self.needs_tmux_recovery() {
            return self.tmux_cursor().map(|(anchor, _)| anchor);
        }
        let status = view.status();
        if !self.state.tmux
            || status.observed_bytes != self.observed_bytes
            || status.epoch != self.epoch
            || !view.syntax_complete()
            || !self.boundary.is_ground()
            || !view.alternate()
            || view.synchronized_update() != SynchronizedUpdate::Disabled
        {
            return None;
        }
        let (row, column) = view.cursor();
        Some(Anchor { row, column })
    }

    pub fn tmux_cursor(&self) -> Option<(Anchor, Rendition)> {
        let state = &self.state;
        if !self.at_stable_boundary()
            || state.wrap
            || state.hyperlink
            || !state.pen_proof.colors()
            || !state.position_known
        {
            return None;
        }
        (state.anchor == Some(state.cursor)).then_some((state.cursor, state.rendition))
    }

    pub fn tmux_copy_pen(&self) -> bool {
        self.state.pen_proof.covers_copy() && self.tmux_cursor().is_some()
    }

    pub fn preserves_tmux(&self, region: CellRegion, bytes: &[u8]) -> bool {
        self.preserves_region(region, bytes, false, true, None)
    }

    /// Call for committed application bytes only. Geometry or host-state changes
    /// must invalidate this instance before subsequent use.
    pub fn advance(&mut self, bytes: &[u8]) {
        self.advance_screen(bytes);
        // A geometry change alone does not introduce child queries. Once
        // unobserved child bytes reach a direct terminal, no ID is exclusive.
        if !bytes.is_empty() && !self.state.tmux && !self.state.valid {
            self.application_queries = None;
        }
    }

    fn advance_screen(&mut self, bytes: &[u8]) {
        // A coalesced resize candidate belongs only to the precise repaint
        // that preceded the audit. The live parser owns later application bytes.
        if self.state.valid && !bytes.is_empty() {
            self.recovery = None;
        }
        self.captured_header = self
            .captured_header
            .filter(|&area| self.preserves_tmux(area, bytes));
        let Some(end) = self.observed_bytes.checked_add(bytes.len() as u64) else {
            self.invalidate();
            return;
        };
        if bytes.len() > MAX_FEED {
            self.invalidate();
            self.observed_bytes = end;
            self.boundary.advance(bytes);
            return;
        }
        if let Some(grid) = self.state.badge_cells.as_mut().and_then(Arc::get_mut) {
            grid.start_batch();
        }
        for chunk in bytes.chunks(PARSE_CHUNK) {
            if self.state.valid {
                self.parse_screen(chunk);
            }
            if !self.state.valid && self.state.tmux && self.state.protected.is_none() {
                // Replay the failing chunk against the independent framer. A
                // redraw may begin immediately after an unsupported sequence.
                for &byte in chunk {
                    self.advance_recovery(byte);
                    self.boundary.advance(std::slice::from_ref(&byte));
                    self.observed_bytes += 1;
                }
            } else {
                self.boundary.advance(chunk);
                self.observed_bytes += chunk.len() as u64;
            }
        }
    }

    fn parse_screen(&mut self, bytes: &[u8]) {
        if bytes.iter().all(|&byte| self.admit(byte)) {
            self.parser.advance(&mut self.state, bytes);
        } else {
            self.state.valid = false;
        }
    }

    fn advance_recovery(&mut self, byte: u8) {
        // CUP and explicit pen evidence require control sequences. Wait for
        // one starting in ground rather than allocating candidates for text.
        if self.recovery.is_none()
            && byte == 0x1b
            && self.boundary.is_ground()
            && crate::observation::geometry(self.state.rows, self.state.columns).is_some()
        {
            let mut probe = Self::new_tmux(self.state.rows, self.state.columns);
            if self.boundary.synchronized_update() != SynchronizedUpdate::Disabled {
                probe.boundary = StreamBoundary::new();
            }
            probe.observed_bytes = self.observed_bytes;
            probe.epoch = self.epoch;
            probe.state.alternate = true;
            probe.state.startup_blank = None;
            probe.state.wide_rows.fill(true);
            self.recovery = Some(Box::new(probe));
        }
        if let Some(probe) = &mut self.recovery {
            let byte = std::slice::from_ref(&byte);
            probe.parse_screen(byte);
            probe.boundary.advance(byte);
            probe.observed_bytes += 1;
            if !probe.is_valid() {
                self.recovery = None;
            }
        }
    }

    pub fn is_valid(&self) -> bool {
        self.state.valid
    }

    pub fn application_queries(&self) -> Option<&BTreeSet<u32>> {
        self.application_queries.as_ref()
    }

    pub fn invalidate(&mut self) {
        self.state.valid = false;
        self.recovery = None;
    }

    /// Preflight one complete application batch against an existing placement.
    /// The caller supplies the exact occupied cells and may write only these
    /// checked bytes before reaching another legal injection boundary. This
    /// checks physical effects, not adapter ownership of the resulting scene.
    pub fn preserves(&self, region: CellRegion, bytes: &[u8]) -> bool {
        self.preserves_region(region, bytes, false, false, None)
    }

    pub fn preserves_copy(&self, region: CellRegion, bytes: &[u8]) -> bool {
        self.preserves_region(region, bytes, true, false, None)
    }

    /// An uploaded image has an ID before it occupies any cells. Only
    /// recognized, read-only graphics commands may pass during that interval.
    pub fn preserves_images(&self, bytes: &[u8]) -> bool {
        self.at_stable_boundary() && self.preview_batch(None, bytes).at_stable_boundary()
    }

    fn preserves_region(
        &self,
        region: CellRegion,
        bytes: &[u8],
        copy: bool,
        tmux: bool,
        backup: Option<&Backup>,
    ) -> bool {
        let Some(end_row) = region.row.checked_add(region.height) else {
            return false;
        };
        let Some(end_column) = region.column.checked_add(region.width) else {
            return false;
        };
        if !self.at_stable_boundary()
            || region.height == 0
            || region.width == 0
            || end_row > self.state.rows
            || end_column > self.state.columns
            || region.contains(self.state.cursor)
        {
            return false;
        }
        let candidate = self.preview_batch(Some(region), bytes);
        candidate.at_stable_boundary()
            && (!copy || candidate.copy_cursor().is_some())
            && (!tmux || candidate.tmux_cursor().is_some())
            && backup.is_none_or(|backup| backup.matches_pen(candidate.state.pen_proof))
    }

    fn preview_batch(&self, protected: Option<CellRegion>, bytes: &[u8]) -> Self {
        // At ground there is no pending parameter, dispatch, or UTF-8 input.
        // Persistent terminal semantics live in Screen and the observed DEC
        // 2026 state. Replay only the latter into the fresh boundary parser.
        let mut candidate = Self::new(self.state.rows, self.state.columns);
        candidate.state = self.state.clone();
        candidate.state.badge_cells = None;
        candidate.state.protected = protected;
        candidate.observed_bytes = self.observed_bytes;
        candidate.boundary.advance(b"\x1b[?2026l");
        candidate.advance(bytes);
        candidate
    }

    fn at_stable_boundary(&self) -> bool {
        self.state.valid
            && self.state.alternate
            && !self.state.column_is_bound
            && !self.state.nested_screen
            && self.boundary.is_ground()
            && matches!(self.syntax, Syntax::Ground)
            && self.utf8_len == 0
            && self.boundary.synchronized_update() == SynchronizedUpdate::Disabled
    }

    pub fn copy_cursor(&self) -> Option<CopyCursor> {
        let state = &self.state;
        if !self.at_stable_boundary() || state.wrap || state.hyperlink {
            return None;
        }
        Some(CopyCursor {
            anchor: state.cursor,
            previous_print: state.previous_print?,
            rendition: state.rendition,
        })
    }

    fn checked_region_anchor(
        &self,
        view: &PredictionView<'_>,
        region: CellRegion,
    ) -> Option<Anchor> {
        let end_row = region.row.checked_add(region.height)?;
        let end_column = region.column.checked_add(region.width)?;
        let state = &self.state;
        let anchor = state.anchor?;
        if !self.at_stable_boundary()
            || !view.syntax_complete()
            || !view.alternate()
            || view.synchronized_update() != SynchronizedUpdate::Disabled
            || view.status().epoch != self.epoch
            || view.status().observed_bytes != self.observed_bytes
            || (view.rows(), view.columns()) != (state.rows, state.columns)
            || view.cursor() != (anchor.row, anchor.column)
            || region.width == 0
            || region.height == 0
            || end_row > state.rows
            || end_column > state.columns
        {
            return None;
        }
        Some(anchor)
    }

    pub fn address(&self, view: &PredictionView<'_>, region: CellRegion) -> Option<Anchor> {
        let anchor = self.checked_region_anchor(view, region)?;
        let covers_cursor = (region.row..region.row + region.height).contains(&anchor.row)
            && (region.column..region.column + region.width).contains(&anchor.column);
        (!covers_cursor).then_some(anchor)
    }

    fn row_is_proven_blank(
        &self,
        view: &PredictionView<'_>,
        row: u16,
        columns: std::ops::Range<u16>,
    ) -> bool {
        !self.state.wide_rows[usize::from(row)]
            && self.state.dirty_end[usize::from(row)] <= columns.start
            && columns.clone().all(|column| view.plain_blank(row, column))
    }

    pub fn authorize(&self, view: &PredictionView<'_>, region: CellRegion) -> Option<Anchor> {
        let anchor = self.address(view, region)?;
        let columns = region.column..region.column + region.width;
        (region.row..region.row + region.height)
            .all(|row| self.row_is_proven_blank(view, row, columns.clone()))
            .then_some(anchor)
    }

    /// Fallback geometry inside the adapter's candidate. Use exactly the same
    /// proof as a draw, so a larger candidate never grants new cell authority.
    pub fn largest_blank_band(
        &self,
        view: &PredictionView<'_>,
        candidate: CellRegion,
    ) -> Option<CellRegion> {
        let anchor = self.checked_region_anchor(view, candidate)?;
        let columns = candidate.column..candidate.column + candidate.width;
        let cursor_in_columns = columns.contains(&anchor.column);
        let mut longest = None;
        let mut start = candidate.row;
        for row in candidate.row..candidate.row + candidate.height {
            if (cursor_in_columns && row == anchor.row)
                || !self.row_is_proven_blank(view, row, columns.clone())
            {
                start = row + 1;
                continue;
            }
            let height = row - start + 1;
            if longest.is_none_or(|band: CellRegion| height > band.height) {
                longest = Some(CellRegion {
                    row: start,
                    height,
                    ..candidate
                });
            }
        }
        longest
    }

    // Restrict parser recovery to avoid accepting sequences that vte silently
    // skips, including opaque strings and ignored/cancelled CSI syntax.
    fn admit(&mut self, byte: u8) -> bool {
        use Syntax::*;
        const QUERY_PREFIX: &[u8] = b"Gi=";
        // UTF-8 is admitted only as text (or within a bounded OSC). Reject
        // malformed encodings and standalone C1 controls.
        if self.utf8_len != 0 || byte >= 0x80 {
            if !matches!(self.syntax, Ground | Osc { .. }) || self.utf8_len == 4 {
                return false;
            }
            self.utf8[self.utf8_len] = byte;
            self.utf8_len += 1;
            match std::str::from_utf8(&self.utf8[..self.utf8_len]) {
                Ok(s) if !s.chars().any(char::is_control) => self.utf8_len = 0,
                Ok(_) => return false,
                Err(error) if error.error_len().is_none() => {}
                Err(_) => return false,
            }
            if let Osc { bytes } = &mut self.syntax {
                *bytes += 1;
                return *bytes < 1024;
            }
            return true;
        }
        self.syntax = match self.syntax {
            Ground => match byte {
                0x1b => Escape,
                0x07..=0x0a | 0x0d | 0x0f | 0x20..=0x7e => Ground,
                _ => return false,
            },
            Escape => match byte {
                b'P' if self.state.tmux => CapabilityPlus,
                b'[' => Csi {
                    phase: 0,
                    bytes: 0,
                    digits: 0,
                },
                b']' => Osc { bytes: 0 },
                b'_' => ApcPrefix(0),
                b'(' => EscapeIntermediate,
                b'7' | b'8' | b'=' | b'>' => Ground,
                _ => return false,
            },
            // XTGETTCAP queries contain hex-encoded terminfo names. Opaque
            // DCS payloads, including passthrough, remain inadmissible.
            CapabilityPlus if byte == b'+' => CapabilityQuery,
            CapabilityQuery if byte == b'q' => CapabilityHex(0),
            CapabilityHex(n) if n < 64 && byte.is_ascii_hexdigit() => CapabilityHex(n + 1),
            CapabilityHex(n) if n > 0 && n % 2 == 0 && byte == 0x1b => CapabilityEnd,
            CapabilityEnd if byte == b'\\' => Ground,
            EscapeIntermediate if byte == b'B' => Ground,
            Csi {
                phase,
                bytes,
                digits,
            } if bytes < 96 => match byte {
                0x40..=0x7e => Ground,
                b'<'..=b'?' if bytes == 0 => Csi {
                    phase: 1,
                    bytes: 1,
                    digits: 0,
                },
                b'0'..=b'9' if phase <= 1 && digits < 4 => Csi {
                    phase: 1,
                    bytes: bytes + 1,
                    digits: digits + 1,
                },
                b';' if phase <= 1 => Csi {
                    phase: 1,
                    bytes: bytes + 1,
                    digits: 0,
                },
                0x20..=0x2f if phase <= 1 => Csi {
                    phase: 2,
                    bytes: bytes + 1,
                    digits: 0,
                },
                _ => return false,
            },
            Osc { bytes } if bytes < 1024 => match byte {
                0x07 => Ground,
                0x1b => OscEscape,
                0x20..=0x7e => Osc { bytes: bytes + 1 },
                _ => return false,
            },
            OscEscape if byte == b'\\' => Ground,
            // One read-only KGP capability-query shape. Other APCs can
            // mutate cells or graphics and revoke this screen's provenance.
            ApcPrefix(index) if QUERY_PREFIX.get(index) == Some(&byte) => {
                if index + 1 == QUERY_PREFIX.len() {
                    ApcId(0)
                } else {
                    ApcPrefix(index + 1)
                }
            }
            ApcId(id) if byte.is_ascii_digit() && (id != 0 || byte != b'0') => {
                let Some(next) = id
                    .checked_mul(10)
                    .and_then(|id| id.checked_add(u32::from(byte - b'0')))
                else {
                    return false;
                };
                ApcId(next)
            }
            ApcId(id) if id != 0 && byte == b',' => ApcQuery { id, index: 0 },
            ApcQuery { id, index } if QUERY_BODY.get(index) == Some(&byte) => {
                if index + 1 == QUERY_BODY.len() {
                    if !self.state.tmux
                        && self.state.protected.is_none()
                        && let Some(queries) = &mut self.application_queries
                        && queries.insert(id)
                        && queries.len() > MAX_QUERY_IDS
                    {
                        self.application_queries = None;
                    }
                    Ground
                } else {
                    ApcQuery {
                        id,
                        index: index + 1,
                    }
                }
            }
            _ => return false,
        };
        true
    }
}

impl CellRegion {
    fn contains(self, cursor: Anchor) -> bool {
        cursor
            .row
            .checked_sub(self.row)
            .is_some_and(|row| row < self.height)
            && cursor
                .column
                .checked_sub(self.column)
                .is_some_and(|column| column < self.width)
    }
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Color {
    #[default]
    Default,
    Ansi(u16),
    Indexed(u16),
    Rgb([u16; 3]),
}

impl Color {
    fn restore(self, out: &mut String, mode: u16, default: u16) {
        match self {
            Self::Default => write!(out, "\x1b[{default}m"),
            Self::Ansi(code) => write!(out, "\x1b[{code}m"),
            Self::Indexed(index) => write!(out, "\x1b[{mode};5;{index}m"),
            Self::Rgb([r, g, b]) => write!(out, "\x1b[{mode};2;{r};{g};{b}m"),
        }
        .expect("String writes succeed");
    }
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct Rendition {
    foreground: Color,
    background: Color,
    inverse: bool,
    attributes: u16,
}

impl Rendition {
    pub(in crate::session) fn restore_fg(self, out: &mut String) {
        self.foreground.restore(out, 38, 39);
    }

    pub(in crate::session) fn restore_bg(self, out: &mut String) {
        self.background.restore(out, 48, 49);
    }

    pub(in crate::session) fn restore_inverse(self, out: &mut String) {
        out.push_str(if self.inverse { "\x1b[7m" } else { "\x1b[27m" });
    }

    pub(super) fn restore_copy(self, out: &mut String) {
        self.restore_components(out, PenProof(PenProof::COPY));
    }

    fn restore_components(self, out: &mut String, proof: PenProof) {
        if proof == PenProof::FULL {
            self.restore(out);
            return;
        }
        if proof.has(PenProof::INTENSITY) {
            out.push_str("\x1b[22m");
            for code in [1, 2] {
                if self.attributes & (1 << code) != 0 {
                    write!(out, "\x1b[{code}m").expect("String writes succeed");
                }
            }
        }
        if proof.has(PenProof::INVERSE) {
            self.restore_inverse(out);
        }
        for (bit, enable, disable) in [
            (PenProof::ITALIC, 3, 23),
            (PenProof::UNDERLINE, 4, 24),
            (PenProof::STRIKE, 9, 29),
        ] {
            if proof.has(bit) {
                let code = if self.attributes & (1 << enable) != 0 {
                    enable
                } else {
                    disable
                };
                write!(out, "\x1b[{code}m").expect("String writes succeed");
            }
        }
        if proof.has(PenProof::FOREGROUND) {
            self.restore_fg(out);
        }
        if proof.has(PenProof::BACKGROUND) {
            self.restore_bg(out);
        }
    }

    fn matches_components(self, candidate: Self, proof: PenProof) -> bool {
        let attributes = [
            (PenProof::INTENSITY, (1 << 1) | (1 << 2)),
            (PenProof::ITALIC, 1 << 3),
            (PenProof::UNDERLINE, 1 << 4),
            (PenProof::STRIKE, 1 << 9),
        ];
        (!proof.has(PenProof::FOREGROUND) || self.foreground == candidate.foreground)
            && (!proof.has(PenProof::BACKGROUND) || self.background == candidate.background)
            && (!proof.has(PenProof::INVERSE) || self.inverse == candidate.inverse)
            && attributes.into_iter().all(|(bit, mask)| {
                !proof.has(bit) || self.attributes & mask == candidate.attributes & mask
            })
    }

    pub fn restore(&self, out: &mut String) {
        out.push_str("\x1b[0");
        for code in [1, 2, 3, 4, 9] {
            if self.attributes & (1 << code) != 0 {
                write!(out, ";{code}").expect("String writes succeed");
            }
        }
        if self.inverse {
            out.push_str(";7");
        }
        for (mode, color) in [(38, self.foreground), (48, self.background)] {
            match color {
                Color::Default => {}
                Color::Ansi(code) => write!(out, ";{code}").expect("String writes succeed"),
                Color::Indexed(index) => {
                    write!(out, ";{mode};5;{index}").expect("String writes succeed")
                }
                Color::Rgb([r, g, b]) => {
                    write!(out, ";{mode};2;{r};{g};{b}").expect("String writes succeed")
                }
            }
        }
        out.push('m');
    }
}

#[derive(Clone, Copy, Default, Eq, PartialEq)]
struct PenProof(u8);

impl PenProof {
    const FOREGROUND: u8 = 1;
    const BACKGROUND: u8 = 2;
    const COLORS: u8 = Self::FOREGROUND | Self::BACKGROUND;
    const INTENSITY: u8 = 4;
    const INVERSE: u8 = 8;
    const COPY: u8 = Self::COLORS | Self::INTENSITY | Self::INVERSE;
    const ITALIC: u8 = 16;
    const UNDERLINE: u8 = 32;
    const STRIKE: u8 = 64;
    // Also establishes the default values of all other terminal pen attrs.
    const FULL: Self = Self(u8::MAX);

    fn has(self, bit: u8) -> bool {
        self.0 & bit != 0
    }

    fn subset_of(self, other: Self) -> bool {
        self.0 & other.0 == self.0
    }

    fn covers_copy(self) -> bool {
        self.0 & Self::COPY == Self::COPY
    }

    fn colors(self) -> bool {
        self.0 & Self::COLORS == Self::COLORS
    }

    fn background(self) -> bool {
        self.0 & Self::BACKGROUND != 0
    }

    fn set_color(&mut self, foreground: bool) {
        self.0 |= if foreground {
            Self::FOREGROUND
        } else {
            Self::BACKGROUND
        };
    }
}

#[derive(Clone)]
struct StartupBlank {
    printed: bool,
    unknown_erase: bool,
    written_end: [u16; MAX_ROWS as usize],
}

#[derive(Clone)]
struct Screen {
    rows: u16,
    columns: u16,
    valid: bool,
    // A suffix bound is sufficient because candidates exclude column zero.
    // Each tracked suffix [dirty_end, columns) is known default blank.
    dirty_end: [u16; MAX_ROWS as usize],
    wide_rows: [bool; MAX_ROWS as usize],
    alternate: bool,
    nested_screen: bool,
    restricted_scroll: bool,
    tmux: bool,
    pen_proof: PenProof,
    position_known: bool,
    column_is_bound: bool,
    badge_cells: Option<Arc<badge_cells::Grid>>,
    replacement: u64,
    startup_blank: Option<StartupBlank>,
    cursor: Anchor,
    saved: Option<(Anchor, Rendition, PenProof, bool, bool)>,
    rendition: Rendition,
    wrap: bool,
    recovered_charset: bool,
    witness: Option<(Anchor, char)>,
    previous_print: Option<char>,
    hyperlink: bool,
    anchor: Option<Anchor>,
    // Set only in a speculative preflight. Any overlap permanently rejects
    // the batch, even when a later operation would restore the final cells.
    protected: Option<CellRegion>,
}

impl Screen {
    fn reposition(&mut self, row: u16, column: u16) {
        self.cursor = Anchor {
            row: row.min(self.rows - 1),
            column: column.min(self.columns - 1),
        };
        self.anchor = None;
        self.wrap = false;
        self.check_cursor();
    }

    fn check_cursor(&mut self) {
        self.valid &= !self
            .protected
            .is_some_and(|region| region.contains(self.cursor));
    }

    fn forget_print_row(&mut self, row: u16) {
        self.check_damage(row, 0, self.columns);
        self.dirty_end[usize::from(row)] = self.columns;
        self.wide_rows[usize::from(row)] = true;
        if let Some(grid) = self.badge_cells.as_mut().and_then(Arc::get_mut) {
            grid.forget_row(row);
        }
    }

    fn check_damage(&mut self, row: u16, start: u16, end: u16) {
        if self
            .witness
            .is_some_and(|(at, _)| at.row == row && (start..end).contains(&at.column))
        {
            self.witness = None;
        }
        if let Some(startup) = &mut self.startup_blank
            && startup.unknown_erase
            && start < end
        {
            let bound = &mut startup.written_end[usize::from(row)];
            *bound = (*bound).max(end);
        }
        self.valid &= !self.protected.is_some_and(|region| {
            row.checked_sub(region.row)
                .is_some_and(|row| row < region.height)
                && start < region.column.saturating_add(region.width)
                && region.column < end
        });
    }

    fn erase(&mut self, row: u16, start: u16, end: u16, whole_screen: bool) {
        if !self.alternate {
            return;
        }
        let row_index = usize::from(row);
        let default_blank = self.pen_proof.background()
            && matches!(self.rendition.background, Color::Default)
            && (self.tmux || !self.rendition.inverse);
        if self.wide_rows[row_index] {
            // Erasing a spacer tail can also erase the wide cell to its left.
            self.check_damage(row, 0, self.columns);
            if start == 0 && end == self.columns && default_blank {
                self.wide_rows[row_index] = false;
            }
        } else {
            self.check_damage(row, start, end);
        }
        if let Some(grid) = self.badge_cells.as_mut().and_then(Arc::get_mut) {
            if self.position_known || whole_screen {
                grid.erase(
                    row,
                    start,
                    end,
                    self.pen_proof
                        .background()
                        .then_some(self.rendition.background),
                );
            } else {
                grid.forget();
            }
        }
        let dirty = &mut self.dirty_end[usize::from(row)];
        if !default_blank {
            *dirty = (*dirty).max(end);
        } else if end >= *dirty {
            *dirty = (*dirty).min(start);
        }
    }

    fn line_feed(&mut self) {
        self.anchor = None;
        self.wrap = false;
        if self.cursor.row + 1 < self.rows {
            self.cursor.row += 1;
        }
    }
}

// Application cursor tracking and the tmux route must agree on every
// modeled advance, including characters restored from the badge backup.
const HAN: RangeInclusive<char> = '\u{4e00}'..='\u{9fff}';
const NARROW_RANGES: &[RangeInclusive<char>] =
    &['\u{2580}'..='\u{259f}', '\u{2800}'..='\u{28ff}', '←'..='↓'];
const NARROW_GLYPHS: &str = "\u{a0}─◐·❯⏵⚠✳◈●›…";

impl super::TmuxLayout {
    /// tmux applies codepoint-widths to UTF-8, not printable ASCII.
    /// Check ranges by intersection, without expanding server options.
    pub fn accepts_width(range: RangeInclusive<char>, width: u8) -> bool {
        let overlaps = |other: &RangeInclusive<char>| {
            range.start() <= other.end() && other.start() <= range.end()
        };
        // The native copy writer also admits the fullwidth comma.
        (width == 2 || !(overlaps(&HAN) || range.contains(&'，')))
            && (width == 1
                || !(NARROW_RANGES.iter().any(overlaps)
                    || NARROW_GLYPHS.chars().any(|glyph| range.contains(&glyph))))
    }
}

impl Perform for Screen {
    fn print(&mut self, ch: char) {
        if !self.valid {
            return;
        }
        if self.nested_screen {
            return;
        }
        // These codepoints are width one under Ghostty 422e5221a's
        // Unicode tables. The pinned uucode generator treats Ambiguous as
        // narrow. No combining marks, variation selectors or ZWJ are admitted.
        let wide = HAN.contains(&ch);
        let modeled = matches!(ch, ' '..='~')
            || wide
            || NARROW_RANGES.iter().any(|range| range.contains(&ch))
            || NARROW_GLYPHS.contains(ch);
        if !modeled && !matches!(unicode_width::UnicodeWidthChar::width(ch), Some(1 | 2)) {
            self.valid = false;
            return;
        }
        if !modeled || self.column_is_bound {
            // tmux printing can touch the preceding glyph on this row. Bound
            // every possible row until absolute addressing settles the cursor.
            // Stop before a possible scroll.
            let end = self
                .cursor
                .column
                .saturating_add(if ch.is_ascii() { 1 } else { 2 });
            if !self.tmux
                || !self.alternate
                || !self.position_known
                || self.wrap
                || self.columns < 3
            {
                self.valid = false;
                return;
            }
            if !self.column_is_bound {
                self.forget_print_row(self.cursor.row);
            }
            if end >= self.columns {
                if self.cursor.row + 1 >= self.rows || self.restricted_scroll {
                    self.valid = false;
                    return;
                }
                self.cursor.row += 1;
                self.forget_print_row(self.cursor.row);
                self.cursor.column = 2;
            } else {
                self.cursor.column = end;
            }
            self.anchor = None;
            self.previous_print = None;
            self.column_is_bound = true;
            return;
        }
        self.anchor = None;
        if self.wrap {
            if self.alternate {
                // A true wrap changes the row of subsequent drawing. This
                // slice admits the application cancelling pending wrap first.
                self.valid = false;
                return;
            }
            self.cursor.column = 0;
            self.line_feed();
        }
        let end = self.cursor.column + if wide { 2 } else { 1 };
        // Never allow a wide print that could set pending wrap or place a
        // spacer on this line and its glyph on the next.
        if wide && (!self.alternate || end >= self.columns) {
            self.valid = false;
            return;
        }
        if self.alternate {
            if let Some(startup) = &mut self.startup_blank {
                startup.printed = true;
                if !self.position_known && startup.unknown_erase {
                    startup.written_end.fill(self.columns);
                }
            }
            if !self.position_known {
                self.dirty_end.fill(self.columns);
            }
            let row = self.cursor.row;
            let row_index = usize::from(row);
            self.wide_rows[row_index] |= wide;
            if self.wide_rows[row_index] {
                // Overwriting a wide glyph or its tail can touch neighbors.
                // Until a full default erase, treat this row as indivisible.
                self.check_damage(row, 0, self.columns);
            } else {
                self.check_damage(row, self.cursor.column, end);
            }
            if let Some(grid) = self.badge_cells.as_mut().and_then(Arc::get_mut) {
                if self.position_known {
                    grid.print(
                        row,
                        self.cursor.column,
                        ch,
                        (!self.hyperlink).then_some((self.rendition, self.pen_proof)),
                    );
                } else {
                    grid.forget();
                }
            }
            if self.witness.is_none()
                && self.position_known
                && ch.is_ascii_alphabetic()
                && !self.hyperlink
                && !self.nested_screen
            {
                self.witness = Some((self.cursor, ch));
            }
            let dirty = &mut self.dirty_end[row_index];
            *dirty = (*dirty).max(end);
        }
        // Ghostty REP refers to the last printed codepoint, independent of
        // cursor movement, screen switches, rendition and erase operations.
        self.previous_print = Some(ch);
        self.wrap = end == self.columns;
        if !self.wrap {
            self.cursor.column = end;
        }
        self.check_cursor();
    }

    fn execute(&mut self, byte: u8) {
        if !self.valid {
            return;
        }
        if byte == 0x0f {
            self.valid &= !self.recovered_charset;
            self.witness = None;
        }
        match byte {
            b'\r' => {
                self.reposition(self.cursor.row, 0);
            }
            0x08..=0x0a if self.nested_screen => {}
            b'\n' if !self.alternate => self.line_feed(),
            0x07 | 0x0f => {}
            _ => self.valid = false,
        }
    }

    fn esc_dispatch(&mut self, intermediates: &[u8], ignore: bool, byte: u8) {
        if !self.valid {
            return;
        }
        if ignore {
            self.valid = false;
            return;
        }
        if self.column_is_bound {
            self.valid = false;
            return;
        }
        self.witness = None;
        match (intermediates, byte) {
            (b"", b'=' | b'>') if self.tmux => {} // application keypad
            (b"(", b'B') | (b"", b'\\') => {}
            (b"", b'7') if !self.alternate => {
                self.saved = Some((
                    self.cursor,
                    self.rendition,
                    self.pen_proof,
                    self.wrap,
                    self.position_known,
                ))
            }
            (b"", b'8') if !self.alternate => {
                if let Some((cursor, rendition, pen_proof, wrap, position_known)) = self.saved {
                    self.cursor = cursor;
                    self.rendition = rendition;
                    self.pen_proof = pen_proof;
                    self.wrap = wrap;
                    self.position_known = position_known;
                } else {
                    self.valid = false;
                }
            }
            _ => self.valid = false,
        }
    }

    fn osc_dispatch(&mut self, fields: &[&[u8]], _: bool) {
        // Ghostty's program-status action (OSC 7501) does not change cells,
        // cursor or modes. The syntax gate still validates framing and length.
        self.valid &= match fields {
            // tmux does not dispatch OSC 7501. Status transitions, including
            // a completed turn, leave its pane cells and current pen intact.
            [b"7501", ..] if self.tmux => true,
            [b"7501", status] => {
                *status == b"?"
                    || *status == b"state=clear"
                    || status
                        .strip_prefix(b"state=idle:app=")
                        .or_else(|| status.strip_prefix(b"state=working:app="))
                        .is_some_and(|app| {
                            !app.is_empty()
                                && app.len() <= 64
                                && app.iter().all(|byte| {
                                    byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_')
                                })
                        })
            }
            [b"8", _, uri] => {
                self.witness = None;
                self.hyperlink = !uri.is_empty();
                true
            }
            [b"10" | b"11", b"?"] | [b"0", _, ..] | [b"9", b"4", ..] => true,
            _ => false,
        };
    }

    fn csi_dispatch(&mut self, params: &Params, intermediates: &[u8], ignore: bool, action: char) {
        if !self.valid {
            return;
        }
        let mut values = [0; 32];
        let len = params.len();
        if ignore || len >= values.len() || params.iter().any(|slice| slice.len() != 1) {
            self.valid = false;
            return;
        }
        for (value, param) in values.iter_mut().zip(params.iter()) {
            *value = param[0];
        }
        let values = &values[..len];
        if self.column_is_bound {
            match (intermediates, action, values) {
                (b"", 'H', [] | [0] | [_, _]) => {
                    self.column_is_bound = false;
                }
                (b"", 'K', [] | [0..=2]) => return, // Entire row is already unknown.
                (b"", 'm', _) | (b"?", 'h' | 'l', [25 | 2026]) => {}
                _ => {
                    self.valid = false;
                    return;
                }
            }
        }
        if intermediates == b"?" && values == [1049] {
            self.witness = None;
        }
        let row = self.cursor.row;
        let col = self.cursor.column;
        let count = values.first().copied().unwrap_or(0).max(1);
        match (intermediates, action, values) {
            (b"", 'J' | 'K', [] | [0..=2]) if self.nested_screen => {}
            (b"", 'H', [] | [0] | [_, _]) => {
                let column = values.get(1).copied().unwrap_or(0).max(1) - 1;
                self.reposition(count - 1, column);
                self.position_known = true;
                if self.alternate
                    && values.len() == 2
                    && column > 0
                    && column + 1 < self.columns
                    && count > 1
                    && count < self.rows
                {
                    self.anchor = Some(self.cursor);
                }
            }
            (b"", 'A' | 'B' | 'C' | 'D' | 'G', [] | [_]) => match action {
                'A' => self.reposition(row.saturating_sub(count), col),
                'B' => self.reposition(row.saturating_add(count), col),
                'C' => self.reposition(row, col.saturating_add(count)),
                'D' => self.reposition(row, col.saturating_sub(count)),
                'G' => self.reposition(row, count - 1),
                _ => unreachable!(),
            },
            (b"", 'r', [] | [0]) if !self.alternate => self.reposition(0, 0),
            (b"", 'J', [] | [0]) if self.position_known && row == 0 && col == 0 && !self.wrap => {
                if self.alternate {
                    self.replacement += 1;
                }
                for row in 0..self.rows {
                    self.erase(row, 0, self.columns, true);
                }
            }
            (b"", 'J', [2]) => {
                if self.alternate {
                    self.replacement += 1;
                }
                let opening_unknown_erase = self.alternate
                    && !self.pen_proof.background()
                    && self
                        .startup_blank
                        .as_ref()
                        .is_some_and(|startup| !startup.printed);
                if !opening_unknown_erase && self.alternate {
                    self.startup_blank = None;
                }
                for row in 0..self.rows {
                    self.erase(row, 0, self.columns, true);
                }
                if opening_unknown_erase && let Some(startup) = &mut self.startup_blank {
                    startup.unknown_erase = true;
                    startup.written_end.fill(0);
                }
                self.wrap = false;
            }
            (b"", 'J', [] | [0] | [1])
                if !self.alternate || (self.tmux && !self.position_known) =>
            {
                self.wrap = false
            }
            (b"", 'K', [] | [0] | [1 | 2]) => {
                let (start, end) = match values {
                    [1] => (0, col + 1),
                    [2] => (0, self.columns),
                    _ => (col, self.columns),
                };
                if self.position_known {
                    self.erase(row, start, end, false);
                }
                self.wrap = false;
            }
            (b"", 'm', _) => self.style(values),
            (b"", 'r', [upper, lower]) if self.nested_screen => {
                // A resize can leave one last update using the old dimensions.
                // Only an explicit full-height margin can re-establish proof.
                self.restricted_scroll = *upper != 1 || *lower != self.rows || upper >= lower;
            }
            (b"", 'r', [] | [0]) if self.nested_screen => self.restricted_scroll = false,
            (b"", 'M' | 'L', [] | [_]) | (b"", 't', [8, _, _]) if self.nested_screen => {}
            // tmux ignores a repeated alternate-screen entry. A nested TUI
            // now owns the existing grid: suspend placement until a physical
            // exit and a fresh entry. Keep parsing persistent mode changes.
            (b"?", 'h', [1049]) if self.tmux && self.alternate => {
                self.nested_screen = true;
                self.valid &= self.protected.is_none();
            }
            (b"?", 'l', [1049]) if self.tmux && !self.alternate => {
                // tmux may restore the saved cursor and pen even on a second exit.
                self.anchor = None;
                self.position_known = false;
                self.pen_proof = PenProof::default();
            }
            (b"?", 'h' | 'l', [1 | 1015])
            | (b"", 'h', [34])
            | (b"", 'n', [5])
            | (b"?$", 'p', [_])
            | (b"<", 'u', [1])
            | (b" ", 'q', [1..=6])
                if self.tmux => {}
            (b"?", 'h', [1049]) if !self.alternate => {
                self.alternate = true;
                // Ghostty 1049 copies the primary cursor/rendition.
                // Require app ED before establishing the alternate cells.
                self.anchor = None;
                self.dirty_end.fill(self.columns);
                if self.tmux {
                    // Unlike direct Ghostty, tmux clears the physical pane grid
                    // on entry. The observer validates alternate-screen support.
                    self.dirty_end.fill(0);
                    self.wide_rows.fill(false);
                    self.replacement += 1;
                    if let Some(grid) = self.badge_cells.as_mut().and_then(Arc::get_mut) {
                        grid.clear();
                    }
                }
            }
            (b"?", 'l', [1049]) if self.tmux && self.alternate => {
                self.alternate = false;
                self.nested_screen = false;
                self.valid &= !self.restricted_scroll;
                self.previous_print = None;
                self.valid &= self.protected.is_none();
                self.startup_blank = None;
                self.anchor = None;
                self.pen_proof = PenProof::default();
                self.position_known = false;
                self.dirty_end.fill(self.columns);
                self.replacement += 1;
                if let Some(grid) = self.badge_cells.as_mut().and_then(Arc::get_mut) {
                    grid.forget();
                }
            }
            (
                b"?",
                'h' | 'l',
                [25 | 1000 | 1002 | 1003 | 1004 | 1006 | 1007 | 2004 | 2026 | 2031],
            )
            | (b"?", 'u', [] | [0])
            | (b"?$", 'p', [1007 | 1016 | 2026])
            | (b"", 'c', [] | [0])
            | (b"", 'n', [6])
            | (b"", 't', [16])
            | (b" ", 'q', [0])
            | (b"<", 'u', [] | [0])
            | (b">", 'u', [5])
            | (b">", 'q', [0])
            | (b">", 'm', [4] | [4, 0 | 2]) => {}
            _ => self.valid = false,
        }
    }
}

impl Screen {
    fn style(&mut self, values: &[u16]) {
        self.valid &= apply_style(&mut self.rendition, &mut self.pen_proof, values);
    }
}

fn captured_style(values: &[u16]) -> Option<Rendition> {
    if values.len() > super::TmuxCapturedCell::MAX_SGR_PARAMS {
        return None;
    }
    let mut rendition = Rendition::default();
    let mut proof = PenProof::FULL;
    apply_style(&mut rendition, &mut proof, values).then_some(rendition)
}

fn apply_style(style: &mut Rendition, proof: &mut PenProof, values: &[u16]) -> bool {
    let mut remaining = if values.is_empty() { &[0] } else { values };
    while let Some((&first, tail)) = remaining.split_first() {
        remaining = match (first, tail) {
            (0, _) => {
                *style = Rendition::default();
                *proof = PenProof::FULL;
                tail
            }
            (1..=4 | 9, _) => {
                proof.0 |= match first {
                    3 => PenProof::ITALIC,
                    4 => PenProof::UNDERLINE,
                    9 => PenProof::STRIKE,
                    _ => 0,
                };
                style.attributes |= 1 << first;
                tail
            }
            (22, _) => {
                proof.0 |= PenProof::INTENSITY;
                style.attributes &= !((1 << 1) | (1 << 2));
                tail
            }
            (23 | 24 | 29, _) => {
                proof.0 |= match first {
                    23 => PenProof::ITALIC,
                    24 => PenProof::UNDERLINE,
                    _ => PenProof::STRIKE,
                };
                style.attributes &= !(1 << (first - 20));
                tail
            }
            (7 | 27, _) => {
                proof.0 |= PenProof::INVERSE;
                style.inverse = first == 7;
                tail
            }
            (30..=37 | 39 | 90..=97, _) => {
                proof.set_color(true);
                style.foreground = if first == 39 {
                    Color::Default
                } else {
                    Color::Ansi(first)
                };
                tail
            }
            (40..=47 | 49 | 100..=107, _) => {
                proof.set_color(false);
                style.background = if first == 49 {
                    Color::Default
                } else {
                    Color::Ansi(first)
                };
                tail
            }
            (38 | 48, [2, r, g, b, rest @ ..]) if *r <= 255 && *g <= 255 && *b <= 255 => {
                proof.set_color(first == 38);
                let color = Color::Rgb([*r, *g, *b]);
                if first == 38 {
                    style.foreground = color;
                } else {
                    style.background = color;
                }
                rest
            }
            (38 | 48, [5, index, rest @ ..]) if *index <= 255 => {
                proof.set_color(first == 38);
                let color = Color::Indexed(*index);
                if first == 38 {
                    style.foreground = color;
                } else {
                    style.background = color;
                }
                rest
            }
            _ => {
                return false;
            }
        };
    }
    true
}

#[cfg(test)]
mod properties;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::observation::TerminalObservation;
    use base64::Engine;
    use base64::engine::general_purpose::STANDARD;
    use serde_json::Value;
    use std::time::Duration;

    const CLAUDE: &str = include_str!(
        "../../../../docs/evidence/cli-observation-fixtures/claude/main-resize-exit.events.json"
    );
    const CODEX: &str = include_str!(
        "../../../../docs/evidence/cli-observation-fixtures/codex/main-menu-resize-exit.events.json"
    );

    const CURRENT_CLAUDE: &str = include_str!(
        "../../../../docs/evidence/owned-preview-2026-11-25/claude-2.1.326-startup.events.json"
    );
    const CURRENT_CODEX: &str = include_str!(
        "../../../../docs/evidence/owned-preview-2026-11-25/codex-0.172.0-startup.events.json"
    );

    #[test]
    fn fresh_cup_and_style_after_proof_loss_are_speculative() {
        let mut trust = OwnedTrust::new_tmux(24, 80);
        trust.advance(b"\x1b[?6h\x1b[?6l");
        trust.advance(b"\x1b[0m\x1b[5;3H");
        let probe = trust.recovery.as_ref().unwrap();
        assert_eq!(probe.observed_bytes, trust.observed_bytes);
        assert!(probe.tmux_cursor().is_some());
        assert!(trust.tmux_cursor().is_none());
        trust.advance(b"\x1b[?6h");
        assert!(trust.recovery.is_none());
    }

    #[test]
    fn editor_tail_and_new_redraw_can_share_a_pty_read() {
        let batch = b"\x1b[?6h\x1b[?6l\x1b[0m\x1b[2;3Hx\x1b[9;2H";
        for split in 0..=batch.len() {
            let mut trust = OwnedTrust::new_tmux(12, 24);
            trust.advance(&batch[..split]);
            trust.advance(&batch[split..]);
            assert_eq!(trust.recovery_witness(), Some((1, 2, 'x')), "split {split}");
            assert!(trust.tmux_cursor().is_none());
        }
    }

    #[test]
    fn recovery_requires_fresh_witness_and_independent_blank_cells() {
        let area = CellRegion {
            row: 4,
            column: 2,
            width: 8,
            height: 2,
        };
        let mut trust = OwnedTrust::new_tmux(12, 24);
        let mut model = TerminalObservation::new_tmux(12, 24);
        for bytes in [
            b"\x1b[?1049h\x1b[?6h\x1b[?6l".as_slice(),
            b"\x1b[0m\x1b[2;3Hx\x1b[9;2H",
        ] {
            trust.advance(bytes);
            model.advance_with_clock(bytes, || Duration::ZERO);
        }
        let view = model.view().unwrap();
        let witness = trust.recovery_witness().unwrap();
        assert!(!trust.recover_tmux_region(&view, Some(area), (1, 2, 'y')));
        assert!(!trust.recover_tmux_region(&view, Some(CellRegion { row: 1, ..area }), witness));
        assert!(trust.tmux_cursor().is_none());
        assert!(trust.recover_tmux_region(&view, Some(area), witness));
        assert!(trust.authorize(&view, area).is_some());
        assert!(
            trust
                .authorize(&view, CellRegion { row: 2, ..area })
                .is_none()
        );
    }

    #[test]
    fn resize_discards_old_recovery_geometry_and_requires_fresh_output() {
        let mut trust = OwnedTrust::new_tmux(24, 80);
        trust.advance(b"\x1b[?6h");
        trust.advance(b"\x1b[3;4Hhello\x1b[5;3H");
        assert!(trust.recovery_witness().is_some());
        trust.resize_tmux(28, 95);
        assert!(trust.recovery_witness().is_none());
        trust.advance(b"\x1b[0m\x1b[27;90H");
        let candidate = trust.recovery.as_ref().unwrap();
        assert_eq!((candidate.state.rows, candidate.state.columns), (28, 95));
        assert_eq!(candidate.epoch, trust.epoch);
        assert!(candidate.tmux_cursor().is_some());
        assert!(trust.tmux_cursor().is_none());
    }

    #[test]
    fn invalid_screen_keeps_tracking_committed_stream_boundaries() {
        let mut trust = OwnedTrust::new_tmux(24, 80);
        let first = b"\x1b[?6h\x1b[";
        trust.advance(first);
        assert!(!trust.is_valid());
        assert!(!trust.boundary.is_ground());
        let second = b"?2026h";
        trust.advance(second);
        assert!(trust.boundary.is_ground());
        assert_eq!(
            trust.boundary.synchronized_update(),
            SynchronizedUpdate::Enabled
        );
        assert_eq!(trust.observed_bytes, (first.len() + second.len()) as u64);
        assert!(trust.tmux_cursor().is_none());
    }

    #[test]
    fn recorded_current_welcomes_require_proven_rendition_in_tmux() {
        for (fixture, count, row, height, rendition_known) in [
            (CURRENT_CLAUDE, 29, 13, 39, false),
            (CURRENT_CODEX, 13, 4, 49, true),
        ] {
            let mut trust = OwnedTrust::new_tmux(58, 160);
            let mut model = TerminalObservation::new(58, 160);
            let events: Vec<Value> = serde_json::from_str(fixture).unwrap();
            for event in events
                .iter()
                .take(count)
                .filter(|event| event["kind"] == "output")
            {
                let bytes = STANDARD.decode(event["base64"].as_str().unwrap()).unwrap();
                trust.advance(&bytes);
                model.advance_with_clock(&bytes, || Duration::ZERO);
            }
            let area = CellRegion {
                row,
                height,
                column: 1,
                width: 158,
            };
            assert_eq!(
                trust.authorize(&model.view().unwrap(), area).is_some(),
                rendition_known
            );
            assert_eq!(trust.tmux_cursor().is_some(), rendition_known);
        }
    }

    #[test]
    fn tmux_can_restore_the_real_codex_mark_and_reject_unknown_cells() {
        let mut trust = OwnedTrust::new_tmux(58, 160);
        trust.enable_tmux_badge_backup();
        let mut model = TerminalObservation::new_tmux(58, 160);
        let events: Vec<Value> = serde_json::from_str(CURRENT_CODEX).unwrap();
        for event in events
            .iter()
            .take(13)
            .filter(|event| event["kind"] == "output")
        {
            let bytes = STANDARD.decode(event["base64"].as_str().unwrap()).unwrap();
            trust.advance(&bytes);
            model.advance_with_clock(&bytes, || Duration::ZERO);
        }
        let area = CellRegion {
            row: 1,
            column: 2,
            width: 2,
            height: 1,
        };
        let backup = trust.tmux_backup(&model.view().unwrap(), area).unwrap();
        let (anchor, rendition) = trust.tmux_cursor().unwrap();
        let restore = backup.restore(anchor, rendition);
        assert!(restore.starts_with(b"\x1b[?2026h\x1b[2;3H\x1b[0m>\x1b[2;4H\x1b[0m_"));

        let changes_badge = b"\x1b[2;3HX\x1b[56;3H";
        assert!(!trust.preserves_tmux(area, changes_badge));
        let replaces_with_link =
            b"\x1b[2;3H\x1b]8;;https://example.invalid\x07>_\x1b]8;;\x07\x1b[56;3H";
        trust.advance(replaces_with_link);
        model.advance_with_clock(replaces_with_link, || Duration::ZERO);
        assert!(trust.tmux_backup(&model.view().unwrap(), area).is_none());
    }

    #[test]
    fn capture_can_only_adopt_untouched_opening_erase_rows() {
        let opening = b"\x1b[?1049h\x1b[2J\x1b[1;1HClaude\x1b[39;49m";
        let anchor = b"\x1b[9;2H";
        let area = CellRegion {
            row: 3,
            column: 2,
            width: 8,
            height: 3,
        };
        for (changes, can_adopt) in [
            (b"".as_slice(), true),
            (b"\x1b[4;1HX\x1b[4;1H\x1b[K", false),
        ] {
            let mut trust = OwnedTrust::new_tmux(10, 20);
            let mut model = TerminalObservation::new_tmux(10, 20);
            for bytes in [opening.as_slice(), changes, anchor.as_slice()] {
                trust.advance(bytes);
                model.advance_with_clock(bytes, || Duration::ZERO);
            }
            let view = model.view().unwrap();
            assert!(trust.needs_tmux_blank_probe());
            assert!(trust.state.pen_proof != PenProof::FULL);
            assert!(trust.authorize(&view, area).is_none());
            assert_eq!(trust.adopt_tmux_blank(&view, area), can_adopt);
            assert_eq!(trust.authorize(&view, area).is_some(), can_adopt);
        }
    }

    #[test]
    fn growing_candidate_reuses_proven_rows_until_the_new_row_is_erased() {
        let mut trust = OwnedTrust::new_tmux(10, 20);
        let mut model = TerminalObservation::new_tmux(10, 20);
        let mut advance = |trust: &mut OwnedTrust, bytes: &[u8]| {
            trust.advance(bytes);
            model.advance_with_clock(bytes, || Duration::ZERO);
        };
        advance(
            &mut trust,
            b"\x1b[?1049h\x1b[2J\x1b[1;1HClaude\x1b[39;49m\x1b[9;2H",
        );
        let known = CellRegion {
            row: 2,
            column: 1,
            width: 18,
            height: 4,
        };
        let expanded = CellRegion { height: 5, ..known };
        let view = model.view().unwrap();
        assert!(trust.adopt_tmux_blank(&view, known));
        assert!(trust.authorize(&view, expanded).is_none());
        assert_eq!(trust.largest_blank_band(&view, expanded), Some(known));
        let bytes = b"\x1b[7;1H\x1b[2K\x1b[9;2H";
        trust.advance(bytes);
        model.advance_with_clock(bytes, || Duration::ZERO);
        assert_eq!(
            trust.largest_blank_band(&model.view().unwrap(), expanded),
            Some(expanded)
        );
        let bytes = b"\x1b[5;1Hoccupied\x1b[9;2H";
        trust.advance(bytes);
        model.advance_with_clock(bytes, || Duration::ZERO);
        let best = trust
            .largest_blank_band(&model.view().unwrap(), expanded)
            .unwrap();
        assert_eq!(best, CellRegion { height: 2, ..known });
    }

    #[test]
    fn tmux_badge_uses_blank_panel_and_restores_original_mixed_cells() {
        let mut trust = OwnedTrust::new_tmux(10, 20);
        trust.enable_tmux_badge_backup();
        let mut model = TerminalObservation::new_tmux(10, 20);
        let area = CellRegion {
            row: 1,
            column: 2,
            width: 2,
            height: 1,
        };
        let bytes = concat!(
            "\x1b[?1049h\x1b[0m\x1b[2J\x1b[2;3H",
            "\x1b[48;2;12;34;56m▐\x1b[48;5;17m▛",
            "\x1b[0m\x1b[8;2H",
        )
        .as_bytes();
        trust.advance(bytes);
        model.advance_with_clock(bytes, || Duration::ZERO);
        let backup = trust
            .tmux_badge_backup(&model.view().unwrap(), area)
            .unwrap();
        assert_eq!(
            backup.protected_area(),
            CellRegion {
                column: 1,
                width: 4,
                ..area
            }
        );
        let mut bg = String::new();
        backup.append_background(&mut bg, 0, 0).unwrap();
        backup.append_background(&mut bg, 0, 1).unwrap();
        assert_eq!(bg, "\x1b[49m");
        let (anchor, pen) = trust.tmux_restore_cursor(&backup).unwrap();
        let original = String::from_utf8(backup.restore(anchor, pen)).unwrap();
        assert!(original.contains("48;2;12;34;56m▐"));
        assert!(original.contains("48;5;17m▛"));
        let change_seam = b"\x1b[2;2H\x1b[43m \x1b[0m\x1b[8;2H";
        assert!(!trust.preserves_tmux_backup(&backup, change_seam));
        trust.advance(change_seam);
        model.advance_with_clock(change_seam, || Duration::ZERO);
        let backup = trust
            .tmux_badge_backup(&model.view().unwrap(), area)
            .unwrap();
        assert_eq!(backup.protected_area(), area);
        bg.clear();
        backup.append_background(&mut bg, 0, 0).unwrap();
        backup.append_background(&mut bg, 0, 1).unwrap();
        assert_eq!(bg, "\x1b[48;2;12;34;56m\x1b[48;5;17m");
    }

    #[test]
    fn tmux_header_capture_recovers_only_matching_historical_style() {
        let mut trust = OwnedTrust::new_tmux(10, 20);
        trust.enable_tmux_badge_backup();
        let mut model = TerminalObservation::new_tmux(10, 20);
        // The first glyph was written with explicitly known colors, but
        // inherited intensity and inverse. The app sets those after the mark.
        let welcome = b"\x1b[?1049h\x1b[2J\x1b[2;2H\x1b[91;40m>\x1b[39;49;22;27m\x1b[9;2H";
        trust.advance(welcome);
        model.advance_with_clock(welcome, || Duration::ZERO);
        assert!(trust.tmux_copy_pen());
        let view = model.view().unwrap();
        let area = CellRegion {
            row: 1,
            column: 1,
            width: 2,
            height: 1,
        };
        assert!(trust.tmux_backup(&view, area).is_none());
        let observed = [
            super::super::TmuxCapturedCell {
                glyph: '>',
                sgr: vec![0, 91, 40, 1],
            },
            super::super::TmuxCapturedCell {
                glyph: ' ',
                sgr: vec![0],
            },
        ];
        let mut bad = observed.clone();
        bad[0].sgr[1] = 92;
        assert!(!trust.adopt_tmux_overlay_capture(&view, area, &bad));
        assert!(trust.adopt_tmux_overlay_capture(&view, area, &observed));
        let backup = trust
            .tmux_backup(&view, area)
            .expect("captured original mark");
        assert!(backup.partial());
        assert!(backup.has_proven_backgrounds());
        let (cursor, pen) = trust.tmux_restore_cursor(&backup).unwrap();
        let restore = String::from_utf8(backup.restore(cursor, pen)).unwrap();
        assert!(!restore.contains("\x1b[0m"));
        assert!(restore.contains("\x1b[1m"));
        assert!(trust.preserves_tmux_backup(&backup, b"\x1b[41m\x1b[9;2H"));
        assert!(!trust.preserves_tmux_backup(&backup, b"\x1b[23m\x1b[9;2H"));
    }

    #[test]
    fn tmux_truncated_header_recovers_after_expanding_pane() {
        let mut trust = OwnedTrust::new_tmux(10, 20);
        let mut model = TerminalObservation::new_tmux(10, 20);
        let opening = b"\x1b[?1049h\x1b[0m\x1b[2J\x1b[9;2H";
        trust.advance(opening);
        model.advance_with_clock(opening, || Duration::ZERO);
        trust.resize_tmux(10, 10);
        model.resize(10, 10);
        let narrow = "\x1b[H\x1b[2JClaude…\x1b[9;2H".as_bytes();
        trust.advance(narrow);
        model.advance_with_clock(narrow, || Duration::ZERO);
        assert!(trust.tmux_cursor().is_some());
        assert_eq!(model.view().unwrap().cell(0, 6).unwrap().width, 1);
        trust.resize_tmux(10, 20);
        model.resize(10, 20);
        let expanded = b"\x1b[H\x1b[2JClaude Code\x1b[9;2H";
        trust.advance(expanded);
        model.advance_with_clock(expanded, || Duration::ZERO);
        let area = CellRegion {
            row: 3,
            column: 2,
            width: 8,
            height: 3,
        };
        assert!(trust.authorize(&model.view().unwrap(), area).is_some());
    }

    #[test]
    fn tmux_welcome_requires_rendition_and_absolute_position_after_resize() {
        let mut trust = OwnedTrust::new_tmux(10, 20);
        let mut model = TerminalObservation::new(10, 20);
        let area = CellRegion {
            row: 2,
            column: 2,
            width: 3,
            height: 3,
        };
        let unknown = b"\x1b[?1049h\x1b[2J\x1b[9;2H\x1b[?2026l";
        trust.advance(unknown);
        model.advance_with_clock(unknown, || Duration::ZERO);
        assert!(trust.tmux_cursor().is_none());
        let clear = b"\x1b[0m\x1b[2J\x1b[9;2H";
        trust.advance(clear);
        model.advance_with_clock(clear, || Duration::ZERO);
        assert!(trust.authorize(&model.view().unwrap(), area).is_some());
        assert!(trust.tmux_cursor().is_some());
        assert!(trust.preserves_tmux(area, b"\x1b[9;2HX\x1b[9;2H"));
        assert!(!trust.preserves_tmux(area, b"\x1b[9;2HX"));
        trust.resize_tmux(11, 21);
        model.resize(11, 21);
        assert!(trust.tmux_cursor().is_none());
        let unknown_home = b"\x1b[J\x1b[9;2H";
        trust.advance(unknown_home);
        model.advance_with_clock(unknown_home, || Duration::ZERO);
        assert!(trust.authorize(&model.view().unwrap(), area).is_none());
        trust.advance(clear);
        model.advance_with_clock(clear, || Duration::ZERO);
        assert!(trust.authorize(&model.view().unwrap(), area).is_some());
    }

    #[test]
    fn recorded_welcome_has_local_provenance_at_owned_geometry() {
        for (fixture, events, rows, columns, region, anchor) in [
            (
                CLAUDE,
                34,
                28,
                118,
                CellRegion {
                    column: 1,
                    row: 8,
                    width: 116,
                    height: 15,
                },
                Anchor { row: 25, column: 2 },
            ),
            (
                CLAUDE,
                41,
                58,
                238,
                CellRegion {
                    column: 1,
                    row: 8,
                    width: 236,
                    height: 45,
                },
                Anchor { row: 55, column: 2 },
            ),
            (
                CODEX,
                34,
                58,
                238,
                CellRegion {
                    column: 1,
                    row: 4,
                    width: 236,
                    height: 48,
                },
                Anchor { row: 54, column: 2 },
            ),
            (
                CURRENT_CLAUDE,
                29,
                58,
                160,
                CellRegion {
                    column: 1,
                    row: 13,
                    width: 158,
                    height: 39,
                },
                Anchor { row: 55, column: 2 },
            ),
            (
                CURRENT_CODEX,
                13,
                58,
                160,
                CellRegion {
                    column: 1,
                    row: 4,
                    width: 158,
                    height: 49,
                },
                Anchor { row: 55, column: 2 },
            ),
        ] {
            let mut trust = OwnedTrust::new(rows, columns);
            let mut model = TerminalObservation::new(rows, columns);
            let recording: Vec<Value> = serde_json::from_str(fixture).unwrap();
            // The direct window has one fixed geometry. A live resize
            // invalidates trust instead of inheriting the recording's sizes.
            for (index, event) in recording.iter().take(events).enumerate() {
                if event["kind"] != "output" {
                    continue;
                }
                let bytes = STANDARD.decode(event["base64"].as_str().unwrap()).unwrap();
                for (offset, chunk) in bytes.chunks(16).enumerate() {
                    trust.advance(chunk);
                    model.advance_with_clock(chunk, || Duration::ZERO);
                    assert!(
                        trust.state.valid,
                        "cut {events}, event {index}, chunk {offset}: {:?}",
                        String::from_utf8_lossy(chunk)
                    );
                }
            }
            let view = model.view().unwrap();
            assert_eq!(
                trust.authorize(&view, region),
                Some(anchor),
                "cut {events} monitor {:?} model {:?} dirty {:?}",
                trust.state.anchor,
                view.cursor(),
                &trust.state.dirty_end
                    [usize::from(region.row)..usize::from(region.row + region.height)]
            );
            trust.invalidate();
            assert_eq!(trust.authorize(&view, region), None);
        }
    }
    #[test]
    fn nested_tmux_screen_needs_a_fresh_grid_and_cursor() {
        let mut trust = OwnedTrust::new_tmux(12, 40);
        let mut model = TerminalObservation::new(12, 40);
        let feed = |trust: &mut OwnedTrust, model: &mut TerminalObservation, bytes: &[u8]| {
            for byte in bytes.chunks(1) {
                trust.advance(byte);
                model.advance_with_clock(byte, || Duration::ZERO);
            }
        };
        let area = CellRegion {
            column: 2,
            row: 2,
            width: 5,
            height: 2,
        };
        let welcome = b"\x1b[?1049h\x1b[0m\x1b[2J\x1b[9;3H\x1b[?2026l";
        feed(&mut trust, &mut model, welcome);
        assert!(trust.authorize(&model.view().unwrap(), area).is_some());
        for _ in 0..2 {
            let editor = b"\x1b[?1049h\x1b[?1h\x1b=\x1bP+q4D73\x1b\\\x1b[9;3H\x08\t\r\n\x1b[J\x1b[3;12r\x1b[M\x1b[1;12r";
            assert!(!trust.preserves_tmux(area, editor));
            feed(&mut trust, &mut model, editor);
            assert!(trust.is_valid());
            assert!(trust.tmux_cursor().is_none());
            assert!(trust.authorize(&model.view().unwrap(), area).is_none());
            feed(&mut trust, &mut model, b"\x1b[?1049l\x1b[?1049l");
            assert!(trust.tmux_cursor().is_none());
            feed(&mut trust, &mut model, welcome);
            assert!(trust.authorize(&model.view().unwrap(), area).is_some());
        }
        // Unsupported persistent modes, unrestored margins, and opaque DCS
        // cannot grant fresh authority merely by switching screens.
        for forbidden in [
            b"\x1b[?6h".as_slice(),
            b"\x1b[2;8r",
            b"\x1bPtmux;payload\x1b\\",
        ] {
            let mut trust = OwnedTrust::new_tmux(12, 40);
            trust.advance(welcome);
            trust.advance(b"\x1b[?1049h");
            trust.advance(forbidden);
            trust.advance(b"\x1b[?1049l");
            trust.advance(welcome);
            assert!(!trust.is_valid());
        }
    }
    #[test]
    fn local_provenance_revokes_on_unsafe_or_incomplete_output() {
        const WELCOME: &[u8] = b"\x1b[?1049h\x1b[2J\x1b[6;3H\x1b[?2026l";
        let region = CellRegion {
            column: 1,
            row: 1,
            width: 8,
            height: 3,
        };
        for suffix in [
            b"\x1b[?".as_slice(),                             // unfinished CSI
            b"\x1b[?6h\x1b[6;3H",                             // origin mode
            b"\x1b[?69h\x1b[6;3H",                            // horizontal margins
            b"\x1b[11111111;3H\x1b[6;3H",                     // parser-specific integer overflow
            b"\x1b[8;?6h\x1b[6;3H",                           // ignored CSI recovery
            b"\x1b_Ga=T;AAAA\x1b\\",                          // graphics display
            b"\x1bPstuff\x1b\\",                              // opaque DCS
            b"\x1b[3;4HX\x1b[6;3H",                           // cell inside region
            b"\x1b[3;4H\x1b[41m\x1b[K\x1b[0m\x1b[6;3H",       // styled erase
            b"\x1b[6;2H\x1b[C",                               // same cursor with no exact anchor
            b"\x1b7\x1b[6;3H",                                // alternate saved-state mutation
            b"\x1b8\x1b[6;3H",                                // alternate saved-state restore
            b"\x1b[6;12HXX\x1b[6;3H",                         // print into a pending wrap
            b"\x1b[?2026h",                                   // app transaction remains open
            b"\x1b[6;3H\xe2",                                 // partial UTF-8
            b"\x1b[6;3H\xc2\x9b",                             // UTF-8 C1
            b"\x1b]7501;state=idle:app=\x07",                 // missing app identifier
            b"\x1b]7501;state=idle:app=codex;extra\x07",      // extra OSC field
            b"\x1b]7501;state=idle:app=codex:progress=5\x07", // extra status field
            b"\x1b]7501;state=working:app=other.app\x07",     // unsupported punctuation
            b"\x1b[6;3H\x1b]0;title\x1b",                     // partial OSC terminator
        ] {
            let mut trust = OwnedTrust::new(8, 12);
            let mut model = TerminalObservation::new(8, 12);
            for byte in WELCOME {
                trust.advance(std::slice::from_ref(byte));
                model.advance_with_clock(std::slice::from_ref(byte), || Duration::ZERO);
            }
            let before = model.view().unwrap();
            assert_eq!(
                trust.authorize(&before, region),
                Some(Anchor { row: 5, column: 2 })
            );
            // Advancing only the trust monitor invalidates the previous view.
            trust.advance(suffix);
            assert_eq!(trust.authorize(&before, region), None);
            model.advance_with_clock(suffix, || Duration::ZERO);
            assert!(
                model
                    .view()
                    .and_then(|view| trust.authorize(&view, region))
                    .is_none(),
                "{suffix:?}"
            );
        }
    }
    #[test]
    fn uncertain_print_width_is_confined_to_a_row_until_column_is_known() {
        let mut trust = OwnedTrust::new_tmux(12, 24);
        let opening = b"\x1b[0m\x1b[?1049h\x1b[2J\x1b[10;3H";
        trust.advance(opening);
        let top = CellRegion {
            row: 1,
            column: 2,
            width: 8,
            height: 1,
        };
        let body = CellRegion { row: 6, ..top };
        let update = "\x1b[7;1H• reply └──\x1b[K\x1b[10;3H".as_bytes();
        assert!(trust.preserves_tmux(top, update));
        assert!(!trust.preserves_tmux(body, update));
        assert!(!trust.preserves_tmux(top, "\x1b[12;24H•\x1b[10;3H".as_bytes()));
        trust.advance("\x1b[7;1H•".as_bytes());
        assert!(trust.tmux_cursor().is_none());
        trust.advance(b"\x1b[10;3H");
        assert!(trust.tmux_cursor().is_some());
    }

    #[test]
    fn claude_status_arrows_outside_art_preserve_tmux_provenance() {
        let opening = b"\x1b[0m\x1b[?1049h\x1b[2J\x1b[6;3H";
        let update = "\x1b[?2026h\x1b[7;1H←↑→↓\x1b[6;3H\x1b[?2026l".as_bytes();
        let area = CellRegion {
            row: 1,
            column: 1,
            width: 8,
            height: 3,
        };
        let anchor = Anchor { row: 5, column: 2 };
        for split in 0..=update.len() {
            let mut trust = OwnedTrust::new_tmux(8, 12);
            let mut model = TerminalObservation::new_tmux(8, 12);
            trust.advance(opening);
            model.advance_with_clock(opening, || Duration::ZERO);
            assert_eq!(trust.authorize(&model.view().unwrap(), area), Some(anchor));
            assert!(trust.preserves_tmux(area, update), "byte split {split}");
            let (before, after) = update.split_at(split);
            for bytes in [before, after] {
                trust.advance(bytes);
                model.advance_with_clock(bytes, || Duration::ZERO);
            }
            let view = model.view().unwrap();
            for (column, arrow) in ["←", "↑", "→", "↓"].into_iter().enumerate() {
                let cell = view.cell(6, column as u16).unwrap();
                assert_eq!((cell.width, cell.text), (1, arrow));
            }
            assert_eq!(trust.authorize(&view, area), Some(anchor));
            assert!(!trust.preserves_tmux(area, "\x1b[2;2H↑\x1b[6;3H".as_bytes()));
            assert!(!trust.preserves_tmux(area, "\x1b[7;1H↑\u{fe0f}\x1b[6;3H".as_bytes()));
        }
    }

    #[test]
    fn query_status_and_sync_gate_are_stable_at_every_split() {
        const WELCOME: &[u8] =
            "\x1b_Gi=31,s=1,v=1,a=q,t=d,f=24;AAAA\x1b\\\x1b[?1049h\x1b[2J\x1b[?2026h\x1b[1;1H─\x1b[6;3H\x1b[?2026l\x1b]7501;state=working:app=tool-2_0\x1b\\\x1b]7501;state=idle:app=codex\x1b\\"
                .as_bytes();
        let region = CellRegion {
            column: 1,
            row: 1,
            width: 8,
            height: 3,
        };
        for split in 0..=WELCOME.len() {
            let mut trust = OwnedTrust::new(8, 12);
            let mut model = TerminalObservation::new(8, 12);
            let (first, second) = WELCOME.split_at(split);
            for chunk in [first, second] {
                trust.advance(chunk);
                model.advance_with_clock(chunk, || Duration::ZERO);
            }
            assert_eq!(
                model.view().and_then(|view| trust.authorize(&view, region)),
                Some(Anchor { row: 5, column: 2 }),
                "byte split {split}",
            );
        }
    }

    #[test]
    fn ideograph_rows_require_full_default_erase_before_authorization() {
        let mut trust = OwnedTrust::new(8, 12);
        let mut model = TerminalObservation::new(8, 12);
        let region = CellRegion {
            column: 5,
            row: 2,
            width: 4,
            height: 1,
        };
        let welcome = b"\x1b[?1049h\x1b[2J\x1b[6;3H\x1b[?2026l";
        let write_outside = "\x1b[6;3H你好\x1b[6;7H";
        let write_inside_row = "\x1b[3;1H中\x1b[6;7H";
        trust.advance(welcome);
        assert!(trust.preserves(region, write_outside.as_bytes()));
        assert!(!trust.preserves(region, write_inside_row.as_bytes()));
        assert!(!trust.preserves(region, "\x1b[8;11H中\x1b[6;7H".as_bytes()));
        assert!(!trust.preserves(region, "\x1b[6;3H中\u{fe0f}\x1b[6;7H".as_bytes()));
        model.advance_with_clock(welcome, || Duration::ZERO);
        for (bytes, authorized) in [
            (write_outside.as_bytes(), true),
            (write_inside_row.as_bytes(), false),
            (b"\x1b[3;2H\x1b[K\x1b[6;7H", false),
            (b"\x1b[3;1H\x1b[41m\x1b[2K\x1b[0m\x1b[6;7H", false),
            (b"\x1b[3;1H\x1b[2K\x1b[6;7H", true),
        ] {
            for byte in bytes {
                trust.advance(std::slice::from_ref(byte));
                model.advance_with_clock(std::slice::from_ref(byte), || Duration::ZERO);
            }
            assert!(trust.is_valid());
            assert_eq!(
                trust.authorize(&model.view().unwrap(), region).is_some(),
                authorized
            );
        }
    }

    #[test]
    fn preflight_admits_only_complete_batches_that_keep_placement_clear() {
        const WELCOME: &[u8] = b"\x1b[?1049h\x1b[2J\x1b[6;3H\x1b[?2026l";
        let region = CellRegion {
            column: 2,
            row: 1,
            width: 6,
            height: 3,
        };
        let mut trust = OwnedTrust::new(8, 12);
        trust.advance(WELCOME);
        for bytes in [
            b"\x1b[1;1Htop\x1b[K\x1b[6;3H".as_slice(),
            b"\x1b[3;9Hside\x1b[6;3H",
            "\x1b[?2026h\x1b[6;3H─\x1b[6;3H\x1b[?2026l".as_bytes(),
        ] {
            assert!(trust.preserves(region, bytes), "{bytes:?}");
        }
        for bytes in [
            b"\x1b[3;3HX\x1b[3;3H\x1b[K\x1b[6;3H".as_slice(), // write then erase
            b"\x1b[3;1H\x1b[K\x1b[6;3H", // cursor stays outside, erase overlaps
            b"\x1b[2J\x1b[6;3H",         // Ghostty ED2 removes visible images
            b"\x1b[H\x1b[J\x1b[6;3H",    // home + ED0
            b"\x1b[3;3H\x1b[6;3H",       // cursor crosses the placement
            b"\x1b[3;2HX\x1b[6;3H",      // printing advances the cursor into it
            b"\x1b[8;12HXX\x1b[6;3H",    // pending wrap may scroll
            b"\x1b[1S\x1b[6;3H",         // scroll
            b"\x1b[?1049l",              // alternate screen switch
            b"\x1b_Ga=d,d=A\x1b\\",      // graphics mutation
            b"\x1b[1;",                  // unfinished CSI
            b"\x1b[?2026h\x1b[6;3H",     // open synchronized update
            b"\x1b]0;title\x1b",         // unfinished OSC
            b"\xe2\x94",                 // unfinished UTF-8
        ] {
            assert!(!trust.preserves(region, bytes), "{bytes:?}");
        }
        assert_eq!(trust.state.cursor, Anchor { row: 5, column: 2 });
        assert_eq!(trust.observed_bytes, WELCOME.len() as u64);
        assert!(trust.preserves(region, b"\x1b[1;1Htop\x1b[6;3H"));
        trust.advance(b"\x1b[1;");
        assert!(!trust.preserves(region, b"1Htop\x1b[6;3H"));
    }
}
