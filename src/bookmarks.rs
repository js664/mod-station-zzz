//! Store bookmarks are separate from favorite local installs. Opening the
//! shelf keeps the catalog's query, category, scroll position and results.
use super::*;

pub(super) struct CatalogView {
    results: Vec<Listing>,
    query: String,
    active_query: String,
    next: bool,
    page: usize,
    feed: UniformListScrollHandle,
    rating: Rating,
    hidden: bool,
    refresh: bool,
}
pub(super) fn filtered(items: &[Listing], text: &str, rating: Rating) -> Vec<Listing> {
    let query = text.trim().to_lowercase();
    items
        .iter()
        .rev()
        .filter(|item| rating.matches_flag(item.sensitive))
        .filter(|item| {
            query.is_empty()
                || item.name.to_lowercase().contains(&query)
                || item.by.to_lowercase().contains(&query)
        })
        .cloned()
        .collect()
}
pub(super) fn remove_installed(rows: &mut Vec<Listing>, known: &install_status::Installed) {
    let ids = rows
        .iter()
        .filter(|l| known.needs_files(l.id))
        .map(|l| l.id)
        .collect::<Vec<_>>();
    if ids.is_empty() {
        return;
    }
    let files = store::file_index(&ids);
    for m in rows.iter_mut().filter(|m| known.needs_files(m.id)) {
        m.set_files(files.get(&m.id).map(Vec::as_slice).unwrap_or_default());
    }
    rows.retain(|m| !m.fully_installed(known));
}
fn bookmark_updates(bookmarks: &[Listing], rows: &[Listing]) -> Vec<(usize, Listing)> {
    let fresh = rows
        .iter()
        .map(|r| (r.id, r))
        .collect::<std::collections::BTreeMap<_, _>>();
    let mut changed = Vec::new();
    for (i, saved) in bookmarks.iter().enumerate() {
        let Some(recent) = fresh.get(&saved.id).copied() else {
            continue;
        };
        if recent.name.is_empty()
            || recent.by.is_empty()
            || recent.updated < saved.updated
            || (recent.sensitive.is_none() && saved.sensitive.is_some())
        {
            continue;
        }
        if recent.name != saved.name
            || recent.by != saved.by
            || recent.sensitive != saved.sensitive
            || recent.updated != saved.updated
            || recent.preview != saved.preview
        {
            changed.push((i, recent.clone()));
        }
    }
    changed
}
impl Ui {
    // Keep saved titles and content labels in sync with catalog pages the
    // user actually visits. Never replace bookmarks with incomplete rows.
    pub(super) fn refresh_bookmarks(&mut self, rows: &[Listing]) {
        if self.tools.settings.bookmarks.is_empty() || self.imports.busy() {
            return;
        }
        let changed = bookmark_updates(&self.tools.settings.bookmarks, rows);
        if !changed.is_empty()
            && let Err(error) = self.tools.settings.try_edit(|next| {
                for (i, recent) in changed {
                    next.bookmarks[i] = recent;
                }
            })
        {
            self.say(format!("Bookmarks could not be refreshed · {error}"), true)
        }
    }
    pub(super) fn bookmarked(&self, id: u64) -> bool {
        self.tools.settings.bookmarks.iter().any(|b| b.id == id)
    }
    fn toggle_bookmark(&mut self, listing: Listing, cx: &mut Context<Self>) {
        let remove = self.bookmarked(listing.id);
        let id = listing.id;
        let result = self.tools.settings.try_edit(|next| {
            next.bookmarks.retain(|l| l.id != id);
            if !remove {
                next.bookmarks.push(listing);
            }
        });
        if let Err(e) = result {
            self.say(format!("Bookmarks could not be saved · {e}"), true)
        } else {
            if remove && self.catalog.is_some() && self.detail.is_none() {
                self.results.retain(|r| r.id != id);
                self.hovered = None;
            }
            self.chime(false);
            self.say(
                if remove {
                    "Bookmark removed"
                } else {
                    "Saved to Bookmarks"
                },
                false,
            );
        }
        cx.notify();
    }
    pub(super) fn bookmark_control(
        &self,
        m: &Listing,
        card: bool,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let id = m.id;
        let on = self.bookmarked(id);
        let label = if on {
            "Remove bookmark"
        } else {
            "Save to Bookmarks"
        };
        let cover_color = if on { accent() } else { 0x0e0e10 };
        row()
            .id((if card { "mark-card" } else { "mark-detail" }, id))
            .flex_none()
            .size(px(if card { 25. } else { 34. }))
            .justify_center()
            .rounded_full()
            .border_2()
            .bg(rgb(cover_color))
            .text_color(rgb(if on { DARK } else { WHITE }))
            .border_color(rgb(if on { DARK } else { LINE }))
            .cursor_pointer()
            .hover(|v| {
                v.border_color(rgb(accent()))
                    .bg(rgb(if on { accent_light() } else { PANEL }))
            })
            .active(|v| v.opacity(0.7))
            .tooltip(move |_, cx| cx.new(|_| polish::Tip(label)).into())
            .child(
                svg()
                    .path(if on { "bookmarked" } else { "bookmark" })
                    .size(px(if card { 14. } else { 16. }))
                    .text_color(rgb(if on { DARK } else { WHITE })),
            )
            .on_click(cx.listener(move |s, _, _, cx| {
                cx.stop_propagation();
                if let Some(item) = s
                    .detail
                    .iter()
                    .chain(s.results.iter())
                    .find(|r| r.id == id)
                    .cloned()
                {
                    s.toggle_bookmark(item, cx)
                }
            }))
    }
    pub(super) fn open_bookmarks(&mut self, cx: &mut Context<Self>) {
        if self.catalog.is_some() {
            self.restore_catalog(cx);
            return;
        }
        self.catalog = Some(CatalogView {
            results: std::mem::take(&mut self.results),
            query: std::mem::take(&mut self.query),
            active_query: std::mem::take(&mut self.active_query),
            next: self.next,
            page: self.page,
            feed: std::mem::replace(&mut self.feed, UniformListScrollHandle::new()),
            rating: self.rating,
            hidden: self.tools.settings.hide,
            refresh: self.busy || self.page_failed || self.error,
        });
        self.browse(cx);
    }
    pub(super) fn restore_catalog(&mut self, cx: &mut Context<Self>) {
        let Some(c) = self.catalog.take() else { return };
        self.query = c.query;
        if self.refresh_following(cx){return}
        if c.refresh || c.hidden != self.tools.settings.hide || c.rating != self.rating {
            self.browse(cx);
            return;
        }
        self.serial = self.serial.wrapping_add(1);
        self.rx = None;
        self.busy = false;
        self.page_failed = false;
        self.results = c.results;
        self.active_query = c.active_query;
        self.next = c.next;
        self.page = c.page;
        self.feed = c.feed;
        self.hovered = None;
        self.field = Field::None;
        self.say(
            if self.next {
                "Scroll for more mods"
            } else {
                "End of results"
            },
            false,
        );
        self.filter_installed(cx);
        self.load_metadata(&self.results, cx);
        cx.notify()
    }
    pub(super) fn show_bookmarks(&mut self, cx: &mut Context<Self>) {
        self.serial = self.serial.wrapping_add(1);
        self.busy = false;
        self.rx = None;
        self.page_failed = false;
        self.next = false;
        self.results = filtered(&self.tools.settings.bookmarks, &self.query, self.rating);
        if self.tools.settings.hide {
            for m in &mut self.results {
                m.archives.clear()
            }
        }
        let count = self.results.len();
        self.say(
            format!("{count} saved   ·   Click a bookmark to remove it"),
            false,
        );
        self.load_metadata(&self.results, cx);
        cx.notify();
    }
    pub(super) fn store_empty(&self, cx: &mut Context<Self>) -> Div {
        let saved = self.catalog.is_some();
        let hidden = self.hide_installed();
        let empty = saved && self.tools.settings.bookmarks.is_empty();
        let searching = !self.query.is_empty();
        if self.busy {
            return feedback::loading("store-loading", if saved { "bookmark" } else { "banana" },
                if saved { "Loading bookmarks…" } else { "Loading mods…" },
                if saved { accent() } else { 0xffd725 }, self.motion.enabled);
        }
        let (title, hint) = if self.error {
            (
                "Couldn’t load the store",
                "Check your connection and try again.",
            )
        } else if empty {
            (
                "Save a mod for later",
                "Click the bookmark on a cover or mod page.",
            )
        } else if saved {
            (
                "No matching bookmarks",
                "Try another search or check your filters.",
            )
        } else if self.creator.is_some() && !hidden {
            ("No matching ZZZ mods", "Try a different search or content filter.")
        } else if hidden {
            (
                "No matching mods",
                "Installed files are hidden. Try showing them.",
            )
        } else {
            (
                "No matching mods",
                "Try a shorter search or a different category.",
            )
        };
        let badge = row()
            .size(px(56.))
            .justify_center()
            .rounded_full()
            .bg(rgb(DARK))
            .border_2()
            .border_color(rgb(LINE))
            .child(
                svg()
                    .path(if saved { "bookmark" } else { "banana" })
                    .size(px(25.))
                    .text_color(rgb(if saved { accent() } else { 0xffd725 })),
            );
        let mut body = col()
            .flex_1()
            .min_h_0()
            .items_center()
            .justify_center()
            .gap_2()
            .child(badge)
            .child(text(title, 19., WHITE))
            .child(text(hint, 13., DIM));
        if !self.busy {
            let controls =
                row()
                    .gap_2()
                    .mt_2()
                    .when(self.error, |v| {
                        v.child(
                            primary("retry-store")
                                .child("Retry")
                                .on_click(cx.listener(|s, _, _, cx| s.browse(cx))),
                        )
                    })
                    .when(!self.error && !empty && searching, |v| {
                        v.child(btn("clear-store-search").child("Clear search").on_click(
                            cx.listener(|s, _, _, cx| {
                                s.query.clear();
                                s.browse(cx)
                            }),
                        ))
                    })
                    .when(!self.error && !empty && hidden, |v| {
                        v.child(btn("reveal-store-files").child("Show installed").on_click(
                            cx.listener(|s, _, _, cx| {
                                s.set_hide_installed(false, cx)
                            }),
                        ))
                    })
                    .when(!self.error && saved, |v| {
                        v.child(
                            primary("return-store")
                                .child("Browse store")
                                .on_click(cx.listener(|s, _, _, cx| s.restore_catalog(cx))),
                        )
                    });
            body = body.child(controls);
        }
        body
    }

