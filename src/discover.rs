//! GameBanana discovery lives only in the global store. The ordinary catalog
//! remains available for search, character stores, folders, and creator pages.
use super::*;
use signals::{Entry, Source};
use std::collections::{BTreeMap, BTreeSet};
mod rank;
mod signals;
fn now_s() -> u64 {
    (now() / 1000) as u64
}

#[derive(Default, Copy, Clone, PartialEq, Eq)]
pub(super) enum Mode {
    #[default]
    Personal,
    Following,
    Browse,
    Rising(usize),
}
#[derive(Default)]
pub(super) struct State {
    mode: Mode,
    info: BTreeMap<u64, Tile>,
    following: Cursors,
    refresh: bool,
    changed: bool,
    manage: bool,
    warmup: bool,
}
struct Tile {
    label: String,
    hint: String,
    hot: bool,
}
type Cursors = BTreeMap<u64, (usize, VecDeque<Entry>)>;
pub(crate) struct Page {
    rows: Vec<Listing>,
    info: BTreeMap<u64, Tile>,
    following: Cursors,
    message: String,
    next: bool,
    warmup: bool,
    cursor: usize,
}

// Merge creator streams at their actual date boundaries. A prolific creator's
// second page may still precede the first post by a less frequent creator.
fn followed(cursors: &mut Cursors) -> anyhow::Result<(Vec<Entry>, bool)> {
    let tasks = cursors
        .iter()
        .filter(|(_, (page, buffer))| *page > 0 && buffer.is_empty())
        .map(|(&id, (page, _))| Source {
            author: Some(id),
            page: *page,
            count: 24,
            ..Source::new(StoreSort::Newest)
        })
        .collect::<Vec<_>>();
    for (id, batch) in signals::parallel(&tasks, |s| (s.author.unwrap(), signals::read_source(*s)))
    {
        let (mut rows, more) = batch?;
        rows.sort_by_key(|e| std::cmp::Reverse((e.created, e.listing.id)));
        let (page, buffer) = cursors.get_mut(&id).unwrap();
        *page = if more { *page + 1 } else { 0 };
        *buffer = rows.into();
    }
    let mut out = Vec::new();
    while out.len() < 40
        && !cursors
            .values()
            .any(|(page, buf)| *page > 0 && buf.is_empty())
    {
        let Some((_, buf)) = cursors
            .values_mut()
            .filter(|(_, b)| !b.is_empty())
            .max_by_key(|(_, b)| b.front().map(|e| (e.created, e.listing.id)))
        else {
            break;
        };
        out.push(buf.pop_front().unwrap());
    }
    Ok((out, cursors.values().any(|(n, b)| *n > 0 || !b.is_empty())))
}
impl Ui {
    pub(super) fn watch_charts(&self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let mut delay = 5;
            loop {
                cx.background_executor()
                    .timer(Duration::from_secs(delay))
                    .await;
                if this.upgrade().is_none() {
                    break;
                }
                delay = cx
                    .background_executor()
                    .spawn(async {
                        match signals::sample(false) {
                            Ok(cache) if !cache.offline => {
                                let ttl = if cache.partial {
                                    300
                                } else {
                                    signals::INTERVAL
                                };
                                (cache.sampled + ttl).saturating_sub(now_s()).max(15)
                            }
                            _ => 300,
                        }
                    })
                    .await;
                // Populate an empty Rising panel when its first measurements
                // arrive, but never reshuffle cards while someone is browsing.
                if this
                    .update(cx, |s, cx| {
                        if s.global_store()
                            && matches!(s.discovery.mode, Mode::Rising(_))
                            && !s.busy
                            && !s.error
                            && s.results.is_empty()
                            && s.detail.is_none()
                            && !s.show_queue
                            && s.tools.page.is_none()
                            && !s.storage.open
                            && !s.check.open
                            && !s.prefs
                        {
                            s.load_page(cx);
                        }
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach()
    }
    pub(super) fn global_store(&self) -> bool {
        self.shop
            && self.general
            && !self.folders.store_from_folder
            && self.catalog.is_none()
            && self.creator.is_none()
    }
    pub(super) fn ranked_store(&self) -> bool {
        self.global_store() && self.discovery.mode != Mode::Browse
    }
    pub(super) fn choose_feed(&mut self, mode: Mode, cx: &mut Context<Self>) {
        self.discovery.mode = mode;
        self.discovery.manage = false;
        self.types.open = false;
        self.sort_menu = false;
        self.query.clear();
        self.browse(cx)
    }
    pub(super) fn refresh_following(&mut self, cx: &mut Context<Self>) -> bool {
        if self.global_store() && self.discovery.mode == Mode::Following && self.discovery.changed {
            self.browse(cx);
            return true;
        }
        false
    }
    pub(super) fn load_discovery(&mut self, cx: &mut Context<Self>) {
        let mode = self.discovery.mode;
        let force = std::mem::take(&mut self.discovery.refresh);
        let mut cursor = self.page;
        let settings = self.tools.settings.clone();
        let rating = self.rating;
        let hidden = self.hide_installed().then(|| self.tools.installed.clone());
        let agents = self
            .agents
            .iter()
            .filter(|a| a.id != 0 && a.id != other::ID && !categories::is_type(a.id))
            .map(|a| (a.name.clone(), a.id))
            .collect::<Vec<_>>();
        let downloads = self
            .recent
            .iter()
            .filter(|(_, o)| matches!(o, Outcome::Installed))
            .map(|(j, _)| (j.agent.clone(), j.listing.by.clone(), j.listing.id))
            .collect::<Vec<_>>();
        let seen = self.results.iter().map(|m| m.id).collect::<BTreeSet<_>>();
        if cursor == 1 {
            self.discovery.manage = false;
            self.discovery.info.clear();
            self.discovery.warmup = false;
            self.discovery.changed = false;
            self.discovery.following.clear();
        }
        let mut following = self.discovery.following.clone();
        self.page_failed = false;
        self.say("Loading GameBanana feed…", false);
        self.request(cx, move |tx| {
            let mut cache = if mode == Mode::Following {
                Default::default()
            } else {
                signals::sample(force)?
            };
            let taste = if mode == Mode::Personal {
                rank::Taste::from_library(&settings, &agents, &downloads, &cache.cards)
            } else {
                rank::Taste::following(&settings)
            };
            let mut pool = if cursor == 1 {
                std::mem::take(&mut cache.cards)
            } else {
                Vec::new()
            };
            if mode == Mode::Following && cursor == 1 {
                following = settings
                    .following
                    .keys()
                    .filter(|id| **id > 0)
                    .map(|id| (*id, (1, VecDeque::new())))
                    .collect();
            }
            let warmup = matches!(mode, Mode::Rising(_))
                && !pool.iter().any(|e| {
                    cache
                        .points
                        .get(&e.listing.id)
                        .is_some_and(|h| signals::movement(&e.stats, h).seconds > 0)
                });
            let mut known = pool.iter().map(|e| e.listing.id).collect::<BTreeSet<_>>();
            let mut partial = cache.partial;
            loop {
                let (mut extra, next) = match mode {
                    Mode::Following => followed(&mut following)?,
                    Mode::Personal if !cache.offline => {
                        let sources = taste.sources(cursor);
                        let (rows, more, ok) = signals::candidates(&sources);
                        partial |= ok < sources.len();
                        anyhow::ensure!(
                            cursor == 1 || ok > 0,
                            "Could not load more GameBanana releases"
                        );
                        (rows, more || cursor == 1)
                    }
                    _ => (Vec::new(), false),
                };
                extra.retain(|e| {
                    !seen.contains(&e.listing.id)
                        && known.insert(e.listing.id)
                        && rating.matches_flag(e.listing.sensitive)
                });
                if !extra.is_empty() {
                    tx.send(Msg::Images)?;
                    partial |= signals::enrich(&mut extra) < extra.len();
                }
                pool.extend(extra);
                pool.retain(|e| {
                    rating.matches_flag(e.listing.sensitive)
                        && hidden
                            .as_ref()
                            .is_none_or(|h| !e.listing.fully_installed(h))
                });
                let ordered = rank::select(std::mem::take(&mut pool), &taste, &cache, mode);
                if ordered.is_empty() && next {
                    tx.send(Msg::Images)?;
                    cursor += 1;
                    continue;
                }
                let mut info = BTreeMap::new();
                let mut rows = Vec::with_capacity(ordered.len());
                for p in ordered {
                    info.insert(p.entry.listing.id, p.tile);
                    rows.push(p.entry.listing);
                }
                let message = if cache.offline {
                    format!(
                        "Offline · saved charts from {} min ago",
                        now_s().saturating_sub(cache.sampled) / 60
                    )
                } else if partial {
                    "Some charts unavailable · showing available results".into()
                } else {
                    match mode {
                        Mode::Following => "Following · newest releases first".into(),
                        Mode::Rising(_) if warmup => {
                            "Measuring changes · checks every 20 min".into()
                        }
                        Mode::Rising(_) => format!(
                            "{} rising · hover a badge for gains and timeframe",
                            rows.len()
                        ),
                        _ => "For You · hover a badge to see why".into(),
                    }
                };
                tx.send(Msg::Ranked(Box::new(Page {
                    rows,
                    info,
                    following,
                    next,
                    message,
                    warmup,
                    cursor,
                })))?;
                return Ok(());
            }
        })
    }
    pub(super) fn receive_discovery(&mut self, page: Page, cx: &mut Context<Self>) {
        self.discovery.info.extend(page.info);
        self.discovery.following = page.following;
        self.discovery.warmup = page.warmup;
        self.load_metadata(&page.rows, cx);
        self.receive(Msg::Results(page.rows, page.next, page.cursor), cx);
        self.say(page.message, false)
    }
}
mod controls;
