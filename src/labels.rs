//! Give each distinct target one short code.
use crate::scan::{Hit, Layout};
use crate::target::Target;
use std::collections::hash_map::{Entry, HashMap};

#[derive(Debug)]
pub struct Hint {
    pub code: String,
    pub target: Target,
    pub places: Vec<Layout>,
}

/// Group equal texts. The first hit has the best pattern, and decides how
/// the text opens and how early its code comes.
pub fn assign(hits: Vec<Hit>) -> Vec<Hint> {
    let mut seen: HashMap<String, usize> = HashMap::new();
    let mut hints: Vec<Hint> = Vec::new();
    for Hit { target, layout } in hits {
        match seen.entry(target.value.clone()) {
            Entry::Occupied(at) => hints[*at.get()].places.push(layout),
            Entry::Vacant(slot) => {
                slot.insert(hints.len());
                hints.push(Hint {
                    code: String::new(),
                    target,
                    places: vec![layout],
                });
            }
        }
    }
    for (hint, code) in hints.iter_mut().zip(codes(seen.len())) {
        hint.code = code;
    }
    hints
}

const KEYS: &[u8] = b"asdfqwerzxcvjklmiuopghtybn";

// Keep as many one-key codes as possible. Split only the last leaves.
fn codes(count: usize) -> Vec<String> {
    let mut keys: Vec<_> = KEYS.iter().map(|b| char::from(*b).to_string()).collect();
    while keys.len() < count {
        let min = keys.iter().map(String::len).min().unwrap();
        let idx = keys.iter().rposition(|k| k.len() == min).unwrap();
        let prefix = keys.remove(idx);
        let n = KEYS.len().min(count - keys.len());
        keys.splice(
            idx..idx,
            KEYS[..n]
                .iter()
                .map(|c| format!("{prefix}{}", char::from(*c))),
        );
    }
    keys.truncate(count);
    keys
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scan::tests::scan_text;

    #[test]
    fn codes_are_prefix_free() {
        for n in [0, 1, 3, 26, 27, 52, 400, 800] {
            let codes = codes(n);
            assert_eq!(codes.len(), n);
            assert!(codes.iter().enumerate().all(|(i, x)| codes
                .iter()
                .enumerate()
                .all(|(j, y)| i == j || !x.starts_with(y))));
        }
    }

    #[test]
    fn a_branch_and_an_equal_path_share_a_code() {
        let hints = assign(scan_text("On branch fix/hints\nfile fix/hints\n"));
        assert_eq!(hints.len(), 1);
        assert_eq!(hints[0].places.len(), 2);
    }

    #[test]
    fn equal_targets_share_a_code() {
        let hints = assign(scan_text(
            "src/a.rs src/b.rs src/a.rs\nhttps://e.org src/b.rs\n",
        ));
        let summary: Vec<_> = hints
            .iter()
            .map(|h| (h.code.as_str(), h.target.value.as_str(), h.places.len()))
            .collect();
        assert_eq!(
            summary,
            [
                ("a", "https://e.org", 1),
                ("s", "src/a.rs", 2),
                ("d", "src/b.rs", 2)
            ]
        );
    }
}
