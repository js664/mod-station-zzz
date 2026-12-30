use super::*;
use std::path::PathBuf;

#[path = "conflict_ui.rs"]
mod conflict_ui;

const WARNING: u32 = 0xffb16c;

// Manual imports can fall back to a directory name that includes the
// download ID. Hide that suffix only when the receipt confirms it.
fn panel_name(name: &str, file_id: u64) -> &str {
    if file_id != 0
        && let Some(base) = name.strip_suffix(&format!(" - {file_id}"))
        && !base.trim().is_empty()
    {
        return base.trim_end();
    }
    name
}
#[derive(Default)]
pub(super) struct Panel {
    pub open: bool,
    pub busy: bool,
    root: PathBuf,
    name: String,
    progress: u32,
    stage: String,
    result: repair::Report,
    available: bool,
    details: bool,
    detail_limit: usize,
    protected: bool,
    log_saved: bool,
    feedback: Option<bool>,
    pub(super) updating_rules: bool,
    reserve_error: Option<String>,
    archive: Archive,
    summary: Summary,
    switches: Option<conflict_ui::Switches>,
    source: Option<ArchiveSource>,
    archive_error: Option<String>,
}
enum Event {
    Stage(u32, String),
    Done(repair::Report, Option<ArchiveSource>, conflict_ui::Plan),
    FetchFailed(String),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ArchiveSource {
    Original,
    Base,
}

impl ArchiveSource {
    fn for_report(root: &std::path::Path, report: &repair::Report) -> Option<Self> {
        if report.title != "Done" || report.missing.is_empty() || !original_files::available(root) {
            return None;
        }
        Some(if original_files::requires_base(root) {
            Self::Base
        } else {
            Self::Original
        })
    }
}

#[derive(Default)]
enum Archive {
    #[default]
    Idle,
    Downloading(store::Transfer),
    Cancelling,
    Applying,
}

impl Archive {
    fn cancel(&mut self) {
        if let Self::Downloading(token) = self {
            *self = if token.cancel() {
                Self::Cancelling
            } else {
                Self::Applying
            };
        }
    }

    fn accepts_progress(&mut self, percent: u32) -> bool {
        // After cancellation, old network ticks must not reset the button or stage.
        match self {
            Self::Cancelling => false,
            Self::Applying => percent >= 90,
            Self::Downloading(_) if percent >= 90 => {
                *self = Self::Applying;
                true
            }
            _ => true,
        }
    }
}

fn restore_action(requires_base: bool) -> (&'static str, &'static str) {
    if requires_base {
        (
            "Get base files",
            "This add-on needs its original base mod. Download the author’s linked GameBanana archive and restore only the missing files.",
        )
    } else {
        (
            "Restore files",
            "Download the original GameBanana archive and restore matching files. Keeps your edits and keys.",
        )
    }
}

fn mesh_path(path: &std::path::Path) -> bool {
    path.extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("ib") || ext.eq_ignore_ascii_case("buf"))
}

fn mesh_missing(r: &repair::Report) -> bool {
    r.missing.iter().any(|file| mesh_path(file))
}

fn files(n: usize) -> String {
    format!("{n} file{}", if n == 1 { "" } else { "s" })
}

fn result_title(r: &repair::Report) -> &str {
    if r.title.starts_with("Rolled back") {
        return "Last repair rolled back";
    }
    if r.title != "Done" {
        return &r.title;
    }
    if mesh_missing(r) {
        return if r.missing.len() == 1 {
            "Missing mesh file"
        } else {
            "Missing mod files"
        };
    }
    if !r.missing.is_empty() {
        return if r.missing.len() == 1 {
            "Missing texture"
        } else {
            "Missing textures"
        };
    }
    if r.fixes == 0
        && r.lines
            .iter()
            .any(|line| line.ends_with("Custom layout left intact."))
    {
        return "Custom layout · Check in ZZZ";
    }
    match (r.fixes, r.issues) {
        (0, 0) if r.requirement.is_some() => "Files checked · Requires an in-game outfit",
        (0, 0) if r.rebuildable > 0 => "No changes · Draw rebuild available",
        (0, 0) if r.optional_draws > 0 => "No changes · Optional adjustment available",
        (0, 0) if r.meshes.is_empty() => "File checks only · No mesh matched",
        (0, 0) => "Meshes checked · No changes made",
        (0, _) => "No changes · Review notes",
        (_, 0) if r.recovered == 1 && r.draw_fixes > 0 => "File restored and draw repairs saved",
        (_, 0) if r.recovered > 1 && r.draw_fixes > 0 => "Files restored and draw repairs saved",
        (_, 0) if r.recovered == 1 => "File restored · Check in ZZZ",
        (_, 0) if r.recovered > 1 => "Files restored · Check in ZZZ",
        (_, 0) if r.draw_fixes > 0 => "Draw repairs saved · Test in ZZZ",
        (_, 0) => "Changes saved · Test in ZZZ",
        (_, _) => "Changes saved · Review notes",
    }
}

fn result_counts(r: &repair::Report) -> String {
    if r.title == "Done" {
        let start = if !r.missing.is_empty() {
            format!("{} missing", files(r.missing.len()))
        } else if r.recovered > 0 {
            format!("{} restored", files(r.recovered))
        } else {
            format!("Changes  {}", r.fixes)
        };
        format!(
            "{start}    ·    Draw fixes  {}    ·    Draws checked  {}    ·    Notes  {}",
            r.draw_fixes, r.verified_draws, r.issues
        )
    } else if r.title.starts_with("Rolled back") {
        // fixes includes recovered files removed by rollback, not just reverted INIs.
        format!("{} affected    ·    Notes  {}", files(r.fixes), r.issues)
    } else {
        format!(
            "File references checked  {}    ·    Notes  {}",
            r.checked, r.issues
        )
    }
}

// Both operations use the same validated, opt-in repair pass. When both
// apply, disclose the count adjustment before the user commits the change.
fn draw_action(r: &repair::Report) -> Option<(&'static str, &'static str)> {
    if r.title != "Done" {
        return None;
    }
    match (r.rebuildable, r.optional_draws) {
        (0, 0) => None,
        (0, _) => Some((
            "Match vertex counts",
            "Try if parts still disappear. Extra vertices can be intentional.",
        )),
        (_, 0) => Some((
            "Rebuild draws",
            "Try if parts stay missing after reloading. Rebuilds the mesh drawing commands.",
        )),
        (_, _) => Some((
            "Rebuild draws",
            "Try if parts stay missing. Also matches padded vertex counts.",
        )),
    }
}

