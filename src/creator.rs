//! A creator is a scoped ZZZ catalog. Keep the parent page alive so going
//! back restores its exact selection, screenshot, search and scroll handle.
use super::*;
use anyhow::{Result, ensure};
use serde_json::Value;
use std::mem::{replace, take};
use std::path::PathBuf;

pub(super) struct View {
    pub submission: u64,
    pub id: Option<u64>,
    name: String,
    pub(super) about: bool,
    collapsed: bool,
    count: Option<u64>,
    member: Option<Member>,
    loading: bool,
    hide: bool,
    parent: Parent,
}

struct Parent {
    shop: bool,
    general: bool,
    catalog: Option<bookmarks::CatalogView>,
    detail: Option<Listing>,
    gallery: gallery::Gallery,
    files: Vec<FileChoice>,
    destination: String,
    query: String,
    active_query: String,
    results: Vec<Listing>,
    page: usize,
    next: bool,
    feed: UniformListScrollHandle,
    sort: StoreSort,
    rating: Rating,
    status: String,
    error: bool,
    retry: bool,
}

struct Member {
    name: String,
    subscribers: Option<u64>,
    joined: Option<u64>,
    avatar: Option<PathBuf>,
    tagline: String,
    submissions: Option<u64>,
    featured: Option<u64>,
    thanks: Option<u64>,
    medals: Option<u64>,
}

fn member(id: u64) -> Result<Member> {
    let v: Value = store::client()
        .get(format!(
            "https://gamebanana.com/apiv11/Member/{id}/ProfilePage"
        ))
        .timeout(Duration::from_secs(12))
        .send()?
        .error_for_status()?
        .json()?;
    let mut profile = member_fields(id, &v)?;
    profile.avatar = avatar_path(id, &v);
    Ok(profile)
}

fn member_fields(id: u64, v: &Value) -> Result<Member> {
    ensure!(
        v["_idRow"] == id && v["_bIsPrivate"] != true,
        "Member unavailable"
    );
    let core = &v["_aCoreStats"];
    let tagline = ["_sUserTitle", "_sHonoraryTitle"]
        .into_iter()
        .filter_map(|k| v[k].as_str())
        .map(|s| {
            description::plain(s)
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ")
        })
        .find(|s| !s.is_empty() && !s.eq_ignore_ascii_case("Bananite"))
        .unwrap_or_default()
        .chars()
        .take(240)
        .collect();
    Ok(Member {
        name: v["_sName"].as_str().unwrap_or("").trim().to_owned(),
        joined: v["_tsJoinDate"]
            .as_u64()
            .filter(|n| (1..=253402300799).contains(n)),
        subscribers: v["_nSubscriberCount"]
            .as_u64()
            .or_else(|| core["_nCurrentSubscribers"].as_u64()),
        avatar: None,
        tagline,
        submissions: core["_nCurrentSubmissions"].as_u64(),
        featured: core["_nSubmissionsFeatured"].as_u64(),
        thanks: core["_nThanksReceived"].as_u64(),
        medals: core["_nMedalsCount"].as_u64(),
    })
}

fn avatar_path(id: u64, v: &Value) -> Option<PathBuf> {
    v["_sAvatarUrl"].as_str().and_then(|url| {
        let path = home().join("Creators").join(format!(
            "{id}-{}.jpg",
            url.rsplit('/')
                .next()?
                .bytes()
                .filter(u8::is_ascii_alphanumeric)
                .take(48)
                .map(char::from)
                .collect::<String>()
        ));
        if !url.starts_with("https://images.gamebanana.com/img/av/") {
            return None;
        }
        store::picture(url, &path).ok()?;
        path.is_file().then_some(path)
    })
}

mod profile;

