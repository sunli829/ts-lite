//! Which itable a class has for an interface: a sparse table (a program of
//! thousands of classes and interfaces has an itable for few of the pairs).

/// By row (a class, or a built-in type) and interface, an itable. The rows
/// share one array of slots, each moved along to where its entries fall
/// on slots the others leave free; a slot names its row.
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ItableIndex {
    /// By row, where it starts.
    bases: Vec<u32>,
    /// Row and itable ([`ItableIndex::FREE`]: a free slot).
    slots: Vec<(u32, u32)>,
}

impl ItableIndex {
    /// The row of a free slot.
    pub const FREE: u32 = u32::MAX;

    /// The index of `entries`: row, interface (below `n_ifaces`) and
    /// itable.
    pub fn new(
        n_rows: usize,
        n_ifaces: usize,
        entries: impl IntoIterator<Item = (u32, u32, u32)>,
    ) -> Self {
        let mut rows: Vec<Vec<(u32, u32)>> = vec![Vec::new(); n_rows];
        for (row, iface, itable) in entries {
            rows[row as usize].push((iface, itable));
        }
        // The rows of most entries first: the others fill the gaps.
        let mut order: Vec<usize> = (0..n_rows).filter(|&r| !rows[r].is_empty()).collect();
        order.sort_by_key(|&r| std::cmp::Reverse(rows[r].len()));
        let mut bases = vec![0; n_rows];
        let mut slots: Vec<(u32, u32)> = Vec::new();
        // The free slots, a bit each (all of those past the end are).
        let mut free: Vec<u64> = Vec::new();
        // 64 slots from `at` on.
        let window = |free: &[u64], at: usize| {
            let word = |i: usize| free.get(i).copied().unwrap_or(u64::MAX);
            match at % 64 {
                0 => word(at / 64),
                by => word(at / 64) >> by | word(at / 64 + 1) << (64 - by),
            }
        };
        // (The words before it have no free slot.)
        let mut first_free = 0;
        for r in order {
            let row = &mut rows[r];
            row.sort_unstable();
            while free.get(first_free) == Some(&0) {
                first_free += 1;
            }
            let mut base = (first_free * 64).saturating_sub(row[0].0 as usize);
            // The starts, of the 64 from `base` on, where every entry falls
            // on a free slot.
            let fits = loop {
                let mut fits = u64::MAX;
                for e in row.iter() {
                    fits &= window(&free, base + e.0 as usize);
                    if fits == 0 {
                        break;
                    }
                }
                if fits != 0 {
                    break fits;
                }
                base += 64;
            };
            base += fits.trailing_zeros() as usize;
            let end = base + row[row.len() - 1].0 as usize + 1;
            if slots.len() < end {
                slots.resize(end, (Self::FREE, 0));
                free.resize(end.div_ceil(64), u64::MAX);
            }
            for &(iface, itable) in row.iter() {
                let at = base + iface as usize;
                slots[at] = (r as u32, itable);
                free[at / 64] &= !(1 << (at % 64));
            }
            bases[r] = base as u32;
        }
        // (Any interface of any row is within the slots.)
        let last = bases.iter().max().map_or(0, |&b| b as usize);
        slots.resize(slots.len().max(last + n_ifaces), (Self::FREE, 0));
        Self { bases, slots }
    }

    /// The itable of `row` for interface `iface`.
    pub fn get(&self, row: u32, iface: u32) -> Option<u32> {
        let base = *self.bases.get(row as usize)?;
        let &(r, itable) = self.slots.get((base + iface) as usize)?;
        (r == row).then_some(itable)
    }

    /// By row, where it starts in [`ItableIndex::slots`].
    pub fn bases(&self) -> &[u32] {
        &self.bases
    }

    /// Row and itable of each slot, that of interface `i` of a row `i`
    /// after its start (in bounds for every row and interface).
    pub fn slots(&self) -> &[(u32, u32)] {
        &self.slots
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_what_was_put_in() {
        let n = 37;
        let has =
            |r: u32, i: u32| !r.is_multiple_of(5) && (r * 7 + i * 13).is_multiple_of(r % 9 + 2);
        let all: Vec<(u32, u32, u32)> = (0..50)
            .flat_map(|r| (0..n).map(move |i| (r, i, r * n + i)))
            .filter(|&(r, i, _)| has(r, i))
            .collect();
        let index = ItableIndex::new(50, n as usize, all.iter().copied());
        for r in 0..50 {
            for i in 0..n {
                assert_eq!(index.get(r, i), has(r, i).then_some(r * n + i), "{r} {i}");
                assert!(((index.bases()[r as usize] + i) as usize) < index.slots().len());
            }
        }
        assert!(index.slots().len() < all.len() * 3 / 2 + 37);
        assert_eq!(ItableIndex::new(3, 4, []).get(2, 3), None);
        assert_eq!(ItableIndex::new(0, 0, []).get(0, 0), None);
    }
}
