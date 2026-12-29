use super::*;

// Top rail, text, frame and inter-row spacing less the square art inset.
// Shared by the virtual list, reorder animation and grid-size scroll anchor.
pub(super) const STORE_ROW_EXTRA: f32 = 4. + 27. + 4. + 32. + 3. + 14. + 9. + 12. - 12.;

pub(super) fn date(timestamp: u64) -> String {
    if timestamp == 0 || timestamp > 253402300799 {
        return "—".into();
    }
    // Civil calendar from Unix days, using March-based Gregorian eras.
    let days = timestamp / 86400 + 719468;
    let era = days / 146097;
    let day = days % 146097;
    let year = (day - day / 1460 + day / 36524 - day / 146096) / 365;
    let ordinal = day - (365 * year + year / 4 - year / 100);
    let month = (5 * ordinal + 2) / 153;
    let d = ordinal - (153 * month + 2) / 5 + 1;
    let y = year + era * 400 + u64::from(month >= 10);
    let m = [
        "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec", "Jan", "Feb",
    ][month as usize];
    format!("{d} {m} {y}")
}

fn size(n: u64) -> String {
    match n {
        0..=999 => format!("{n} B"),
        1000..=999999 => format!("{} KB", n.div_ceil(1000)),
        1000000..=9999999 => format!("{:.1} MB", n as f64 / 1e6),
        10000000..=999999999 => format!("{} MB", (n + 500000) / 1000000),
        _ => format!("{:.1} GB", n as f64 / 1e9),
    }
}

pub(super) fn line(bytes: Option<(u64, bool)>, updated: u64) -> Div {
    tile_line(bytes, updated, f32::INFINITY)
}
pub(super) fn tile_line(bytes: Option<(u64, bool)>, updated: u64, side: f32) -> Div {
    let label = bytes
        .map(|(n, many)| format!("{}{}", size(n), if many { "+" } else { "" }))
        .unwrap_or_else(|| "—".into());
    row()
        .w_full()
        .h(px(14.))
        .justify_between()
        .child(text(label, 11.5, 0xb7c2ce).line_height(px(14.)))
        .when(side >= 134., |d| {
            d.child(text(date(updated), 11.5, DIM).line_height(px(14.)))
        })
}

impl Ui {
    pub(super) fn load_sizes(&self, ids: Vec<u64>, cx: &mut Context<Self>) {
        let serial = self.serial;
        cx.spawn(async move |this, cx| {
            for group in ids.chunks(10) {
                let ids = group.to_vec();
                let rows = cx
                    .background_executor()
                    .spawn(async move { store::file_index(&ids) })
                    .await;
                if !this
                    .update(cx, |s, cx| {
                        if !s.shop
                            || (s.serial != serial
                                && s.detail.is_none()
                                && !s.results.iter().any(|item| rows.contains_key(&item.id)))
                        {
                            return false;
                        }
                        for (id, files) in rows {
                            if let Some(item) = s.results.iter_mut().find(|m| m.id == id) {
                                item.set_files(&files);
                            }
                        }
                        if s.detail.is_none() && s.tools.settings.hide {
                            s.filter_installed(cx)
                        }
                        cx.notify();
                        true
                    })
                    .unwrap_or(false)
                {
                    break;
                }
            }
        })
        .detach();
    }
}
#[cfg(test)]
mod tests {
    use super::{date, size, store};
    #[test]
    fn compact_metadata() {
        assert_eq!(date(0), "—");
        assert_eq!(date(951782400), "29 Feb 2000");
        assert_eq!(date(1798296986), "26 Dec 2026");
        assert_eq!(size(20_000_000), "20 MB");
        assert_eq!(size(1_500_000_000), "1.5 GB");
    }
    #[test]
    #[ignore = "Uses live GameBanana metadata"]
    fn store_sizes() -> anyhow::Result<()> {
        let rows = store::card_sizes(&[763900, 541825])?;
        println!("{rows:?}");
        assert!(rows.iter().any(|r| r.0 == 763900 && r.1 > 0));
        assert!(rows.iter().any(|r| r.0 == 541825 && r.2));
        Ok(())
    }
    #[test]
    #[ignore = "Reads local installed outfit folders"]
    fn installed_cards() {
        for agent in ["Anby Demara", "Jane Doe", "Nicole Demara"] {
            let mods = crate::library::items(agent);
            assert!(!mods.is_empty());
            for m in mods {
                let total: u64 = walkdir::WalkDir::new(&m.path)
                    .into_iter()
                    .flatten()
                    .filter(|e| e.file_type().is_file())
                    .map(|e| e.metadata().unwrap().len())
                    .sum();
                assert_eq!(total, m.bytes);
                assert!(m.updated > 0);
                println!("{} | {} | {}", m.name, size(m.bytes), date(m.updated));
            }
        }
    }
}
