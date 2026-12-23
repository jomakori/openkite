//! Per-object usage history for the inspector's metric charts.
//!
//! The server owns the series so a chart can show the window the reader picked: a browser
//! tab only observes the handful of samples it happened to fetch since it opened and loses
//! even those when the panel closes.

use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};

use openkite_ui::inspector::Range;
use openkite_ui::metrics::SAMPLE_CAP;

/// How long a sample stays plottable and an unseen object's series is kept.
pub const RETENTION_SECS: i64 = 24 * 60 * 60;

/// Minimum wall-clock gap between two automatic prunes driven by [`MetricHistory::record`].
pub const PRUNE_INTERVAL_SECS: i64 = 60;

/// One reading at a wall-clock second.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Sample {
    pub at: i64,
    pub pct: u8,
}

/// Identifies one metric of one object.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct MetricKey {
    pub kind: String,
    /// `None` for a cluster-scoped object.
    pub namespace: Option<String>,
    pub name: String,
    pub label: String,
}

impl MetricKey {
    pub fn pod(namespace: &str, name: &str, label: &str) -> Self {
        MetricKey {
            kind: "pods".to_owned(),
            namespace: Some(namespace.to_owned()),
            name: name.to_owned(),
            label: label.to_owned(),
        }
    }

    pub fn object(kind: &str, namespace: Option<&str>, name: &str, label: &str) -> Self {
        MetricKey {
            kind: kind.to_owned(),
            namespace: namespace.map(str::to_owned),
            name: name.to_owned(),
            label: label.to_owned(),
        }
    }

    /// Aggregate cluster usage as a share of node allocatable.
    pub fn cluster(label: &str) -> Self {
        MetricKey::object("cluster", None, "summary", label)
    }

    /// Aggregate namespace usage as a share of active pod requests.
    pub fn namespace_summary(namespace: &str, label: &str) -> Self {
        MetricKey::object("namespaces", Some(namespace), "summary", label)
    }
}

#[derive(Debug)]
struct Entry {
    samples: Vec<Sample>,
    last_seen: i64,
    /// True while `samples` is in non-decreasing `at` order, which lets `prune` drop an
    /// expired prefix with `partition_point` + `drain` instead of scanning every sample.
    ascending: bool,
}

impl Entry {
    fn new(at: i64) -> Self {
        Entry {
            samples: Vec::new(),
            last_seen: at,
            ascending: true,
        }
    }
}

/// Timestamped series keyed by object and metric label.
#[derive(Debug, Default)]
pub struct MetricHistory {
    entries: HashMap<MetricKey, Entry>,
    last_prune: Option<i64>,
}

impl MetricHistory {
    /// Appends one reading. A second reading in the same tick replaces the first instead of
    /// doubling that point on the line. Anything older than the retention window or an object
    /// unseen for a whole day is dropped by a prune that runs at most once per
    /// [`PRUNE_INTERVAL_SECS`], not on every reading.
    pub fn record(&mut self, key: &MetricKey, pct: u8, at: i64) {
        let due = match self.last_prune {
            Some(last) => at - last >= PRUNE_INTERVAL_SECS,
            None => true,
        };
        if due {
            self.prune(at);
        }
        let entry = self
            .entries
            .entry(key.clone())
            .or_insert_with(|| Entry::new(at));
        entry.last_seen = entry.last_seen.max(at);
        match entry.samples.last_mut() {
            Some(last) if last.at == at => last.pct = pct,
            Some(last) => {
                if at < last.at {
                    entry.ascending = false;
                }
                entry.samples.push(Sample { at, pct });
            }
            None => entry.samples.push(Sample { at, pct }),
        }
    }

    /// Drops keys unseen for more than [`RETENTION_SECS`] and samples that fell out of that
    /// window, relative to `now`.
    pub fn prune(&mut self, now: i64) {
        self.last_prune = Some(now);
        let cutoff = now - RETENTION_SECS;
        self.entries.retain(|_, entry| entry.last_seen >= cutoff);
        for entry in self.entries.values_mut() {
            if entry.ascending {
                let cut = entry.samples.partition_point(|sample| sample.at < cutoff);
                entry.samples.drain(..cut);
            } else {
                entry.samples.retain(|sample| sample.at >= cutoff);
            }
        }
    }

