//! Public GameBanana counters. Retain the observations locally, never infer growth
//! from an item's age or lifetime popularity. Only compare matching listing IDs.
use super::*;
use anyhow::{Context as _, Result, ensure};
use serde::{Deserialize, Serialize};
use std::path::Path;
use std::sync::Mutex;
use std::thread;

pub(super) const INTERVAL: u64 = 20 * 60;
const MIN_INTERVAL: u64 = 10 * 60;
const DAY: u64 = 86_400;
const TOP: u64 = 40;
const MAX_TRACKED: usize = 420;
const SORTS: [StoreSort; 5] = [
    StoreSort::Downloads,
    StoreSort::Viewed,
    StoreSort::Liked,
    StoreSort::Newest,
    StoreSort::Updated,
];
static SAMPLING: Mutex<()> = Mutex::new(());

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub(super) struct Observation {
    pub at: u64,
    pub totals: [Option<u64>; 4],
    pub positions: [u16; 3],
}
#[derive(Clone, Serialize, Deserialize)]
pub(super) struct Entry {
    pub listing: Listing,
    pub author: u64,
    pub category: u64,
    pub category_name: String,
    pub created: u64,
    pub activity: u64,
    pub stats: Observation,
}
#[derive(Default, Serialize, Deserialize)]
pub(super) struct Cache {
    pub sampled: u64,
    pub cards: Vec<Entry>,
    pub points: BTreeMap<u64, Vec<Observation>>,
    pub partial: bool,
    #[serde(skip)]
    pub offline: bool,
}
impl Cache {
    fn load(path: &Path) -> Self {
        fs::metadata(path)
            .ok()
            .filter(|m| m.len() < 16_000_000)
            .and_then(|_| fs::read(path).ok())
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default()
    }
    fn record(&mut self, mut entries: Vec<Entry>, now: u64) {
        for e in &mut entries {
            let points = self.points.entry(e.listing.id).or_default();
            if points.last().is_some_and(|s| s.at > now) {
                points.clear()
            }
            if let Some(last) = points.last()
                && now.saturating_sub(last.at) < MIN_INTERVAL
            {
                // Manual refreshes should not continuously erase the first baseline.
                continue;
            }
            points.push(e.stats.clone());
        }
        self.points.retain(|_, points| {
            points.retain(|s| now.saturating_sub(s.at) <= DAY * 3);
            !points.is_empty()
        });
        self.cards = entries;
        self.sampled = now;
    }
}

#[derive(Clone, Copy)]
pub(super) struct Source {
    pub category: u64,
    pub author: Option<u64>,
    pub sort: StoreSort,
    pub page: usize,
    pub count: u64,
}
impl Source {
    pub fn new(sort: StoreSort) -> Self {
        Self {
            category: 0,
            author: None,
            sort,
            page: 1,
            count: TOP,
        }
    }
}
pub(super) fn read_source(source: Source) -> Result<(Vec<Entry>, bool)> {
    let raw = store::index(
        source.category,
        source.author,
        "",
        source.page,
        source.sort,
        source.count,
    )?;
    let records = raw["_aRecords"]
        .as_array()
        .context("Missing GameBanana list")?;
    let more = raw["_aMetadata"]["_nRecordCount"]
        .as_u64()
        .map_or(records.len() >= source.count as usize, |n| {
            n > source.count * source.page as u64
        });
    let at = now_s();
    let entries = records
        .iter()
        .enumerate()
        .filter_map(|(i, r)| {
            if r["_aGame"]["_idRow"] != 19567
                || r["_bIsObsolete"] == true
                || r["_bHasFiles"] == false
            {
                return None;
            }
            let mut listing = store::listing(r)?;
            if listing.id == 0 || listing.name.trim().is_empty() {
                return None;
            }
            let created = r["_tsDateAdded"].as_u64().unwrap_or_default();
            let activity = r["_tsDateUpdated"]
                .as_u64()
                .unwrap_or_default()
                .max(created);
            let mut positions = [0; 3];
            if source.category == 0
                && source.author.is_none()
                && source.page == 1
                && let Some(k) = SORTS[..3].iter().position(|&s| s == source.sort)
            {
                positions[k] = (i + 1) as u16
            }
            if listing.updated == 0 {
                listing.updated = created
            }
            Some(Entry {
                author: store::submitter(r).unwrap_or_default(),
                category: source.category,
                category_name: String::new(),
                created,
                activity,
                stats: Observation {
                    at,
                    totals: [
                        None,
                        r["_nViewCount"].as_u64(),
                        r["_nLikeCount"].as_u64(),
                        r["_nPostCount"].as_u64(),
                    ],
                    positions,
                },
                listing,
            })
        })
        .collect();
    Ok((entries, more))
}

