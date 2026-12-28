type Cursor = (u32, u32);

/// Limit both reporter visits and asset reads. Empty or expired groups
/// cannot cause an unbounded scan. A cursor always points past scanned slots.
pub fn scan<T>(
    total: u32,
    cursor: Option<Cursor>,
    limit: u32,
    cap: u32,
    mut group: impl FnMut(u32) -> (T, u32),
    mut visit: impl FnMut(&T, u32),
) -> Option<Cursor> {
    let (mut asset, mut offset) = cursor.unwrap_or_default();
    let mut remaining = limit.min(cap);
    if remaining == 0 {
        return None;
    }
    let end = total.min(asset.saturating_add(cap));
    while asset < end && remaining > 0 {
        let (items, len) = group(asset);
        while offset < len && remaining > 0 {
            visit(&items, offset);
            offset += 1;
            remaining -= 1;
        }
        if offset >= len {
            asset += 1;
            offset = 0;
        }
    }
    (asset < total).then_some((asset, offset))
}

#[cfg(test)]
mod tests {
    extern crate std;

    use self::std::vec::Vec;
    use super::scan;
    #[test]
    fn paginates_without_restarting_or_repeating_pairs() {
        let groups = [3, 0, 2, 1];
        for limit in [1, 2, 3, 50, u32::MAX] {
            let mut cursor = None;
            let mut seen = Vec::new();
            loop {
                let start = cursor.unwrap_or((0, 0)).0;
                let before = seen.len();
                cursor = scan(
                    4,
                    cursor,
                    limit,
                    2,
                    |i| {
                        assert!(i >= start && i - start < 2);
                        (i, groups[i as usize])
                    },
                    |a, i| seen.push((*a, i)),
                );
                assert!(seen.len() - before <= 2);
                if cursor.is_none() {
                    break;
                }
            }
            assert_eq!(seen, [(0, 0), (0, 1), (0, 2), (2, 0), (2, 1), (3, 0)]);
        }
    }
    #[test]
    fn empty_groups_and_missing_rows_advance() {
        assert_eq!(
            scan(100, None, 5, 5, |_| ((), 0), |_, _| panic!()),
            Some((5, 0))
        );
        let mut rows = Vec::new();
        let next = scan(
            1,
            None,
            2,
            50,
            |_| ((), 3),
            |_, slot| {
                if slot != 0 {
                    rows.push(slot)
                }
            },
        );
        assert_eq!(rows, [1]);
        assert_eq!(next, Some((0, 2)));
        assert_eq!(
            scan(1, next, 1, 50, |_| ((), 3), |_, slot| rows.push(slot)),
            None
        );
        assert_eq!(rows, [1, 2]);
    }
    #[test]
    fn zero_limits_and_invalid_cursors_terminate() {
        for (total, start, limit) in [(0, None, 10), (5, None, 0), (5, Some((u32::MAX, 0)), 1)] {
            assert_eq!(
                scan(total, start, limit, 50, |_| ((), 0), |_, _| panic!()),
                None
            );
        }
        assert_eq!(
            scan(1, Some((0, u32::MAX)), 50, 50, |_| ((), 1), |_, _| panic!()),
            None
        );
    }
}
