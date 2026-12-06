//! Private, expendable ranking of logical pipeline keys. Never contains driver blobs.
use std::collections::HashMap;
use std::time::Duration;

pub(super) const LIMIT: usize = 256;
const MIN_REPLAY_SCORE: u32 = 20_000;
const STARTUP_LIMIT: usize = 64;
const MIN_STARTUP_SCORE: u32 = 100_000;
const MAX_SCORE: u32 = 5_000_000;
const HEADER: &str = "larp-pso-history-v1";
#[derive(Default)]
pub(super) struct Plan(HashMap<String, u32>);

impl Plan {
    pub(super) fn parse(text: &str) -> Self {
        let mut lines = text.lines();
        let mut result = Self::default();
        if lines.next() != Some(HEADER) {
            return result;
        }
        for line in lines.take(LIMIT) {
            let Some((key, score)) = line.split_once(' ') else {
                continue;
            };
            if key.len() != 32 || !key.bytes().all(|b| b.is_ascii_hexdigit()) {
                continue;
            }
            if let Ok(n) = score.parse::<u32>() {
                // Age old routes even when they are present in the file.
                let score = n.min(MAX_SCORE) * 3 / 4;
                if score > 0 {
                    result.raise(key, score);
                }
            }
        }
        result
    }
    fn raise(&mut self, key: &str, cost: u32) {
        // Bound bookkeeping even on long sessions with many unique draws.
        if self.0.len() >= LIMIT * 2 {
            self.0 = self
                .order()
                .into_iter()
                .map(|k| {
                    let score = self.0[&k];
                    (k, score)
                })
                .collect();
        }
        let slot = self.0.entry(key.to_owned()).or_default();
        *slot = cost.max(*slot);
    }
    pub(super) fn used(&mut self, key: &str, wait: Duration) {
        let cost = wait.as_micros().min(MAX_SCORE as u128) as u32;
        self.raise(key, cost.max(200));
    }
    pub(super) fn order(&self) -> Vec<String> {
        let mut entries: Vec<_> = self.0.iter().collect();
        entries.sort_unstable_by(|(ka, a), (kb, b)| b.cmp(a).then_with(|| ka.cmp(kb)));
        entries
            .into_iter()
            .take(LIMIT)
            .map(|(key, _)| key.clone())
            .collect()
    }
    pub(super) fn replay(&self) -> Vec<String> {
        self.order().into_iter().filter(|key| self.0[key] >= MIN_REPLAY_SCORE).collect()
    }

    pub(super) fn startup_keys(&self) -> Vec<String> {
        self.order().into_iter().filter(|key| self.0[key] >= MIN_STARTUP_SCORE)
            .take(STARTUP_LIMIT).collect()
    }

    pub(super) fn encode(&self) -> String {
        use std::fmt::Write;
        let mut out = format!("{HEADER}\n");
        for key in self.order() {
            writeln!(out, "{key} {}", self.0[&key]).unwrap();
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn orders_by_wait_and_survives_reruns() {
        let mut p = Plan::default();
        let a = "a".repeat(32);
        let b = "b".repeat(32);
        let c = "c".repeat(32);
        p.used(&a, Duration::from_millis(1301));
        p.used(&b, Duration::from_micros(4));
        p.used(&a, Duration::ZERO);
        p.used(&c, Duration::from_millis(4));
        let q = Plan::parse(&p.encode());
        assert_eq!(q.order(), [a.clone(), c, b]);
        assert_eq!(q.0[&a], 975750);
        assert_eq!(q.replay(), [a]);
    }
    #[test]
    fn malformed_history_is_disposable() {
        assert!(Plan::parse("old\n").order().is_empty());
        let s = format!(
            "{HEADER}\n{} bad\n{} 1\n../bad 50\n{} 4294967295\n",
            "a".repeat(32),
            "z".repeat(32),
            "b".repeat(32)
        );
        let p = Plan::parse(&s);
        assert_eq!(p.order(), ["b".repeat(32)]);
        assert_eq!(p.0[&"b".repeat(32)], MAX_SCORE * 3 / 4);
    }
    #[test]
    fn startup_only_selects_the_slowest_bounded_subset() {
        let mut p = Plan::default();
        for n in 0..100 {
            p.used(&format!("{n:032x}"), Duration::from_millis(105 + n));
        }
        p.used(&"f".repeat(32), Duration::from_millis(98));
        assert_eq!(p.startup_keys().len(), 64);
        assert_eq!(p.startup_keys()[0], format!("{:032x}", 99));
        assert_eq!(p.startup_keys()[63], format!("{:032x}", 36));
        assert!(!p.startup_keys().contains(&"f".repeat(32)));
        assert!(p.replay().contains(&"f".repeat(32)));
        assert!(Plan::default().startup_keys().is_empty());
    }

    #[test]
    fn bounded_deterministic() {
        let mut p = Plan::default();
        for n in 0..LIMIT * 3 {
            p.used(&format!("{n:032x}"), Duration::from_millis(n as u64));
        }
        assert!(p.0.len() <= 2 * LIMIT);
        assert_eq!(p.order().len(), LIMIT);
        assert_eq!(p.order()[0], format!("{:032x}", LIMIT * 3 - 1));
        assert_eq!(p.encode().lines().count(), LIMIT + 1);
    }
}
