//! Small receipts for permanent deletions. Never retain archives or mod code.
use super::*;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[cfg(test)]
mod tests;
mod ui;

const LIMIT: usize = 100;
const MAX_LOOK: usize = 32 * 1024;
const HISTORY: &str = "recently-deleted.json";

#[derive(Serialize, Deserialize)]
pub(super) struct Record {
    time: u64,
    name: String,
    agent: String,
    key: String,
    size: u64,
    source: Option<updates::Source>,
    look: Option<skin_settings::Look>,
}

impl Record {
    fn same(&self, other: &Self) -> bool {
        match (&self.source, &other.source) {
            (Some(a), Some(b)) => {
                a.file == b.file
                    && a.listing.id == b.listing.id
                    && self.agent.eq_ignore_ascii_case(&other.agent)
            }
            (None, None) => self.key == other.key,
            _ => false,
        }
    }

    fn matches(&self, agent: &str, listing: u64, file: u64) -> bool {
        self.agent.eq_ignore_ascii_case(agent)
            && self
                .source
                .as_ref()
                .is_some_and(|s| s.listing.id == listing && s.file == file)
    }

    fn count(&self) -> usize {
        self.look
            .as_ref()
            .map_or(0, |l| l.shortcuts.len() + l.values.len())
    }
}

fn read(path: &Path) -> Result<Vec<Record>> {
    match fs::read(path) {
        Ok(data) => Ok(serde_json::from_slice(&data)?),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(e.into()),
    }
}

#[derive(Default)]
pub(super) struct Batch {
    keep: bool,
    names: BTreeMap<String, String>,
    removed: Vec<Record>,
}
impl Batch {
    pub(super) fn new(settings: &collection::Settings) -> Self {
        Self {
            keep: !settings.forget_deleted_settings,
            names: settings.names.clone(),
            ..Default::default()
        }
    }

    pub(super) fn capture(&self, entry: &Entry) -> Record {
        let path = &entry.dir;
        let key = collection::key(path);
        let source = updates::source(path);
        let name = self
            .names
            .get(&key)
            .cloned()
            .or_else(|| {
                source
                    .as_ref()
                    .map(|src| src.listing.name.clone())
                    .filter(|n| !n.is_empty() && n != "Unnamed")
            })
            .unwrap_or_else(|| collection::clean(path));
        let agent = if matches!(entry.agent.as_str(), "Other" | "Others")
            && let Some(src) = &source
            && let Some(&category) = categories::mapping().get(&src.listing.id)
        {
            categories::destination(category).to_owned()
        } else {
            entry.agent.clone()
        };
        let look = if self.keep {
            let live = if entry.state == "Archived" {
                root().join(&agent).join(path.file_name().unwrap())
            } else {
                path.clone()
            };
            skin_settings::capture_one(path, &live)
                .ok()
                .flatten()
                .filter(|l| serde_json::to_vec(l).is_ok_and(|bytes| bytes.len() <= MAX_LOOK))
        } else {
            None
        };
        Record {
            time: (now() / 1000) as u64,
            name,
            agent,
            key,
            size: entry.size,
            source,
            look,
        }
    }
    pub(super) fn removed(&mut self, record: Record) {
        self.removed.push(record);
        if self.removed.len() > LIMIT {
            self.removed.remove(0);
        }
    }

    fn save_to(self, path: &Path) -> Result<()> {
        if self.removed.is_empty() {
            return Ok(());
        }
        let mut rows = read(path)?;
        for r in self.removed {
            rows.retain(|other| !r.same(other));
            rows.insert(0, r);
        }
        rows.truncate(LIMIT);
        fs::create_dir_all(path.parent().unwrap())?;
        atomic(path, &serde_json::to_vec(&rows)?)
    }
    pub(super) fn save(self) -> Result<()> {
        self.save_to(&home().join(HISTORY))
    }
}

fn restore_from(
    path: &Path,
    agent: &str,
    listing: u64,
    file: u64,
    payload: &Path,
    dest: &Path,
) -> Result<usize> {
    // A damaged history is reported by the history page. It must not
    // prevent unrelated GameBanana installations from succeeding.
    let Some(look) = read(path)
        .unwrap_or_default()
        .into_iter()
        .find(|r| r.matches(agent, listing, file))
        .and_then(|r| r.look)
    else {
        return Ok(0);
    };
    let changes = skin_settings::Changes::staged(payload, dest, look)?;
    changes.apply()?;
    Ok(changes.matched)
}

pub(crate) fn restore(
    agent: &str,
    listing: u64,
    file: u64,
    payload: &Path,
    dest: &Path,
) -> Result<usize> {
    let path = home().join(HISTORY);
    if !path.is_file() || collection::Settings::load().forget_deleted_settings {
        return Ok(0);
    }
    restore_from(&path, agent, listing, file, payload, dest)
}

#[derive(Default)]
pub(super) struct View {
    pub(super) previous_query: String,
    rows: Vec<Record>,
    pub(super) installed: install_status::Installed,
    covers: BTreeMap<u64, PathBuf>,
    checking: HashSet<u64>,
    message: String,
    loading: bool,
    scroll: ScrollHandle,
}
