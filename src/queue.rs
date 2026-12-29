//! Durable downloads. Active work is always the head of the saved queue.
//! A worker never starts until its job has been written successfully.
use super::*;
use anyhow::{Context as _, Result, ensure};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::path::Path;

#[derive(Default)]
pub(super) struct Downloads {
    pub instance: Option<instance::Instance>,
    pub handoff: bool,
    polling: bool,
    pending_read: bool,
    pending_exists: bool,
    pub paused: bool,
    pub closing: bool,
    pub batch: Option<transfer::Batch>,
    pub message: String,
    corrupt: bool,
    pub lock: Option<fs::File>,
    pub finishing: bool,
    pub first_bytes: u64,
}

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct Snapshot {
    version: u32,
    batch: Option<transfer::Batch>,
    paused: bool,
    jobs: VecDeque<Job>,
    recent: VecDeque<(Job, Outcome)>,
}

pub(super) fn safe_component(part: &str) -> bool {
    if part.is_empty()
        || part.ends_with(['.', ' '])
        || part.starts_with('.')
        || part
            .chars()
            .any(|c| c.is_control() || r#"<>:"/\|?*"#.contains(c))
        || part.encode_utf16().count() > 255
    {
        return false;
    }
    let stem = part
        .split('.')
        .next()
        .unwrap()
        .trim_end()
        .to_ascii_uppercase();
    !matches!(
        stem.as_str(),
        "CON" | "AUX" | "PRN" | "NUL" | "CONIN$" | "CONOUT$"
    ) && !["COM", "LPT"].iter().any(|p| {
        stem.strip_prefix(p)
            .is_some_and(|s| s.chars().count() == 1 && "0123456789¹²³".contains(s))
    })
}

fn defer_once(active: &mut Option<Job>, waiting: &mut VecDeque<Job>) -> bool {
    // Give the last job the same single recovery pass as any queued job.
    if active.as_ref().is_none_or(|j| j.retried) {
        return false;
    }
    let Some(mut job) = active.take() else {
        return false;
    };
    job.retried = true;
    waiting.push_back(job);
    true
}

impl Job {
    pub(super) fn uid(&self) -> (u64, Option<usize>) {
        (self.file.id, self.restore)
    }
    pub(super) fn same_archive(&self, file: &FileChoice) -> bool {
        self.file.id > 0
            && self.file.id == file.id
            && self.file.size == file.size
            && !file.checksum.is_empty()
            && self.file.checksum.eq_ignore_ascii_case(&file.checksum)
    }
    fn valid(&self) -> bool {
        if self.restore.is_some() && self.file.id == 0 {
            return self.replace.is_none() && safe_component(&self.agent) && self.file.size > 0;
        }
        self.file.id > 0
            && self.listing.id > 0
            && (1..=2_000_000_000).contains(&self.file.size)
            && safe_component(&self.agent)
            && !self.agent.to_lowercase().starts_with("disabled")
            && self.file.name.rsplit_once('.').is_some_and(|(_, ext)| {
                matches!(ext.to_ascii_lowercase().as_str(), "zip" | "7z" | "rar")
            })
            && self.replace.as_ref().is_none_or(|src| {
                src.file > 0
                    && (src.agent == self.agent || matches!(src.agent.as_str(), "Other" | "Others"))
                    && src.listing.id == self.listing.id
                    && src.key.split_once('/').is_some_and(|(agent, folder)| {
                        agent == src.agent.to_lowercase() && safe_component(folder)
                    })
            })
    }
}
fn open_lock(base: &Path) -> Result<fs::File> {
    fs::create_dir_all(base)?;
    let lock = fs::File::options()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(base.join("active.lock"))?;
    lock.try_lock()?;
    Ok(lock)
}
fn in_use(err: &anyhow::Error) -> bool {
    if matches!(
        err.downcast_ref::<std::fs::TryLockError>(),
        Some(std::fs::TryLockError::WouldBlock)
    ) {
        return true;
    }
    let io = match err.downcast_ref::<std::fs::TryLockError>() {
        Some(std::fs::TryLockError::Error(inner)) => Some(inner),
        _ => err.downcast_ref::<std::io::Error>(),
    };
    io.is_some_and(|e| matches!(e.raw_os_error(), Some(32 | 33)))
}

fn preserve_damaged_queue(base: &Path) -> Result<()> {
    preserve_file(base, "queue.json")
}
fn preserve_file(base: &Path, file: &str) -> Result<()> {
    let _guard = open_lock(base)?;
    let path = base.join(file);
    // A transient sharing problem or an already recovered queue should be
    // retried normally. Never displace a readable queue from a second window.
    if let Err(error) = Snapshot::read(&path) {
        if error.downcast_ref::<std::io::Error>().is_some() {
            return Err(error);
        }
        let stem = file.trim_end_matches(".json");
        let backup = base.join(format!("{stem}-{}.json.bak", now()));
        ensure!(
            path.symlink_metadata()?.is_file() && !backup.try_exists()?,
            "Cannot back up the saved queue"
        );
        fs::rename(&path, backup)?;
    }
    Ok(())
}
impl Snapshot {
    fn read(path: &Path) -> Result<Self> {
        if !path.try_exists()? {
            return Ok(Self::default());
        }
        ensure!(
            path.metadata()?.len() <= 64 * 1024 * 1024,
            "Download queue is too large"
        );
        let mut s: Self = serde_json::from_slice(&fs::read(path)?)
            .context("Saved queue is incomplete or unreadable")?;
        ensure!(s.version == 1, "Unknown download queue version");
        let mut unique = BTreeSet::new();
        ensure!(
            s.jobs.iter().all(|j| j.valid()
                && unique.insert(j.uid())
                && j.restore.is_none_or(|i| s
                    .batch
                    .as_ref()
                    .is_some_and(|b| i < b.total && j.replace.is_none())))
                && s.recent
                    .iter()
                    .all(|(j, _)| j.restore.is_none() && j.valid()),
            "Invalid saved download"
        );
        if path.file_name().is_some_and(|f| f == "pending.json") {
            ensure!(
                s.batch.is_none()
                    && s.recent.is_empty()
                    && s.jobs.iter().all(|j| j.restore.is_none()),
                "Invalid pending downloads"
            );
        }
        // A retry is one job, even if an earlier version left its failed
        // attempt in history. Keep just the newest entry for each file.
        s.recent.retain(|(j, _)| unique.insert(j.uid()));
        Ok(s)
    }
    // Only the profile's main window writes pending.json. An older copy
    // can still own queue.json and its partially written archives.
    fn merge_pending(&mut self, jobs: &VecDeque<Job>, paused: bool) {
        let mut ids = self.jobs.iter().map(Job::uid).collect::<BTreeSet<_>>();
        let pause_existing = self.paused && !self.jobs.is_empty();
        self.jobs
            .extend(jobs.iter().filter(|j| ids.insert(j.uid())).cloned());
        self.recent.retain(|(j, _)| !ids.contains(&j.uid()));
        self.paused = pause_existing || (paused && !jobs.is_empty());
    }
    fn save(&self, path: &Path) -> Result<()> {
        let bytes = serde_json::to_vec(self)?;
        ensure!(
            bytes.len() <= 64 * 1024 * 1024,
            "Download queue is too large"
        );
        atomic(path, &bytes)
    }
}

pub(super) fn overlaps(plan: &collection::Moves, job: Option<&Job>) -> bool {
    job.and_then(|j| j.replace.as_ref())
        .is_some_and(|s| plan.iter().any(|(p, _)| collection::key(p) == s.key))
}

impl Ui {
    // Close only after the worker persisted its range cursors, dropped its
    // private extraction directory, or completed an atomic install. A window
    // close does not change the user's pause setting.
    pub(super) fn prepare_close(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.dropped.busy(){self.cancel_drop();}
        if self.transfer.is_none() && !self.imports.busy() && !self.dropped.busy() {
            return true;
        }
        if self.downloads.closing {
            return false;
        }
        self.downloads.closing = true;
        self.imports.cancel_worker();
        if let Some(t) = &self.transfer {
            t.pause();
        }
        cx.notify();
        cx.spawn_in(window, async move |view, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(32))
                    .await;
                let done = view.update_in(cx, |s, w, _| {
                    if s.transfer.is_none() && !s.imports.busy() && !s.dropped.busy() {
                        w.remove_window();
                        true
                    } else {
                        false
                    }
                });
                if done.unwrap_or(true) {
                    break;
                }
            }
        })
        .detach();
        false
    }
    fn read_downloads(&mut self) -> Result<()> {
        let base = home().join("Downloads");
        self.downloads.corrupt = false;
        if !self.downloads.pending_read {
            let path = base.join("pending.json");
            if path.try_exists()? {
                self.downloads.corrupt = true;
                let pending = Snapshot::read(&path)?;
                self.downloads.corrupt = false;
                self.waiting = pending.jobs;
                self.downloads.paused = pending.paused;
                self.downloads.pending_exists = true;
            }
            self.downloads.pending_read = true;
        }
        let lock = open_lock(&base)?;
        let mut state = match Snapshot::read(&base.join("queue.json")) {
            Ok(state) => state,
            Err(error) => {
                self.downloads.corrupt = error.downcast_ref::<std::io::Error>().is_none();
                return Err(error);
            }
        };
        state.merge_pending(&self.waiting, self.downloads.paused);
        if !state.jobs.is_empty() && root().is_dir() {
            // Recover a commit followed by a crash before the queue advanced.
            let installed = collection::folders()?
                .iter()
                .filter_map(|path| updates::source(path))
                .map(|s| (s.agent.to_lowercase(), s.listing.id, s.file))
                .collect::<BTreeSet<_>>();
            state.jobs.retain(|job| {
                if job.restore.is_none()
                    && installed.contains(&(job.agent.to_lowercase(), job.listing.id, job.file.id))
                {
                    download::discard(&job.file);
                    state.recent.push_front((job.clone(), Outcome::Installed));
                    false
                } else {
                    true
                }
            });
        }
        self.downloads.handoff = false;
        self.downloads.lock = Some(lock);
        self.downloads.batch = state.batch;
        self.downloads.paused = (!root().is_dir() || state.paused) && !state.jobs.is_empty();
        self.waiting = state.jobs;
        self.recent = state.recent;
        self.recent.truncate(20);
        self.downloads.first_bytes = self.waiting.front().map_or(0, |j| download::saved(&j.file));
        Ok(())
    }
    pub(super) fn queue_warning(&self, cx: &mut Context<Self>) -> Div {
        let reset = self.downloads.corrupt;
        row()
            .px_4()
            .gap_2()
            .pb_2()
            .flex_none()
            .child(
                div()
                    .text_size(px(12.))
                    .text_color(rgb(0xffad81))
                    .flex_1()
                    .min_w_0()
                    .child(self.downloads.message.clone()),
            )
            .child(
                btn("read-queue")
                    .child("Retry")
                    .on_click(cx.listener(|s, _, _, cx| {
                        if s.downloads.lock.is_none() {
                            s.resume_downloads(cx);
                        } else if s.persist_queue() {
                            s.start_next(cx);
                        }
                        cx.notify()
                    })),
            )
            .when(reset, |v| {
                v.child(
                    btn("save-bad-queue")
                        .child("Back up & reset")
                        .tooltip(|_, cx| {
                            cx.new(|_| {
                                polish::Tip(
                                    "Keep a backup of this unreadable queue and start fresh",
                                )
                            })
                            .into()
                        })
                        .on_click(cx.listener(|s, _, _, cx| {
                            if !s.downloads.corrupt || s.downloads.lock.is_some() {
                                return;
                            }
                            let base = home().join("Downloads");
                            let saved = if s.downloads.pending_read {
                                preserve_damaged_queue(&base)
                            } else {
                                preserve_file(&base, "pending.json")
                            };
                            match saved {
                                Err(e) => {
                                    s.downloads.message =
                                        format!("Could not preserve the old queue · {e}")
                                }
                                Ok(()) => s.resume_downloads(cx),
                            }
                            cx.notify()
                        })),
                )
            })
    }
    fn connect_downloads(&mut self, cx: &mut Context<Self>) -> bool {
        if self.downloads.lock.is_some() || self.downloads.closing {
            return true;
        }
        if let Err(e) = self.read_downloads() {
            if in_use(&e) {
                self.downloads.handoff = true;
                self.downloads.message.clear();
                return false;
            }
            self.downloads.handoff = false;
            self.downloads.message = format!("Could not restore downloads · {e}");
            self.say(self.downloads.message.clone(), true);
            return true;
        }
        if self.persist_queue() {
            self.start_next(cx);
        }
        true
    }

    pub(super) fn resume_downloads(&mut self, cx: &mut Context<Self>) {
        if self.connect_downloads(cx) || self.downloads.polling {
            return;
        }
        self.downloads.polling = true;
        cx.spawn(async move |view, cx| {
            let mut delay = 150;
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(delay))
                    .await;
                let ready = view.update(cx, |s, cx| {
                    let ready = s.connect_downloads(cx);
                    if ready {
                        s.downloads.polling = false;
                        cx.notify();
                    }
                    ready
                });
                if ready.unwrap_or(true) {
                    break;
                }
                delay = (delay * 2).min(1000);
            }
        })
        .detach();
    }
    pub(super) fn persist_queue(&mut self) -> bool {
        let pending = self.downloads.lock.is_none();
        if pending
            && (!self.downloads.handoff
                || !self.downloads.pending_read
                || self.active.is_some()
                || self.downloads.batch.is_some())
        {
            return false;
        }
        let s = Snapshot {
            version: 1,
            batch: self.downloads.batch.clone(),
            paused: self.downloads.paused,
            jobs: self
                .active
                .iter()
                .filter(|_| !self.transfer.as_ref().is_some_and(|t| t.cancelled()))
                .chain(&self.waiting)
                .cloned()
                .collect(),
            recent: self.recent.clone(),
        };
        let base = home().join("Downloads");
        let target = if pending {
            "pending.json"
        } else {
            "queue.json"
        };
        match s.save(&base.join(target)) {
            Ok(()) => {
                self.downloads.message.clear();
                if pending {
                    self.downloads.pending_exists = true;
                } else if self.downloads.pending_exists {
                    // The merge is durable before retiring pending work. A crash
                    // between writes is harmless because job IDs are deduplicated.
                    match fs::remove_file(base.join("pending.json")) {
                        Ok(()) => self.downloads.pending_exists = false,
                        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                            self.downloads.pending_exists = false
                        }
                        Err(e) => {
                            self.downloads.message =
                                format!("Cannot finalize saved downloads · {e}");
                            return false;
                        }
                    }
                }
                true
            }
            Err(e) => {
                self.downloads.message = format!("Queue could not be saved · {e}");
                self.say(self.downloads.message.clone(), true);
                self.downloads.paused = true;
                false
            }
        }
    }

    pub(super) fn add_jobs(
        &mut self,
        jobs: impl IntoIterator<Item = Job>,
        cx: &mut Context<Self>,
    ) -> usize {
        if self.downloads.lock.is_none() {
            self.resume_downloads(cx);
        }
        if self.downloads.lock.is_none() && !(self.downloads.handoff && self.downloads.pending_read)
        {
            self.say(self.downloads.message.clone(), true);
            cx.notify();
            return 0;
        }
        let before = self.waiting.len();
        let mut ids = self
            .active
            .iter()
            .chain(&self.waiting)
            .map(|j| j.uid())
            .collect::<BTreeSet<_>>();
        let mut invalid = false;
        for job in jobs {
            if !job.valid() {
                invalid = true;
                continue;
            }
            if ids.insert(job.uid()) {
                self.waiting.push_back(job)
            }
        }
        if invalid {
            self.say("Unsupported download or folder name", true)
        }
        let mut count = self.waiting.len() - before;
        if count > 0 {
            let previous = self
                .recent
                .iter()
                .any(|(j, _)| ids.contains(&j.uid()))
                .then(|| self.recent.clone());
            if previous.is_some() {
                self.recent.retain(|(j, _)| !ids.contains(&j.uid()));
            }
            if self.persist_queue() {
                if self.downloads.handoff {
                    self.say("Queued · Will start automatically", false);
                }
                self.start_next(cx)
            } else {
                self.waiting.truncate(before);
                if let Some(previous) = previous {
                    self.recent = previous;
                }
                count = 0
            }
        }
        cx.notify();
        count
    }

    pub(super) fn pause_queue(&mut self, cx: &mut Context<Self>) {
        if self.downloads.finishing {
            return;
        }
        if self.downloads.paused && !root().is_dir() {
            self.say(
                "ZZMI Mods folder unavailable · Reconnect it to resume",
                true,
            );
            cx.notify();
            return;
        }
        self.downloads.paused = !self.downloads.paused;
        if self.downloads.paused {
            if let Some(t) = &self.transfer {
                if t.pause() {
                    self.transfer_status = "Pausing…".into();
                    self.downloads.finishing = true;
                } else {
                    self.transfer_status = "Finishing this installation…".into();
                }
            }
        }
        if self.persist_queue() && !self.downloads.paused {
            self.start_next(cx)
        }
        cx.notify()
    }
    pub(super) fn defer_interrupted(&mut self, cx: &mut Context<Self>) -> bool {
        if !defer_once(&mut self.active, &mut self.waiting) {
            return false;
        }
        self.transfer = None;
        self.downloads.finishing = false;
        if self.persist_queue() {
            self.start_next(cx);
        }
        cx.notify();
        true
    }
    pub(super) fn stop_worker(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(token) = self.transfer.as_ref() else {
            return false;
        };
        if token.paused() {
            if let Some(job) = self.active.take() {
                self.downloads.first_bytes = download::saved(&job.file);
                self.waiting.push_front(job);
            }
            self.transfer = None;
            self.downloads.finishing = false;
            self.persist_queue();
            cx.notify();
            return true;
        }
        if token.cancelled() {
            self.finish(Outcome::Cancelled, cx);
            return true;
        }
        false
    }
    pub(super) fn drop_waiting(&mut self, pos: usize, cx: &mut Context<Self>) {
        if let Some(job) = self.waiting.remove(pos) {
            let before = self.downloads.batch.clone();
            if let Some(i) = job.restore
                && let Some(batch) = &mut self.downloads.batch
            {
                batch
                    .failures
                    .insert(i, format!("{} · Skipped", job.listing.name));
            }
            if self.waiting.is_empty() && self.active.is_none() {
                self.downloads.paused = false;
            }
            if self.persist_queue() {
                if self.downloads.lock.is_some()
                    && !self
                        .active
                        .iter()
                        .chain(&self.waiting)
                        .any(|p| p.same_archive(&job.file))
                {
                    download::discard(&job.file)
                }
            } else {
                self.downloads.batch = before;
                self.waiting.insert(pos, job)
            }
        }
        self.downloads.first_bytes = self.waiting.front().map_or(0, |j| download::saved(&j.file));
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::{FileChoice, Job, Listing, Outcome, Result, Snapshot, VecDeque, overlaps, updates};
    fn job(id: u64) -> Job {
        Job {
            restore: None,
            retried: false,
            skipped: String::new(),
            replace: None,
            agent: "Anby Demara".into(),
            listing: Listing {
                sensitive: None,
                archives: vec![],
                updated: 42,
                download_size: None,
                older: false,
                id: 77,
                name: "Look".into(),
                by: "Example".into(),
                image: String::new(),
                preview: String::new(),
                likes: 0,
            },
            file: FileChoice {
                id,
                name: "look.zip".into(),
                size: 5612,
                added: 0,
                checksum: String::new(),
            },
        }
    }
    #[test]
    fn transient_owner_defers_access_until_it_releases_the_lock() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let owner = super::open_lock(temp.path())?;
        let error = super::open_lock(temp.path()).expect_err("second owner");
        assert!(super::in_use(&error), "{error:?}");
        assert!(!super::in_use(&anyhow::anyhow!("unknown version")));
        drop(owner);
        let _owned = super::open_lock(temp.path())?;
        Ok(())
    }

    #[test]
    fn pending_installs_survive_restart_and_merge_once_without_unpausing_a_queue() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let queue = temp.path().join("queue.json");
        let pending = temp.path().join("pending.json");
        let existing = Snapshot {
            version: 1,
            paused: true,
            jobs: VecDeque::from([job(5), job(7)]),
            recent: VecDeque::from([(job(8), Outcome::Cancelled)]),
            ..Default::default()
        };
        existing.save(&queue)?;
        let waiting = Snapshot {
            version: 1,
            jobs: VecDeque::from([job(7), job(8), job(12)]),
            ..Default::default()
        };
        waiting.save(&pending)?;
        for _ in 0..2 {
            let mut s = Snapshot::read(&queue)?;
            let added = Snapshot::read(&pending)?;
            s.merge_pending(&added.jobs, added.paused);
            assert!(s.paused);
            assert_eq!(
                s.jobs.iter().map(|j| j.file.id).collect::<Vec<_>>(),
                [5, 7, 8, 12]
            );
            assert!(s.recent.is_empty());
            s.save(&queue)?;
        }
        let mut idle = Snapshot {
            paused: true,
            ..Default::default()
        };
        idle.merge_pending(&waiting.jobs, false);
        assert!(!idle.paused);
        Ok(())
    }

    #[test]
    fn pending_with_history_can_be_preserved_and_reset() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let p = tmp.path().join("pending.json");
        Snapshot {
            version: 1,
            recent: VecDeque::from([(job(8), Outcome::Cancelled)]),
            ..Default::default()
        }
        .save(&p)?;
        assert!(Snapshot::read(&p).is_err());
        super::preserve_file(tmp.path(), "pending.json")?;
        assert!(!p.exists());
        Ok(())
    }

    #[test]
    fn queue_round_trip_keeps_order_pause_and_retries() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let path = tmp.path().join("queue.json");
        let mut s = Snapshot {
            version: 1,
            batch: None,
            paused: true,
            jobs: VecDeque::from([job(7), job(5)]),
            recent: VecDeque::from([(job(3), Outcome::Failed("offline".into()))]),
        };
        s.save(&path)?;
        let from_disk = Snapshot::read(&path)?;
        assert!(from_disk.paused);
        assert_eq!(
            from_disk.jobs.iter().map(|j| j.file.id).collect::<Vec<_>>(),
            [7, 5]
        );
        assert!(matches!(&from_disk.recent[0].1,Outcome::Failed(t) if t=="offline"));
        s.jobs.push_back(job(5));
        s.save(&path)?;
        assert!(Snapshot::read(&path).is_err());
        Ok(())
    }
    #[test]
    fn a_retried_download_never_appears_as_cancelled_at_the_same_time() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let path = tmp.path().join("queue.json");
        Snapshot {
            version: 1,
            jobs: VecDeque::from([job(7)]),
            recent: VecDeque::from([
                (job(7), Outcome::Cancelled),
                (job(5), Outcome::Installed),
                (job(5), Outcome::Failed("interrupted".into())),
            ]),
            ..Snapshot::default()
        }
        .save(&path)?;
        let s = Snapshot::read(&path)?;
        assert_eq!(s.jobs[0].file.id, 7);
        assert_eq!(s.recent.len(), 1);
        assert_eq!(s.recent[0].0.file.id, 5);
        assert!(matches!(s.recent[0].1, Outcome::Installed));
        Ok(())
    }
    #[test]
    fn one_interrupted_job_retries_once_without_another_download(){
        let mut current=Some(job(12));
        let mut queue=VecDeque::new();
        assert!(super::defer_once(&mut current,&mut queue));
        current=queue.pop_front();
        assert!(current.as_ref().unwrap().retried);
        assert!(!super::defer_once(&mut current,&mut queue));
        assert!(queue.is_empty());
    }
    #[test]
    fn delayed_jobs_can_only_rotate_once_even_after_restart() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let path = tmp.path().join("queue.json");
        let mut current = Some(job(22));
        let mut jobs = VecDeque::new();
        jobs.push_back(job(23));
        assert!(super::defer_once(&mut current, &mut jobs));
        assert!(current.is_none());
        assert_eq!(jobs.front().unwrap().file.id, 23);
        let s = Snapshot {
            version: 1,
            jobs,
            ..Snapshot::default()
        };
        s.save(&path)?;
        let mut jobs = Snapshot::read(&path)?.jobs;
        let mut current = jobs.pop_back();
        assert!(!super::defer_once(&mut current, &mut jobs));
        assert_eq!(current.unwrap().file.id, 22);
        Ok(())
    }
    #[test]
    fn unreadable_queues_can_be_saved_aside_without_disturbing_a_valid_queue() -> Result<()> {
        let d = tempfile::tempdir()?;
        let path = d.path().join("queue.json");
        std::fs::write(&path, b"{interrupted")?;
        let lock = super::open_lock(d.path())?;
        assert!(super::preserve_damaged_queue(d.path()).is_err());
        drop(lock);
        super::preserve_damaged_queue(d.path())?;
        assert!(!path.exists());
        let bak = d
            .path()
            .read_dir()?
            .flatten()
            .map(|e| e.path())
            .find(|p| p.extension().is_some_and(|e| e == "bak"))
            .unwrap();
        assert_eq!(std::fs::read(bak)?, b"{interrupted");
        let s = Snapshot {
            version: 1,
            jobs: VecDeque::from([job(7)]),
            ..Snapshot::default()
        };
        s.save(&path)?;
        super::preserve_damaged_queue(d.path())?;
        assert_eq!(Snapshot::read(&path)?.jobs[0].file.id, 7);
        Ok(())
    }
    #[test]
    fn restored_job_folder_must_be_one_normal_name() {
        let mut j = job(9);
        for name in [
            "..",
            r"C:\Windows",
            r"A\..\B",
            "A/B",
            "NUL",
            "coM2.txt",
            "a.",
            "b ",
            "disabled_new",
        ] {
            j.agent = name.into();
            assert!(!j.valid(), "{name}");
        }
    }
    #[test]
    fn switches_only_lock_the_folder_being_replaced() {
        let mut update = job(9);
        let plan = vec![(
            "Anby Demara/DISABLED_Look".into(),
            "Anby Demara/Look".into(),
        )];
        assert!(!overlaps(&plan, Some(&update)));
        update.replace = Some(updates::Source {
            agent: update.agent.clone(),
            file: 2,
            name: "look.zip".into(),
            key: "anby demara/look".into(),
            listing: update.listing.clone(),
            date: 55,
        });
        assert!(overlaps(&plan, Some(&update)));
        assert!(!overlaps(
            &vec![(
                "Anby Demara/Other".into(),
                "Anby Demara/DISABLED_Other".into()
            )],
            Some(&update)
        ));
    }
}
