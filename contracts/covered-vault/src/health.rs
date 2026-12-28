/// Both observations must be current at the same ledger timestamp.
pub fn score(
    now: u64,
    max_age: u64,
    supply_time: u64,
    reserve_time: u64,
    bps: u32,
    quality: u32,
) -> Option<u32> {
    if now.checked_sub(supply_time)? > max_age || now.checked_sub(reserve_time)? > max_age {
        return None;
    }
    bps.min(10_000).checked_mul(quality).map(|n| n / 100)
}

#[cfg(test)]
mod tests {
    use super::score;
    #[test]
    fn assurance_and_fractional_rounding() {
        for (weight, expected) in [(100, 9999), (80, 7999), (60, 5999)] {
            assert_eq!(score(20, 10, 10, 20, 9999, weight), Some(expected));
        }
        assert_eq!(score(20, 10, 20, 20, 0, 80), Some(0));
        assert_eq!(score(20, 10, 20, 20, u32::MAX, 80), Some(8000));
    }
    #[test]
    fn independently_rejects_old_and_future_observations() {
        for (s, r) in [(9, 20), (20, 9), (21, 20), (20, 21)] {
            assert_eq!(score(20, 10, s, r, 10000, 100), None);
        }
        assert_eq!(
            score(u64::MAX, 1, u64::MAX, u64::MAX - 1, 10000, 100),
            Some(10000)
        );
    }
}