impl Ui {
    pub(super) fn hide_installed(&self) -> bool {
        self.creator
            .as_ref()
            .map_or(self.tools.settings.hide, |v| v.hide)
    }
    pub(super) fn set_hide_installed(&mut self, hide: bool, cx: &mut Context<Self>) {
        self.tools.indexed = None;
        if let Some(view) = self.creator.as_mut() {
            view.hide = hide;
        } else {
            self.tools.settings.hide = hide;
            self.save_tools();
        }
        self.browse(cx)
    }
    pub(super) fn creator_link(
        &self,
        submission: u64,
        by: &str,
        id: Option<u64>,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let name = if by.trim().is_empty() {
            "Creator profile"
        } else {
            by.trim()
        }
        .to_owned();
        let hint = format!("View creator profile · {name}");
        row()
            .id(("creator", submission))
            .h(px(22.))
            .gap(px(4.))
            .min_w_0()
            .max_w(px(((self.width - self.rail()) * 0.34).clamp(115., 320.)))
            .cursor_pointer()
            .text_color(rgb(accent()))
            .hover(|d| d.text_color(rgb(WHITE)))
            .active(|d| d.opacity(0.7))
            .child(icon("\u{e77b}").text_size(px(13.)).flex_none())
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .font_weight(FontWeight::BOLD)
                    .text_size(px(13.))
                    .child(name.clone()),
            )
            .child(icon("\u{e76c}").text_size(px(10.)).flex_none())
            .tooltip(move |_, cx| cx.new(|_| preset_cards::CardTip(hint.clone())).into())
            .on_click(cx.listener(move |s, _, _, cx| {
                cx.stop_propagation();
                if s.creator.is_some() {
                    s.leave(cx)
                } else {
                    s.open_creator(submission, id, name.clone(), cx)
                }
            }))
    }

    pub(crate) fn open_creator(
        &mut self,
        submission: u64,
        id: Option<u64>,
        name: String,
        cx: &mut Context<Self>,
    ) {
        let parent = Parent {
            shop: self.shop,
            general: self.general,
            catalog: self.catalog.take(),
            detail: self.detail.take(),
            gallery: take(&mut self.gallery),
            files: take(&mut self.files),
            destination: take(&mut self.destination),
            query: take(&mut self.query),
            active_query: take(&mut self.active_query),
            results: take(&mut self.results),
            page: self.page,
            next: self.next,
            feed: replace(&mut self.feed, UniformListScrollHandle::new()),
            sort: self.sort,
            rating: self.rating,
            status: self.status.clone(),
            error: self.error,
            retry: self.busy,
        };
        self.creator = Some(View {
            submission,
            id,
            name,
            count: None,
            collapsed: false,
            about: false,
            member: None,
            loading: false,
            hide: self.tools.settings.hide,
            parent,
        });
        self.types.open = false;
        self.sort_menu = false;
        self.general = true;
        self.browse(cx);
    }

    pub(super) fn discard_creator(&mut self) {
        if let Some(view) = self.creator.take() {
            self.rating = view.parent.rating;
            self.sort = view.parent.sort;
        }
    }

    pub(super) fn return_from_creator(&mut self, cx: &mut Context<Self>) {
        let Some(view) = self.creator.take() else {
            return;
        };
        let p = view.parent;
        self.serial = self.serial.wrapping_add(1);
        self.rx = None;
        self.busy = false;
        self.page_failed = false;
        self.sort_menu = false;
        self.field = Field::None;
        self.hovered = None;
        self.shop = p.shop;
        self.general = p.general;
        self.catalog = p.catalog;
        self.results = p.results;
        self.query = p.query;
        self.active_query = p.active_query;
        self.page = p.page;
        self.next = p.next;
        self.feed = p.feed;
        self.sort = p.sort;
        self.rating = p.rating;
        self.gallery = p.gallery;
        self.detail = p.detail;
        self.files = p.files;
        self.destination = p.destination;
        self.shop_covers.clear();
        if self.detail.is_none() && !self.managing_creators() && self.refresh_following(cx) {
            return;
        }
        self.say(p.status, p.error);
        if p.retry
            && let Some(m) = &self.detail
            && let Some(i) = self.results.iter().position(|v| v.id == m.id)
        {
            self.details(i, cx);
        }
        cx.notify();
    }

    // The existing store receiver checks the request serial before dispatch.
    // Fetching the optional avatar must never block the mod grid.
    pub(super) fn creator_info(&mut self, id: u64, count: Option<u64>, cx: &mut Context<Self>) {
        let Some(view) = self.creator.as_mut() else {
            return;
        };
        if view.id.is_some_and(|n| n != id) {
            return;
        }
        view.id = Some(id);
        view.count = count.or(view.count);
        if view.loading || view.member.is_some() {
            return;
        }
        view.loading = true;
        cx.spawn(async move |this, cx| {
            let profile = cx
                .background_executor()
                .spawn(async move { member(id).ok() })
                .await;
            let _ = this.update(cx, |s, cx| {
                if let Some(view) = s.creator.as_mut().filter(|v| v.id == Some(id)) {
                    view.loading = false;
                    if let Some(profile) = profile {
                        if !profile.name.is_empty() {
                            view.name = profile.name.clone()
                        }
                        view.member = Some(profile);
                    }
                    cx.notify()
                }
            });
        })
        .detach()
    }
}

#[cfg(test)]
mod tests {
    use super::{Rating, StoreSort, member, store};
    use anyhow::Result;
    #[test]
    fn member_title_and_public_counts_use_only_the_requested_profile() {
        let mut v = serde_json::json!({"_idRow":7,"_sName":"Name","_sUserTitle":"<b>Texture</b> maker<script>hidden</script>","_aCoreStats":{"_nCurrentSubscribers":135,"_nSubmissionsFeatured":0}});
        let profile = super::member_fields(7, &v).unwrap();
        assert_eq!(profile.tagline, "Texture maker");
        assert_eq!(profile.subscribers, Some(135));
        assert_eq!(profile.featured, Some(0));
        assert_eq!(profile.thanks, None);
        assert!(super::member_fields(9, &v).is_err());
        v["_bIsPrivate"] = true.into();
        assert!(super::member_fields(7, &v).is_err());
    }
    #[test]
    fn default_flair_and_invalid_dates_are_omitted() {
        let v = serde_json::json!({"_idRow":8,"_sUserTitle":"Bananite","_tsJoinDate":0,"_nSubscriberCount":0});
        let p = super::member_fields(8, &v).unwrap();
        assert!(p.tagline.is_empty() && p.joined.is_none());
        assert_eq!(p.subscribers, Some(0));
    }
    #[test]
    fn only_a_numeric_submitter_is_a_creator() {
        for value in [
            serde_json::json!({"_idRow":123}),
            serde_json::json!({"_aSubmitter":{"_idRow":0}}),
            serde_json::json!({"_aSubmitter":{"_idRow":"42","_sName":"name"}}),
        ] {
            assert!(store::submitter(&value).is_none());
        }
        assert_eq!(
            store::submitter(&serde_json::json!({"_aSubmitter":{"_idRow":42}})),
            Some(42)
        );
    }
    #[test]
    #[ignore = "Uses the live GameBanana catalog"]
    fn live_creator_catalog() -> Result<()> {
        let (mods, _, _) = store::listings(0, None, "", 1, StoreSort::Newest, Rating::All)?;
        let original = &mods[0];
        let id = store::submitter(&store::profile_data(original.id)?).unwrap();
        let profile = member(id)?;
        assert!(!profile.name.is_empty());
        let (rows, _, count) =
            store::listings(30580, Some(id), "", 1, StoreSort::Newest, Rating::All)?;
        assert!(count.is_some_and(|n| n > 0) && rows.iter().any(|m| m.id == original.id));
        Ok(())
    }
}
