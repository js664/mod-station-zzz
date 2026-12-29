//! Local, explainable reranking. No profile of page views or dwell time.
use super::*;
use signals::{Change, Entry, Source};
use std::cmp::Reverse;

#[derive(Default)]
pub(super) struct Taste {
    characters: BTreeMap<u64, f64>,
    authors: BTreeMap<String, f64>,
    follows: BTreeSet<u64>,
}
impl Taste {
    pub fn following(s: &collection::Settings) -> Self {
        Self {
            follows: s.following.keys().copied().collect(),
            ..Default::default()
        }
    }
    pub fn from_library(
        settings: &collection::Settings,
        agents: &[(String, u64)],
        downloads: &[(String, String, u64)],
        pool: &[Entry],
    ) -> Self {
        let ids: BTreeMap<_, _> = agents
            .iter()
            .map(|(name, id)| (name.to_lowercase(), *id))
            .collect();
        let mut t = Self {
            follows: settings.following.keys().copied().collect(),
            ..Default::default()
        };
        let mut seen = BTreeSet::new();
        let history: Vec<String> = fs::read(home().join("recent-outfits.json"))
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        let recent = history.into_iter().take(24).collect::<BTreeSet<_>>();
        let mut add = |name: &str, by: &str, value: f64| {
            if let Some(id) = ids.get(&name.to_lowercase()) {
                *t.characters.entry(*id).or_default() += value
            }
            if !by.trim().is_empty() {
                *t.authors.entry(by.to_lowercase()).or_default() += value
            }
        };
        for name in &settings.agents {
            add(name, "", 6.)
        }
        for path in collection::folders().unwrap_or_default() {
            let key = collection::key(&path);
            let receipt = updates::source(&path);
            let mut weight = if receipt.as_ref().is_some_and(|s| seen.insert(s.listing.id)) {
                1.
            } else {
                0.
            };
            if settings.favorites.contains(&key) {
                weight += 5.
            }
            if collection::active(&path) {
                weight += 3.
            } else if recent.contains(&key) {
                weight += 1.
            }
            if weight > 0. {
                add(
                    key.split('/').next().unwrap_or_default(),
                    receipt.as_ref().map_or("", |s| &s.listing.by),
                    weight,
                );
            }
        }
        for (name, by, id) in downloads {
            if seen.insert(*id) {
                add(name, by, 1.)
            }
        }
        for bookmark in &settings.bookmarks {
            add("", &bookmark.by, 4.);
        }
        for bookmark in &settings.bookmarks {
            if let Some(e) = pool
                .iter()
                .find(|e| e.listing.id == bookmark.id && e.category != 0)
            {
                *t.characters.entry(e.category).or_default() += 3.;
            }
        }
        t
    }
    pub fn sources(&self, page: usize) -> Vec<Source> {
        let mut top = self.characters.iter().collect::<Vec<_>>();
        top.sort_by(|a, b| b.1.total_cmp(a.1));
        let base = Source {
            page,
            count: 16,
            ..Source::new(StoreSort::Newest)
        };
        let mut extra = top
            .into_iter()
            .take(3)
            .map(|(&category, _)| Source { category, ..base })
            .collect::<Vec<_>>();
        // Rotate the personalized sources daily when following more than six accounts.
        let skip = (now_s() as usize / 86400 * 6) % self.follows.len().max(1);
        for &id in self
            .follows
            .iter()
            .cycle()
            .skip(skip)
            .take(self.follows.len().min(6))
        {
            extra.push(Source {
                author: Some(id),
                count: 8,
                ..base
            })
        }
        if page > 1 {
            for sort in [StoreSort::Newest, StoreSort::Updated] {
                extra.push(Source {
                    page,
                    ..Source::new(sort)
                })
            }
        }
        extra
    }
}
const METRICS: [&str; 4] = ["downloads", "views", "likes", "comments"];
pub(super) struct Pick {
    pub entry: Entry,
    pub tile: Tile,
    score: f64,
    familiar: bool,
}
fn score(t: &Taste, e: Entry, c: Change, now: u64, mode: Mode) -> Option<Pick> {
    let id = e.author;
    let followed = t.follows.contains(&id);
    let agent = t.characters.get(&e.category).copied().unwrap_or_default();
    let creator = t
        .authors
        .get(&e.listing.by.to_lowercase())
        .copied()
        .unwrap_or_default();
    let familiar = followed || agent > 0. || creator > 0.;
    let age = now.saturating_sub(e.activity) as f64 / 86400.;
    let fresh = 1. / (1. + age / 5.);
    let quality = ((e.listing.likes as f64).ln_1p() / 8.).min(1.);
    let relevance =
        if followed { 3. } else { 0. } + 1.5 * agent.ln_1p().min(3.) + creator.ln_1p().min(3.);
    let mut score = 1. + relevance + 3.5 * fresh + 1.3 * quality + 0.9 * c.score.min(7.);
    let mut label = if followed {
        "Following".into()
    } else if creator > 0. {
        "From your picks".into()
    } else if agent > 0. && !e.category_name.is_empty() {
        e.category_name.clone()
    } else if age < 2. {
        "New".into()
    } else {
        "Discover".into()
    };
    let mut hint = if followed {
        "You follow this creator"
    } else if creator > 0. {
        "A creator in your library or bookmarks"
    } else if agent > 0. {
        "Based on your character preferences"
    } else {
        "Explore beyond your usual characters"
    }
    .to_owned();
    let mut hot = false;
    if let Mode::Rising(metric) = mode {
        score = if metric == 0 {
            c.score
        } else {
            c.metric_scores.get(metric - 1).copied().unwrap_or(0.)
        };
        if score <= 0. {
            return None;
        }
        hint = "GameBanana momentum".into();
        hot = true;
    } else if mode == Mode::Following {
        if !followed {
            return None;
        }
        label = e.listing.by.clone();
        score = e.created as f64;
    } else if c.score >= 2.0 {
        hot = true
    }
    if c.seconds > 0 {
        let span = if c.seconds >= 3600 {
            format!("{}h {}m", c.seconds / 3600, c.seconds % 3600 / 60)
        } else {
            format!("{} min", c.seconds / 60)
        };
        let mut detail = Vec::new();
        let mut best = 0.;
        for (i, &n) in c.gains.iter().enumerate() {
            let rank = c.ranks.get(i).copied().unwrap_or_default();
            if n == 0 && rank <= 0 {
                continue;
            }
            let delta = if rank > 0 {
                format!("↑{rank} in {}", METRICS[i])
            } else {
                format!("+{n} {}", METRICS[i])
            };
            if rank > 0 && n > 0 {
                detail.push(format!("+{n} {} (↑{rank})", METRICS[i]))
            } else {
                detail.push(delta.clone())
            }
            let strength = n as f64 * [1., 0.035, 3., 1.4][i] + rank.max(0) as f64;
            if hot
                && (matches!(mode,Mode::Rising(k) if k==i+1)
                    || (!matches!(mode, Mode::Rising(1..)) && strength > best))
            {
                best = strength;
                label = delta;
            }
        }
        if !detail.is_empty() {
            hint.push_str(&format!(" · {} in {span}", detail.join(", ")));
            if c.acceleration > 0.2 {
                hint.push_str(" · Accelerating")
            }
        }
    }
    Some(Pick {
        entry: e,
        tile: Tile { label, hint, hot },
        score,
        familiar,
    })
}
pub(super) fn select(pool: Vec<Entry>, t: &Taste, cache: &signals::Cache, mode: Mode) -> Vec<Pick> {
    let now = now_s();
    let mut picks = pool
        .into_iter()
        .filter_map(|e| {
            let c = cache
                .points
                .get(&e.listing.id)
                .map(|h| signals::movement(&e.stats, h))
                .unwrap_or_default();
            score(t, e, c, now, mode)
        })
        .collect::<Vec<_>>();
    picks.sort_by(|a, b| {
        b.score
            .total_cmp(&a.score)
            .then_with(|| b.entry.listing.id.cmp(&a.entry.listing.id))
    });
    if mode != Mode::Personal {
        return picks;
    }
    diversify(picks)
}
fn diversify(mut pool: Vec<Pick>) -> Vec<Pick> {
    let mut out = Vec::with_capacity(pool.len());
    let mut authors = BTreeMap::<u64, usize>::new();
    let mut recent = VecDeque::new();
    while !pool.is_empty() {
        let explore = out.len() % 5 == 4;
        let best = pool
            .iter()
            .enumerate()
            .map(|(i, p)| {
                let repeats = authors.get(&p.entry.author).copied().unwrap_or_default();
                let decay = 0.25 + 0.75 * 0.52f64.powi(repeats as i32);
                let character = if recent.contains(&p.entry.category) {
                    0.52
                } else {
                    1.
                };
                (
                    i,
                    p.familiar == !explore,
                    p.score * decay * character,
                    Reverse(i),
                )
            })
            .max_by(|a, b| {
                a.1.cmp(&b.1)
                    .then_with(|| a.2.total_cmp(&b.2))
                    .then_with(|| a.3.cmp(&b.3))
            })
            .unwrap()
            .0;
        let choice = pool.remove(best);
        if choice.entry.author > 0 {
            *authors.entry(choice.entry.author).or_default() += 1
        }
        if recent.len() == 3 {
            recent.pop_front();
        }
        recent.push_back(choice.entry.category);
        out.push(choice);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::{Entry, Mode, Taste, select, store};
    fn item(n: u64, author: u64) -> Entry {
        Entry {
            listing: store::listing(&serde_json::json!({"_idRow":n,"_sName":"Test"})).unwrap(),
            category: author,
            category_name: String::new(),
            author,
            created: n,
            activity: n,
            stats: Default::default(),
        }
    }
    #[test]
    fn mixes_discovery_and_breaks_up_repeats() {
        let t = Taste {
            follows: [1, 2].into(),
            ..Default::default()
        };
        let got = select(
            vec![
                item(1, 1),
                item(2, 2),
                item(3, 3),
                item(4, 1),
                item(5, 1),
                item(6, 1),
            ],
            &t,
            &Default::default(),
            Mode::Personal,
        );
        assert_eq!(got.len(), 6);
        assert_eq!(got[1].entry.author, 2);
        assert_eq!(got[4].entry.author, 3);
    }
    #[test]
    fn following_requires_an_exact_id_and_sorts_by_publication() {
        let t = Taste {
            follows: [1].into(),
            ..Default::default()
        };
        let got = select(
            vec![item(1, 1), item(9, 2), item(3, 1)],
            &t,
            &Default::default(),
            Mode::Following,
        );
        assert_eq!(
            got.iter().map(|p| p.entry.created).collect::<Vec<_>>(),
            [3, 1]
        );
    }
    #[test]
    fn measured_gains_are_scoped_to_the_chosen_metric() {
        let mut entry = item(537466, 1);
        let mut cache = super::signals::Cache::default();
        let earlier = super::signals::Observation {
            at: 100,
            totals: [Some(962559), Some(993989), Some(6318), Some(765)],
            positions: [1, 0, 0],
        };
        entry.stats = super::signals::Observation {
            at: 724,
            totals: [Some(962567), Some(994008), Some(6318), Some(765)],
            positions: [1, 0, 0],
        };
        cache
            .points
            .insert(entry.listing.id, vec![earlier, entry.stats.clone()]);
        let rank = |metric| {
            select(
                vec![entry.clone()],
                &Taste::default(),
                &cache,
                Mode::Rising(metric),
            )
        };
        assert_eq!(rank(0)[0].tile.label, "+8 downloads");
        assert_eq!(rank(1)[0].tile.label, "+8 downloads");
        assert_eq!(rank(2)[0].tile.label, "+19 views");
        assert!(rank(2)[0].tile.hint.contains("in 10 min"));
        assert!(rank(3).is_empty() && rank(4).is_empty());
    }
    #[test]
    fn following_holds_older_releases_until_the_next_page_is_known() {
        let mut cursors = super::super::Cursors::new();
        cursors.insert(1, (2, vec![item(15, 1), item(12, 1)].into()));
        cursors.insert(2, (0, vec![item(14, 2), item(8, 2)].into()));
        let (first, more) = super::super::followed(&mut cursors).unwrap();
        assert!(more);
        assert_eq!(
            first.iter().map(|e| e.created).collect::<Vec<_>>(),
            [15, 14, 12]
        );
        cursors.insert(1, (0, vec![item(10, 1)].into()));
        let (last, more) = super::super::followed(&mut cursors).unwrap();
        assert!(!more);
        assert_eq!(last.iter().map(|e| e.created).collect::<Vec<_>>(), [10, 8]);
    }
    #[test]
    fn no_synthetic_risers_on_first_visit() {
        assert!(
            select(
                vec![item(1, 1)],
                &Default::default(),
                &Default::default(),
                Mode::Rising(0)
            )
            .is_empty()
        );
    }
}
