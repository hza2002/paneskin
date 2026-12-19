//! Wait for CLI descriptors without extending an absolute deadline on signals.

use rustix::event::{PollFd, Timespec, poll};
use std::io;
use std::time::Instant;

/// An expired deadline still permits an immediate readiness check.
pub(crate) fn poll_until(events: &mut [PollFd<'_>], deadline: Instant) -> io::Result<bool> {
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        let timeout = Timespec::try_from(remaining).map_err(io::Error::other)?;
        match poll(events, Some(&timeout)) {
            Ok(ready) => return Ok(ready != 0),
            Err(rustix::io::Errno::INTR) if !remaining.is_zero() => continue,
            Err(error) => return Err(error.into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustix::event::PollFlags;
    use std::os::unix::net::UnixDatagram;

    #[test]
    fn expired_deadline_checks_only_current_readiness() {
        let (writer, reader) = UnixDatagram::pair().unwrap();
        let mut events = [PollFd::new(&reader, PollFlags::IN)];
        let expired = Instant::now();
        assert!(!poll_until(&mut events, expired).unwrap());
        writer.send(b"ready").unwrap();
        assert!(poll_until(&mut events, expired).unwrap());
        assert!(events[0].revents().contains(PollFlags::IN));
    }
}
