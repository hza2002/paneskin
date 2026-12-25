//! Speculative replay for one complete application batch. The caller owns
//! target identity and containment. Only committed bytes update live trust.

use super::{Backup, CellRegion, OwnedTrust};

/// Occupied or in-flight cells in one artwork decision. Gaps between
/// rectangles remain available to the application.
#[derive(Clone, Copy)]
pub(in crate::session) struct ArtworkRegions {
    pub hero: CellRegion,
    pub staged_hero: Option<CellRegion>,
    pub copy: [Option<CellRegion>; 2],
}

impl ArtworkRegions {
    pub(in crate::session) fn regions(self) -> impl Iterator<Item = CellRegion> {
        std::iter::once(self.hero)
            .chain(self.staged_hero)
            .chain(self.copy.into_iter().flatten())
    }
}

#[derive(Clone)]
pub(super) enum Protected {
    None,
    Region(CellRegion),
    #[cfg(feature = "grouped-artwork-preflight")]
    Artwork(ArtworkRegions),
}

impl Protected {
    pub(super) fn is_none(&self) -> bool {
        matches!(self, Self::None)
    }

    pub(super) fn any(&self, overlaps: impl Fn(CellRegion) -> bool) -> bool {
        match self {
            Self::None => false,
            Self::Region(region) => overlaps(*region),
            #[cfg(feature = "grouped-artwork-preflight")]
            Self::Artwork(artwork) => artwork.regions().any(overlaps),
        }
    }
}

enum EndCursor<'a> {
    Stable,
    DirectCopy,
    Tmux(Option<&'a Backup>),
}

impl OwnedTrust {
    pub(in crate::session) fn preserves_artwork(
        &self,
        artwork: ArtworkRegions,
        bytes: &[u8],
    ) -> bool {
        if !self.state.tmux && artwork.staged_hero.is_some() {
            return false;
        }
        // All footprints withdraw together. A single hit rejects the whole
        // batch, even if later bytes would restore the final cells.
        #[cfg(feature = "grouped-artwork-preflight")]
        if artwork.staged_hero.is_some() || artwork.copy.iter().any(Option::is_some) {
            let cursor = if self.state.tmux {
                EndCursor::Tmux(None)
            } else {
                EndCursor::DirectCopy
            };
            return self.preflight(Protected::Artwork(artwork), bytes, cursor);
        }
        self.preserves_separately(artwork, bytes)
    }

    fn preserves_separately(&self, artwork: ArtworkRegions, bytes: &[u8]) -> bool {
        if self.state.tmux {
            return artwork
                .regions()
                .all(|area| self.preserves_tmux(area, bytes));
        }
        self.preserves(artwork.hero, bytes)
            && artwork
                .copy
                .into_iter()
                .flatten()
                .all(|area| self.preflight(Protected::Region(area), bytes, EndCursor::DirectCopy))
    }

    pub(in crate::session) fn preserves(&self, region: CellRegion, bytes: &[u8]) -> bool {
        self.preflight(Protected::Region(region), bytes, EndCursor::Stable)
    }

    pub(super) fn preserves_tmux(&self, region: CellRegion, bytes: &[u8]) -> bool {
        self.preflight(Protected::Region(region), bytes, EndCursor::Tmux(None))
    }

    pub(in crate::session) fn preserves_tmux_backup(&self, backup: &Backup, bytes: &[u8]) -> bool {
        self.preflight(
            Protected::Region(backup.protected_area()),
            bytes,
            EndCursor::Tmux(Some(backup)),
        )
    }

    /// An uploaded image has an ID before it occupies any cells. Only
    /// recognized, read-only graphics commands may pass during that interval.
    pub(in crate::session) fn preserves_images(&self, bytes: &[u8]) -> bool {
        self.preflight(Protected::None, bytes, EndCursor::Stable)
    }

    fn preflight(&self, protected: Protected, bytes: &[u8], cursor: EndCursor<'_>) -> bool {
        if !self.at_stable_boundary()
            || protected.any(|region| {
                region.height == 0
                    || region.width == 0
                    || region
                        .row
                        .checked_add(region.height)
                        .is_none_or(|end| end > self.state.rows)
                    || region
                        .column
                        .checked_add(region.width)
                        .is_none_or(|end| end > self.state.columns)
                    || region.contains(self.state.cursor)
            })
        {
            return false;
        }
        let candidate = self.preview_batch(protected, bytes);
        match cursor {
            EndCursor::Stable => candidate.at_stable_boundary(),
            EndCursor::DirectCopy => candidate.copy_cursor().is_some(),
            EndCursor::Tmux(backup) => {
                candidate.tmux_cursor().is_some()
                    && backup.is_none_or(|backup| backup.matches_pen(candidate.state.pen_proof))
            }
        }
    }

    fn preview_batch(&self, protected: Protected, bytes: &[u8]) -> Self {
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
}

#[cfg(all(test, feature = "grouped-artwork-preflight"))]
#[test]
fn grouped_matches_separate_replay_at_every_prefix() {
    use crate::observation::MAX_FEED;

    let rect = |row| CellRegion {
        row,
        column: 4,
        width: 3,
        height: 1,
    };
    let mut checked = 0;
    for tmux in [false, true] {
        let mut trust = if tmux {
            OwnedTrust::new_tmux(12, 24)
        } else {
            OwnedTrust::new(12, 24)
        };
        let initial = b"\x1b[?1049h\x1b[0m\x1b[2Jx\x1b[11;2H\x1b[?2026l";
        trust.advance(initial);
        for mask in 1..=if tmux { 7 } else { 3 } {
            let artwork = ArtworkRegions {
                hero: rect(1),
                staged_hero: (mask & 4 != 0).then(|| rect(3)),
                copy: [
                    (mask & 1 != 0).then(|| rect(5)),
                    (mask & 2 != 0).then(|| rect(7)),
                ],
            };
            let mut check = |bytes: &[u8]| {
                assert_eq!(
                    trust.preserves_artwork(artwork, bytes),
                    trust.preserves_separately(artwork, bytes),
                    "tmux={tmux}, mask={mask}, length={}",
                    bytes.len()
                );
                checked += 1;
            };
            for row in 1..=10 {
                for change in ["abc", "中", "\x1b[K", "\x1b[5G", "\x1b[4CX\x1b[2K"] {
                    let update = format!("\x1b[{row};1H{change}\x1b[11;2H");
                    let sync = format!("\x1b[?2026h{update}\x1b[?2026l");
                    for batch in [update, sync] {
                        for end in 0..=batch.len() {
                            check(&batch.as_bytes()[..end]);
                        }
                    }
                }
            }
            for batch in [
                b"\x1b[?1049l\x1b[?1049h\x1b[11;2H".as_slice(),
                b"\x1b_Gi=7,s=1,v=1,a=q,t=d,f=24;AAAA\x1b\\",
                b"\x1b_Ga=d,d=A\x1b\\",
                b"\x1b[2J\x1b[11;2H",
                b"\x1b]8;;link\x1b\\text\x1b[11;2H",
                b"\x1b[12;24Hxx",
            ] {
                for end in 0..=batch.len() {
                    check(&batch[..end]);
                }
            }
            for len in [MAX_FEED - 1, MAX_FEED, MAX_FEED + 1] {
                check(&vec![b'\r'; len]);
            }
        }
        assert_eq!(trust.observed_bytes, initial.len() as u64);
        assert!(trust.application_queries().unwrap().is_empty());
    }
    assert_eq!(checked, 27_710);
}
