//! Check cache with configurable TTL (TASK-004). Pure logic, std only.
//!
//! The cache is generic over the stored value and the clock. It must only
//! ever hold per-player check results (keyed by steam_id64). Never store the
//! Steam API key here. Bump `FORMAT_HEADER` when the stored rules change so
//! old entries are discarded on load.

use std::collections::HashMap;

const FORMAT_HEADER: &str = "gc-cache v1";

/// Source of the current time in whole seconds (injected for tests).
pub trait Clock {
    fn now_secs(&self) -> u64;
}

/// Wall clock backed by `SystemTime`.
pub struct SystemClock;

impl Clock for SystemClock {
    fn now_secs(&self) -> u64 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0)
    }
}

/// Map of key -> (value, instant stored). A TTL of 0 disables caching.
pub struct Cache<V: Clone, C: Clock> {
    ttl_secs: u64,
    clock: C,
    entries: HashMap<String, (V, u64)>,
}

impl<V: Clone, C: Clock> Cache<V, C> {
    pub fn new(ttl_secs: u64, clock: C) -> Self {
        Self {
            ttl_secs,
            clock,
            entries: HashMap::new(),
        }
    }

    fn is_fresh(&self, stored_at: u64) -> bool {
        self.ttl_secs > 0 && self.clock.now_secs().saturating_sub(stored_at) < self.ttl_secs
    }

    /// Returns the value only if it is still within its TTL.
    pub fn get(&self, key: &str) -> Option<&V> {
        self.entries
            .get(key)
            .filter(|(_, at)| self.is_fresh(*at))
            .map(|(v, _)| v)
    }

    pub fn insert(&mut self, key: &str, value: V) {
        if self.ttl_secs == 0 {
            return;
        }
        let now = self.clock.now_secs();
        self.entries.insert(key.to_string(), (value, now));
    }

    /// Returns the cached value when fresh; otherwise calls `fetch` and caches its result.
    pub fn get_or_fetch<F: FnOnce() -> V>(&mut self, key: &str, fetch: F) -> V {
        if let Some(v) = self.get(key) {
            return v.clone();
        }
        let v = fetch();
        self.insert(key, v.clone());
        v
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn clear(&mut self) {
        self.entries.clear();
    }

    /// Line format: header, then `key<TAB>stored_at<TAB>value` per entry.
    /// Keys and encoded values are escaped (`\\`, `\t`, `\n`, `\r`).
    pub fn save_to_string(&self, enc: impl Fn(&V) -> String) -> String {
        let mut keys: Vec<&String> = self.entries.keys().collect();
        keys.sort();
        let mut out = format!("{FORMAT_HEADER}\n");
        for key in keys {
            let (value, at) = &self.entries[key];
            out.push_str(&format!(
                "{}\t{}\t{}\n",
                escape(key),
                at,
                escape(&enc(value))
            ));
        }
        out
    }

    /// Rebuilds a cache from `save_to_string` output. Rejects unknown format headers.
    pub fn load_from_string(
        text: &str,
        ttl_secs: u64,
        clock: C,
        dec: impl Fn(&str) -> Option<V>,
    ) -> Result<Self, String> {
        let mut lines = text.lines();
        if lines.next() != Some(FORMAT_HEADER) {
            return Err("unknown cache format".to_string());
        }
        let mut cache = Self::new(ttl_secs, clock);
        for line in lines.filter(|l| !l.is_empty()) {
            let mut parts = line.splitn(3, '\t');
            let (Some(key), Some(at), Some(value)) = (parts.next(), parts.next(), parts.next())
            else {
                return Err(format!("malformed cache line: {line}"));
            };
            let at: u64 = at.parse().map_err(|_| "bad timestamp".to_string())?;
            let value = dec(&unescape(value)).ok_or_else(|| "bad cached value".to_string())?;
            cache.entries.insert(unescape(key), (value, at));
        }
        Ok(cache)
    }
}

fn escape(s: &str) -> String {
    s.replace('\\', "\\\\")
        .replace('\t', "\\t")
        .replace('\n', "\\n")
        .replace('\r', "\\r")
}

fn unescape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('t') => out.push('\t'),
            Some('n') => out.push('\n'),
            Some('r') => out.push('\r'),
            Some('\\') => out.push('\\'),
            Some(other) => {
                out.push('\\');
                out.push(other);
            }
            None => out.push('\\'),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    use std::rc::Rc;