    /// Every reading of `key` inside `range`, oldest first, before downsampling.
    fn in_range(&self, key: &MetricKey, range: Range, now: i64) -> Vec<Sample> {
        let since = now - range.window().as_secs() as i64;
        let mut in_range: Vec<Sample> = self
            .entries
            .get(key)
            .map(|entry| {
                entry
                    .samples
                    .iter()
                    .filter(|sample| sample.at >= since && sample.at <= now)
                    .copied()
                    .collect()
            })
            .unwrap_or_default();
        in_range.sort_by_key(|sample| sample.at);
        in_range
    }

    /// The readings of `key` inside `range`, oldest first, downsampled to at most
    /// [`SAMPLE_CAP`] points by bucket mean.
    pub fn samples(&self, key: &MetricKey, range: Range, now: i64) -> Vec<Sample> {
        downsample(self.in_range(key, range, now))
    }

    /// Mean percentage reading inside `range`, for tests that inspect the aggregate.
    #[cfg(test)]
    pub fn aggregate(&self, key: &MetricKey, range: Range, now: i64) -> Option<u8> {
        aggregate_of(&self.in_range(key, range, now), range, now)
    }
}

/// Mean of the readings in a window, when at least two readings span 90% of the
/// window and the newest reading is no older than the remaining 10%. A handful of
/// recent samples therefore cannot masquerade as an hour or a day of history.
fn aggregate_of(samples: &[Sample], range: Range, now: i64) -> Option<u8> {
    if samples.len() < 2 {
        return None;
    }
    let (first, last) = (samples.first()?, samples.last()?);
    let secs = range.window().as_secs() as i64;
    if (last.at - first.at) * 10 < secs * 9 || now - last.at > secs / 10 {
        return None;
    }
    let sum: usize = samples.iter().map(|sample| usize::from(sample.pct)).sum();
    Some(((sum + samples.len() / 2) / samples.len()) as u8)
}

/// Averages contiguous buckets down to [`SAMPLE_CAP`] points. The first and last timestamps
/// are kept verbatim so the plotted series spans the same window the samples did.
fn downsample(samples: Vec<Sample>) -> Vec<Sample> {
    let len = samples.len();
    if len <= SAMPLE_CAP {
        return samples;
    }
    (0..SAMPLE_CAP)
        .map(|bucket| {
            let start = bucket * len / SAMPLE_CAP;
            let end = ((bucket + 1) * len / SAMPLE_CAP).max(start + 1);
            let slice = &samples[start..end];
            let sum: usize = slice.iter().map(|sample| usize::from(sample.pct)).sum();
            let pct = ((sum + slice.len() / 2) / slice.len()) as u8;
            let at = if bucket == 0 {
                slice[0].at
            } else if bucket + 1 == SAMPLE_CAP {
                slice[slice.len() - 1].at
            } else {
                (slice[0].at + slice[slice.len() - 1].at) / 2
            };
            Sample { at, pct }
        })
        .collect()
}

static HISTORY: LazyLock<Mutex<MetricHistory>> =
    LazyLock::new(|| Mutex::new(MetricHistory::default()));

fn history() -> std::sync::MutexGuard<'static, MetricHistory> {
    HISTORY
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Records a sample in the process-wide history.
pub fn record(key: &MetricKey, pct: u8, at: i64) {
    history().record(key, pct, at);
}

/// The process-wide series for `key` inside `range`, oldest first.
pub fn series(key: &MetricKey, range: Range, now: i64) -> Vec<u8> {
    history()
        .samples(key, range, now)
        .into_iter()
        .map(|sample| sample.pct)
        .collect()
}