    pub(super) fn bookmark_tab(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let shown = self.catalog.is_some();
        let wide = self.layout_width() >= 843.;
        let label = if shown { "Back to store" } else { "Bookmarks" };
        control(
            "bookmarks-tab",
            if shown { Face::Accent } else { Face::Black },
        )
        .px_2()
        .flex_none()
        .when(!wide, |d| d.size(px(34.)).px_0())
        .map(|d| {
            if shown {
                d.child(icon("\u{e72b}"))
            } else {
                d.child(
                    svg()
                        .path("bookmarked")
                        .size(px(15.))
                        .text_color(rgb(accent())),
                )
            }
        })
        .when(wide, |d| {
            d.child(if shown {
                "Store".into()
            } else {
                format!("Bookmarks  {}", self.tools.settings.bookmarks.len())
            })
        })
        .tooltip(move |_, cx| cx.new(|_| polish::Tip(label)).into())
        .on_click(cx.listener(|s, _, _, cx| s.open_bookmarks(cx)))
    }
}

#[cfg(test)]
mod tests {
    use super::{Listing, Rating, filtered};
    use crate::install_status::Installed;
    fn example(id: u64, sensitive: Option<bool>) -> Listing {
        Listing {
            id,
            sensitive,
            archives: vec![],
            name: "Festival".into(),
            by: "Banana".into(),
            image: "".into(),
            preview: "".into(),
            likes: 0,
            older: false,
            updated: 1,
            download_size: None,
        }
    }
    #[test]
    fn catalog_refresh_keeps_new_titles_without_losing_content_labels() {
        let saved = example(4, Some(false));
        let mut fresh = saved.clone();
        fresh.name = "Promenade".into();
        let changes = super::bookmark_updates(&[example(8, None), saved.clone()], &[fresh.clone()]);
        assert_eq!(changes.len(), 1);
        assert_eq!(changes[0].0, 1);
        assert_eq!(changes[0].1.name, "Promenade");
        fresh.sensitive = None;
        assert!(super::bookmark_updates(std::slice::from_ref(&saved), &[fresh.clone()]).is_empty());
        fresh.sensitive = Some(true);
        fresh.updated = 0;
        assert!(super::bookmark_updates(&[saved], &[fresh]).is_empty());
    }
    #[test]
    fn saved_search_and_rating_are_local_and_newest_first() {
        let items = [
            example(1, Some(false)),
            example(2, Some(true)),
            example(3, None),
        ];
        assert_eq!(filtered(&items, "banANA", Rating::All)[0].id, 3);
        assert_eq!(filtered(&items, "festi", Rating::Only)[0].id, 2);
        assert_eq!(filtered(&items, "", Rating::Hide).len(), 1);
        assert!(filtered(&items, "unknown", Rating::All).is_empty());
    }
    #[test]
    fn one_install_does_not_hide_uninstalled_variants_or_unknown_files() {
        let mut row = example(7, None);
        let mut ids = Installed::default();
        ids.add(7, 1, "Wise");
        ids.add(7, 2, "Wise");
        ids.add(8, 3, "Wise");
        assert!(!row.fully_installed(&ids));
        row.archives = vec![1, 3];
        assert!(!row.fully_installed(&ids));
        row.archives = vec![1, 2];
        assert!(row.fully_installed(&ids));
    }
}
