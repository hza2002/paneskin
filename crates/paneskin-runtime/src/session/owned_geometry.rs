//! One bounded cell-size query before any application shares the owned surface.
//! Window pixel dimensions can include padding and are not cell dimensions.

use rustix::event::{PollFd, PollFlags, Timespec, poll};
use std::fs::File;
use std::io;
use std::os::fd::AsRawFd;
use std::time::{Duration, Instant};

const QUERY: &[u8] = b"\x1b[16t";
const LIMIT: usize = 4096;
const TIMEOUT: Duration = Duration::from_millis(200);

type Measurement = (Option<(u16, u16)>, Vec<u8>);

/// Requires exclusive ownership, raw mode and a completed known-state reset.
/// The child has not been started. All bytes outside one exact cell-size reply
/// are returned for forwarding to the child, including an incomplete reply on
/// timeout. No untagged query is issued once the application starts.
pub(super) fn measure(terminal: &File) -> io::Result<Measurement> {
    measure_with_timeout(terminal, TIMEOUT)
}

// Both the owned reset and geometry query recompute their remaining time
// after each wake, including an interruption. Neither can extend its deadline.
pub(super) fn wait_terminal(
    terminal: &File,
    interest: PollFlags,
    remaining: Duration,
) -> io::Result<bool> {
    let timeout = Timespec::try_from(remaining).map_err(io::Error::other)?;
    match poll(&mut [PollFd::new(terminal, interest)], Some(&timeout)) {
        Ok(ready) => Ok(ready != 0),
        Err(rustix::io::Errno::INTR) => Ok(false),
        Err(error) => Err(error.into()),
    }
}

fn measure_with_timeout(terminal: &File, timeout: Duration) -> io::Result<Measurement> {
    let deadline = Instant::now() + timeout;
    let fd = terminal.as_raw_fd();
    let mut sent = 0;
    let mut input = Vec::with_capacity(LIMIT);
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return if sent == QUERY.len() {
                Ok((None, input))
            } else {
                Err(io::ErrorKind::TimedOut.into())
            };
        }
        let interest = if sent < QUERY.len() {
            PollFlags::OUT
        } else {
            PollFlags::IN
        };
        if !wait_terminal(terminal, interest, remaining)? {
            continue;
        }
        if sent < QUERY.len() {
            match super::raw_write(fd, &QUERY[sent..]) {
                Ok(0) => return Err(io::ErrorKind::WriteZero.into()),
                Ok(count) => sent += count,
                Err(error) if retryable(&error) => {}
                Err(error) => return Err(error),
            }
            continue;
        }
        let mut bytes = [0; 512];
        let capacity = bytes.len().min(LIMIT - input.len());
        match super::raw_read(fd, &mut bytes[..capacity]) {
            Ok(0) => return Ok((None, input)),
            Ok(count) => input.extend_from_slice(&bytes[..count]),
            Err(error) if retryable(&error) => continue,
            Err(error) => return Err(error),
        }
        if let Some((span, size)) = reply(&input) {
            input.drain(span);
            return Ok((Some(size), input));
        }
        if input.len() == LIMIT {
            return Ok((None, input));
        }
    }
}

fn retryable(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::Interrupted | io::ErrorKind::WouldBlock
    )
}

fn reply(bytes: &[u8]) -> Option<(std::ops::Range<usize>, (u16, u16))> {
    // Pasted report-shaped text cannot establish geometry. Keep the whole input
    // untouched if paste delimiters are present, including a partial prior paste.
    if bytes
        .windows(6)
        .any(|part| matches!(part, b"\x1b[200~" | b"\x1b[201~"))
    {
        return None;
    }
    let mut boundary = crate::framing::StreamBoundary::new();
    let mut found = None;
    for start in 0..bytes.len() {
        let ground = boundary.is_ground();
        boundary.advance(&bytes[start..start + 1]);
        if !ground || !bytes[start..].starts_with(b"\x1b[6;") {
            continue;
        }
        let Some((height, end)) = number(bytes, start + 4, b';') else {
            continue;
        };
        let Some((width, end)) = number(bytes, end, b't') else {
            continue;
        };
        if found.is_some() {
            return None;
        }
        found = Some((start..end, (width, height)));
    }
    found
}

fn number(bytes: &[u8], start: usize, delimiter: u8) -> Option<(u16, usize)> {
    const MAX_DIGITS: usize = u16::MAX.ilog10() as usize + 1;
    let mut value = 0u16;
    for digits in 0..=MAX_DIGITS {
        let byte = *bytes.get(start + digits)?;
        if byte == delimiter && digits != 0 && value != 0 {
            return Some((value, start + digits + 1));
        }
        if !byte.is_ascii_digit() || digits == MAX_DIGITS {
            return None;
        }
        value = value.checked_mul(10)?.checked_add(u16::from(byte - b'0'))?;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::os::fd::OwnedFd;
    use std::os::unix::net::UnixStream;

    #[test]
    fn exact_report_never_treats_window_pixels_or_bad_coordinates_as_cell_size() {
        assert_eq!(reply(b"a\x1b[6;18;9tb"), Some((1..10, (9, 18))));
        assert_eq!(reply(b"\x1b[6;65535;1t"), Some((0..12, (1, u16::MAX))));
        for raw in [
            b"\x1b[6;000001;9t",
            b"\x1b[4;900;1200t".as_slice(),
            b"\x1b[6;0;9t",
            b"\x1b[6;18;65536t",
            b"\x1b[6;18;9",
            b"\x1b[6;;9t",
            b"\x1b[6;18;9;1t",
            b"\x1b[6;18;9t\x1b[6;20;10t",
            b"\x1b[200~\x1b[6;18;9t\x1b[201~",
            b"\x1b]title;\x1b[6;18;9t\x07",
        ] {
            assert_eq!(reply(raw), None, "{raw:?}");
        }
    }

    #[test]
    fn fragmented_measurement_preserves_input_and_timeout_releases_partial_reply() {
        for respond in [true, false] {
            let (host, mut peer) = UnixStream::pair().unwrap();
            host.set_nonblocking(true).unwrap();
            peer.set_read_timeout(Some(Duration::from_secs(1))).unwrap();
            let host = File::from(OwnedFd::from(host));
            let child = std::thread::spawn(move || {
                let mut query = [0; QUERY.len()];
                peer.read_exact(&mut query).unwrap();
                assert_eq!(&query, QUERY);
                peer.write_all(b"typed\x1b[6;18;").unwrap();
                if respond {
                    std::thread::sleep(Duration::from_millis(2));
                    peer.write_all(b"9tmore").unwrap();
                }
                // Keep the endpoint open until the host finishes or times out.
                let mut byte = [0];
                assert_eq!(peer.read(&mut byte).unwrap(), 0);
            });
            let (size, input) = measure_with_timeout(&host, Duration::from_millis(50)).unwrap();
            if respond {
                assert_eq!(size, Some((9, 18)));
                assert_eq!(input, b"typedmore");
            } else {
                assert_eq!(size, None);
                assert_eq!(input, b"typed\x1b[6;18;");
            }
            drop(host);
            child.join().unwrap();
        }
    }
}
