//! Library cover editing is local. The mod, original image and store cache stay intact.
//! Store a bounded, metadata-free master so reopening the editor can zoom back out.
use super::*;
use anyhow::{Result, ensure};
use image::{DynamicImage, ImageDecoder, ImageFormat, ImageReader, imageops::FilterType};
use sha2::{Digest, Sha256};
use std::{
    io::Cursor,
    path::{Path, PathBuf},
    sync::Arc,
};

#[path = "cover_motion.rs"]
mod animated;
pub(crate) use animated::validate_tile;

fn is_format(path: &Path, ext: &str) -> bool {
    path.extension()
        .is_some_and(|s| s.eq_ignore_ascii_case(ext))
}

// GPUI only advances animations on stateful images. Key each GIF by its
// immutable file so a replacement never reuses a stale frame index.
pub(crate) fn artwork(path: PathBuf) -> gpui::Img {
    let id = is_format(&path, "gif").then(|| SharedString::from(format!("art-{}", path.display())));
    let mut image = img(path);
    image.interactivity().element_id = id.map(Into::into);
    image
}

const MAX_SIDE: u32 = 2048;
const MAX_ZOOM: f32 = 4.;

#[derive(Clone, Copy, PartialEq, Debug)]
struct Crop {
    width: u32,
    height: u32,
    x: f32,
    y: f32,
    zoom: f32,
}

impl Crop {
    fn new((width, height): (u32, u32)) -> Self {
        Self {
            width,
            height,
            x: width as f32 * 0.5,
            y: height as f32 * 0.5,
            zoom: 1.,
        }
    }
    fn side(&self) -> u32 {
        ((self.width.min(self.height) as f32 / self.zoom).round() as u32).max(1)
    }
    fn constrain(&mut self) {
        let half = self.side() as f32 * 0.5;
        self.x = self.x.clamp(half, self.width as f32 - half);
        self.y = self.y.clamp(half, self.height as f32 - half);
    }
    fn magnify(&mut self, amount: f32) {
        self.zoom = (self.zoom + amount).clamp(1., MAX_ZOOM);
        self.constrain();
    }
    fn pan(&mut self, dx: f32, dy: f32, side: f32) {
        let scale = self.side() as f32 / side.max(1.);
        self.x -= dx * scale;
        self.y -= dy * scale;
        self.constrain();
    }
    fn rect(self) -> (u32, u32, u32) {
        let n = self.side();
        let half = n as f32 * 0.5;
        (
            (self.x - half).round() as u32,
            (self.y - half).round() as u32,
            n,
        )
    }
    fn restore(size: (u32, u32), x: u32, y: u32, n: u32) -> Option<Self> {
        if n == 0 || n > size.0.min(size.1) || x > size.0 - n || y > size.1 - n {
            return None;
        }
        let mut crop = Self::new(size);
        crop.magnify(size.0.min(size.1) as f32 / n as f32 - 1.);
        if crop.side() != n {
            return None;
        }
        crop.x = x as f32 + n as f32 * 0.5;
        crop.y = y as f32 + n as f32 * 0.5;
        Some(crop)
    }
}

fn read_image(path: &Path) -> Result<DynamicImage> {
    use std::io::Read;
    let file = fs::File::open(path)?;
    const LIMIT: u64 = 32 << 20;
    ensure!(file.metadata()?.is_file(), "Choose a local image");
    let mut raw = Vec::new();
    file.take(LIMIT + 1).read_to_end(&mut raw)?;
    ensure!(raw.len() as u64 <= LIMIT, "Choose an image under 32 MB");
    let mut input = ImageReader::new(Cursor::new(raw)).with_guessed_format()?;
    ensure!(
        matches!(
            input.format(),
            Some(ImageFormat::Png | ImageFormat::Jpeg | ImageFormat::WebP)
        ),
        "Choose PNG, JPEG, WebP, GIF or MP4"
    );
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(16384);
    limits.max_image_height = Some(16384);
    limits.max_alloc = Some(192 << 20);
    input.limits(limits);
    let mut decoder = input.into_decoder()?;
    let (w, h) = decoder.dimensions();
    ensure!(
        w > 0
            && h > 0
            && u64::from(w) * u64::from(h) <= 40_000_000
            && decoder.total_bytes() <= 160 << 20,
        "Choose an image up to 40 megapixels"
    );
    let orientation = decoder.orientation().ok();
    let mut img = DynamicImage::from_decoder(decoder)?;
    if let Some(o) = orientation {
        img.apply_orientation(o);
    }
    if img.width().max(img.height()) > MAX_SIDE {
        img = img.resize(MAX_SIDE, MAX_SIDE, FilterType::Triangle);
    }
    Ok(DynamicImage::ImageRgba8(img.into_rgba8()))
}

