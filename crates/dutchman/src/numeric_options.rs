//! Bounded numeric command-line values. Zero retains its documented sentinel meanings.

/// Parse --jobs within its supported range.
pub fn jobs(text: &str) -> Result<std::num::NonZeroUsize, String> {
    let message = || "--jobs must be in the range 1..=65536".to_owned();
    let value: u64 = text.parse().map_err(|_| message())?;
    if !(1..=65536).contains(&value) {
        return Err(message());
    }
    usize::try_from(value)
        .ok()
        .and_then(std::num::NonZeroUsize::new)
        .ok_or_else(message)
}

/// Parse --threads: 0 picks the number for this computer; larger values are capped to it later.
pub fn threads(text: &str) -> Result<usize, String> {
    text.parse().map_err(|_| {
        format!(
            "--threads must be a whole number in the range 0..={} (0 picks one for this computer)",
            usize::MAX
        )
    })
}

/// Parse --memory-mb within its supported range.
pub fn memory_mb(text: &str) -> Result<u64, String> {
    let message = || "--memory-mb must be in the range 1..=1073741824".to_owned();
    let value: u64 = text.parse().map_err(|_| message())?;
    if !(1..=1073741824).contains(&value) {
        return Err(message());
    }
    Ok(value)
}

/// Parse --max-memory within its supported range.
pub fn max_memory(text: &str) -> Result<u64, String> {
    let message = || "--max-memory must be in the range 0..=1073741824".to_owned();
    let value: u64 = text.parse().map_err(|_| message())?;
    if !(0..=1073741824).contains(&value) {
        return Err(message());
    }
    Ok(value)
}

/// Parse --memory-limit within its supported range.
pub fn memory_limit(text: &str) -> Result<f64, String> {
    let message = || "--memory-limit must be in the range 1e-06..=1048576".to_owned();
    let value: f64 = text.parse().map_err(|_| message())?;
    if !value.is_finite() || !(0.000001..=1048576.0).contains(&value) {
        return Err(message());
    }
    Ok(value)
}

/// Parse --timeout within its supported range.
pub fn timeout(text: &str) -> Result<u64, String> {
    let message = || "--timeout must be in the range 1..=31536000".to_owned();
    let value: u64 = text.parse().map_err(|_| message())?;
    if !(1..=31536000).contains(&value) {
        return Err(message());
    }
    Ok(value)
}

/// Parse --freecad-timeout within its supported range.
pub fn freecad_timeout(text: &str) -> Result<u64, String> {
    let message = || "--freecad-timeout must be in the range 1..=31536000".to_owned();
    let value: u64 = text.parse().map_err(|_| message())?;
    if !(1..=31536000).contains(&value) {
        return Err(message());
    }
    Ok(value)
}

/// Parse --verify-timeout within its supported range.
pub fn verify_timeout(text: &str) -> Result<u64, String> {
    let message = || "--verify-timeout must be in the range 1..=31536000".to_owned();
    let value: u64 = text.parse().map_err(|_| message())?;
    if !(1..=31536000).contains(&value) {
        return Err(message());
    }
    Ok(value)
}

/// Parse --interval within its supported range.
pub fn interval(text: &str) -> Result<std::num::NonZeroU64, String> {
    let message = || "--interval must be in the range 1..=31536000".to_owned();
    let value: u64 = text.parse().map_err(|_| message())?;
    if !(1..=31536000).contains(&value) {
        return Err(message());
    }
    std::num::NonZeroU64::try_from(value).map_err(|_| message())
}

/// Parse --settle within its supported range.
pub fn settle(text: &str) -> Result<u64, String> {
    let message = || "--settle must be in the range 0..=31536000".to_owned();
    let value: u64 = text.parse().map_err(|_| message())?;
    if !(0..=31536000).contains(&value) {
        return Err(message());
    }
    Ok(value)
}

/// Parse --max-calls within its supported range; 0 reads only the cache.
pub fn max_calls(text: &str) -> Result<u32, String> {
    text.parse()
        .map_err(|_| "--max-calls must be in the range 0..=4294967295".to_owned())
}

/// Parse --min-interval within its supported range.
pub fn min_interval(text: &str) -> Result<f64, String> {
    let message = || "--min-interval must be in the range 0..=31536000".to_owned();
    let value: f64 = text.parse().map_err(|_| message())?;
    if !value.is_finite() || !(0.0..=31536000.0).contains(&value) {
        return Err(message());
    }
    Ok(value)
}

/// Parse --max-upload within its supported range.
pub fn max_upload(text: &str) -> Result<u64, String> {
    let message = || "--max-upload must be in the range 1..=1073741824".to_owned();
    let value: u64 = text.parse().map_err(|_| message())?;
    if !(1..=1073741824).contains(&value) {
        return Err(message());
    }
    Ok(value)
}

/// Parse --max-data within its supported range.
pub fn max_data(text: &str) -> Result<u64, String> {
    let message = || "--max-data must be in the range 1..=1073741824".to_owned();
    let value: u64 = text.parse().map_err(|_| message())?;
    if !(1..=1073741824).contains(&value) {
        return Err(message());
    }
    Ok(value)
}

/// Parse --min-free within its supported range.
pub fn min_free(text: &str) -> Result<u64, String> {
    let message = || "--min-free must be in the range 0..=1073741824".to_owned();
    let value: u64 = text.parse().map_err(|_| message())?;
    if !(0..=1073741824).contains(&value) {
        return Err(message());
    }
    Ok(value)
}

/// Parse --max-unzipped within its supported range.
pub fn max_unzipped(text: &str) -> Result<u64, String> {
    let message = || "--max-unzipped must be in the range 1..=1073741824".to_owned();
    let value: u64 = text.parse().map_err(|_| message())?;
    if !(1..=1073741824).contains(&value) {
        return Err(message());
    }
    Ok(value)
}

/// Parse --keep within its supported range.
pub fn keep(text: &str) -> Result<u64, String> {
    let message = || "--keep must be in the range 1..=525600".to_owned();
    let value: u64 = text.parse().map_err(|_| message())?;
    if !(1..=525600).contains(&value) {
        return Err(message());
    }
    Ok(value)
}

/// Parse --uploads within its supported range.
pub fn uploads(text: &str) -> Result<usize, String> {
    let message = || "--uploads must be in the range 1..=65536".to_owned();
    let value: u64 = text.parse().map_err(|_| message())?;
    if !(1..=65536).contains(&value) {
        return Err(message());
    }
    usize::try_from(value).map_err(|_| message())
}

/// Parse --runs within its supported range.
pub fn runs(text: &str) -> Result<usize, String> {
    let message = || "--runs must be in the range 1..=65536".to_owned();
    let value: u64 = text.parse().map_err(|_| message())?;
    if !(1..=65536).contains(&value) {
        return Err(message());
    }
    usize::try_from(value).map_err(|_| message())
}

/// Parse preflight's --time-limit, in milliseconds, up to one day; 0 stops the scan at its first check.
pub fn preflight_time_limit(text: &str) -> Result<u64, String> {
    let message = || {
        "--time-limit must be in the range 0..=86400000 milliseconds (0 stops at the first check)"
            .to_owned()
    };
    let value: u64 = text.parse().map_err(|_| message())?;
    if value > 86_400_000 {
        return Err(message());
    }
    Ok(value)
}
