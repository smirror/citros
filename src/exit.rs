use uefi_raw::Status;

/// After the first ExitBootServices attempt, use only GetMemoryMap and
/// ExitBootServices on the same preallocated buffer. Never return a stale map.
pub fn exit_with_retry<T: Copy>(
    mut snapshot: impl FnMut() -> Result<(usize, T), Status>,
    mut exit: impl FnMut(usize) -> Status,
) -> Result<T, Status> {
    let mut retry = true;
    loop {
        let (key, map) = snapshot()?;
        match exit(key) {
            Status::SUCCESS => return Ok(map),
            Status::INVALID_PARAMETER if retry => retry = false,
            status => return Err(status),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::{vec, vec::Vec};

    #[test]
    fn stale_key_refreshes_both_key_and_map() {
        let mut snapshots = [(10, 51), (12, 53)].into_iter();
        let mut keys = Vec::new();
        let result = exit_with_retry(
            || Ok(snapshots.next().unwrap()),
            |key| {
                keys.push(key);
                if key == 12 {
                    Status::SUCCESS
                } else {
                    Status::INVALID_PARAMETER
                }
            },
        );
        assert_eq!(keys, vec![10, 12]);
        assert_eq!(result, Ok(53));
    }

    #[test]
    fn does_not_retry_permanent_errors_or_loop_on_invalid_keys() {
        for (error, expected) in [(Status::DEVICE_ERROR, 1), (Status::INVALID_PARAMETER, 2)] {
            let mut calls = 0;
            let result = exit_with_retry(
                || {
                    calls += 1;
                    Ok((calls, ()))
                },
                |_| error,
            );
            assert_eq!((result, calls), (Err(error), expected));
        }
        assert_eq!(
            exit_with_retry::<()>(|| Err(Status::BUFFER_TOO_SMALL), |_| unreachable!()),
            Err(Status::BUFFER_TOO_SMALL)
        );
    }
}