// Keep only a handful of requests in flight, even when following many creators.
pub(super) fn parallel<T: Sync, R: Send>(tasks: &[T], work: impl Fn(&T) -> R + Sync) -> Vec<R> {
    let mut out = Vec::new();
    for group in tasks.chunks(4) {
        thread::scope(|scope| {
            let work = &work;
            let workers = group
                .iter()
                .map(|t| scope.spawn(move || work(t)))
                .collect::<Vec<_>>();
            for worker in workers {
                if let Ok(rows) = worker.join() {
                    out.push(rows)
                }
            }
        });
    }
    out
}
pub(super) fn candidates(sources: &[Source]) -> (Vec<Entry>, bool, usize) {
    let mut unique = BTreeMap::<u64, Entry>::new();
    let mut more = false;
    let mut ok = 0;
    for (rows, has_more) in parallel(sources, |s| read_source(*s)).into_iter().flatten() {
        ok += 1;
        more |= has_more;
        for row in rows {
            if let Some(existing) = unique.get_mut(&row.listing.id) {
                for (rank, new) in existing.stats.positions.iter_mut().zip(row.stats.positions) {
                    *rank = (*rank).max(new)
                }
            } else {
                unique.insert(row.listing.id, row);
            }
        }
    }
    (unique.into_values().collect(), more, ok)
}
fn totals(ids: &[u64]) -> Result<Vec<serde_json::Value>> {
    let query = ids.iter().map(u64::to_string).collect::<Vec<_>>().join(",");
    let rows:Vec<serde_json::Value>=store::client().get("https://gamebanana.com/apiv11/Mod/Multi")
        .query(&[("_csvRowIds",query.as_str()),("_csvProperties","_idRow,_nDownloadCount,_nViewCount,_nLikeCount,_nPostCount,_aCategory,_aFiles,_aGame")])
        .timeout(Duration::from_secs(12)).send()?.error_for_status()?.json()?;
    Ok(rows)
}
pub(super) fn enrich(entries: &mut [Entry]) -> usize {
    let ids = entries.iter().map(|e| e.listing.id).collect::<Vec<_>>();
    let groups = ids.chunks(30).collect::<Vec<_>>();
    let mut index: BTreeMap<_, _> = entries.iter_mut().map(|e| (e.listing.id, e)).collect();
    let mut count = 0;
    for row in parallel(&groups, |ids| totals(ids))
        .into_iter()
        .flatten()
        .flatten()
    {
        if row["_aGame"]["_idRow"] != 19567 {
            continue;
        }
        let Some(id) = row["_idRow"].as_u64() else {
            continue;
        };
        let Some(e) = index.remove(&id) else { continue };
        count += 1;
        for (i, key) in [
            "_nDownloadCount",
            "_nViewCount",
            "_nLikeCount",
            "_nPostCount",
        ]
        .into_iter()
        .enumerate()
        {
            if let Some(n) = row[key].as_u64() {
                e.stats.totals[i] = Some(n)
            }
        }
        if let Some(n) = e.stats.totals[2] {
            e.listing.likes = n
        }
        e.category = row["_aCategory"]["_idRow"].as_u64().unwrap_or(e.category);
        e.category_name = row["_aCategory"]["_sName"]
            .as_str()
            .unwrap_or_default()
            .into();
        if row["_aFiles"].is_array() {
            e.listing.set_files(&store::archive_choices(&row))
        }
    }
    count
}
pub(super) fn sample(force: bool) -> Result<Cache> {
    let _guard = SAMPLING.lock().unwrap_or_else(|e| e.into_inner());
    let path = home().join("Feed").join("charts-v1.json");
    let mut cache = Cache::load(&path);
    let now = now_s();
    let ttl = if force {
        60
    } else if cache.partial {
        300
    } else {
        INTERVAL
    };
    if !cache.cards.is_empty() && now >= cache.sampled && now - cache.sampled < ttl {
        return Ok(cache);
    }
    let (fresh, _, ok) = candidates(&SORTS.map(Source::new));
    if fresh.is_empty() {
        ensure!(
            !cache.cards.is_empty() && now.saturating_sub(cache.sampled) < DAY * 2,
            "Could not reach GameBanana. Retry to load your feed."
        );
        cache.offline = true;
        return Ok(cache);
    }
    let mut entries = fresh;
    let seen: BTreeSet<_> = entries.iter().map(|e| e.listing.id).collect();
    // Keep measuring new releases after they roll off the front page.
    cache.cards.sort_by_key(|e| std::cmp::Reverse(e.activity));
    for mut prev in std::mem::take(&mut cache.cards) {
        if entries.len() >= MAX_TRACKED {
            break;
        }
        if seen.contains(&prev.listing.id) || now.saturating_sub(prev.activity) > DAY * 2 {
            continue;
        }
        prev.stats = Observation {
            at: now,
            ..Default::default()
        };
        entries.push(prev);
    }
    let ready = enrich(&mut entries);
    cache.partial = ok < SORTS.len() || ready < entries.len();
    entries.retain(|e| seen.contains(&e.listing.id) || e.stats.totals.iter().any(Option::is_some));
    cache.record(entries, now);
    fs::create_dir_all(path.parent().unwrap())?;
    library::atomic(&path, &serde_json::to_vec(&cache)?)?;
    Ok(cache)
}

