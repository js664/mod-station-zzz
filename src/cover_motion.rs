//! Local animated artwork. Keep only the bounded GIF master and publish a
//! cropped, metadata-free tile. MP4 inputs never leave the computer.
use super::{Crop, atomic, collection, fs};
use anyhow::{Context as _, Result, ensure};
use image::{
    AnimationDecoder, Frame, ImageDecoder, RgbaImage,
    codecs::gif::{GifDecoder, GifEncoder, Repeat},
    imageops::{self, FilterType},
};
use sha2::{Digest, Sha256};
use std::{
    io::{Cursor, Read},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant},
};

const MAX_BYTES: usize = 32 << 20;
const MAX_FRAMES: usize = 360;
const TILE_PIXELS: u64 = 10_000_000;
const PREVIEW_PIXELS: u64 = 18_000_000;
const CLIP_FRAMES: usize = 240;

pub(super) struct Animation {
    bytes: Vec<u8>,
    count: usize,
}

fn read(path: &Path) -> Result<Vec<u8>> {
    let file = fs::File::open(path)?;
    let meta = file.metadata()?;
    ensure!(
        meta.is_file() && meta.len() <= MAX_BYTES as u64,
        "Choose a GIF under 32 MB"
    );
    let mut bytes = vec![];
    file.take(MAX_BYTES as u64 + 1).read_to_end(&mut bytes)?;
    ensure!(bytes.len() <= MAX_BYTES, "Choose a GIF under 32 MB");
    Ok(bytes)
}

fn decoder(bytes: &[u8]) -> Result<GifDecoder<Cursor<&[u8]>>> {
    let mut decoder = GifDecoder::new(Cursor::new(bytes))?;
    let (w, h) = decoder.dimensions();
    ensure!(
        w > 0 && h > 0 && u64::from(w) * u64::from(h) <= 8_000_000,
        "GIF frames must be under 8 megapixels"
    );
    let mut limits = image::Limits::default();
    limits.max_alloc = Some(64 << 20);
    decoder.set_limits(limits)?;
    Ok(decoder)
}

// GPUI decodes the whole animation. Check imported archive covers before
// they can reach the renderer, even when the file extension was forged.
pub(crate) fn validate_tile(bytes: &[u8]) -> Result<()> {
    let decoder = decoder(bytes)?;
    let (w, h) = decoder.dimensions();
    ensure!(w == h && w <= 480, "Invalid GIF cover size");
    let mut count = 0;
    for frame in decoder.into_frames() {
        count += 1;
        ensure!(
            count <= MAX_FRAMES && count as u64 * u64::from(w) * u64::from(h) <= TILE_PIXELS,
            "GIF cover too large"
        );
        frame?;
    }
    ensure!(count > 0, "Empty GIF");
    Ok(())
}

fn resize(frame: Frame, size: (u32, u32)) -> Frame {
    if frame.buffer().dimensions() == size {
        return frame;
    }
    let pixels = imageops::resize(frame.buffer(), size.0, size.1, FilterType::Triangle);
    Frame::from_parts(pixels, 0, 0, frame.delay())
}

fn fit((w, h): (u32, u32), longest: u32) -> (u32, u32) {
    let max = w.max(h);
    if max <= longest {
        return (w, h);
    }
    ((w * longest / max).max(1), (h * longest / max).max(1))
}

impl Animation {
    pub(super) fn open(path: &Path, video: bool) -> Result<(Self, Crop, Vec<Frame>)> {
        let bytes = if video { convert(path)? } else { read(path)? };
        let decoder = decoder(&bytes)?;
        let size = decoder.dimensions();
        let mut dims = fit(size, 480);
        let mut frames = Vec::new();
        for frame in decoder.into_frames() {
            let count = frames.len() + 1;
            ensure!(
                count <= MAX_FRAMES
                    && count as u64 * u64::from(size.0) * u64::from(size.1) <= 300_000_000,
                "Choose a shorter GIF or a smaller resolution"
            );
            // Downsample incrementally without keeping a full-resolution movie.
            if count as u64 * u64::from(dims.0) * u64::from(dims.1) > PREVIEW_PIXELS {
                dims = fit(size, dims.0.max(dims.1) * 3 / 4);
                frames = frames.into_iter().map(|f| resize(f, dims)).collect();
            }
            let mut frame = resize(frame?, dims);
            for p in frame.buffer_mut().chunks_exact_mut(4) {
                p.swap(0, 2);
            }
            frames.push(frame);
        }
        ensure!(!frames.is_empty(), "No animation frames");
        Ok((
            Self {
                bytes,
                count: frames.len(),
            },
            Crop::new(size),
            frames,
        ))
    }

