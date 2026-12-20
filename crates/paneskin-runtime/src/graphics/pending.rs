//! One outstanding graphics operation and its tagged query barrier.
//!
//! Callers establish exclusive use of the expected identifiers, serialize
//! writes, and enforce display authority independently. A matched result is
//! protocol evidence only. The ledger never writes or consumes terminal bytes.
//! A fresh nonce identifies the barrier, but cannot distinguish an earlier
//! delayed action reply that carries the same identifiers. After cancellation
//! or timeout, callers must avoid reopening that match shape until they can
//! exclude late replies.
//! Keep all query nonces disjoint from action image IDs for the transport's
//! lifetime: an old query reply must never become a new image-action reply.

use std::time::Duration;

use super::{
    ImageId,
    reply::{Expected, Reply},
};

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct RequestToken {
    pub generation: u64,
    pub sequence: u64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Request {
    pub token: RequestToken,
    pub action: Option<Expected>,
    pub requires_positive_ack: bool,
    pub nonce: ImageId,
    pub deadline: Duration,
}

static_error! {
    BeginError {
        Busy => "a graphics request is already pending",
        InvalidAction => "invalid graphics action expectation",
        NonceConflict => "query nonce equals the action image ID",
        NonceNotIncreasing => "query nonce must increase",
        NonceExhausted => "query nonce space is exhausted",
        StaleToken => "graphics request token must increase",
        Expired => "graphics request deadline has passed",
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Outcome {
    QueryOnly,
    PositiveAction,
    BarrierOnly,
    MissingAck,
    Rejected,
    DuplicateAction,
    UnexpectedReply,
    TimedOut,
    Cancelled,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Completion {
    pub token: RequestToken,
    pub outcome: Outcome,
    /// Reported by a positive allocation reply, even if the barrier failed.
    /// Callers must check collisions before registering or deleting this ID.
    pub assigned: Option<ImageId>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Observation {
    Forward,
    Consumed {
        /// An early allocation report independent of barrier completion.
        assigned: Option<ImageId>,
        completion: Option<Completion>,
    },
}

struct Pending {
    request: Request,
    action_ok: Option<bool>,
    duplicate: bool,
    uncertain: bool,
    assigned: Option<ImageId>,
}

impl Pending {
    fn complete(self, outcome: Outcome) -> Completion {
        Completion {
            token: self.request.token,
            outcome,
            assigned: self.assigned,
        }
    }
}

#[derive(Default)]
pub struct Ledger {
    last_nonce: Option<ImageId>,
    last_token: Option<RequestToken>,
    pending: Option<Pending>,
}

impl Ledger {
    /// Record a request before its serialized write. Successful admission
    /// spends the nonce and token, even if the request is subsequently cancelled.
    pub fn begin(&mut self, request: Request, now: Duration) -> Result<(), BeginError> {
        if self.pending.is_some() {
            return Err(BeginError::Busy);
        }
        if now >= request.deadline {
            return Err(BeginError::Expired);
        }
        match request.action {
            Some(Expected::Query(_)) => return Err(BeginError::InvalidAction),
            None if request.requires_positive_ack => return Err(BeginError::InvalidAction),
            Some(Expected::Image { image, .. }) if image == request.nonce => {
                return Err(BeginError::NonceConflict);
            }
            _ => {}
        }
        if let Some(previous) = self.last_nonce {
            if previous.get() == u32::MAX {
                return Err(BeginError::NonceExhausted);
            }
            if request.nonce.get() <= previous.get() {
                return Err(BeginError::NonceNotIncreasing);
            }
        }
        if self
            .last_token
            .is_some_and(|previous| request.token <= previous)
        {
            return Err(BeginError::StaleToken);
        }
        self.last_nonce = Some(request.nonce);
        self.last_token = Some(request.token);
        self.pending = Some(Pending {
            request,
            action_ok: None,
            duplicate: false,
            uncertain: false,
            assigned: None,
        });
        Ok(())
    }

    /// Inspect one complete parsed reply. An expired request cannot consume
    /// it. Call `expire` to retire that request and collect its timeout.
    pub fn observe(&mut self, reply: Reply<'_>, now: Duration) -> Observation {
        self.observe_scoped(reply, now, |_| false)
    }

    pub(crate) fn observe_scoped(
        &mut self,
        reply: Reply<'_>,
        now: Duration,
        application_query: impl FnOnce(u32) -> bool,
    ) -> Observation {
        let Some(pending) = self.pending.as_mut() else {
            return Observation::Forward;
        };
        if now >= pending.request.deadline {
            return Observation::Forward;
        }
        // A bare image ID may also answer a child probe. An ambiguous
        // error cannot be ignored as evidence of a silent action's success.
        if let Some(id) = reply.image
            && reply.matches(Expected::Query(ImageId(id)))
            && application_query(id.get())
        {
            pending.uncertain |= !reply.is_ok()
                && pending
                    .request
                    .action
                    .is_some_and(|action| reply.matches(action));
            return Observation::Forward;
        }
        if reply.matches(Expected::Query(pending.request.nonce)) {
            // Only an unambiguous negative allocation reply permits a retry.
            // Rejection of the query alone says nothing about the upload.
            let outcome = if pending.duplicate {
                Outcome::DuplicateAction
            } else if pending.uncertain {
                Outcome::UnexpectedReply
            } else if pending.request.requires_positive_ack && pending.action_ok.is_none() {
                Outcome::MissingAck
            } else if !reply.is_ok() || pending.action_ok == Some(false) {
                Outcome::Rejected
            } else if pending.request.action.is_none() {
                Outcome::QueryOnly
            } else if pending.action_ok == Some(true) {
                Outcome::PositiveAction
            } else {
                Outcome::BarrierOnly
            };
            return Observation::Consumed {
                assigned: None,
                completion: self.finish(outcome),
            };
        }
        let expected = pending.request.action;
        if !expected.is_some_and(|action| reply.matches(action)) {
            let associated = reply.image == Some(pending.request.nonce.0)
                || match expected {
                    Some(Expected::Image { image, .. }) => reply.image == Some(image.0),
                    Some(Expected::Allocation(number)) => reply.number == Some(number),
                    _ => false,
                };
            pending.uncertain |= associated;
            return Observation::Forward;
        }
        if pending.action_ok.is_some() {
            pending.duplicate = true;
            return Observation::Forward;
        }
        pending.action_ok = Some(reply.is_ok());
        if reply.is_ok() && matches!(expected, Some(Expected::Allocation(_))) {
            pending.assigned = reply.image.map(ImageId);
        }
        Observation::Consumed {
            assigned: pending.assigned,
            completion: None,
        }
    }

    /// Record an unparseable graphics envelope seen while inspecting replies.
    /// Retain the current request and any reported allocation for cleanup.
    pub fn invalidate_evidence(&mut self) {
        if let Some(pending) = self.pending.as_mut() {
            pending.uncertain = true;
        }
    }

    /// Return the identity of a wholly unanswered, untainted action.
    /// This grants no further time to complete the operation.
    pub(crate) fn unanswered_at_timeout(&self, now: Duration) -> Option<(Expected, ImageId)> {
        let pending = self.pending.as_ref()?;
        let request = pending.request;
        let action = request.action?;
        (now >= request.deadline && !pending.uncertain && pending.action_ok.is_none())
            .then_some((action, request.nonce))
    }

    pub(crate) fn live_nonce(&self, now: Duration) -> Option<ImageId> {
        let request = &self.pending.as_ref()?.request;
        (now < request.deadline).then_some(request.nonce)
    }

    pub fn deadline(&self) -> Option<Duration> {
        self.pending
            .as_ref()
            .map(|pending| pending.request.deadline)
    }

    pub fn is_pending(&self) -> bool {
        self.pending.is_some()
    }

    pub fn expire(&mut self, now: Duration) -> Option<Completion> {
        if now >= self.pending.as_ref()?.request.deadline {
            self.finish(Outcome::TimedOut)
        } else {
            None
        }
    }

    pub fn cancel(&mut self, token: RequestToken) -> Option<Completion> {
        if token == self.pending.as_ref()?.request.token {
            self.finish(Outcome::Cancelled)
        } else {
            None
        }
    }

    fn finish(&mut self, outcome: Outcome) -> Option<Completion> {
        self.pending.take().map(|pending| pending.complete(outcome))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::num::NonZeroU32;

    const START: Duration = Duration::ZERO;
    const END: Duration = Duration::from_secs(1);
    const TOKEN: RequestToken = RequestToken {
        generation: 4,
        sequence: 3,
    };

    const NEXT: RequestToken = RequestToken {
        sequence: 4,
        ..TOKEN
    };

    fn id(value: u32) -> ImageId {
        ImageId::new(value).unwrap()
    }

    fn request(action: Option<Expected>, requires_positive_ack: bool) -> Request {
        Request {
            token: TOKEN,
            action,
            requires_positive_ack,
            nonce: id(20),
            deadline: END,
        }
    }

    fn image_action() -> Expected {
        Expected::Image {
            image: id(5),
            placement: None,
            frame: NonZeroU32::new(2),
        }
    }

    fn observe(ledger: &mut Ledger, bytes: &[u8]) -> Observation {
        ledger.observe(Reply::parse(bytes).unwrap(), START)
    }

    fn complete(outcome: Outcome) -> Observation {
        complete_token(TOKEN, outcome)
    }

    fn complete_token(token: RequestToken, outcome: Outcome) -> Observation {
        Observation::Consumed {
            assigned: None,
            completion: Some(Completion {
                token,
                outcome,
                assigned: None,
            }),
        }
    }

    const QUERY_OK: &[u8] = b"\x1b_Gi=20;OK\x1b\\";
    const ACTION_OK: &[u8] = b"\x1b_Gi=5,r=2;OK\x1b\\";
    const WAITING: Observation = Observation::Consumed {
        assigned: None,
        completion: None,
    };

    #[test]
    fn distinguishes_query_only_required_missing_and_optional_barrier() {
        for (request, outcome) in [
            (request(None, false), Outcome::QueryOnly),
            (request(Some(image_action()), true), Outcome::MissingAck),
            (request(Some(image_action()), false), Outcome::BarrierOnly),
        ] {
            let mut ledger = Ledger::default();
            ledger.begin(request, START).unwrap();
            assert_eq!(observe(&mut ledger, QUERY_OK), complete(outcome));
            assert_eq!(observe(&mut ledger, QUERY_OK), Observation::Forward);
            assert_eq!(observe(&mut ledger, ACTION_OK), Observation::Forward);
        }
    }

    #[test]
    fn exact_action_must_precede_query_and_duplicates_cannot_succeed() {
        for duplicate in [false, true] {
            let mut ledger = Ledger::default();
            ledger
                .begin(request(Some(image_action()), true), START)
                .unwrap();
            assert_eq!(
                observe(&mut ledger, b"\x1b_Gi=19;OK\x1b\\"),
                Observation::Forward
            );
            assert_eq!(observe(&mut ledger, ACTION_OK), WAITING);
            if duplicate {
                assert_eq!(observe(&mut ledger, ACTION_OK), Observation::Forward);
            }
            let outcome = if duplicate {
                Outcome::DuplicateAction
            } else {
                Outcome::PositiveAction
            };
            assert_eq!(observe(&mut ledger, QUERY_OK), complete(outcome));
        }
    }

    #[test]
    fn forwards_relevant_wrong_shapes_without_allowing_success() {
        for required in [false, true] {
            for wrong in [
                &b"\x1b_Gi=5;EINVAL\x1b\\"[..],
                b"\x1b_Gi=5,r=3;OK\x1b\\",
                b"\x1b_Gi=20,p=3;OK\x1b\\",
            ] {
                let mut ledger = Ledger::default();
                ledger
                    .begin(request(Some(image_action()), required), START)
                    .unwrap();
                assert_eq!(observe(&mut ledger, wrong), Observation::Forward);
                if required {
                    assert_eq!(observe(&mut ledger, ACTION_OK), WAITING);
                }
                assert_eq!(
                    observe(&mut ledger, QUERY_OK),
                    complete(Outcome::UnexpectedReply)
                );
            }
        }
    }

    #[test]
    fn malformed_evidence_marks_only_current_request_uncertain() {
        let mut ledger = Ledger::default();
        assert!(!ledger.is_pending());
        ledger.invalidate_evidence();
        ledger.begin(request(None, false), START).unwrap();
        assert_eq!(ledger.deadline(), Some(END));
        ledger.invalidate_evidence();
        assert!(ledger.is_pending());
        assert_eq!(
            observe(&mut ledger, QUERY_OK),
            complete(Outcome::UnexpectedReply)
        );
        assert_eq!(ledger.deadline(), None);

        ledger
            .begin(
                Request {
                    nonce: id(21),
                    token: NEXT,
                    ..request(None, false)
                },
                START,
            )
            .unwrap();
        assert_eq!(
            observe(&mut ledger, b"\x1b_Gi=19,p=3;OK\x1b\\"),
            Observation::Forward
        );
        assert_eq!(
            observe(&mut ledger, b"\x1b_Gi=21;OK\x1b\\"),
            complete_token(NEXT, Outcome::QueryOnly)
        );
    }

    #[test]
    fn action_or_barrier_rejection_cannot_succeed() {
        let mut ledger = Ledger::default();
        ledger
            .begin(request(Some(image_action()), false), START)
            .unwrap();
        assert_eq!(observe(&mut ledger, b"\x1b_Gi=5,r=2;EINVAL\x1b\\"), WAITING);
        assert_eq!(observe(&mut ledger, QUERY_OK), complete(Outcome::Rejected));

        ledger
            .begin(
                Request {
                    nonce: id(21),
                    token: NEXT,
                    ..request(Some(image_action()), true)
                },
                START,
            )
            .unwrap();
        assert_eq!(observe(&mut ledger, ACTION_OK), WAITING);
        assert_eq!(
            observe(&mut ledger, b"\x1b_Gi=21;EINVAL\x1b\\"),
            complete_token(NEXT, Outcome::Rejected)
        );
    }

    #[test]
    fn only_an_unambiguous_allocation_refusal_permits_a_retry() {
        let refused = b"\x1b_GI=42;EINVAL\x1b\\";
        let assigned = b"\x1b_Gi=13,I=42;OK\x1b\\";
        for barrier in [QUERY_OK, b"\x1b_Gi=20;EINVAL\x1b\\"] {
            for (answers, expected) in [
                (&[][..], Outcome::MissingAck),
                (&[refused.as_slice()], Outcome::Rejected),
                (
                    &[refused.as_slice(), assigned.as_slice()],
                    Outcome::DuplicateAction,
                ),
            ] {
                let mut ledger = Ledger::default();
                let allocation = Expected::Allocation(NonZeroU32::new(42).unwrap());
                ledger
                    .begin(request(Some(allocation), true), START)
                    .unwrap();
                for answer in answers {
                    observe(&mut ledger, answer);
                }
                assert_eq!(observe(&mut ledger, barrier), complete(expected));
            }
        }
    }

    #[test]
    fn allocation_id_survives_timeout_and_token_guarded_cancellation() {
        for timeout in [false, true] {
            let mut ledger = Ledger::default();
            ledger
                .begin(
                    request(
                        Some(Expected::Allocation(NonZeroU32::new(42).unwrap())),
                        true,
                    ),
                    START,
                )
                .unwrap();
            assert_eq!(
                observe(&mut ledger, b"\x1b_Gi=13,I=42;OK\x1b\\"),
                Observation::Consumed {
                    assigned: Some(id(13)),
                    completion: None
                }
            );
            assert!(
                ledger
                    .cancel(RequestToken {
                        sequence: 9,
                        ..TOKEN
                    })
                    .is_none()
            );
            assert!(ledger.expire(END - Duration::from_nanos(1)).is_none());
            let completion = if timeout {
                assert_eq!(
                    ledger.observe(Reply::parse(QUERY_OK).unwrap(), END),
                    Observation::Forward
                );
                ledger.expire(END)
            } else {
                ledger.cancel(TOKEN)
            };
            assert_eq!(
                completion,
                Some(Completion {
                    token: TOKEN,
                    outcome: if timeout {
                        Outcome::TimedOut
                    } else {
                        Outcome::Cancelled
                    },
                    assigned: Some(id(13))
                })
            );
            assert_eq!(observe(&mut ledger, QUERY_OK), Observation::Forward);
            assert!(ledger.expire(END).is_none());
        }
    }

    #[test]
    fn nonce_is_spent_on_admission_and_cannot_wrap_or_collide() {
        let mut ledger = Ledger::default();
        let query = request(None, false);
        assert_eq!(ledger.begin(query, END), Err(BeginError::Expired));
        assert_eq!(
            ledger.begin(request(None, true), START),
            Err(BeginError::InvalidAction)
        );
        assert_eq!(
            ledger.begin(
                Request {
                    nonce: id(5),
                    ..request(Some(image_action()), true)
                },
                START
            ),
            Err(BeginError::NonceConflict)
        );
        ledger.begin(query, START).unwrap();
        assert_eq!(ledger.begin(query, START), Err(BeginError::Busy));
        ledger.cancel(TOKEN).unwrap();
        for nonce in [id(19), id(20)] {
            assert_eq!(
                ledger.begin(Request { nonce, ..query }, START),
                Err(BeginError::NonceNotIncreasing)
            );
        }
        ledger
            .begin(
                Request {
                    nonce: id(u32::MAX),
                    token: NEXT,
                    ..query
                },
                START,
            )
            .unwrap();
        ledger.cancel(NEXT).unwrap();
        assert_eq!(ledger.begin(query, START), Err(BeginError::NonceExhausted));
    }
    #[test]
    fn stale_token_does_not_spend_nonce_or_cancel_new_request() {
        let mut ledger = Ledger::default();
        let query = request(None, false);
        ledger.begin(query, START).unwrap();
        ledger.cancel(TOKEN).unwrap();
        let next = Request {
            nonce: id(21),
            ..query
        };
        for stale in [
            TOKEN,
            RequestToken {
                generation: TOKEN.generation - 1,
                sequence: u64::MAX,
            },
        ] {
            assert_eq!(
                ledger.begin(
                    Request {
                        token: stale,
                        ..next
                    },
                    START
                ),
                Err(BeginError::StaleToken)
            );
        }
        let next_token = RequestToken {
            generation: TOKEN.generation + 1,
            sequence: 0,
        };
        ledger
            .begin(
                Request {
                    token: next_token,
                    ..next
                },
                START,
            )
            .unwrap();
        assert!(ledger.cancel(TOKEN).is_none());
        assert_eq!(
            observe(&mut ledger, b"\x1b_Gi=21;OK\x1b\\"),
            complete_token(next_token, Outcome::QueryOnly)
        );
    }
}