#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Change {
    pub gains: [u64; 4],
    pub ranks: [i32; 3],
    pub seconds: u64,
    pub score: f64,
    pub acceleration: f64,
    pub metric_scores: [f64; 4],
}
fn diff(older: &Observation, newer: &Observation) -> [u64; 4] {
    std::array::from_fn(|i| match (older.totals[i], newer.totals[i]) {
        (Some(a), Some(b)) => b.saturating_sub(a),
        _ => 0,
    })
}
fn rate(gains: [u64; 4], seconds: u64) -> f64 {
    let hours = seconds as f64 / 3600.;
    let score = gains
        .into_iter()
        .zip([1., 0.035, 3., 1.4])
        .map(|(n, w)| n as f64 * w)
        .sum::<f64>();
    (score / (hours + 0.6)).ln_1p()
}
pub(super) fn movement(now: &Observation, history: &[Observation]) -> Change {
    // Prefer a six-hour window, with a shorter one during warm-up.
    let Some(prev) = history
        .iter()
        .filter(|p| (MIN_INTERVAL..=DAY).contains(&now.at.saturating_sub(p.at)))
        .min_by_key(|p| now.at.saturating_sub(p.at).abs_diff(6 * 3600))
    else {
        return Change::default();
    };
    let seconds = now.at - prev.at;
    let gains = diff(prev, now);
    let ranks = std::array::from_fn(|i| match (prev.positions[i], now.positions[i]) {
        (p, n) if p > 0 && n > 0 => p as i32 - n as i32,
        _ => 0,
    });
    // Separate the visible measurement window from short-term velocity.
    // Compare the last hour to the previous hour only for counters present
    // at all three boundaries. Missing data should never look like a spike.
    let short = history
        .iter()
        .filter(|p| (MIN_INTERVAL..=seconds).contains(&now.at.saturating_sub(p.at)))
        .min_by_key(|p| now.at.saturating_sub(p.at).abs_diff(3600))
        .unwrap_or(prev);
    let elapsed = now.at - short.at;
    let recent = diff(short, now);
    let valid = |i: usize| {
        short.totals[i].is_some()
            && prev.totals[i].is_some()
            && now.totals[i].is_some()
            && gains[i] > 0
    };
    let recent = std::array::from_fn(|i| if valid(i) { recent[i].min(gains[i]) } else { 0 });
    let current = 0.4 * rate(gains, seconds) + 0.6 * rate(recent, elapsed);
    let acceleration = history
        .iter()
        .filter(|p| (elapsed * 2 / 3..=elapsed * 3 / 2).contains(&short.at.saturating_sub(p.at)))
        .min_by_key(|p| short.at.saturating_sub(p.at).abs_diff(elapsed))
        .map_or(0., |p| {
            let older = diff(p, short);
            let comparable =
                std::array::from_fn(|i| if p.totals[i].is_some() { recent[i] } else { 0 });
            (rate(comparable, elapsed) - rate(older, short.at - p.at)).clamp(0., 1.8)
        });
    let metric_scores = std::array::from_fn(|i| {
        let climb = ranks.get(i).copied().unwrap_or_default().max(0);
        0.4 * (gains[i] as f64 / (seconds as f64 / 3600. + 0.6)).ln_1p()
            + 0.6 * (recent[i] as f64 / (elapsed as f64 / 3600. + 0.6)).ln_1p()
            + 0.65 * (climb as f64).ln_1p()
    });
    let climb = ranks
        .iter()
        .map(|v| (*v).max(0) as f64)
        .sum::<f64>()
        .ln_1p();
    Change {
        seconds,
        gains,
        ranks,
        metric_scores,
        score: current + 0.65 * climb + 0.55 * acceleration,
        acceleration,
    }
}