    pub(super) fn save(&self, dir: &Path, crop: Crop) -> Result<String> {
        let decoder = decoder(&self.bytes)?;
        let (x, y, n) = crop.rect();
        ensure!(
            decoder.dimensions() == (crop.width, crop.height)
                && Crop::restore(decoder.dimensions(), x, y, n).is_some(),
            "Invalid crop"
        );
        let side = n
            .min(480)
            .min(((TILE_PIXELS / self.count as u64) as f64).sqrt() as u32);
        let mut tile = Vec::new();
        {
            let mut enc = GifEncoder::new_with_speed(&mut tile, 10);
            enc.set_repeat(Repeat::Infinite)?;
            for frame in decoder.into_frames() {
                let frame = frame?;
                let pixels: RgbaImage = imageops::crop_imm(frame.buffer(), x, y, n, n).to_image();
                let delay = if Duration::from(frame.delay()).is_zero() {
                    image::Delay::from_numer_denom_ms(100, 1)
                } else {
                    frame.delay()
                };
                enc.encode_frame(resize(Frame::from_parts(pixels, 0, 0, delay), (side, side)))?;
            }
        }
        ensure!(tile.len() <= MAX_BYTES, "Animated cover too large");
        validate_tile(&tile)?;
        fs::create_dir_all(dir)?;
        ensure!(collection::real(dir), "Linked cover folder");
        let originals = dir.join("Originals");
        fs::create_dir_all(&originals)?;
        ensure!(collection::real(&originals), "Linked originals folder");
        let key = format!("{:x}", Sha256::digest(&self.bytes));
        let name = format!("crop-{key}-{x}-{y}-{n}.gif");
        atomic(&originals.join(format!("{key}.gif")), &self.bytes)?;
        atomic(&dir.join(&name), &tile)?;
        Ok(name)
    }
}

fn ffmpeg() -> Option<PathBuf> {
    let exe = if cfg!(windows) {
        "ffmpeg.exe"
    } else {
        "ffmpeg"
    };
    let local =
        std::env::var_os("LOCALAPPDATA").map(|p| PathBuf::from(p).join("Microsoft/WinGet/Links"));
    let folder = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_owned));
    let path = std::env::var_os("PATH").unwrap_or_default();
    folder
        .into_iter()
        .chain(local)
        .chain(std::env::split_paths(&path))
        .filter(|dir| dir.is_absolute())
        .map(|dir| dir.join(exe))
        .find(|p| p.is_file())
}

