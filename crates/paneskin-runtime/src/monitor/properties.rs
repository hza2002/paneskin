use super::*;

#[test]
fn failed_control_writes_preserve_queued_exit_reports() {
    for prefix in 0..8 {
        for status in [0, 1 << 8, 42 << 8, 255 << 8, SIGTERM] {
            let (relay, peer) = UnixStream::pair().unwrap();
            let relay = Channel::new(relay);
            let peer = Channel::new(peer);
            peer.send(EXITED, status).unwrap();

            let mut socket = &relay.socket;
            let mut remaining = prefix;
            let result = relay.send_with(SIGNAL, SIGHUP, |packet| {
                if remaining == 0 {
                    return Err(io::ErrorKind::WouldBlock.into());
                }
                let sent = socket.write(&packet[..remaining])?;
                remaining -= sent;
                Ok(sent)
            });
            assert_eq!(result.unwrap_err().kind(), io::ErrorKind::WouldBlock);
            assert_eq!(relay.abort().unwrap_err().kind(), io::ErrorKind::BrokenPipe);
            assert_eq!(
                relay.receive().unwrap(),
                Some((EXITED, status)),
                "prefix={prefix}"
            );
        }
    }
}