/// The process-wide series for `key` in `range` plus its mean percentage when the
/// stored history covers enough of the window to stand for it. A window without that
/// coverage yields no samples, so a partial run cannot be drawn as the full range.
pub fn window(key: &MetricKey, range: Range, now: i64) -> (Option<u8>, Vec<u8>) {
    let history = history();
    let samples = history.in_range(key, range, now);
    let Some(aggregate) = aggregate_of(&samples, range, now) else {
        return (None, Vec::new());
    };
    let series = downsample(samples)
        .into_iter()
        .map(|sample| sample.pct)
        .collect();
    (Some(aggregate), series)
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_800_000_000;

    fn key(label: &str) -> MetricKey {
        MetricKey::pod("prod", "api", label)
    }

    /// Seeds 24 hours of 15-second readings, oldest first.
    fn seeded_day() -> (MetricHistory, MetricKey) {
        let mut history = MetricHistory::default();
        let cpu = key("CPU");
        for step in 0..=5760i64 {
            let at = NOW - RETENTION_SECS + step * 15;
            history.record(&cpu, (step % 100) as u8, at);
        }
        (history, cpu)
    }

    #[test]
    fn a_seeded_day_spans_a_day_and_fifteen_minutes_spans_fifteen_minutes() {
        let (history, cpu) = seeded_day();

        let day = history.samples(&cpu, Range::OneDay, NOW);
        assert_eq!(day.len(), SAMPLE_CAP, "downsampled to the cap");
        assert_eq!(day[0].at, NOW - RETENTION_SECS, "starts 24h back");
        assert_eq!(day[day.len() - 1].at, NOW, "ends at now");
        assert_eq!(day[day.len() - 1].at - day[0].at, RETENTION_SECS);

        let short = history.samples(&cpu, Range::FifteenMinutes, NOW);
        assert!(short.len() <= SAMPLE_CAP);
        assert_eq!(short[0].at, NOW - 900, "no older than the 15m window");
        assert_eq!(short[short.len() - 1].at, NOW);
        assert_eq!(short[short.len() - 1].at - short[0].at, 900);
    }

    #[test]
    fn an_object_unseen_for_a_day_is_pruned() {
        let mut history = MetricHistory::default();
        let gone = MetricKey::pod("prod", "gone", "CPU");
        let live = key("CPU");
        history.record(&gone, 10, NOW - RETENTION_SECS - 10);
        history.record(&live, 20, NOW - RETENTION_SECS + 5);
        assert_eq!(
            history.entries.len(),
            2,
            "within the cadence, record has not pruned"
        );
        history.prune(NOW);
        assert_eq!(history.entries.len(), 1);
        assert!(history.samples(&gone, Range::OneDay, NOW).is_empty());
        assert_eq!(history.samples(&live, Range::OneDay, NOW).len(), 1);
    }

    #[test]
    fn record_does_not_prune_within_the_cadence() {
        let mut history = MetricHistory::default();
        let stale = MetricKey::pod("prod", "gone", "CPU");
        let live = key("CPU");
        history.record(&live, 20, NOW);
        history.record(&stale, 10, NOW - RETENTION_SECS);
        history.record(&live, 20, NOW + PRUNE_INTERVAL_SECS - 1);
        assert_eq!(
            history.entries.len(),
            2,
            "no prune before the cadence elapses"
        );
        history.record(&live, 30, NOW + PRUNE_INTERVAL_SECS);
        assert_eq!(history.entries.len(), 1, "pruned once the cadence elapses");
        assert!(!history.entries.contains_key(&stale));
    }

    #[test]
    fn out_of_order_readings_still_drop_expired_samples_on_prune() {
        let mut history = MetricHistory::default();
        let cpu = key("CPU");
        history.record(&cpu, 1, NOW);
        history.record(&cpu, 2, NOW - RETENTION_SECS - 10);
        history.prune(NOW);
        let samples = history.samples(&cpu, Range::OneDay, NOW);
        assert_eq!(samples.len(), 1);
        assert_eq!(samples[0].at, NOW);
        assert!(!history.entries[&cpu].ascending);
    }

    #[test]
    fn a_second_reading_in_the_same_tick_replaces_the_first() {
        let mut history = MetricHistory::default();
        let cpu = key("CPU");
        history.record(&cpu, 10, NOW);
        history.record(&cpu, 40, NOW);
        let samples = history.samples(&cpu, Range::OneHour, NOW);
        assert_eq!(samples.len(), 1);
        assert_eq!(samples[0].pct, 40);
    }
}
