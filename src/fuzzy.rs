//! Fuzzy matching for the command palette and quick open.

/// Score `query` against `candidate`. Higher is better. `None` means no match.
/// An empty query matches everything with score 0.
pub fn score(query: &str, candidate: &str) -> Option<i32> {
    let query = query.trim();
    if query.is_empty() {
        return Some(0);
    }
    let q: Vec<char> = query.chars().flat_map(|ch| ch.to_lowercase()).collect();
    let c: Vec<char> = candidate.chars().flat_map(|ch| ch.to_lowercase()).collect();
    if q.is_empty() {
        return Some(0);
    }
    let mut qi = 0usize;
    let mut score = 0i32;
    let mut last = None;
    let mut consecutive = 0i32;
    for (i, ch) in c.iter().enumerate() {
        if qi >= q.len() {
            break;
        }
        if *ch != q[qi] {
            continue;
        }
        score += 8;
        if i == 0 || matches!(c.get(i - 1), Some('/' | '\\' | '_' | '-' | '.' | ' ')) {
            score += 12;
        }
        if last == Some(i.saturating_sub(1)) && i > 0 {
            consecutive += 1;
            score += 6 + consecutive;
        } else {
            consecutive = 0;
        }
        last = Some(i);
        qi += 1;
    }
    if qi != q.len() {
        return None;
    }
    // Prefer shorter candidates and earlier matches.
    score -= (c.len() as i32) / 4;
    if let Some(at) = last {
        score -= at as i32 / 8;
    }
    Some(score)
}

/// Rank items by fuzzy score. Stable for equal scores.
pub fn rank<'a, T>(query: &str, items: impl IntoIterator<Item = (&'a str, T)>) -> Vec<(i32, T)> {
    let mut ranked: Vec<(i32, usize, T)> = items
        .into_iter()
        .enumerate()
        .filter_map(|(ix, (text, item))| score(query, text).map(|score| (score, ix, item)))
        .collect();
    ranked.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    ranked
        .into_iter()
        .map(|(score, _, item)| (score, item))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_query_matches() {
        assert_eq!(score("", "Save"), Some(0));
    }

    #[test]
    fn subsequence_matches_and_misses() {
        assert!(score("sv", "Save").is_some());
        assert!(score("xyz", "Save").is_none());
    }

    #[test]
    fn prefix_and_boundary_rank_higher() {
        let save = score("sav", "Save").unwrap();
        let other = score("sav", "unsaved").unwrap();
        assert!(save > other, "{save} vs {other}");
        let file = score("main", "src/main.rg").unwrap();
        let nested = score("main", "domain.rg").unwrap();
        assert!(file > nested, "{file} vs {nested}");
    }

    #[test]
    fn rank_orders_best_first() {
        let ranked = rank("op", [("Open File", 1), ("Save", 2), ("Split Down", 3)]);
        assert_eq!(ranked[0].1, 1);
        assert!(ranked.iter().all(|(_, id)| *id != 2));
    }
}