fn record<'a>(file: &'a str, suffix: &str) -> Option<(&'a str, u32, u32, u32)> {
    let name = file.strip_prefix("crop-")?.strip_suffix(suffix)?;
    let mut parts = name.split('-');
    let key = parts.next()?;
    if key.len() != 64 || !key.bytes().all(|v| v.is_ascii_hexdigit()) {
        return None;
    }
    let x = parts.next()?.parse().ok()?;
    let y = parts.next()?.parse().ok()?;
    let n = parts.next()?.parse().ok()?;
    if parts.next().is_some() {
        return None;
    }
    Some((key, x, y, n))
}

fn master(dir: &Path, file: &str) -> Option<(DynamicImage, Crop)> {
    let (key, x, y, n) = record(file, ".png")?;
    let image = read_image(&dir.join("Originals").join(format!("{key}.png"))).ok()?;
    let crop = Crop::restore((image.width(), image.height()), x, y, n)?;
    Some((image, crop))
}

fn png(image: &DynamicImage) -> Result<Vec<u8>> {
    let mut bytes = Cursor::new(Vec::new());
    image.write_to(&mut bytes, ImageFormat::Png)?;
    Ok(bytes.into_inner())
}

fn save(dir: &Path, image: &DynamicImage, crop: Crop) -> Result<String> {
    ensure!(
        (image.width(), image.height()) == (crop.width, crop.height),
        "Source changed"
    );
    let (x, y, n) = crop.rect();
    ensure!(
        Crop::restore((crop.width, crop.height), x, y, n).is_some(),
        "Invalid crop"
    );
    fs::create_dir_all(dir)?;
    ensure!(collection::real(dir), "Linked cover folder");
    let originals = dir.join("Originals");
    fs::create_dir_all(&originals)?;
    ensure!(collection::real(&originals), "Linked originals folder");
    let bytes = png(image)?;
    let key = format!("{:x}", Sha256::digest(&bytes));
    let name = format!("crop-{key}-{x}-{y}-{n}.png");
    let mut tile = image.crop_imm(x, y, n, n);
    if n > 768 {
        tile = tile.resize_exact(768, 768, FilterType::Lanczos3);
    }
    atomic(&originals.join(format!("{key}.png")), &bytes)?;
    atomic(&dir.join(&name), &png(&tile)?)?;
    Ok(name)
}

enum Source {
    Still(DynamicImage),
    Animated(animated::Animation),
}

struct Art {
    source: Arc<Source>,
    preview: Arc<RenderImage>,
    crop: Crop,
    drag: Option<(Point<Pixels>, Crop)>,
}
impl Art {
    fn open(path: PathBuf, saved: Option<String>) -> Result<Self> {
        let video = is_format(&path, "mp4");
        if video || is_format(&path, "gif") {
            let original = saved
                .as_deref()
                .and_then(|name| record(name, ".gif"))
                .and_then(|(key, x, y, n)| {
                    let file = home()
                        .join("Covers")
                        .join("Originals")
                        .join(format!("{key}.gif"));
                    let (animation, crop, frames) = animated::Animation::open(&file, false).ok()?;
                    let restored = Crop::restore((crop.width, crop.height), x, y, n)?;
                    Some((animation, restored, frames))
                });
            let (animation, crop, frames) = match original {
                Some(saved) => saved,
                None => animated::Animation::open(&path, video)?,
            };
            return Ok(Self {
                source: Arc::new(Source::Animated(animation)),
                preview: Arc::new(RenderImage::new(frames)),
                crop,
                drag: None,
            });
        }
        let (image, crop) =
            if let Some(source) = saved.and_then(|name| master(&home().join("Covers"), &name)) {
                source
            } else {
                let image = read_image(&path)?;
                let crop = Crop::new((image.width(), image.height()));
                (image, crop)
            };
        let mut pixels = image.to_rgba8();
        for p in pixels.chunks_exact_mut(4) {
            p.swap(0, 2);
        }
        let preview = Arc::new(RenderImage::new(vec![image::Frame::new(pixels)]));
        Ok(Self {
            source: Arc::new(Source::Still(image)),
            preview,
            crop,
            drag: None,
        })
    }
    fn release(self, cx: &mut Context<Ui>) {
        let preview = self.preview;
        cx.defer(move |app| app.drop_image(preview, None));
    }
}