// Confidence describes the evidence from the completed scan. Only the player's
// explicit feedback for this run can establish an in-game result.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Confidence {
    High,
    Limited(&'static str),
    Experimental,
    PreviouslyChecked(bool),
    Incomplete(&'static str),
    Confirmed,
    Broken,
}

impl Confidence {
    fn assess(r: &repair::Report, summary: &Summary) -> Option<Self> {
        if r.title != "Done" {
            return None;
        }
        let assessment = if !r.missing.is_empty() {
            Self::Incomplete("Required files are missing. Restore them and run Repair again.")
        } else if r.issues > 0 {
            Self::Incomplete("Unresolved checks remain. Review the notes below.")
        } else if summary.estimated_weights {
            Self::Experimental
        } else if !summary.warnings.is_empty() {
            Self::Limited("A custom layout or possible conflict still needs review.")
        } else if r.requirement.is_some() {
            Self::Limited("The mod depends on the outfit equipped in ZZZ.")
        } else if r
            .lines
            .iter()
            .any(|s| s.starts_with("Info   ") && s.contains("depends on the external"))
        {
            Self::Limited("An external controller determines which parts appear.")
        } else if r.fixes == 0
            && let Some(ok) = summary.previous_check()
        {
            Self::PreviouslyChecked(ok)
        } else if r.rebuildable != 0 || r.optional_draws != 0 {
            Self::Limited("Optional draw adjustments remain. Test the current result first.")
        } else if r.verified_draws == 0 || r.meshes.is_empty() || r.checked == 0 {
            Self::Limited("No mesh draw could be verified against a known model.")
        } else if r.verified_draws != r.meshes.len() {
            Self::Limited("Draws and mesh outputs could not be matched one to one.")
        } else if r.fixes == 0 {
            Self::Limited("Draws checked out. Repair found no change to make.")
        } else {
            Self::High
        };
        Some(assessment)
    }

    fn feedback(self, feedback: Option<bool>) -> Self {
        match feedback {
            Some(false) => Self::Broken,
            Some(true) if !matches!(self, Self::Incomplete(_)) => Self::Confirmed,
            _ => self,
        }
    }

    fn color(self) -> u32 {
        match self {
            Self::Confirmed | Self::PreviouslyChecked(true) | Self::High => accent(),
            Self::Limited(_) => DIM,
            Self::Incomplete(_)
            | Self::Broken
            | Self::PreviouslyChecked(false)
            | Self::Experimental => WARNING,
        }
    }

    fn view(self) -> Div {
        let (label, reason) = match self {
            Self::High => (
                "High confidence",
                "Draw ranges fit the mesh buffers. Check the result in ZZZ.",
            ),
            Self::Limited(reason) => ("Limited confidence", reason),
            Self::Experimental => (
                "Experimental",
                "Repair estimated animation weights. Check the outfit in motion.",
            ),
            Self::Incomplete(reason) => ("Incomplete", reason),
            Self::PreviouslyChecked(true) => (
                "Previously confirmed",
                "These files match an outfit you marked working in ZZZ.",
            ),
            Self::PreviouslyChecked(false) => (
                "Previously broken",
                "You marked these files broken. Repair excludes this result from reuse.",
            ),
            Self::Confirmed => ("Confirmed in ZZZ", "You marked this result as working."),
            Self::Broken => (
                "Still broken",
                "You marked this result as broken. Repair will skip this example.",
            ),
        };
        row()
            .gap_2()
            .child(
                text(label, 12., DARK)
                    .flex_none()
                    .font_weight(FontWeight::BLACK)
                    .italic()
                    .line_height(px(20.))
                    .px_2()
                    .bg(rgb(self.color()))
                    .rounded_full()
                    .border_1()
                    .border_color(rgb(DARK)),
            )
            .child(paragraph(reason, WHITE).flex_1())
    }
}

// Summary text is for display only. File recovery and action eligibility
// always use the structured report, never parsed log messages.
#[derive(Default)]
struct Summary {
    confidence: Option<Confidence>,
    memory: Vec<String>,
    changes: Vec<String>,
    warnings: Vec<String>,
    removed_recovery: bool,
    estimated_weights: bool,
}

fn estimated_weights(change: &str) -> Option<String> {
    let (label, detail) = change.split_once(" · ")?;
    let count = detail
        .strip_prefix("estimated missing skin weights on ")
        .or_else(|| detail.strip_prefix("reconstructed missing skin weights on "))?
        .split_once(" vertices")?
        .0
        .parse::<usize>()
        .ok()?;
    Some(format!(
        "{label} · Estimated animation weights for {count} vertices"
    ))
}

fn leaf(path: &str) -> &str {
    path.rsplit(['/', '\\']).next().unwrap_or(path)
}

fn count_change(expr: &str) -> Option<String> {
    let (a, b) = expr.split_once('→')?;
    let count = |s: &str| s.trim().split([',', ' ']).next()?.parse::<u32>().ok();
    Some(format!("{} → {}", count(a)?, count(b)?))
}

fn draw_change(line: &str) -> Option<String> {
    let (name, body) = line.split_once(" · ")?;
    if name.starts_with("line ") || name == "vertex count" {
        let indexed = body.contains("] drawindexed · ");
        if indexed || name == "vertex count" || body.contains("] draw · ") {
            let counts = count_change(body.rsplit(" · ").next()?)?;
            let unit = if indexed { "indices" } else { "vertices" };
            return Some(format!("Draw size · {counts} {unit}"));
        }
        return None;
    }
    if name.starts_with('[') || name.contains('\\') || name.len() > 56 {
        return None;
    }
    let changes = body
        .split(" · ")
        .filter_map(|piece| {
            let (prefix, values) = piece.split_once("draw ")?;
            let range = count_change(values)?;
            if let Some((_, preset)) = prefix.split_once(" = ") {
                Some(format!(
                    "preset {} · {range}",
                    preset.trim().parse::<i32>().ok()?
                ))
            } else {
                Some(range)
            }
        })
        .take(3)
        .collect::<Vec<_>>();
    if !changes.is_empty() {
        return Some(format!("{name} · {} vertices", changes.join(", ")));
    }
    let action = if body.contains("bound UVs") {
        "Reconnected texture coordinates and mesh draws"
    } else if body.contains("Position ") && body.contains("→ Blend ") {
        "Updated the drawing commands"
    } else if body.contains("UV stride ") {
        "Converted texture coordinates"
    } else if body.contains("remapped ") && body.contains("joint") {
        "Updated animation bindings"
    } else if body.contains("reserved ") && body.contains(" vertices") {
        "Adjusted mesh capacity"
    } else {
        return None;
    };
    Some(format!("{name} · {action}"))
}

impl Summary {
    fn previous_check(&self) -> Option<bool> {
        self.memory.iter().find_map(|line| {
            if line.starts_with("You marked these exact files working") {
                Some(true)
            } else if line.starts_with("Previously marked broken") {
                Some(false)
            } else {
                None
            }
        })
    }

    fn new(r: &repair::Report) -> Self {
        let mut summary = Self::default();
        let mut saved = vec![];
        let mut sizes = vec![];
        let mut others = vec![];
        let mut shared_resources = false;
        let mut shared_shortcuts = false;
        for line in &r.lines {
            if let Some(message) = line.strip_prefix("Memory   ") {
                summary.memory.push(message.to_owned());
            }
            if line.starts_with("Info   ") && line.ends_with("Custom layout left intact.") {
                summary
                    .warnings
                    .push(line.trim_start_matches("Info   ").to_string());
            }
            if let Some(change) = line.strip_prefix("Change   ") {
                if change.starts_with("Kept ") && change.contains(" · Paused ") {
                    summary.changes.insert(0, change.to_string());
                } else if change.starts_with("Preserved ")
                    && change.contains("custom hair vertices")
                {
                    summary.changes.push("Separated custom hair and legs. Kept both meshes and updated the animation bindings.".into());
                } else if change.contains(" · reconstructed ") && !change.contains("skin weights")
                {
                    summary.changes.push(change.to_string());
                } else if change.starts_with("Separated the old ")
                    && change.contains("native head details")
                {
                    summary.changes.push("Separated the leg mesh from the hair and accessories. Updated joint numbers and kept the outfit shortcuts.".into());
                } else if change.contains("restored the colour selector on the second shirt panel")
                {
                    summary
                        .changes
                        .push("Linked both shirt panels to the same color shortcut.".into());
                } else if change
                    .contains("kept outfit shortcuts active when the game reuses a pose")
                {
                    summary.changes.push(
                        "Kept outfit shortcuts active while the character stands still.".into(),
                    );
                } else if let Some(note) = estimated_weights(change) {
                    summary.estimated_weights = true;
                    summary.changes.insert(0, note);
                } else if let Some(name) = change
                    .strip_prefix("Restored ")
                    .and_then(|v| v.strip_suffix(" from the original GameBanana file"))
                {
                    summary.changes.push(format!("Restored {}", leaf(name)));
                } else if let Some(text) = draw_change(change) {
                    if text.contains('→') {
                        sizes.push(text)
                    } else {
                        others.push(text)
                    }
                }
            } else if let Some(path) = line.strip_prefix("Saved   ") {
                saved.push(format!("Updated {}", leaf(path)));
            } else if let Some(path) = line.strip_prefix("Restored   ") {
                summary.changes.push(format!("Restored {}", leaf(path)));
            } else if let Some(removed) = line.strip_prefix("Removed   ") {
                summary.removed_recovery = true;
                summary.changes.push(format!("Removed {removed}"));
            } else if line.starts_with("On activation") || line.starts_with("Note   Shared") {
                shared_resources |= line.contains("Shared overrides");
                shared_shortcuts |= line.contains("Shared shortcuts");
            }
        }
        // Prefer measured draw corrections over the associated hook and
        // buffer updates; a single part may have several changes in one pass.
        if sizes.is_empty() {
            sizes = others;
        } else {
            // Keep distinct named parts, omitting duplicate lower-case hook names.
            for detail in others {
                if let Some((part, _)) = detail.split_once(" · ")
                    && part.contains(' ')
                    && !sizes
                        .iter()
                        .any(|s| s.split_once(" · ").is_some_and(|(name, _)| name == part))
                {
                    sizes.push(detail);
                }
            }
        }
        if sizes.is_empty() && r.fixes > r.recovered {
            sizes = saved;
        }
        summary.changes.extend(sizes);
        if !r.missing.is_empty() {
            let mut list = r
                .missing
                .iter()
                .filter(|p| mesh_path(p))
                .chain(r.missing.iter().filter(|p| !mesh_path(p)))
                .filter_map(|p| p.file_name())
                .take(3)
                .map(|name| name.to_string_lossy())
                .collect::<Vec<_>>()
                .join(", ");
            if r.missing.len() > 3 {
                list += &format!(" and {} more", r.missing.len() - 3);
            }
            summary.warnings.push(format!("Missing · {list}"));
        } else if summary.removed_recovery {
            summary.warnings.push(
                "The mod is back in its previous state. Run repair again to recover missing data."
                    .into(),
            );
        } else if r.title != "Done" && !r.title.starts_with("Rolled back") {
            if let Some(reason) = r
                .lines
                .iter()
                .rev()
                .find_map(|line| line.strip_prefix("Note   "))
            {
                summary.warnings.push(reason.into());
            }
        } else if r.issues > 0
            && r.lines
                .iter()
                .any(|line| line.starts_with("Note   ") && !line.starts_with("Note   Shared "))
        {
            let notes = r
                .lines
                .iter()
                .filter_map(|line| line.strip_prefix("Note   "))
                .collect::<Vec<_>>();
            let warning = if notes
                .iter()
                .any(|s| s.starts_with("Choose one outfit folder"))
            {
                "These variants replace the same parts. Keep one outfit folder and prefix the others with DISABLED_."
            } else if notes
                .iter()
                .any(|s| s.contains("No active INI") || s.contains("No readable INI"))
            {
                "No readable mod configuration was found. Check the installation folder."
            } else if notes.iter().any(|s| {
                s.contains("missing file")
                    || s.contains("invalid file")
                    || s.contains("missing section")
            }) {
                "Some resources are missing or invalid. See Details for the affected files."
            } else if notes.iter().any(|s| {
                s.contains("mesh")
                    || s.contains("draw")
                    || s.contains("vertices")
                    || s.contains("UV ")
            }) {
                "Some mesh changes could not be verified. See Details for the affected parts."
            } else {
                "Some checks need review. See Details for the remaining notes."
            };
            summary.warnings.push(warning.into());
        }
        if shared_resources {
            summary
                .warnings
                .push("Another enabled mod uses some of the same game resources.".into());
        }
        if shared_shortcuts {
            summary.warnings.push(
                "Another enabled mod uses the same shortcut. See Details for the keys.".into(),
            );
        }
        summary.confidence = Confidence::assess(r, &summary);
        summary
    }
}

fn paragraph(value: impl Into<SharedString>, color: u32) -> Div {
    div()
        .min_w_0()
        .text_size(px(13.))
        .line_height(px(18.))
        .text_color(rgb(color))
        .child(value.into())
}

fn action_row(button: Stateful<Div>, label: impl Into<SharedString>) -> Div {
    row()
        .flex_none()
        .gap_3()
        .child(button.flex_none())
        .child(paragraph(label, DIM).flex_1())
}

impl Ui {
    fn launch_check(&mut self, undo: bool, cx: &mut Context<Self>) {
        self.run_check(undo, false, cx)
    }
    fn run_check(&mut self, undo: bool, normalize: bool, cx: &mut Context<Self>) {
        self.run_repair(undo, normalize, false, cx)
    }
    fn run_repair(&mut self, undo: bool, normalize: bool, restore: bool, cx: &mut Context<Self>) {
        if !self.tools.settings.repair_alpha || self.check.busy {
            return;
        }
        let root = self.check.root.clone();
        let base = repair::history(&root);
        if restore && (self.check.source.is_none() || self.check.result.missing.is_empty()) {
            return;
        }
        let token = restore.then(store::Transfer::default);
        self.check.archive = token.clone().map(Archive::Downloading).unwrap_or_default();
        let missing = self.check.result.missing.clone();
        self.check.feedback = None;
        self.check.archive_error = None;
        self.check.busy = true;
        self.check.details = false;
        self.check.detail_limit = 250;
        self.check.reserve_error = None;
        self.check.progress = 3;
        self.check.stage = if restore && self.check.source == Some(ArchiveSource::Base) {
            "Checking the linked base mod"
        } else if restore {
            "Checking original GameBanana file"
        } else if undo {
            "Preparing rollback"
        } else if normalize {
            "Checking draw adjustments"
        } else {
            "Reading mod folder"
        }
        .into();
        if !restore {
            self.check.result = Default::default();
        }
        let smart = self.allow_conflict_switches() && !undo;
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let progress = |p, s| {
                let _ = tx.send(Event::Stage(p, s));
            };
            let result = if let Some(token) = token {
                // Reserve 90–100 for the non-cancellable repair transaction.
                let fetched =
                    original_files::fetch(&root, &missing, &token, |p, s| progress(p.min(89), s))
                        .and_then(|files| {
                            anyhow::ensure!(!files.is_empty(), "No matching files in this archive");
                            token.commit()?;
                            Ok(files)
                        });
                match fetched {
                    Ok(files) => {
                        progress(90, "Restoring files and checking repairs".into());
                        repair::recover(&root, &base, files, |p, s| {
                            progress(90 + p.min(99) / 10, s)
                        })
                    }
                    Err(err) => {
                        let _ = tx.send(Event::FetchFailed(format!("{err:#}")));
                        return;
                    }
                }
            } else if normalize {
                repair::execute_with_counts(&root, &base, false, true, progress)
            } else {
                repair::execute(&root, &base, undo, progress)
            };
            // The add-on receipt may require local file signature checks.
            // Keep those reads on the worker with the rest of the scan.
            let source = ArchiveSource::for_report(&root, &result);
            let plan = conflict_ui::plan(smart, &root, &result);
            let _ = tx.send(Event::Done(result, source, plan));
        });
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(105))
                    .await;
                let mut next = match rx.try_recv() {
                    Ok(event) => event,
                    Err(mpsc::TryRecvError::Empty) => continue,
                    Err(_) => Event::Done(
                        repair::Report {
                            title: "Scan interrupted · Check saved reports".into(),
                            issues: 1,
                            ..Default::default()
                        },
                        None,
                        Default::default(),
                    ),
                };
                // Never let queued progress ticks delay a completed repair.
                for event in rx.try_iter() {
                    next = event;
                }
                let done = this
                    .update(cx, |s, cx| {
                        cx.notify();
                        match next {
                            Event::Stage(p, stage) => {
                                if s.check.archive.accepts_progress(p) {
                                    s.check.progress = p;
                                    s.check.stage = stage;
                                }
                                false
                            }
                            Event::FetchFailed(message) => {
                                s.check.busy = false;
                                s.check.progress = 100;
                                let cancelled = matches!(s.check.archive, Archive::Cancelling);
                                s.check.archive = Archive::Idle;
                                s.check.stage = if cancelled {
                                    "Restore cancelled · No files changed"
                                } else {
                                    "Could not restore files"
                                }
                                .into();
                                s.check.archive_error = (!cancelled).then_some(message);
                                s.say(s.check.stage.clone(), !cancelled);
                                true
                            }
                            Event::Done(mut result, source, plan) => {
                                s.check.busy = false;
                                s.check.archive = Archive::Idle;
                                if result.fixes > 0 {
                                    s.undo = None;
                                }
                                s.apply_conflict_switches(plan, &mut result);
                                s.check.summary = Summary::new(&result);
                                s.check.source = source;
                                s.check.progress = 100;
                                s.check.stage = if source == Some(ArchiveSource::Base) {
                                    "Base mod files needed".into()
                                } else {
                                    result_title(&result).to_owned()
                                };
                                s.check.available =
                                    repair::latest(&repair::history(&s.check.root)).is_some();
                                s.check.protected = repair::protected(&s.check.root);
                                s.check.log_saved = result.path.is_file();
                                if result.fixes > 0 {
                                    s.pending_reload = true;
                                    s.refresh();
                                }
                                s.say(s.check.stage.clone(), result.issues > 0);
                                s.check.result = result;
                                true
                            }
                        }
                    })
                    .unwrap_or(true);
                if done {
                    break;
                }
            }
        })
        .detach();
        cx.notify()
    }
    pub(super) fn check_mod(&mut self, i: usize, undo: bool, cx: &mut Context<Self>) {
        if !self.tools.settings.repair_alpha {
            return;
        }
        if self
            .mods
            .get(i)
            .and_then(|m| m.target.as_ref())
            .is_some_and(|t| t.source != t.current)
        {
            self.say("Switch Outfit target to Original before repairing", true);
            cx.notify();
            return;
        }
        if self.check.busy {
            return;
        }
        let key = collection::key(&self.mods[i].path);
        if self
            .active
            .iter()
            .chain(self.waiting.iter())
            .any(|j| j.replace.as_ref().is_some_and(|source| source.key == key))
        {
            self.say("Wait for the queued update before repairing this mod", true);
            cx.notify();
            return;
        }
        self.check = Panel {
            open: true,
            root: self.mods[i].path.clone(),
            name: panel_name(&self.mods[i].name, self.mods[i].file_id).to_owned(),
            ..Default::default()
        };
        self.confirm = false;
        self.capture = None;
        self.launch_check(undo, cx)
    }
    pub(super) fn check_view(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = &self.check;
        let r = &p.result;
        let finished = !p.busy && r.title == "Done";
        let requires_base = p.source == Some(ArchiveSource::Base);
        let blocked = mesh_missing(r) || requires_base;
        let rolled_back = r.title.starts_with("Rolled back");
        let can_reload = !p.busy
            && !blocked
            && !p.summary.removed_recovery
            && (rolled_back || finished && (r.fixes > 0 || !r.meshes.is_empty()));
        let confidence = p
            .summary
            .confidence
            .filter(|_| finished)
            .map(|c| c.feedback(p.feedback));
        let status_color = if p.busy {
            accent()
        } else if r.issues > 0
            || p.reserve_error.is_some()
            || p.archive_error.is_some()
            || blocked
            || p.summary.removed_recovery
        {
            WARNING
        } else if let Some(level) = confidence {
            level.color()
        } else {
            accent()
        };
        let buttons = if p.busy {
            0.
        } else {
            (if self.layout_width() < 830. {
                207.
            } else {
                246.
            }) + if p.available { 95. } else { 0. }
        };
        let room = (self.layout_width() - 218. - 40. - buttons).max(64.);
        let size = if p.name.chars().count() > 23 || room < 240. {
            17.
        } else {
            20.
        };
        let name = fitted_label(cx, &p.name, room, size, FontWeight::BLACK, true);
        let mut top = row().gap_1().flex_none().child(
            col()
                .min_w_0()
                .flex_1()
                .overflow_hidden()
                .child(text("MOD REPAIR · EARLY ALPHA", 11., WARNING))
                .child(text(name, size, WHITE)),
        );
        if !p.busy {
            top = top.child(
                btn("repair-history")
                    .px_2()
                    .child("Logs")
                    .on_click(cx.listener(|s, _, _, _| {
                        let _ = Command::new("explorer.exe")
                            .arg(repair::history(&s.check.root))
                            .spawn();
                    })),
            );
            if p.available {
                top = top.child(
                    btn("repair-rollback")
                        .child("Roll back")
                        .text_color(rgb(0xffbf9e))
                        .on_click(cx.listener(|s, _, _, cx| s.launch_check(true, cx))),
                )
            }
            top = top
                .child(
                    action("repair-again", "repair", 0xff8100)
                        .child(if self.layout_width() < 830. {
                            "Run"
                        } else {
                            "Run again"
                        })
                        .on_click(cx.listener(|s, _, _, cx| s.launch_check(false, cx))),
                )
                .child(primary("repair-close").child("Done").on_click(cx.listener(
                    |s, _, _, cx| {
                        s.check.open = false;
                        cx.notify()
                    },
                )));
        }
        let mut body = col()
            .id(if p.busy {
                "repair-progress"
            } else if p.details {
                "repair-details"
            } else {
                "repair-report"
            })
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .gap_2()
            .p_3()
            .rounded(px(10.))
            .bg(rgb(PANEL));
        if p.busy {
            body = match p.archive {
                Archive::Downloading(_) => body.child(action_row(
                    btn("repair-cancel-restore")
                        .child("Cancel")
                        .on_click(cx.listener(|s, _, _, cx| {
                            s.check.archive.cancel();
                            s.check.stage = if matches!(s.check.archive, Archive::Cancelling) {
                                "Cancelling download"
                            } else {
                                "Finishing file restore"
                            }
                            .into();
                            cx.notify();
                        })),
                    if requires_base {
                        format!(
                            "Checking the linked base mod for {}. Existing files are kept.",
                            files(r.missing.len())
                        )
                    } else {
                        format!(
                            "Checking the original archive for {}. Existing files are kept.",
                            files(r.missing.len())
                        )
                    },
                )),
                Archive::Cancelling => body.child(paragraph(
                    "Stopping the download. No files have been changed.",
                    DIM,
                )),
                Archive::Applying => body.child(paragraph(
                    "Saving verified files and checking the outfit again.",
                    DIM,
                )),
                Archive::Idle => body.child(paragraph(
                    "Checking mod files, textures and mesh data…",
                    DIM,
                )),
            };
        } else {
            if !p.details {
                if finished && let Some(hint) = r.reload_hint() {
                    body = body.child(paragraph(hint, WARNING).flex_none());
                }
                if let Some(needed) = r.requirement {
                    body = body.child(crate::outfit_hint(needed));
                }
                if p.feedback.is_none()
                    && !matches!(confidence, Some(Confidence::PreviouslyChecked(_)))
                {
                    for message in &p.summary.memory {
                        let color = if message.starts_with("Previously marked broken") {
                            WARNING
                        } else {
                            DIM
                        };
                        body = body.child(paragraph(message.clone(), color).flex_none());
                    }
                }
                if let Some(row) = self.switched_outfits_row(cx) {
                    body = body.child(row);
                }
                if finished && p.source.is_some() {
                    let (label, help) = restore_action(requires_base);
                    body = body.child(action_row(
                        control("repair-restore-files", Face::Yellow)
                            .child(label)
                            .on_click(
                                cx.listener(|s, _, _, cx| s.run_repair(false, false, true, cx)),
                            ),
                        help,
                    ));
                    if let Some(message) = &p.archive_error {
                        body = body.child(paragraph(message.clone(), WARNING).flex_none());
                    }
                }
                if !p.summary.warnings.is_empty() {
                    body = body.child(
                        text("NEEDS REVIEW", 11., WARNING)
                            .font_weight(FontWeight::BOLD)
                            .flex_none(),
                    );
                    for warning in &p.summary.warnings {
                        body = body.child(paragraph(warning.clone(), WHITE).flex_none());
                    }
                }
                if finished && !r.missing.is_empty() && p.source.is_none() {
                    let hint = "No original download is on record. Copy the missing files from the original archive, then run repair again.";
                    body = body.child(paragraph(hint, DIM).flex_none());
                }
                if !p.summary.changes.is_empty() {
                    body = body.child(
                        text(
                            if rolled_back {
                                "ROLLBACK"
                            } else {
                                "WHAT CHANGED"
                            },
                            11.,
                            accent(),
                        )
                        .font_weight(FontWeight::BOLD)
                        .flex_none(),
                    );
                    for change in p.summary.changes.iter().take(4) {
                        body = body.child(paragraph(change.clone(), WHITE).flex_none());
                    }
                    if p.summary.changes.len() > 4 {
                        body =
                            body.child(paragraph("See Details for all changes.", DIM).flex_none());
                    }
                }
            }
            if finished && !p.details {
                if !blocked && self.mods.iter().any(|m| m.path == p.root && !m.enabled) {
                    let smart =
                        !self.tools.settings.manual && !categories::is_type(self.agent().id);
                    body = body.child(action_row(
                        primary("activate-fixed")
                            .child("Enable mod")
                            .on_click(cx.listener(|s, _, _, cx| {
                                if let Some(i) = s
                                    .mods
                                    .iter()
                                    .position(|m| m.path == s.check.root && !m.enabled)
                                {
                                    s.check.open = false;
                                    s.switch(i, cx);
                                }
                            })),
                        if smart {
                            "Smart switching turns off conflicting mods."
                        } else {
                            "Disable conflicting mods before enabling this one."
                        },
                    ));
                }
                let reserved =
                    !self.tools.settings.disable_swap_reserve && self.swaps.covers(&p.root);
                if r.missing.is_empty() {
                    let guide = if p.summary.estimated_weights && !rolled_back {
                        "Press F10 in ZZZ, switch away and back, then check movement. Roll back if the outfit stretches or clips."
                    } else if r.requirement.is_some() && reserved {
                        "F10 swap protection is on. Reload the area once after adding a larger outfit."
                    } else if r.requirement.is_some() {
                        ""
                    } else if reserved {
                        "F10 swap protection is on. Press F10 in ZZZ. Reload the area once if this outfit needs more space than before."
                    } else if !r.meshes.is_empty() {
                        "Press F10 in ZZZ and switch to another character and back. If parts are still missing, restart ZZZ with the outfit enabled."
                    } else if r.fixes > 0 {
                        "Press F10 in ZZZ to check the file changes. No matching mesh draw was verified."
                    } else if r.issues == 0 {
                        "No supported mesh draw matched. Texture-only mods may have no mesh."
                    } else {
                        ""
                    };
                    if !guide.is_empty() && (r.reload_capacity == 0 || p.summary.estimated_weights)
                    {
                        body = body.child(paragraph(guide, DIM).flex_none());
                    }
                }
                if p.log_saved && !blocked {
                    let mut line = row().gap_2().flex_none().child(text(
                        match p.feedback {
                            Some(true) => "Marked working",
                            Some(false) => "Marked broken",
                            None => "Checked in ZZZ?",
                        },
                        12.,
                        DIM,
                    ));
                    for (id, label, ok) in [
                        ("repair-ok", "Looks right", true),
                        ("repair-bad", "Still broken", false),
                    ] {
                        let color = match (p.feedback, ok) {
                            (Some(true), true) => accent(),
                            (Some(false), false) => WARNING,
                            _ => WHITE,
                        };
                        line = line.child(
                            btn(id)
                                .child(label)
                                .text_color(rgb(color))
                                .on_click(cx.listener(move |s, _, _, cx| {
                                    let r = &s.check.result;
                                    let outcome = serde_json::json!({
                                        "schema": 1,
                                        "app": env!("CARGO_PKG_VERSION"),
                                        "database": repair::recipe_revision(),
                                        "verified_draws": r.verified_draws,
                                        "changes": r.fixes,
                                        "issues": r.issues,
                                        "looks_correct": ok
                                    });
                                    let path = r.path.with_file_name("visual-check.json");
                                    if library::atomic(&path, outcome.to_string().as_bytes()).is_ok() {
                                        s.check.feedback = Some(ok);
                                        let message = if ok {
                                            "Saved locally · Repair checks past results for matching files"
                                        } else {
                                            "Marked broken · Excluded from repair memory"
                                        };
                                        s.say(message, false);
                                    } else {
                                        s.say("Could not save your visual check", true)
                                    }
                                    cx.notify()
                                })),
                        );
                    }
                    body = body.child(line);
                }
                if let Some((button, help)) = draw_action(r) {
                    let help = if blocked {
                        "Only affects verified parts. Missing files still need recovery."
                    } else {
                        help
                    };
                    body = body.child(action_row(
                        action("normalize-draw", "repair", 0xff8100)
                            .child(button)
                            .on_click(cx.listener(|s, _, _, cx| s.run_check(false, true, cx))),
                        help,
                    ));
                }
                if (!reserved && !r.meshes.is_empty()) || p.protected {
                    let on = p.protected;
                    body = body.child(action_row(
                        btn("protect")
                            .child(if on {
                                "Remove reserve"
                            } else {
                                "Protect swaps"
                            })
                            .on_click(cx.listener(move |s, _, _, cx| {
                                let p = &mut s.check;
                                let result = if on {
                                    repair::unprotect(&p.root)
                                } else {
                                    repair::protect(&p.root, &p.result)
                                };
                                match result {
                                    Ok(()) => {
                                        p.protected = !on;
                                        p.reserve_error = None;
                                        p.stage = if blocked && on {
                                            "Reserve removed · Files still missing"
                                        } else if blocked {
                                            "Reserve saved · Files still missing"
                                        } else if on {
                                            "Reserve removed · Press F10"
                                        } else {
                                            "Swap protection saved · Press F10"
                                        }
                                        .into();
                                    }
                                    Err(e) => {
                                        p.protected = repair::protected(&p.root);
                                        p.reserve_error = Some(e.to_string());
                                    }
                                }
                                cx.notify()
                            })),
                        if on {
                            "Swap protection is on. Mesh space stays reserved while the mod is off."
                        } else {
                            "Reserve mesh space if parts disappear after changing outfits."
                        },
                    ));
                    if let Some(error) = &p.reserve_error {
                        body = body.child(paragraph(error.clone(), WARNING).flex_none());
                    }
                }
            }
            if p.details {
                body = body.child(action_row(
                    btn("repair-database")
                        .child(if p.updating_rules {
                            "Checking…"
                        } else {
                            "Check for fixes"
                        })
                        .on_click(cx.listener(|s, _, _, cx| s.check_recipes(cx))),
                    format!(
                        "Database v{}  ·  {} file references checked",
                        repair::recipe_revision(),
                        r.checked
                    ),
                ));
                if let Some(error) = &p.archive_error {
                    body = body.child(paragraph(error.clone(), WARNING).flex_none());
                }
                for line in r.lines.iter().take(p.detail_limit) {
                    let color = if line.starts_with("Note")
                        || line.starts_with("On activation")
                        || line.starts_with("Possible conflicts")
                        || line.starts_with("Removed")
                    {
                        WARNING
                    } else if line.starts_with("Change")
                        || line.starts_with("Restored")
                        || line.starts_with("Saved")
                    {
                        accent()
                    } else {
                        WHITE
                    };
                    body = body.child(paragraph(line.clone(), color).flex_none());
                }
                if p.detail_limit < r.lines.len() {
                    body = body.child(
                        btn("repair-more-details")
                            .flex_none()
                            .child("Show more entries")
                            .on_click(cx.listener(|s, _, _, cx| {
                                s.check.detail_limit = s.check.detail_limit.saturating_add(250);
                                cx.notify();
                            })),
                    );
                }
            }
        }
        let mut bottom = row().gap_2().flex_none();
        if !p.busy {
            if can_reload {
                bottom = bottom.child(text("F10 · Reload in ZZZ", 12., DIM));
            }
            bottom = bottom.child(div().flex_1());
            if !r.lines.is_empty() {
                bottom = bottom.child(
                    btn("repair-toggle-details")
                        .child(if p.details { "Summary" } else { "Details" })
                        .on_click(cx.listener(|s, _, _, cx| {
                            s.check.details = !s.check.details;
                            cx.notify();
                        })),
                );
            }
            if p.log_saved {
                bottom = bottom.child(btn("open-log").child("Open full log").on_click(cx.listener(
                    |s, _, _, _| {
                        let _ = Command::new("notepad.exe")
                            .arg(&s.check.result.path)
                            .spawn();
                    },
                )))
            }
        }
        col()
            .size_full()
            .p_4()
            .gap_3()
            .child(top)
            .child(
                col()
                    .flex_none()
                    .relative()
                    .child(skin::surface(skin::Surface::Speech, 18.))
                    .p_4()
                    .gap_2()
                    .child(
                        row()
                            .gap_2()
                            .child(
                                text(p.stage.clone(), 16., WHITE)
                                    .min_w_0()
                                    .flex_1()
                                    .truncate(),
                            )
                            .when(p.busy, |d| {
                                d.child(text(format!("{}%", p.progress), 13., status_color))
                            }),
                    )
                    .when(p.busy, |d| {
                        d.child(
                            div().rounded_full().w_full().h(px(5.)).bg(rgb(LINE)).child(
                                div()
                                    .rounded_full()
                                    .h_full()
                                    .w(relative(p.progress as f32 / 100.))
                                    .bg(rgb(status_color)),
                            ),
                        )
                    })
                    .when_some(confidence, |d, level| d.child(level.view()))
                    .when(!p.busy, |d| {
                        d.child(paragraph(result_counts(r), status_color))
                    }),
            )
            .child(body)
            .child(bottom)
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::{
        Archive, Summary, draw_action, draw_change, mesh_missing, repair, result_counts,
        result_title, store,
    };

    #[test]
    fn keep_authored_numbers_in_outfit_names() {
        assert_eq!(
            super::panel_name("Lucy Helmet Add-on - 1355577", 1355577),
            "Lucy Helmet Add-on"
        );
        assert_eq!(super::panel_name("Outfit - 2025", 1355577), "Outfit - 2025");
        assert_eq!(super::panel_name("Outfit - 0", 0), "Outfit - 0");
        assert_eq!(super::panel_name("丽娜 - 21", 21), "丽娜");
    }

    fn completed() -> repair::Report {
        repair::Report {
            title: "Done".into(),
            ..Default::default()
        }
    }

    #[test]
    fn linked_base_is_distinct_from_an_ordinary_restore() {
        let (button, help) = super::restore_action(true);
        assert_eq!(button, "Get base files");
        assert!(help.contains("base mod") && help.contains("linked GameBanana archive"));
        assert!(help.contains("restore only the missing files"));
        let (button, help) = super::restore_action(false);
        assert_eq!(button, "Restore files");
        assert!(!help.contains("base mod"));
    }

    #[test]
    fn confidence_requires_matched_draws_and_an_actual_repair() {
        use super::Confidence::*;
        let mut r = completed();
        r.checked = 6;
        r.fixes = 1;
        assert!(matches!(Summary::new(&r).confidence, Some(Limited(_))));
        r.verified_draws = 1;
        r.meshes.insert("hair".into(), (6953, 40));
        assert_eq!(Summary::new(&r).confidence, Some(High));
        r.rebuildable = 1;
        assert!(matches!(Summary::new(&r).confidence, Some(Limited(_))));
        r.rebuildable = 0;
        r.meshes.insert("body".into(), (7097, 40));
        assert!(matches!(Summary::new(&r).confidence, Some(Limited(_))));
        r.verified_draws = 2;
        r.fixes = 0;
        assert!(matches!(Summary::new(&r).confidence, Some(Limited(_))));
        r.fixes = 1;
        r.lines = vec!["Info   Hair · Custom layout left intact.".into()];
        assert!(matches!(Summary::new(&r).confidence, Some(Limited(_))));
        r.lines = vec!["On activation   Shared overrides · Other outfit".into()];
        assert!(matches!(Summary::new(&r).confidence, Some(Limited(_))));
        r.issues = 1;
        assert!(matches!(Summary::new(&r).confidence, Some(Incomplete(_))));
        r.title = "Rolled back".into();
        assert_eq!(Summary::new(&r).confidence, None);
        r.title = "Repair interrupted".into();
        assert_eq!(Summary::new(&r).confidence, None);
    }

    #[test]
    fn confidence_distinguishes_prior_evidence_from_the_current_visual_check() {
        use super::Confidence::*;
        let mut r = completed();
        r.fixes = 1;
        r.verified_draws = 1;
        r.checked = 8;
        r.meshes.insert("body".into(), (7097, 40));
        r.lines = vec![
            "Memory   Matched a previously confirmed repair".into(),
            "Change   Body · estimated missing skin weights on 6 vertices using nearby rows".into(),
        ];
        let summary = Summary::new(&r);
        assert_eq!(summary.memory, ["Matched a previously confirmed repair"]);
        let level = summary.confidence.unwrap();
        assert_eq!(level.feedback(None), Experimental);
        assert_eq!(level.feedback(Some(true)), Confirmed);
        assert_eq!(level.feedback(Some(false)), Broken);
        assert_eq!(High.feedback(Some(false)), Broken);
        r.fixes = 0;
        r.lines = vec!["Memory   You marked these exact files working in ZZZ.".into()];
        assert_eq!(Summary::new(&r).confidence, Some(PreviouslyChecked(true)));
        r.lines =
            vec!["Memory   Previously marked broken. This result is excluded from reuse.".into()];
        let prior = Summary::new(&r).confidence.unwrap();
        assert_eq!(prior, PreviouslyChecked(false));
        assert_eq!(prior.feedback(Some(true)), Confirmed);
        r.missing.push("body.ib".into());
        let missing = Summary::new(&r).confidence.unwrap();
        assert!(matches!(missing.feedback(Some(true)), Incomplete(_)));
    }

    #[test]
    fn alternative_summary_identifies_the_selected_folder_or_the_manual_choice() {
        let mut r = completed();
        r.fixes = 1;
        r.lines = vec!["Change   Kept Thicc · Paused Slim".into()];
        assert_eq!(Summary::new(&r).changes, ["Kept Thicc · Paused Slim"]);
        r.fixes = 0;
        r.issues = 1;
        r.lines = vec!["Note   Choose one outfit folder · Slim, Thicc".into()];
        assert!(
            Summary::new(&r)
                .warnings
                .iter()
                .any(|w| w.contains("DISABLED_"))
        );
    }

    #[test]
    fn warnings_keep_key_conflicts_and_missing_mesh_files_separate() {
        let mut r = completed();
        r.missing = ["A.dds", "B.dds", "C.dds", "Z.ib"].map(Into::into).to_vec();
        r.lines
            .push("On activation   Shared shortcuts · Test · F11".into());
        let summary = Summary::new(&r);
        assert!(summary.warnings[0].starts_with("Missing · Z.ib"));
        assert!(summary.warnings[1].contains("shortcut"));
        assert!(!summary.warnings.join(" ").contains("resources"));
    }

    #[test]
    fn missing_mesh_takes_priority_over_follow_on_diagnostics() {
        let mut r = completed();
        r.missing.push(r"JaneDoe Short Hair\janedoehaira.IB".into());
        r.issues = 3;
        r.lines=vec![
            "Note   resourcejanedoehairaib · janedoehaira.ib · missing file, restore from the original archive".into(),
            "Note   24323bf9 · skipped shared ID or incompatible mesh layout".into(),
            "Note   janedoehair · Legacy position draw has no active vertex limit.".into(),
        ];
        assert!(mesh_missing(&r));
        assert_eq!(result_title(&r), "Missing mesh file");
        assert!(result_counts(&r).contains("1 file missing"));
        let summary = Summary::new(&r);
        assert!(summary.changes.is_empty());
        assert_eq!(summary.warnings, ["Missing · janedoehaira.IB"]);
        r.missing[0] = "Face.dds".into();
        assert!(!mesh_missing(&r));
        assert_eq!(result_title(&r), "Missing texture");
        r.missing.push("Body.bUf".into());
        assert!(mesh_missing(&r));
        assert!(result_counts(&r).contains("2 files missing"));
    }

    #[test]
    fn recovered_draw_shows_the_file_name_and_before_after_counts() {
        let mut r = completed();
        r.fixes = 3;
        r.recovered = 1;
        r.draw_fixes = 2;
        r.lines=vec![
            r"Change   Restored JaneDoe Short Hair No Tie\janedoehaira.ib from the original GameBanana file".into(),
            "Change   Jane Hair · draw 9125 → 8963 vertices · UV stride 32 → 24 for 8963 vertices · 24323bf9 → 33a09cfe · first index 33780 → 16986".into(),
            "Change   janedoehair · Position 33a09cfe → Blend e42717df · restored limit of 8963 vertices at stride 40".into(),
            r"Saved   JaneDoe Short Hair No Tie\JaneDoe.ini".into(),
        ];
        let summary = Summary::new(&r);
        assert_eq!(
            summary.changes,
            [
                "Restored janedoehaira.ib",
                "Jane Hair · 9125 → 8963 vertices"
            ]
        );
        assert!(summary.warnings.is_empty());
        assert!(result_counts(&r).contains("1 file restored"));
        assert!(result_title(&r).starts_with("File restored"));
        r.recovered = 2;
        assert!(result_title(&r).starts_with("Files restored"));
        assert!(result_counts(&r).contains("2 files restored"));
    }

    #[test]
    fn surface_estimates_remain_visible_next_to_draw_corrections() {
        for verb in ["estimated", "reconstructed"] {
            let mut r = completed();
            r.fixes = 2;
            r.lines = vec![
                "Change   Corin Bear · draw 6203 → 6202 vertices".into(),
                format!(
                    "Change   Corin Bear · {verb} missing skin weights on 6 vertices using nearby rows"
                ),
            ];
            let result = Summary::new(&r);
            assert!(result.estimated_weights);
            assert_eq!(
                result.changes[0],
                "Corin Bear · Estimated animation weights for 6 vertices"
            );
            assert!(result.changes[1].contains("6203 → 6202"));
        }
        assert!(
            super::estimated_weights(
                "Corin Bear · replaced non-finite skin weights for 6 vertices"
            )
            .is_none()
        );
    }

    #[test]
    fn summaries_preserve_preset_numbers_and_distinguish_index_counts() {
        let line = "ZhuYuan Body · $swapvar = 2 draw 27900 → 22190 · $swapvar = 4 draw 27231 → 21521 · reserved 27900 vertices for the largest preset";
        assert_eq!(
            draw_change(line).as_deref(),
            Some("ZhuYuan Body · preset 2 · 27900 → 22190, preset 4 · 27231 → 21521 vertices")
        );
        assert_eq!(
            draw_change("line 78 · [textureoverridebodya] drawindexed · 55836,0,0 → 49128, 0, 0")
                .as_deref(),
            Some("Draw size · 55836 → 49128 indices")
        );
        assert_eq!(
            draw_change("line 11 · [textureoverridehair] hash · 12345678 → 23456789"),
            None
        );
    }

    #[test]
    fn rollback_distinguishes_removed_recoveries_from_restored_configs() {
        let r = repair::Report {
            title: "Rolled back · Press F10 in ZZZ".into(),
            fixes: 2,
            lines: vec![
                "Removed   1 file added by the last repair".into(),
                r"Restored   JaneDoe Short Hair\JaneDoe.ini".into(),
            ],
            ..Default::default()
        };
        let summary = Summary::new(&r);
        assert!(summary.removed_recovery);
        assert_eq!(
            summary.changes,
            [
                "Removed 1 file added by the last repair",
                "Restored JaneDoe.ini"
            ]
        );
        assert!(result_counts(&r).starts_with("2 files affected"));
        assert!(!result_title(&r).contains("F10"));
    }

    #[test]
    fn cancelling_ignores_stale_progress_and_cannot_interrupt_publication() {
        let token = store::Transfer::default();
        let mut state = Archive::Downloading(token.clone());
        assert!(state.accepts_progress(78));
        state.cancel();
        state.cancel();
        assert!(!state.accepts_progress(89));
        assert!(!state.accepts_progress(90));
        assert!(matches!(state, Archive::Cancelling));
        assert!(token.commit().is_err());

        let token = store::Transfer::default();
        let mut state = Archive::Downloading(token.clone());
        token.commit().unwrap();
        state.cancel();
        assert!(matches!(state, Archive::Applying));
        assert!(!state.accepts_progress(83));
        assert!(state.accepts_progress(90));
    }

    #[test]
    fn summary_distinguishes_file_edits_and_draw_repairs() {
        let mut r = completed();
        assert!(result_title(&r).contains("No mesh matched"));
        r.fixes = 2;
        assert!(result_counts(&r).contains("Draw fixes  0"));
        assert!(!result_title(&r).contains("Draw repairs"));
        r.draw_fixes = 1;
        assert!(result_title(&r).contains("Draw repairs saved"));
        assert!(result_counts(&r).contains("Draw fixes  1"));
        r.issues = 1;
        assert!(result_title(&r).contains("Review notes"));
    }

    #[test]
    fn opt_in_describes_both_adjustments_and_requires_a_finished_check() {
        let mut r = completed();
        assert!(draw_action(&r).is_none());
        r.rebuildable = 2;
        assert_eq!(draw_action(&r).unwrap().0, "Rebuild draws");
        r.optional_draws = 1;
        let (button, help) = draw_action(&r).unwrap();
        assert_eq!(button, "Rebuild draws");
        assert!(help.contains("vertex counts"));
        r.rebuildable = 0;
        assert_eq!(draw_action(&r).unwrap().0, "Match vertex counts");
        r.title = "Operation stopped".into();
        assert!(draw_action(&r).is_none());
        assert!(!result_counts(&r).contains("restored"));
        r.title = "Rolled back · Press F10 in ZZZ".into();
        assert!(draw_action(&r).is_none());
        assert!(result_counts(&r).contains("affected"));
    }
}
