use std::{io, path::Path, thread, time::Duration};

/// Five total attempts with backoff from 50 ms to 1 s across four waits.
pub(crate) const RETRY_DELAYS: [Duration; 4] = [
    Duration::from_millis(50),
    Duration::from_millis(150),
    Duration::from_millis(450),
    Duration::from_millis(1000),
];

pub(crate) fn is_transient(err: &io::Error) -> bool {
    if err.kind() == io::ErrorKind::WouldBlock {
        return true;
    }
    #[cfg(unix)]
    if let Some(code) = err.raw_os_error() {
        if code == rustix::io::Errno::BUSY.raw_os_error()
            || code == rustix::io::Errno::AGAIN.raw_os_error()
        {
            return true;
        }
    }
    #[cfg(windows)]
    if err.kind() == io::ErrorKind::PermissionDenied
        || matches!(err.raw_os_error(), Some(5 | 32 | 33))
    {
        return true;
    }
    false
}

pub(crate) fn retry_io<T>(path: &Path, op: impl FnMut() -> io::Result<T>) -> io::Result<T> {
    retry_with(path, op, thread::sleep)
}

pub(crate) fn retry_with<T>(
    path: &Path,
    mut op: impl FnMut() -> io::Result<T>,
    mut sleep: impl FnMut(Duration),
) -> io::Result<T> {
    let mut attempt = 0usize;
    loop {
        match op() {
            Ok(value) => return Ok(value),
            Err(err) => {
                if !is_transient(&err) {
                    return Err(err);
                }
                if let Some(&delay) = RETRY_DELAYS.get(attempt) {
                    attempt += 1;
                    sleep(delay);
                    continue;
                }
                return Err(io::Error::new(
                    err.kind(),
                    format!(
                        "could not access '{}': close Minecraft and other programs using the file ({err})",
                        path.display()
                    ),
                ));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retries_transient_errors_up_to_five_attempts_and_names_file_on_exhaustion() {
        let mut sleeps = Vec::new();
        let mut calls = 0usize;
        let path = Path::new("saves/world/region/r.0.0.mca");

        let ok = retry_with(
            path,
            || {
                calls += 1;
                if calls < 3 {
                    Err(io::Error::from(io::ErrorKind::WouldBlock))
                } else {
                    Ok(42)
                }
            },
            |d| sleeps.push(d),
        )
        .unwrap();
        assert_eq!(ok, 42);
        assert_eq!(calls, 3);
        assert_eq!(sleeps, vec![RETRY_DELAYS[0], RETRY_DELAYS[1]]);

        // Exhaust all 5 attempts with EBUSY/WouldBlock -> clear error naming the file and Minecraft.
        let mut exhausted_sleeps = Vec::new();
        let mut exhausted_calls = 0usize;
        let err = retry_with(
            path,
            || {
                exhausted_calls += 1;
                #[cfg(unix)]
                {
                    Err::<(), _>(io::Error::from_raw_os_error(
                        rustix::io::Errno::BUSY.raw_os_error(),
                    ))
                }
                #[cfg(windows)]
                {
                    Err::<(), _>(io::Error::from_raw_os_error(32))
                }
            },
            |d| exhausted_sleeps.push(d),
        )
        .unwrap_err();
        assert_eq!(exhausted_calls, 5);
        assert_eq!(exhausted_sleeps, RETRY_DELAYS);
        let msg = err.to_string();
        assert!(msg.contains("r.0.0.mca"), "{msg}");
        assert!(msg.contains("close Minecraft"), "{msg}");
    }

    #[test]
    fn never_retries_non_transient_errors() {
        for kind in [
            io::ErrorKind::NotFound,
            io::ErrorKind::AlreadyExists,
            io::ErrorKind::InvalidInput,
            io::ErrorKind::StorageFull,
        ] {
            let mut sleeps = Vec::new();
            let mut calls = 0usize;
            let err = retry_with(
                Path::new("mods/a.jar"),
                || {
                    calls += 1;
                    Err::<(), _>(io::Error::from(kind))
                },
                |d| sleeps.push(d),
            )
            .unwrap_err();
            assert_eq!(err.kind(), kind);
            assert_eq!(calls, 1);
            assert!(sleeps.is_empty());
        }
    }
}