pub(super) struct Editor {
    key: String,
    title: String,
    saved: Option<String>,
    art: Option<Art>,
    session: Arc<()>,
    busy: Option<&'static str>,
    error: Option<String>,
}

impl Ui {
    pub(super) fn cover(&mut self, i: usize, cx: &mut Context<Self>) {
        let Some(m) = self.mods.get(i) else {
            return;
        };
        let key = collection::key(&m.path);
        let saved = self.tools.settings.covers.get(&key).cloned();
        let initial = m.cover.clone();
        let name = m.name.clone();
        self.close_cover_editor(cx);
        self.cover_editor = Some(Editor {
            key,
            title: name,
            saved: saved.clone(),
            art: None,
            busy: None,
            error: None,
            session: Arc::new(()),
        });
        self.capture = None;
        self.field = Field::None;
        self.cover_focus = false;
        self.tools.menu = None;
        self.tools.typing = false;
        if let Some(path) = initial {
            self.load_cover(path, saved, cx);
        }
        cx.notify();
    }

    pub(super) fn close_cover_editor(&mut self, cx: &mut Context<Self>) {
        if let Some(editor) = self.cover_editor.take() {
            if let Some(art) = editor.art {
                art.release(cx);
            }
            cx.notify();
        }
    }

    fn session(&mut self, id: &Arc<()>) -> Option<&mut Editor> {
        self.cover_editor
            .as_mut()
            .filter(|ed| Arc::ptr_eq(&ed.session, id))
    }
    fn load_cover(&mut self, path: PathBuf, saved: Option<String>, cx: &mut Context<Self>) {
        let Some(ed) = self.cover_editor.as_mut() else {
            return;
        };
        let id = ed.session.clone();
        ed.busy = Some(if is_format(&path, "mp4") {
            "Converting MP4 to GIF…"
        } else {
            "Loading cover…"
        });
        ed.error = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { Art::open(path, saved) })
                .await;
            let _ = this.update(cx, |s, cx| {
                let Some(ed) = s.session(&id) else {
                    return;
                };
                ed.busy = None;
                match result {
                    Ok(art) => {
                        if let Some(old) = ed.art.replace(art) {
                            old.release(cx);
                        }
                    }
                    Err(e) => ed.error = Some(format!("Could not open cover · {e}")),
                }
                cx.notify()
            });
        })
        .detach();
    }

    fn choose_cover(&mut self, cx: &mut Context<Self>) {
        let Some(ed) = self.cover_editor.as_mut().filter(|e| e.busy.is_none()) else {
            return;
        };
        let id = ed.session.clone();
        ed.busy = Some("Choosing cover…");
        let prompt = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Choose a cover · PNG, JPEG, WebP, GIF or MP4".into()),
        });
        cx.spawn(async move |this, cx| {
            let paths = prompt.await;
            let _ = this.update(cx, |s, cx| {
                let Some(ed) = s.session(&id) else {
                    return;
                };
                ed.busy = None;
                match paths {
                    Ok(Ok(Some(files))) => {
                        if let Some(p) = files.into_iter().next() {
                            s.load_cover(p, None, cx);
                        }
                    }
                    Ok(Ok(None)) => {}
                    _ => ed.error = Some("Could not open the file picker".into()),
                }
                cx.notify()
            });
        })
        .detach();
    }

    fn publish_cover(&mut self, file: Option<String>, cx: &mut Context<Self>) {
        let Some(ed) = self.cover_editor.as_mut().filter(|e| e.busy.is_none()) else {
            return;
        };
        if self.tools.settings.covers.get(&ed.key) != ed.saved.as_ref()
            || !self
                .mods
                .iter()
                .any(|m| collection::key(&m.path) == ed.key && m.path.is_dir())
        {
            ed.error = Some("Mod changed. Close this editor and reopen the card.".into());
            cx.notify();
            return;
        }
        let mut next = self.tools.settings.clone();
        let msg = if let Some(file) = file {
            next.covers.insert(ed.key.clone(), file);
            "Custom cover saved"
        } else {
            next.covers.remove(&ed.key);
            "Original cover restored"
        };
        if let Err(e) = next.save() {
            ed.error = Some(format!("Could not save cover · {e}"));
            cx.notify();
            return;
        }
        self.tools.settings.covers = next.covers;
        self.close_cover_editor(cx);
        self.refresh();
        self.chime(true);
        self.say(msg, false);
        cx.notify();
    }

    fn save_cover(&mut self, cx: &mut Context<Self>) {
        let Some(ed) = self.cover_editor.as_mut().filter(|e| e.busy.is_none()) else {
            return;
        };
        let Some(art) = &ed.art else {
            return;
        };
        let id = ed.session.clone();
        let image = art.source.clone();
        let crop = art.crop;
        ed.busy = Some("Saving cover…");
        ed.error = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let dir = home().join("Covers");
                    match image.as_ref() {
                        Source::Still(img) => save(&dir, img, crop),
                        Source::Animated(animation) => animation.save(&dir, crop),
                    }
                })
                .await;
            let _ = this.update(cx, |s, cx| {
                let Some(ed) = s.session(&id) else {
                    return;
                };
                ed.busy = None;
                match result {
                    Ok(file) => s.publish_cover(Some(file), cx),
                    Err(e) => ed.error = Some(format!("Could not save cover · {e}")),
                }
                cx.notify()
            });
        })
        .detach();
    }

    fn active_art(&mut self) -> Option<&mut Art> {
        self.cover_editor
            .as_mut()
            .filter(|ed| ed.busy.is_none())?
            .art
            .as_mut()
    }

    pub(super) fn cover_key(&mut self, key: &str, cx: &mut Context<Self>) {
        match key {
            "escape" => return self.close_cover_editor(cx),
            "enter" => return self.save_cover(cx),
            "o" => return self.choose_cover(cx),
            _ => {}
        }
        let Some(art) = self.active_art() else { return };
        let crop = &mut art.crop;
        match key {
            "+" | "=" => crop.magnify(0.1),
            "-" => crop.magnify(-0.1),
            "0" => *crop = Crop::new((crop.width, crop.height)),
            "left" => crop.pan(-1., 0., 100.),
            "right" => crop.pan(1., 0., 100.),
            "up" => crop.pan(0., -1., 100.),
            "down" => crop.pan(0., 1., 100.),
            _ => return,
        }
        art.drag = None;
        cx.notify();
    }

    fn crop_stage(&self, ed: &Editor, side: f32, cx: &mut Context<Self>) -> Div {
        let mut frame = row()
            .size(px(side))
            .flex_none()
            .relative()
            .justify_center()
            .bg(rgb(DARK))
            .overflow_hidden()
            .rounded(px(11.));
        let Some(art) = &ed.art else {
            return frame.child(
                col()
                    .items_center()
                    .gap_2()
                    .child(svg().path("picture").size(px(44.)).text_color(rgb(DIM)))
                    .child(text(ed.busy.unwrap_or("Pick a cover to start"), 14., WHITE)),
            );
        };
        let crop = art.crop;
        let (x, y, n) = crop.rect();
        let scale = side / n as f32;
        frame = frame
            .cursor(if art.drag.is_some() {
                CursorStyle::ClosedHand
            } else {
                CursorStyle::OpenHand
            })
            .child(
                img(art.preview.clone())
                    .id(("art-preview", art.preview.id.0))
                    .absolute()
                    .left(px(-(x as f32) * scale))
                    .top(px(-(y as f32) * scale))
                    .w(px(crop.width as f32 * scale))
                    .h(px(crop.height as f32 * scale))
                    .object_fit(ObjectFit::Fill),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|s, e: &MouseDownEvent, _, cx| {
                    if let Some(art) = s.active_art() {
                        if e.click_count >= 2 {
                            art.crop = Crop::new((art.crop.width, art.crop.height));
                            art.drag = None;
                        } else {
                            art.drag = Some((e.position, art.crop));
                        }
                        cx.stop_propagation();
                        cx.notify()
                    }
                }),
            )
            .on_scroll_wheel(cx.listener(|s, e: &ScrollWheelEvent, _, cx| {
                cx.stop_propagation();
                if let Some(art) = s.active_art() {
                    let delta = f32::from(e.delta.pixel_delta(px(12.)).y);
                    art.crop.magnify((delta / 220.).clamp(-0.3, 0.3));
                    art.drag = None;
                    cx.notify()
                }
            }));
        if art.drag.is_some() {
            for offset in [side / 3., side * 2. / 3.] {
                frame = frame
                    .child(
                        div()
                            .absolute()
                            .left(px(offset))
                            .top_0()
                            .h_full()
                            .w(px(1.))
                            .bg(rgba(0xffffff69)),
                    )
                    .child(
                        div()
                            .absolute()
                            .left_0()
                            .top(px(offset))
                            .w_full()
                            .h(px(1.))
                            .bg(rgba(0xffffff69)),
                    );
            }
        }
        frame.child(cover_corners(11., DARK)).child(
            div()
                .absolute()
                .inset_0()
                .rounded(px(11.))
                .border_2()
                .border_color(rgb(if art.drag.is_some() { accent() } else { LINE })),
        )
    }

    pub(super) fn cover_view(&self, ed: &Editor, cx: &mut Context<Self>) -> Div {
        let side = (self.tools.height - 184.)
            .clamp(236., 356.)
            .min((self.width - 280.).max(236.));
        let ready = ed.art.is_some() && ed.busy.is_none();
        let zoom = ed.art.as_ref().map_or(1., |a| a.crop.zoom);
        let mut controls = col()
            .flex_1()
            .min_w_0()
            .h(px(side))
            .gap(px(if side < 270. { 4. } else { 8. }))
            .child(
                skin::command("cover-file", "picture", 0x28ccff)
                    .w_full()
                    .child("Choose artwork")
                    .on_click(cx.listener(|s, _, _, cx| s.choose_cover(cx))),
            )
            .child(text("PNG, JPG, WebP, GIF, MP4", 12., DIM))
            .child(text("MP4 · first 4 s at 60 fps", 12., DIM))
            .child(div().flex_1())
            .child(
                row()
                    .gap_2()
                    .child(skin::slashes(accent()))
                    .child(text("ZOOM", 11., WHITE).font_weight(FontWeight::BOLD)),
            )
            .child(
                row()
                    .gap_2()
                    .child(
                        btn("cover-minus")
                            .w(px(42.))
                            .child("−")
                            .opacity(if ready && zoom > 1. { 1. } else { 0.42 })
                            .on_click(cx.listener(|s, _, _, cx| s.cover_key("-", cx))),
                    )
                    .child(row().flex_1().justify_center().child(text(
                        format!("{:.0}%", zoom * 100.),
                        18.,
                        accent(),
                    )))
                    .child(
                        btn("cover-plus")
                            .w(px(42.))
                            .child("+")
                            .opacity(if ready && zoom < MAX_ZOOM { 1. } else { 0.42 })
                            .on_click(cx.listener(|s, _, _, cx| s.cover_key("+", cx))),
                    ),
            )
            .child(
                btn("cover-center")
                    .w_full()
                    .child("Center & fit")
                    .opacity(if ready { 1. } else { 0.42 })
                    .on_click(cx.listener(|s, _, _, cx| s.cover_key("0", cx))),
            )
            .child(div().flex_1());
        if ed.saved.is_some() {
            controls = controls.child(
                skin::command("cover-reset", "reset", 0xb49bff)
                    .w_full()
                    .child("Restore original")
                    .on_click(cx.listener(|s, _, _, cx| s.publish_cover(None, cx))),
            );
        }
        let message = ed
            .busy
            .or(ed.error.as_deref())
            .unwrap_or("Drag to move · Scroll to zoom");
        let body = preferences::panel(side + 252.)
            .child(
                row()
                    .gap_2()
                    .child(skin::slashes(accent()))
                    .child(text("Edit cover", 21., WHITE).flex_none())
                    .child(
                        text(ed.title.clone(), 13., DIM)
                            .flex_1()
                            .min_w_0()
                            .truncate(),
                    ),
            )
            .child(
                row()
                    .gap_4()
                    .child(self.crop_stage(ed, side, cx))
                    .child(controls),
            )
            .child(
                row()
                    .gap_2()
                    .child(
                        text(
                            message.to_owned(),
                            12.,
                            if ed.error.is_some() { 0xffab7a } else { DIM },
                        )
                        .flex_1()
                        .min_w_0()
                        .truncate(),
                    )
                    .child(
                        btn("cover-cancel")
                            .child("Cancel")
                            .on_click(cx.listener(|s, _, _, cx| s.close_cover_editor(cx))),
                    )
                    .child(
                        primary("cover-save")
                            .child("Save cover")
                            .opacity(if ready { 1. } else { 0.4 })
                            .on_click(cx.listener(|s, _, _, cx| s.save_cover(cx))),
                    ),
            );
        preferences::modal()
            .child(body)
            .on_mouse_move(cx.listener(move |s, e: &MouseMoveEvent, _, cx| {
                if let Some(art) = s.active_art()
                    && let Some((origin, mut crop)) = art.drag
                {
                    if e.pressed_button == Some(MouseButton::Left) {
                        crop.pan(
                            f32::from(e.position.x - origin.x),
                            f32::from(e.position.y - origin.y),
                            side,
                        );
                        art.crop = crop;
                    } else {
                        art.drag = None;
                    }
                    cx.notify();
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|s, _, _, cx| {
                    if let Some(art) = s.active_art()
                        && art.drag.take().is_some()
                    {
                        cx.notify();
                    }
                }),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::{Crop, master, read_image, save};
    use image::{DynamicImage, RgbaImage};

    #[test]
    fn pan_and_zoom_stay_in_bounds_for_landscape_and_portrait() {
        for size in [(9, 11), (2048, 647), (113, 957), (1, 8), (3, 3)] {
            let mut c = Crop::new(size);
            for _ in 0..44 {
                for delta in [-1e4, 0., 1e4] {
                    c.pan(delta, -delta, 330.);
                    let (x, y, n) = c.rect();
                    assert!(n > 0 && x + n <= size.0 && y + n <= size.1);
                    assert_eq!(Crop::restore(size, x, y, n).unwrap().rect(), (x, y, n));
                }
                c.magnify(0.1);
            }
            assert_eq!(c.zoom, 4.);
            c.magnify(-50.);
            assert_eq!(c.zoom, 1.);
        }
    }

    #[test]
    fn recrop_reopens_original_and_only_publishes_the_chosen_square() -> anyhow::Result<()> {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path().join("Covers");
        let img = DynamicImage::ImageRgba8(RgbaImage::from_fn(160, 100, |x, y| {
            image::Rgba([x as u8, y as u8, 128, 255])
        }));
        let mut crop = Crop::new((160, 100));
        crop.magnify(1.);
        crop.pan(-500., 500., 120.);
        let name = save(&root, &img, crop)?;
        assert!(crate::queue::safe_component(&name));
        let out = read_image(&root.join(&name))?;
        assert_eq!((out.width(), out.height()), (50, 50));
        assert_eq!(out.to_rgba8().get_pixel(0, 0).0, [110, 0, 128, 255]);
        let (original, restored) = master(&root, &name).unwrap();
        assert_eq!(img, original);
        assert_eq!(crop.rect(), restored.rect());
        assert_eq!(save(&root, &img, crop)?, name);
        Ok(())
    }

    #[test]
    fn rejects_bad_images_and_out_of_bounds_crop_records() -> anyhow::Result<()> {
        let tmp = tempfile::tempdir()?;
        let f = tmp.path().join("invalid.jpg");
        std::fs::write(&f, b"not an image")?;
        assert!(read_image(&f).is_err());
        assert!(master(tmp.path(), "crop-../preview-1-1-9.png").is_none());
        assert!(Crop::restore((100, 100), 0, 0, 0).is_none());
        assert!(Crop::restore((100, 100), 0, 0, 10).is_none());
        assert!(Crop::restore((100, 100), u32::MAX, 0, 60).is_none());
        Ok(())
    }
}
