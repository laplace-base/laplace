//! The log of the notifications: what the launcher has told the user, kept in a key-value storage
//! by days — the key of a day is `notifications:<YYYY-MM-DD>`, its value the JSON array of its
//! entries, the oldest first.
//!
//! The log gives way: it holds [`LIMIT`] entries at most, and when the storage refuses a write, the
//! oldest entries go until the new one fits. Nothing but its own keys is touched.

use serde::{Deserialize, Serialize};

/// The prefix of the keys of the log in the storage.
pub const KEY_PREFIX: &str = "notifications:";

/// How many entries the log keeps: the page of the notifications stays fast.
pub const LIMIT: usize = 1000;

/// How long the text of an entry may be, in bytes.
pub const TEXT_LIMIT: usize = 4096;

/// Where the log is kept: the web storage of the launcher window, a map in the tests.
pub trait Storage {
    fn keys(&self) -> Vec<String>;

    fn get(&self, key: &str) -> Option<String>;

    /// Fails when the storage has no room for the value.
    fn set(&mut self, key: &str, value: &str) -> Result<(), String>;

    fn remove(&mut self, key: &str);
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Error,
    Warning,
    Success,
    Info,
}

/// A notification as it is kept.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Entry {
    pub kind: Kind,

    pub text: String,

    /// When it was shown, in milliseconds of the Unix time.
    pub at: f64,

    /// The lapp it is about.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lapp: Option<String>,

    /// Whether the text is cut to [`TEXT_LIMIT`].
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub truncated: bool,
}

impl Entry {
    pub fn new(kind: Kind, text: &str, at: f64, lapp: Option<&str>) -> Self {
        let mut end = text.len().min(TEXT_LIMIT);
        while !text.is_char_boundary(end) {
            end -= 1;
        }

        Self {
            kind,
            text: text[..end].to_owned(),
            at,
            lapp: lapp.map(str::to_owned),
            truncated: end < text.len(),
        }
    }
}

pub struct Log<S> {
    storage: S,
}

impl<S: Storage> Log<S> {
    pub fn new(storage: S) -> Self {
        Self { storage }
    }

    /// The keys of the days of the log, the oldest first: the dates sort as text.
    fn day_keys(&self) -> Vec<String> {
        let mut keys: Vec<_> = self
            .storage
            .keys()
            .into_iter()
            .filter(|key| key.starts_with(KEY_PREFIX))
            .collect();
        keys.sort();
        keys
    }

    /// The entries under `key`; none if the value is not what the log writes.
    fn entries(&self, key: &str) -> Vec<Entry> {
        self.storage
            .get(key)
            .and_then(|value| serde_json::from_str(&value).ok())
            .unwrap_or_default()
    }

    fn write(&mut self, key: &str, entries: &[Entry]) -> Result<(), String> {
        let value = serde_json::to_string(entries).map_err(|err| err.to_string())?;
        self.storage.set(key, &value)
    }

    /// Adds `entry` to the day `day`, `YYYY-MM-DD`. When the storage has no room, the oldest days
    /// go, then the oldest entries of the day itself; an entry that does not fit even alone is not
    /// kept, which is the error.
    pub fn add(&mut self, day: &str, entry: Entry) -> Result<(), String> {
        let key = format!("{KEY_PREFIX}{day}");
        let mut entries = self.entries(&key);
        entries.push(entry);

        let mut first = 0;
        while let Err(err) = self.write(&key, &entries[first..]) {
            match self.day_keys().into_iter().find(|other| *other != key) {
                Some(oldest) => self.storage.remove(&oldest),
                None if first + 1 < entries.len() => first += 1,
                None => {
                    // What was there before stays, without the entries given up for nothing.
                    self.write(&key, &entries[..entries.len() - 1]).ok();
                    return Err(err);
                },
            }
        }

        self.keep_limit();
        Ok(())
    }

    /// Drops the oldest entries over [`LIMIT`]: whole days, then the start of the oldest day left.
    fn keep_limit(&mut self) {
        let days: Vec<_> = self
            .day_keys()
            .into_iter()
            .map(|key| {
                let entries = self.entries(&key);
                (key, entries)
            })
            .collect();
        let total: usize = days.iter().map(|(_, entries)| entries.len()).sum();
        let mut excess = total.saturating_sub(LIMIT);

        for (key, entries) in days {
            if excess == 0 {
                break;
            }
            if entries.len() <= excess {
                excess -= entries.len();
                self.storage.remove(&key);
            } else {
                // Shorter than what is there: the storage has room for it.
                self.write(&key, &entries[excess..]).ok();
                excess = 0;
            }
        }
    }