fn convert(path: &Path) -> Result<Vec<u8>> {
    use std::os::windows::process::CommandExt;
    let exe = ffmpeg().context("MP4 needs FFmpeg. Install FFmpeg or choose a GIF.")?;
    ensure!(path.is_file() && path.is_absolute(), "Choose a local MP4");
    let tmp = tempfile::tempdir()?;
    let output = tmp.path().join("clip.gif");
    // GIF uses centiseconds. The fps filter and GIF muxer distribute 1/2
    // centisecond delays across each second instead of rounding every frame.
    let mut child=Command::new(exe)
        .creation_flags(0x08000000)
        .args(["-nostdin","-hide_banner","-loglevel","error","-protocol_whitelist","file",
            "-threads","2","-filter_threads","2","-t","4","-f","mov","-i"])
        .arg(path)
        .args(["-map","0:v:0","-an","-sn","-dn","-map_metadata","-1","-vf",
            "setpts=PTS-STARTPTS,fps=60,scale=384:384:force_original_aspect_ratio=decrease:flags=lanczos,setsar=1,split[a][b];[a]palettegen=stats_mode=diff[p];[b][p]paletteuse=dither=bayer:bayer_scale=3",
            "-frames:v",&CLIP_FRAMES.to_string(),"-loop","0","-final_delay","2","-fs","33554432"])
        .arg(&output)
        .stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null())
        .spawn().context("Could not start FFmpeg")?;
    let started = Instant::now();
    loop {
        if let Some(status) = child.try_wait()? {
            ensure!(
                status.success(),
                "Cannot read this MP4. Try an H.264 video."
            );
            break;
        }
        if started.elapsed() > Duration::from_secs(60) {
            let _ = child.kill();
            let _ = child.wait();
            anyhow::bail!("Video conversion timed out. Try a smaller MP4.");
        }
        std::thread::sleep(Duration::from_millis(40));
    }
    read(&output)
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{Delay, Rgba};

    #[test]
    fn gif_recrop_preserves_motion_and_timing() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let src = tmp.path().join("input.gif");
        {
            let mut writer = GifEncoder::new(fs::File::create(&src)?);
            for (color, ms) in [(12, 40), (245, 130)] {
                let pixels = RgbaImage::from_fn(64, 32, |x, _| Rgba([color, x as u8, 0, 255]));
                writer.encode_frame(Frame::from_parts(
                    pixels,
                    0,
                    0,
                    Delay::from_numer_denom_ms(ms, 1),
                ))?;
            }
        }
        let (anim, mut crop, preview) = Animation::open(&src, false)?;
        assert_eq!(preview.len(), 2);
        crop.pan(-999., 0., 32.);
        let dir = tmp.path().join("Covers");
        let name = anim.save(&dir, crop)?;
        let (key, x, y, n) = super::super::record(&name, ".gif").unwrap();
        assert_eq!((x, y, n), (32, 0, 32));
        let master = dir.join("Originals").join(format!("{key}.gif"));
        assert_eq!(read(&master)?, read(&src)?);
        let (again, _, _) = Animation::open(&master, false)?;
        let restored = Crop::restore((64, 32), x, y, n).unwrap();
        assert_eq!(again.save(&dir, restored)?, name);
        let tile = read(&dir.join(name))?;
        let frames = decoder(&tile)?.into_frames().collect_frames()?;
        assert_eq!(frames.len(), 2);
        for (f, (color, ms)) in frames.iter().zip([(12, 40), (245, 130)]) {
            assert_eq!(f.buffer().dimensions(), (32, 32));
            assert_eq!(f.buffer().get_pixel(0, 0).0, [color, 32, 0, 255]);
            assert_eq!(Duration::from(f.delay()).as_millis(), ms);
        }
        assert!(validate_tile(&read(&src)?).is_err());
        assert!(validate_tile(b"GIF89a").is_err());
        Ok(())
    }

    #[test]
    #[ignore = "Requires local FFmpeg"]
    fn mp4_to_four_second_cover() -> Result<()> {
        use std::os::windows::process::CommandExt;
        let temp = tempfile::tempdir()?;
        let file = temp.path().join("clip test.mp4");
        let status = Command::new(ffmpeg().context("missing FFmpeg")?)
            .creation_flags(0x08000000)
            .args([
                "-hide_banner",
                "-loglevel",
                "error",
                "-f",
                "lavfi",
                "-i",
                "testsrc2=s=480x270:r=30:d=5",
                "-c:v",
                "mpeg4",
            ])
            .arg(&file)
            .status()?;
        ensure!(status.success(), "Could not create fixture");
        let (video, crop, frames) = Animation::open(&file, true)?;
        assert_eq!(frames.len(), 240);
        let dir = temp.path().join("Covers");
        let name = video.save(&dir, crop)?;
        let tile = read(&dir.join(name))?;
        let frames = decoder(&tile)?.into_frames().collect_frames()?;
        assert_eq!(frames.len(), 240);
        let duration: u128 = frames
            .iter()
            .map(|f| Duration::from(f.delay()).as_millis())
            .sum();
        assert_eq!(duration, 4000);
        assert_ne!(frames[0].buffer(), frames[120].buffer());
        assert!(
            frames
                .iter()
                .all(|f| matches!(Duration::from(f.delay()).as_millis(), 10 | 20))
        );
        Ok(())
    }
}
