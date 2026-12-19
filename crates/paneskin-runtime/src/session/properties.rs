use super::*;

#[test]
fn labeling_io_failures_preserves_the_original_errno() {
    for operation in ["restore terminal", "read terminal", "write application"] {
        for code in [
            libc::EINTR,
            libc::EBADF,
            libc::EIO,
            libc::EPIPE,
            libc::ENOTTY,
        ] {
            let source = io::Error::from_raw_os_error(code);
            let kind = source.kind();
            let labeled = context(operation, source);
            assert_eq!(labeled.kind(), kind);
            assert!(labeled.to_string().starts_with(operation));
            let original = labeled
                .get_ref()
                .and_then(|detail| detail.source())
                .and_then(|error| error.downcast_ref::<io::Error>());
            assert_eq!(original.and_then(io::Error::raw_os_error), Some(code));
        }
    }
}