    #[derive(Clone)]
    struct FakeClock(Rc<Cell<u64>>);
    impl Clock for FakeClock {
        fn now_secs(&self) -> u64 {
            self.0.get()
        }
    }

    fn fake() -> (FakeClock, Rc<Cell<u64>>) {
        let t = Rc::new(Cell::new(1_000));
        (FakeClock(t.clone()), t)
    }

    fn enc(v: &str) -> String {
        v.to_string()
    }
    fn dec(s: &str) -> Option<String> {
        Some(s.to_string())
    }

    #[test]
    fn fresh_entry_returns_cached_without_fetch() {
        let (clock, _t) = fake();
        let mut cache: Cache<String, _> = Cache::new(60, clock);
        let mut calls = 0;
        let first = cache.get_or_fetch("765", || {
            calls += 1;
            "ok".to_string()
        });
        let second = cache.get_or_fetch("765", || {
            calls += 1;
            "other".to_string()
        });
        assert_eq!(first, "ok");
        assert_eq!(second, "ok");
        assert_eq!(calls, 1);
    }

    #[test]
    fn expired_entry_fetches_again() {
        let (clock, t) = fake();
        let mut cache: Cache<String, _> = Cache::new(60, clock);
        let mut calls = 0;
        cache.get_or_fetch("765", || {
            calls += 1;
            "a".to_string()
        });
        t.set(1_000 + 60); // exactly at TTL: expired
        let v = cache.get_or_fetch("765", || {
            calls += 1;
            "b".to_string()
        });
        assert_eq!(v, "b");
        assert_eq!(calls, 2);
    }

    #[test]
    fn round_trip_survives_save_and_load() {
        let (clock, t) = fake();
        let mut cache: Cache<String, _> = Cache::new(60, clock.clone());
        cache.insert("765\t1", "tab\nnew\\line".to_string());
        cache.insert("765002", "ok".to_string());
        let text = cache.save_to_string(|v| enc(v));
        let restored: Cache<String, _> =
            Cache::load_from_string(&text, 60, clock, dec).expect("load");
        assert!(restored.get("765002").is_some());
        assert_eq!(
            restored.get("765\t1").map(String::as_str),
            Some("tab\nnew\\line")
        );
        assert_eq!(restored.len(), 2);
        t.set(1_030);
        assert!(restored.get("765002").is_some());
    }

    #[test]
    fn load_rejects_unknown_format_version() {
        let (clock, _t) = fake();
        let r: Result<Cache<String, _>, _> = Cache::load_from_string("v0\n", 60, clock, dec);
        assert!(r.is_err());
    }

    #[test]
    fn clear_removes_everything() {
        let (clock, _t) = fake();
        let mut cache: Cache<String, _> = Cache::new(60, clock);
        cache.insert("a", "1".to_string());
        cache.insert("b", "2".to_string());
        cache.clear();
        assert_eq!(cache.len(), 0);
        assert!(cache.get("a").is_none());
    }

    #[test]
    fn zero_ttl_disables_caching() {
        let (clock, _t) = fake();
        let mut cache: Cache<String, _> = Cache::new(0, clock);
        let mut calls = 0;
        for _ in 0..3 {
            cache.get_or_fetch("765", || {
                calls += 1;
                "x".to_string()
            });
        }
        assert_eq!(calls, 3);
        assert_eq!(cache.len(), 0);
    }
}