    /// The log by days, the newest day and the newest entry of a day first.
    pub fn days(&self) -> Vec<(String, Vec<Entry>)> {
        self.day_keys()
            .into_iter()
            .rev()
            .filter_map(|key| {
                let mut entries = self.entries(&key);
                entries.reverse();
                let day = key[KEY_PREFIX.len()..].to_owned();
                (!entries.is_empty()).then_some((day, entries))
            })
            .collect()
    }

    /// Removes the whole log, and nothing else of the storage.
    pub fn clear(&mut self) {
        for key in self.day_keys() {
            self.storage.remove(&key);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;

    /// A storage with room for `capacity` bytes of keys and values.
    #[derive(Default)]
    struct Memory {
        values: BTreeMap<String, String>,
        capacity: Option<usize>,
    }

    impl Memory {
        fn with_capacity(capacity: usize) -> Self {
            Self {
                values: BTreeMap::new(),
                capacity: Some(capacity),
            }
        }

        fn used(&self) -> usize {
            self.values.iter().map(|(key, value)| key.len() + value.len()).sum()
        }
    }

    impl Storage for &mut Memory {
        fn keys(&self) -> Vec<String> {
            self.values.keys().cloned().collect()
        }

        fn get(&self, key: &str) -> Option<String> {
            self.values.get(key).cloned()
        }

        fn set(&mut self, key: &str, value: &str) -> Result<(), String> {
            let freed = self.values.get(key).map_or(0, |old| key.len() + old.len());
            let used = self.used() - freed + key.len() + value.len();
            if self.capacity.is_some_and(|capacity| used > capacity) {
                return Err("QuotaExceededError".into());
            }
            self.values.insert(key.to_owned(), value.to_owned());
            Ok(())
        }

        fn remove(&mut self, key: &str) {
            self.values.remove(key);
        }
    }

    fn entry(text: &str) -> Entry {
        Entry::new(Kind::Info, text, 0.0, None)
    }

    fn texts(log: &Log<&mut Memory>) -> Vec<(String, Vec<String>)> {
        log.days()
            .into_iter()
            .map(|(day, entries)| (day, entries.into_iter().map(|entry| entry.text).collect()))
            .collect()
    }

    #[test]
    fn log_is_grouped_by_days_the_newest_first() {
        let mut memory = Memory::default();
        let mut log = Log::new(&mut memory);

        log.add("2026-12-20", entry("a")).unwrap();
        log.add("2026-12-21", entry("b")).unwrap();
        log.add("2026-12-21", Entry::new(Kind::Error, "c", 5.0, Some("echo")))
            .unwrap();

        let days = log.days();
        assert_eq!(days.len(), 2);
        assert_eq!(days[0].0, "2026-12-21");
        assert_eq!(days[0].1[0], Entry {
            kind: Kind::Error,
            text: "c".into(),
            at: 5.0,
            lapp: Some("echo".into()),
            truncated: false,
        });
        assert_eq!(texts(&log), [
            ("2026-12-21".to_owned(), vec!["c".to_owned(), "b".into()]),
            ("2026-12-20".to_owned(), vec!["a".to_owned()])
        ]);
    }

    #[test]
    fn clearing_removes_only_the_log() {
        let mut memory = Memory::default();
        memory.values.insert("color-scheme".into(), "dark".into());
        let mut log = Log::new(&mut memory);
        log.add("2026-12-20", entry("a")).unwrap();
        log.add("2026-12-21", entry("b")).unwrap();

        log.clear();
        assert!(log.days().is_empty());
        assert_eq!(memory.values.len(), 1);
        assert_eq!(memory.values["color-scheme"], "dark");
    }

    #[test]
    fn long_text_is_cut_at_a_character() {
        let text = "ж".repeat(TEXT_LIMIT);
        let entry = entry(&text);
        assert!(entry.truncated);
        assert_eq!(entry.text.len(), TEXT_LIMIT);
        assert!(text.starts_with(&entry.text));

        let odd = format!("a{text}");
        let entry = Entry::new(Kind::Info, &odd, 0.0, None);
        assert_eq!(entry.text.len(), TEXT_LIMIT - 1);

        assert!(!Entry::new(Kind::Info, "short", 0.0, None).truncated);
    }

    #[test]
    fn oldest_entries_go_over_the_limit() {
        let mut memory = Memory::default();
        let mut log = Log::new(&mut memory);
        for day in ["2026-12-18", "2026-12-19"] {
            for number in 0..10 {
                log.add(day, entry(&format!("{day} {number}"))).unwrap();
            }
        }
        for number in 0..LIMIT - 5 {
            log.add("2026-12-20", entry(&number.to_string())).unwrap();
        }

        // The first day is gone whole, the second has lost its oldest half.
        let days = texts(&log);
        assert_eq!(days.iter().map(|(_, entries)| entries.len()).sum::<usize>(), LIMIT);
        assert_eq!(days.len(), 2);
        assert_eq!(days[1].0, "2026-12-19");
        assert_eq!(days[1].1, [
            "2026-12-19 9",
            "2026-12-19 8",
            "2026-12-19 7",
            "2026-12-19 6",
            "2026-12-19 5"
        ]);

        // Within one day too.
        log.clear();
        for number in 0..LIMIT + 3 {
            log.add("2026-12-21", entry(&number.to_string())).unwrap();
        }
        let days = texts(&log);
        assert_eq!(days[0].1.len(), LIMIT);
        assert_eq!(days[0].1[0], (LIMIT + 2).to_string());
        assert_eq!(days[0].1[LIMIT - 1], "3");
    }

    #[test]
    fn oldest_days_go_when_the_storage_is_full() {
        let mut memory = Memory::with_capacity(700);
        memory.values.insert("color-scheme".into(), "dark".into());
        let mut log = Log::new(&mut memory);
        let text = "x".repeat(150);

        for day in ["2026-12-18", "2026-12-19", "2026-12-20"] {
            log.add(day, entry(&format!("{day} {text}"))).unwrap();
        }
        // No room for the fourth: the oldest day gives it.
        log.add("2026-12-21", entry(&format!("2026-12-21 {text}"))).unwrap();

        let days: Vec<_> = log.days().into_iter().map(|(day, _)| day).collect();
        assert_eq!(days, ["2026-12-21", "2026-12-20", "2026-12-19"]);
        assert_eq!(memory.values["color-scheme"], "dark");
    }

    #[test]
    fn oldest_entries_of_the_day_go_when_it_is_the_only_one() {
        let mut memory = Memory::with_capacity(700);
        let mut log = Log::new(&mut memory);
        let text = "x".repeat(150);

        for number in 0..6 {
            log.add("2026-12-21", entry(&format!("{number} {text}"))).unwrap();
        }

        let days = texts(&log);
        let kept: Vec<_> = days[0].1.iter().map(|text| &text[..1]).collect();
        assert_eq!(kept.first(), Some(&"5"));
        assert!(kept.len() < 6 && kept.len() >= 2, "{kept:?}");
        assert!(kept.windows(2).all(|pair| pair[0] > pair[1]), "{kept:?}");
    }

    #[test]
    fn entry_that_does_not_fit_alone_is_not_kept() {
        let mut memory = Memory::with_capacity(300);
        memory.values.insert("color-scheme".into(), "dark".into());
        let mut log = Log::new(&mut memory);
        log.add("2026-12-20", entry("old")).unwrap();
        log.add("2026-12-21", entry("kept")).unwrap();

        assert!(log.add("2026-12-21", entry(&"x".repeat(1000))).is_err());

        // The day keeps what it had; the older day was given up for the try.
        assert_eq!(texts(&log), [("2026-12-21".to_owned(), vec!["kept".to_owned()])]);
        assert_eq!(memory.values["color-scheme"], "dark");

        // The log goes on.
        let mut log = Log::new(&mut memory);
        log.add("2026-12-21", entry("next")).unwrap();
        assert_eq!(texts(&log)[0].1, ["next", "kept"]);
    }

    #[test]
    fn spoiled_day_is_empty() {
        let mut memory = Memory::default();
        memory
            .values
            .insert(format!("{KEY_PREFIX}2026-12-20"), "not json".into());
        memory
            .values
            .insert(format!("{KEY_PREFIX}2026-12-21"), r#"{"a":1}"#.into());
        let mut log = Log::new(&mut memory);

        assert!(log.days().is_empty());

        log.add("2026-12-21", entry("new")).unwrap();
        assert_eq!(texts(&log), [("2026-12-21".to_owned(), vec!["new".to_owned()])]);
    }
}