#[cfg(test)]
mod tests {
    use super::{Observation, movement};
    fn sample(at: u64, n: u64) -> Observation {
        Observation {
            at,
            totals: [Some(n), None, None, None],
            positions: [20, 0, 0],
        }
    }
    #[test]
    fn rise_needs_elapsed_time_and_never_uses_lifetime_totals() {
        let a = sample(100, 5_000_000);
        assert_eq!(movement(&a, &[]).score, 0.);
        assert_eq!(movement(&sample(201, 6_000_000), &[a.clone()]).score, 0.);
        assert_eq!(movement(&sample(3700, 9), &[a.clone()]).score, 0.);
        assert_eq!(movement(&sample(90000, 7_000_000), &[a]).score, 0.);
    }
    #[test]
    fn a_fresh_burst_beats_equal_growth_that_stalled() {
        let now = sample(21600, 1100);
        let fresh = movement(
            &now,
            &[sample(0, 1000), sample(14400, 1001), sample(18000, 1002)],
        );
        let stalled = movement(
            &now,
            &[sample(0, 1000), sample(14400, 1099), sample(18000, 1100)],
        );
        assert_eq!(fresh.gains, stalled.gains);
        assert!(fresh.score > stalled.score && fresh.metric_scores[0] > stalled.metric_scores[0]);
        assert_eq!(fresh.metric_scores[1], 0.);
    }
    #[test]
    fn counters_not_collected_in_the_earlier_sample_do_not_accelerate() {
        let mut start = sample(0, 12);
        start.totals[0] = None;
        let change = movement(&sample(7200, 75), &[start, sample(3600, 25)]);
        assert_eq!(change.acceleration, 0.);
        assert_eq!(change.score, 0.);
    }
    #[test]
    fn acceleration_and_chart_climbs_count_once() {
        let mut c = sample(7200, 75);
        c.positions = [16, 1, 0];
        c.totals[1] = Some(99999);
        let delta = movement(&c, &[sample(0, 20), sample(3600, 25), c.clone()]);
        assert_eq!(delta.seconds, 7200);
        assert_eq!(delta.gains, [55, 0, 0, 0]);
        assert_eq!(delta.ranks, [4, 0, 0]);
        assert!(delta.acceleration > 0. && delta.score > movement(&c, &[sample(3600, 25)]).score)
    }
}
