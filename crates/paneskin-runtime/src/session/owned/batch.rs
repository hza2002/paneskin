//! Application output admitted across a live placement. Once a prefix is on
//! the terminal, no graphics can interrupt the suffix, even after revocation.

#[derive(Default)]
pub(super) struct AdmittedBatch {
    remaining: usize,
    started: bool,
}

impl AdmittedBatch {
    pub(super) fn admit(&mut self, bytes: usize) {
        self.remaining = bytes;
        self.started = false;
    }

    pub(super) fn active(&self) -> bool {
        self.remaining != 0
    }

    pub(super) fn awaiting_first_write(&self) -> bool {
        self.active() && !self.started
    }

    pub(super) fn committed(&mut self, bytes: usize) {
        if bytes != 0 {
            self.remaining = self.remaining.saturating_sub(bytes);
            self.started = self.active();
        }
    }

    pub(super) fn cancel_if_unsent(&mut self) {
        if !self.started {
            self.remaining = 0;
        }
    }

    #[cfg(test)]
    pub(super) fn remaining(&self) -> usize {
        self.remaining
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_successful_prefix_prevents_cancellation() {
        let mut batch = AdmittedBatch::default();
        for size in [1, 17, crate::session::CHUNK] {
            for prefix in 0..=size {
                batch.admit(size);
                assert!(batch.awaiting_first_write());
                batch.committed(prefix);
                batch.committed(0);
                batch.cancel_if_unsent();
                assert!(!batch.awaiting_first_write());
                assert_eq!(batch.active(), prefix != 0 && prefix < size);
                assert_eq!(
                    batch.remaining(),
                    if prefix == 0 { 0 } else { size - prefix }
                );
                batch.committed(size - prefix);
                assert!(!batch.active());
            }
        }
    }
}
