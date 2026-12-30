//! Range requests are optional. Never publish an archive until its length and
//! the checksum supplied by GameBanana (when present) both match.
use crate::store::{FileChoice, Msg, Transfer, interruptible};
use anyhow::{Result, bail, ensure};
use md5::{Digest, Md5};
use reqwest::{Client, Response, StatusCode, header};
use std::{
    cell::{Cell, RefCell},
    fs::File,
    io::{Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    sync::{OnceLock, mpsc::Sender},
    time::{Duration, Instant},
};

const MULTI_MIN: u64 = 4 * 1024 * 1024;
const HEAD_START: Duration = Duration::from_millis(220);
mod routing;
const NO_PROGRESS: Duration = Duration::from_secs(24);
const TRICKLE: Duration = Duration::from_secs(45);

#[derive(Debug, PartialEq, Eq)]
enum FetchFailure {
    InvalidRange,
    Stalled,
    Incomplete,
}
impl std::fmt::Display for FetchFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::InvalidRange => "Server returned an unexpected file range",
            Self::Incomplete => "Connection interrupted after two retries",
            Self::Stalled => "GameBanana stalled · Progress saved for retry",
        })
    }
}
impl std::error::Error for FetchFailure {}

// Only interrupted network transfers may go to the back of the queue. A
// missing archive, checksum mismatch or filesystem error needs user review.
pub(super) fn failure(error: anyhow::Error) -> Msg {
    if matches!(
        error.downcast_ref::<FetchFailure>(),
        Some(FetchFailure::Incomplete | FetchFailure::Stalled)
    ) {
        return Msg::Delayed(error.to_string());
    }
    let Some(e) = error.downcast_ref::<reqwest::Error>() else {
        return Msg::Error(error.to_string());
    };
    if e.is_timeout() {
        return Msg::Delayed("GameBanana timed out".into());
    }
    if e.is_connect() || e.is_body() || e.is_request() {
        return Msg::Delayed("Could not reach GameBanana".into());
    }
    match e.status() {
        Some(StatusCode::NOT_FOUND | StatusCode::GONE) => {
            Msg::Error("File no longer available on GameBanana · Try other files".into())
        }
        Some(StatusCode::TOO_MANY_REQUESTS) => {
            Msg::Error("GameBanana rate limit reached. Retry in a few minutes.".into())
        }
        Some(StatusCode::REQUEST_TIMEOUT) => Msg::Delayed("GameBanana timed out".into()),
        Some(code) if code.is_server_error() => {
            Msg::Delayed(format!("GameBanana is unavailable ({})", code.as_u16()))
        }
        Some(code) => Msg::Error(format!(
            "GameBanana refused the download ({})",
            code.as_u16()
        )),
        None => Msg::Error("GameBanana download failed".into()),
    }
}
// Keep HTTPS connections and the Tokio driver together. A long import can
// reuse pooled connections even though each extraction has its own worker.
// The runtime has no permanently running worker thread.
struct Transport {
    runtime: tokio::runtime::Runtime,
    client: Client,
}
fn transport() -> Result<&'static Transport> {
    static HTTP: OnceLock<Transport> = OnceLock::new();
    if let Some(http) = HTTP.get() {
        return Ok(http);
    }
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let client = {
        let _entered = runtime.enter();
        Client::builder()
            .user_agent(crate::store::USER_AGENT)
            .dns_resolver(std::sync::Arc::new(routing::DistributionDns::default()))
            .connect_timeout(Duration::from_secs(7))
            .read_timeout(Duration::from_secs(18))
            .pool_idle_timeout(Duration::from_secs(30))
            .pool_max_idle_per_host(4)
            .redirect(reqwest::redirect::Policy::none())
            .build()?
    };
    Ok(HTTP.get_or_init(move || Transport { runtime, client }))
}
struct Meter<'a> {
    tx: &'a Sender<Msg>,
    token: &'a Transfer,
    size: u64,
    count: Cell<u64>,
    last: Cell<Option<(Instant, u64)>>,
    speed: Cell<f64>,
}
// Weight samples by wall time so a brief burst after a pause doesn't
// erase the time spent waiting for the server.
fn sampled_rate(previous: f64, bytes: u64, seconds: f64) -> f64 {
    let measured = bytes as f64 / seconds.max(0.01);
    if previous == 0. {
        return measured;
    }
    let weight = 1. - (-seconds / 4.).exp();
    previous + (measured - previous) * weight
}
impl Meter<'_> {
    fn advance(&self, n: u64) -> Result<()> {
        self.token.check()?;
        let done = self.count.get() + n;
        self.count.set(done);
        // DNS, redirects and TLS setup are not transfer time. Start the
        // speed sample on the first byte, even on a resumed archive.
        let Some((last, base)) = self.last.get() else {
            self.last.set(Some((Instant::now(), done)));
            self.tx.send(Msg::Progress(done, self.size, 0.))?;
            return Ok(());
        };
        let delta = last.elapsed().as_secs_f64();
        if delta >= 0.35 || done == self.size {
            let speed = sampled_rate(self.speed.get(), done - base, delta);
            self.last.set(Some((Instant::now(), done)));
            self.speed.set(speed);
            self.tx.send(Msg::Progress(done, self.size, speed))?;
        }
        Ok(())
    }
}
fn valid_range(response: &Response, start: u64, end: u64, size: u64) -> bool {
    response.status() == StatusCode::PARTIAL_CONTENT
        && response
            .headers()
            .get(header::CONTENT_RANGE)
            .and_then(|v| v.to_str().ok())
            == Some(&format!("bytes {start}-{}/{size}", end - 1))
}
// The file may be sparse while parallel ranges are in flight. Its length
// cannot tell us which bytes arrived. Save a separate cursor for each range
// under the server's file ID, size and digest. Never cache unsigned lengths.
#[derive(Clone, Copy, Default, serde::Serialize, serde::Deserialize, Debug, PartialEq, Eq)]
struct Parts {
    split: bool,
    bytes: [u64; 4],
}
impl Parts {
    fn done(self) -> u64 {
        self.bytes.iter().sum()
    }
    fn valid(self, len: u64, size: u64, parallel: bool) -> bool {
        if len > size || (self.split && !parallel) {
            return false;
        }
        if !self.split {
            return self.bytes[0] <= len && self.bytes[1..] == [0; 3];
        }
        let width = size / 4;
        self.bytes.into_iter().enumerate().all(|(i, n)| {
            let i = i as u64;
            let a = width * i;
            let b = if i == 3 { size } else { a + width };
            n <= b - a && (n == 0 || a + n <= len)
        })
    }
}
fn cache_path(base: &Path, file: &FileChoice) -> Option<PathBuf> {
    (file.checksum.len() == 32
        && file.checksum.bytes().all(|c| c.is_ascii_hexdigit())
        && file.id > 0)
        .then(|| {
            base.join(format!(
                "{}-{}-{}.part",
                file.id,
                file.size,
                file.checksum.to_ascii_lowercase()
            ))
        })
}
fn cached_parts(path: &Path, size: u64, parallel: bool) -> Parts {
    let Ok(data) = std::fs::read(path.with_extension("state")) else {
        return Parts::default();
    };
    let Ok(parts) = serde_json::from_slice::<Parts>(&data) else {
        return Parts::default();
    };
    let Ok(meta) = path.symlink_metadata() else {
        return Parts::default();
    };
    if meta.is_file() && parts.valid(meta.len(), size, parallel) {
        parts
    } else {
        Parts::default()
    }
}
pub(crate) fn discard(file: &FileChoice) {
    if let Some(path) = cache_path(&crate::home().join("Downloads"), file) {
        let _ = std::fs::remove_file(path.with_extension("state"));
        let _ = std::fs::remove_file(path);
    }
}
// Full packages have already served their purpose, even if extraction
// failed. Retain only resumable, incomplete transfers on a network failure.
pub(crate) fn release(file: &FileChoice, failed: bool) {
    if !failed || !resumable(saved(file), file.size) {
        discard(file);
    }
}
fn resumable(done: u64, size: u64) -> bool {
    done > 0 && done < size
}
pub(crate) fn saved(file: &FileChoice) -> u64 {
    cache_path(&crate::home().join("Downloads"), file)
        .map(|path| cached_parts(&path, file.size, file.size >= MULTI_MIN).done())
        .unwrap_or(0)
}
struct Fetch<'a> {
    parts: Cell<Parts>,
    gateway: RefCell<Option<String>>,
    best: RefCell<routing::Best>,
    saved_at: Cell<Instant>,
    checkpoint: bool,
    client: Client,
    file: &'a FileChoice,
    path: &'a Path,
    meter: Meter<'a>,
}
async fn keep_peers(
    work: impl std::future::Future<Output = Result<()>>,
) -> Result<Option<anyhow::Error>> {
    match work.await {
        Ok(()) => Ok(None),
        Err(e)
            if e.downcast_ref::<FetchFailure>() == Some(&FetchFailure::Incomplete)
                || e.downcast_ref::<reqwest::Error>().is_some_and(|e| {
                    e.is_timeout()
                        || e.is_connect()
                        || e.is_body()
                        || e.status().is_some_and(|s| {
                            s.is_server_error() || s == StatusCode::REQUEST_TIMEOUT
                        })
                }) =>
        {
            Ok(Some(e))
        }
        Err(e) => Err(e),
    }
}
impl Fetch<'_> {
    fn record(&self) -> Result<()> {
        if self.checkpoint {
            crate::library::atomic(
                &self.path.with_extension("state"),
                &serde_json::to_vec(&self.parts.get())?,
            )?;
            self.saved_at.set(Instant::now());
        }
        Ok(())
    }
    fn reset(&self, split: bool) -> Result<()> {
        self.meter.count.set(0);
        self.meter.last.set(None);
        self.meter.speed.set(0.);
        self.parts.set(Parts {
            split,
            ..Parts::default()
        });
        self.record()
    }
    // The /dl URL records a single download. Keep its official distribution
    // URL so other ranges and retries can be routed independently, rather
    // than pinning a slow edge or repeating the download counter.
    async fn request(&self, url: &str, pos: u64, end: u64) -> Result<Response> {
        let mut next = reqwest::Url::parse(url)?;
        for hop in 0..=8 {
            let mut req = self.client.get(next.clone());
            if pos != 0 || end != self.file.size {
                req = req.header(header::RANGE, format!("bytes={pos}-{}", end - 1));
            }
            let response = req.send().await?;
            if !response.status().is_redirection() {
                return Ok(response);
            }
            ensure!(
                hop < 8 && matches!(response.status().as_u16(), 301 | 302 | 303 | 307 | 308),
                "Unexpected download redirect"
            );
            let location = response
                .headers()
                .get(header::LOCATION)
                .and_then(|v| v.to_str().ok())
                .ok_or_else(|| anyhow::anyhow!("Missing download location"))?;
            next = next.join(location)?;
            ensure!(
                crate::store::trusted_download(&next),
                "Unexpected GameBanana download host"
            );
            if self.gateway.borrow().is_none()
                && next.host_str().is_some_and(|s| s != "gamebanana.com")
            {
                self.gateway.replace(Some(next.to_string()));
            }
        }
        bail!("Too many download redirects")
    }

    fn route(&self, first: &str) -> String {
        self.gateway
            .borrow()
            .clone()
            .unwrap_or_else(|| first.to_owned())
    }
    // A cold cache may take several seconds to answer. Keep the original
    // request alive while trying one alternate on the first attempt.
    // Never hedge /dl, or send extra requests after an explicit refusal.
    async fn headers(
        &self,
        first: impl std::future::Future<Output = Result<Response>>,
        pos: u64,
        end: u64,
        attempt: u64,
    ) -> Option<Result<Response>> {
        let mut original = Box::pin(first);
        let budget = if attempt == 0 && self.parts.get().split && self.gateway.borrow().is_some() {
            if let Ok(result) = tokio::time::timeout(Duration::from_secs(3), &mut original).await {
                return Some(result);
            }
            let other = self
                .best
                .borrow()
                .preferred()
                .or_else(|| self.gateway.borrow().clone())?;
            let race = async {
                let (response, remaining) = match futures::future::select(
                    original,
                    Box::pin(self.request(&other, pos, end)),
                )
                .await
                {
                    futures::future::Either::Left((r, pending)) => {
                        (r, futures::future::Either::Left(pending))
                    }
                    futures::future::Either::Right((r, pending)) => {
                        (r, futures::future::Either::Right(pending))
                    }
                };
                match response {
                    Ok(r) if r.status().is_server_error() => remaining.await,
                    Err(e)
                        if e.downcast_ref::<reqwest::Error>()
                            .is_some_and(|x| x.is_timeout() || x.is_connect()) =>
                    {
                        remaining.await
                    }
                    result => result,
                }
            };
            return tokio::time::timeout(Duration::from_secs(11), race)
                .await
                .ok();
        } else if self.gateway.borrow().is_some() {
            14
        } else {
            [4, 6, 9][attempt as usize]
        };
        tokio::time::timeout(Duration::from_secs(budget), original)
            .await
            .ok()
    }
    async fn with_status(&self, url: &str, parallel: bool) -> Result<()> {
        let mut job = std::pin::pin!(self.fetch(url, parallel));
        let mut last = self.meter.count.get();
        let mut activity = Instant::now();
        let mut milestone = (last, activity);
        let mut notice = 0;
        loop {
            if let Ok(result) = tokio::time::timeout(Duration::from_secs(1), &mut job).await {
                return result;
            }
            let n = self.meter.count.get();
            if n != last {
                last = n;
                activity = Instant::now();
                notice = 0;
            }
            // Drop trickling transfers as well as sockets with no responses.
            if n < milestone.0 || n - milestone.0 >= 64 * 1024 {
                milestone = (n, Instant::now());
            }
            if activity.elapsed() >= NO_PROGRESS || milestone.1.elapsed() >= TRICKLE {
                self.record()?;
                bail!(FetchFailure::Stalled)
            }
            let secs = activity.elapsed().as_secs();
            if secs >= 2 && secs / 2 > notice {
                notice = secs / 2;
                let what = if secs < 4 {
                    "Waiting for data"
                } else {
                    "Reconnecting"
                };
                let pct = 100 * n / self.file.size.max(1);
                self.meter
                    .tx
                    .send(Msg::Status(format!("{pct}%   ·   {what}   ·   {secs}s")))?;
                // Keep the sample clock running through this interruption.
            }
        }
    }

    // Keep the existing read alive while a replacement establishes a
    // connection. Only one stream can ever write to the range. Require an
    // exact Content-Range and actual payload, not just a quick HTTP header.
    async fn rescue(
        &self,
        current: &mut Response,
        route: &str,
        pos: u64,
        end: u64,
    ) -> Result<Option<(Option<Response>, Vec<u8>)>> {
        let original = async {
            current
                .chunk()
                .await
                .ok()
                .flatten()
                .map(|bytes| (None, bytes.to_vec()))
        };
        let spare = async {
            let mut response = self.request(route, pos, end).await?;
            response.error_for_status_ref()?;
            if !valid_range(&response, pos, end, self.file.size) {
                return Ok::<_, anyhow::Error>(None);
            }
            let data = response.chunk().await?;
            Ok(data
                .filter(|d| !d.is_empty())
                .map(|d| (Some(response), d.to_vec())))
        };
        let result = match futures::future::select(Box::pin(original), Box::pin(spare)).await {
            futures::future::Either::Left((Some(winner), _)) => Some(winner),
            futures::future::Either::Left((None, pending)) => pending.await?,
            futures::future::Either::Right((Ok(Some(winner)), _)) => Some(winner),
            futures::future::Either::Right((Err(e), _))
                if e.downcast_ref::<reqwest::Error>().and_then(|e| e.status())
                    == Some(StatusCode::TOO_MANY_REQUESTS) =>
            {
                return Err(e);
            }
            futures::future::Either::Right((_, pending)) => pending.await,
        };
        Ok(result)
    }

    async fn part(
        &self,
        url: &str,
        index: usize,
        start: u64,
        end: u64,
        mut first: Option<Response>,
    ) -> Result<()> {
        let mut pos = start + self.parts.get().bytes[index];
        if pos == end {
            return Ok(());
        }
        let mut out = File::options().write(true).open(self.path)?;
        out.seek(SeekFrom::Start(pos))?;
        for attempt in 0..3 {
            self.meter.token.check()?;
            if attempt > 0 {
                if self
                    .meter
                    .last
                    .get()
                    .is_none_or(|(t, _)| t.elapsed() > Duration::from_secs(1))
                {
                    self.meter.tx.send(Msg::Retrying)?;
                }
                tokio::time::sleep(Duration::from_millis(180 * attempt)).await;
            }
            let mut started = Instant::now();
            let mut from = pos;
            let mut r = if let Some(r) = first.take() {
                r
            } else {
                let winner = if attempt == 1
                    || (attempt == 0 && self.parts.get().split && self.meter.count.get() > 0)
                {
                    self.best.borrow().preferred()
                } else {
                    None
                };
                let route = winner.unwrap_or_else(|| self.route(url));
                match self
                    .headers(self.request(&route, pos, end), pos, end, attempt)
                    .await
                {
                    Some(Ok(r)) => r,
                    Some(Err(e))
                        if attempt < 2
                            && e.downcast_ref::<reqwest::Error>()
                                .is_some_and(|e| e.is_timeout() || e.is_connect()) =>
                    {
                        continue;
                    }
                    Some(Err(e)) => return Err(e),
                    None => continue,
                }
            };
            if r.status() == StatusCode::RANGE_NOT_SATISFIABLE
                && pos > 0
                && start == 0
                && end == self.file.size
                && attempt < 2
            {
                self.reset(false)?;
                out.rewind()?;
                pos = 0;
                continue;
            }
            if r.status().is_server_error() && attempt < 2 {
                continue;
            }
            r.error_for_status_ref()?;
            if r.status() == StatusCode::OK && start == 0 && end == self.file.size {
                if pos > 0 {
                    out.rewind()?;
                    pos = 0;
                    self.reset(false)?;
                }
            } else {
                ensure!(
                    valid_range(&r, pos, end, self.file.size),
                    FetchFailure::InvalidRange
                );
            }
            let mut marked = pos;
            let mut rescued: Option<(Instant, u64)> = None;
            while pos < end {
                let can_rescue = self.parts.get().split
                    && self.gateway.borrow().is_some()
                    && rescued.is_none_or(|(t, n)| {
                        t.elapsed() >= Duration::from_secs(10)
                            && pos.saturating_sub(n) >= 512 * 1024
                    });
                let limit = if can_rescue {
                    Duration::from_millis(2200)
                } else {
                    Duration::from_secs(if self.gateway.borrow().is_some() {
                        12
                    } else {
                        [4, 6, 9][attempt as usize]
                    })
                };
                let regular;
                let alternate;
                let data: &[u8] = match tokio::time::timeout(limit, r.chunk()).await {
                    Ok(Ok(Some(bytes))) => {
                        regular = bytes;
                        &regular
                    }
                    Err(_) if can_rescue => {
                        rescued = Some((Instant::now(), pos));
                        let route = self
                            .best
                            .borrow()
                            .preferred()
                            .filter(|v| v != r.url().as_str())
                            .unwrap_or_else(|| self.route(url));
                        let race = self.rescue(&mut r, &route, pos, end);
                        match tokio::time::timeout(Duration::from_secs(11), race).await {
                            Ok(Ok(Some((winner, bytes)))) => {
                                if let Some(new) = winner {
                                    r = new;
                                    started = Instant::now();
                                    from = pos;
                                    marked = pos;
                                }
                                alternate = bytes;
                                &alternate
                            }
                            Ok(Err(e))
                                if e.downcast_ref::<reqwest::Error>().and_then(|e| e.status())
                                    == Some(StatusCode::TOO_MANY_REQUESTS) =>
                            {
                                return Err(e);
                            }
                            _ => break,
                        }
                    }
                    _ => break,
                };
                let n = data.len() as u64;
                ensure!(pos + n <= end, "Invalid download length");
                out.write_all(data)?;
                pos += n;
                let mut parts = self.parts.get();
                parts.bytes[index] = pos - start;
                self.parts.set(parts);
                if self.checkpoint && self.saved_at.get().elapsed() >= Duration::from_secs(2) {
                    self.record()?;
                }
                self.meter.advance(n)?;
                if pos - marked >= 128 * 1024 || pos == end {
                    self.best
                        .borrow_mut()
                        .record(r.url(), pos - from, started.elapsed());
                    marked = pos;
                }
                // A few bytes every second used to keep a bad connection
                // alive indefinitely. Switch only if a peer is much faster.
                if attempt == 0
                    && end - pos > 128 * 1024
                    && self
                        .best
                        .borrow()
                        .lagging(r.url(), pos - from, started.elapsed())
                {
                    break;
                }
            }
            if pos == end {
                out.flush()?;
                return Ok(());
            }
        }
        bail!(FetchFailure::Incomplete)
    }
    async fn fetch(&self, url: &str, parallel: bool) -> Result<()> {
        let size = self.file.size;
        let old = self.parts.get();
        if old.done() > 0 {
            self.meter.tx.send(Msg::Progress(old.done(), size, 0.))?;
            if old.done() == size {
                return Ok(());
            }
        }
        if !parallel || old.done() > 0 && !old.split {
            return self.part(url, 0, 0, size, None).await;
        }
        let width = size / 4;
        let span = |i: usize| {
            let from = width * i as u64;
            (from, if i == 3 { size } else { from + width })
        };
        let idx = (0..4)
            .find(|&i| {
                let (a, b) = span(i);
                a + old.bytes[i] < b
            })
            .ok_or_else(|| anyhow::anyhow!("No unfinished ranges"))?;
        let (start, end) = span(idx);
        let pos = start + old.bytes[idx];
        // Reuse a quick 200 response as the full archive if ranges are
        // unsupported. For a cold cache, share its routing URL as soon as
        // possible while keeping the original request in flight.
        let mut probe = Box::pin(self.request(url, pos, end));
        let quick = loop {
            match tokio::time::timeout(HEAD_START, &mut probe).await {
                Ok(result) => break Some(result),
                Err(_)
                    if self.gateway.borrow().is_some()
                        || !url.starts_with("https://gamebanana.com/dl/") =>
                {
                    break None;
                }
                Err(_) => continue,
            }
        };
        let first = match quick {
            Some(Ok(response)) => {
                if response.status() == StatusCode::OK {
                    self.reset(false)?;
                    return self.part(url, 0, 0, size, Some(response)).await;
                }
                if old.done() == 0
                    && (response.status() == StatusCode::RANGE_NOT_SATISFIABLE
                        || response.status().is_server_error())
                {
                    drop(response);
                    return self.part(url, 0, 0, size, None).await;
                }
                if !response.status().is_server_error() {
                    if response.status() == StatusCode::RANGE_NOT_SATISFIABLE {
                        self.reset(false)?;
                        return self.part(url, 0, 0, size, None).await;
                    }
                    response.error_for_status_ref()?;
                    if !valid_range(&response, pos, end, size) {
                        drop(response);
                        self.reset(false)?;
                        return self.part(url, 0, 0, size, None).await;
                    }
                }
                Some(response)
            }
            Some(Err(e))
                if e.downcast_ref::<reqwest::Error>()
                    .is_some_and(|e| e.is_connect() || e.is_timeout()) =>
            {
                if old.done() == 0 {
                    return self.part(url, 0, 0, size, None).await;
                }
                return Err(e);
            }
            Some(Err(e)) => return Err(e),
            None => None,
        };
        if !old.split {
            self.reset(true)?;
        }
        let route = self.route(url);
        let lead = async {
            let first = match first {
                Some(r) => Some(r),
                None => match self.headers(probe, pos, end, 0).await {
                    Some(Ok(r)) => Some(r),
                    Some(Err(e))
                        if e.downcast_ref::<reqwest::Error>()
                            .is_some_and(|e| e.is_connect() || e.is_timeout()) =>
                    {
                        None
                    }
                    Some(Err(e)) => return Err(e),
                    None => None,
                },
            };
            self.part(&route, idx, start, end, first).await
        };
        let others = (0..4).filter(|&i| i != idx).map(|i| {
            let (a, b) = span(i);
            self.part(&route, i, a, b, None)
        });
        // Preserve healthy ranges when another exhausts its retries. Fatal
        // errors (including cancellation, 404 and 429) still stop immediately.
        let mut result = futures::future::try_join(
            keep_peers(lead),
            futures::future::try_join_all(others.map(keep_peers)),
        )
        .await
        .map(|(first, rest)| first.or_else(|| rest.into_iter().flatten().next()));
        let mut mark = old.done();
        // Refill only missing ranges in parallel, and only after meaningful
        // progress. A failing gateway cannot create an unlimited retry loop.
        for _ in 0..2 {
            if !matches!(result, Ok(Some(_)))
                || self.parts.get().done().saturating_sub(mark) < 256 * 1024
                || self.gateway.borrow().is_none()
            {
                break;
            }
            mark = self.parts.get().done();
            self.meter
                .tx
                .send(Msg::Status("Resuming missing ranges…".into()))?;
            self.record()?;
            let missing = (0..4).map(|i| {
                let (a, b) = span(i);
                keep_peers(self.part(&route, i, a, b, None))
            });
            result = futures::future::try_join_all(missing)
                .await
                .map(|errors| errors.into_iter().flatten().next());
        }
        let result = result.and_then(|failure| failure.map_or(Ok(()), Err));
        if let Err(e) = result {
            self.meter.token.check()?;
            // Keep every completed range across network outages. Restart as
            // a single stream only if the server explicitly rejects ranges.
            if e.downcast_ref::<FetchFailure>() != Some(&FetchFailure::InvalidRange)
                && e.downcast_ref::<reqwest::Error>().and_then(|x| x.status())
                    != Some(StatusCode::RANGE_NOT_SATISFIABLE)
            {
                return Err(e);
            }
            self.meter.tx.send(Msg::Retrying)?;
            self.reset(false)?;
            self.part(&route, 0, 0, size, None).await?;
        }
        Ok(())
    }
}
pub fn run(path: &Path, file: &FileChoice, tx: &Sender<Msg>, token: &Transfer) -> Result<()> {
    let url = format!("https://gamebanana.com/dl/{}", file.id);
    fetch_url(
        &url,
        path,
        file,
        tx,
        token,
        file.size >= MULTI_MIN && !file.checksum.is_empty(),
    )
}
pub(crate) fn cached(
    temp: &Path,
    file: &FileChoice,
    tx: &Sender<Msg>,
    token: &Transfer,
) -> Result<PathBuf> {
    let base = crate::home().join("Downloads");
    let Some(path) = cache_path(&base, file) else {
        run(temp, file, tx, token)?;
        return Ok(temp.to_owned());
    };
    std::fs::create_dir_all(&base)?;
    let url = format!("https://gamebanana.com/dl/{}", file.id);
    fetch_inner(&url, &path, file, tx, token, file.size >= MULTI_MIN, true)?;
    Ok(path)
}

fn fetch_url(
    url: &str,
    path: &Path,
    file: &FileChoice,
    tx: &Sender<Msg>,
    token: &Transfer,
    parallel: bool,
) -> Result<()> {
    fetch_inner(url, path, file, tx, token, parallel, false)
}

fn fetch_inner(
    url: &str,
    path: &Path,
    file: &FileChoice,
    tx: &Sender<Msg>,
    token: &Transfer,
    parallel: bool,
    checkpoint: bool,
) -> Result<()> {
    token.check()?;
    let previous = if checkpoint {
        cached_parts(path, file.size, parallel)
    } else {
        Parts::default()
    };
    if previous.done() == 0 {
        if checkpoint {
            if path.symlink_metadata().is_ok() {
                std::fs::remove_file(path)?;
            }
            let _ = std::fs::remove_file(path.with_extension("state"));
        }
        File::create_new(path)?;
    }
    let previous = if previous.done() > 0 {
        previous
    } else {
        Parts::default()
    };
    let http = transport()?;
    http.runtime.block_on(async {
        let client = http.client.clone();
        let worker = Fetch {
            parts: Cell::new(previous),
            gateway: RefCell::new(None),
            best: RefCell::default(),
            saved_at: Cell::new(Instant::now()),
            checkpoint,
            client,
            file,
            path,
            meter: Meter {
                tx,
                token,
                size: file.size,
                count: Cell::new(previous.done()),
                last: Cell::new(None),
                speed: Cell::new(0.),
            },
        };
        let mut result = interruptible(token, worker.with_status(url, parallel)).await;
        // A missing edge copy isn't proof the listing has been removed. Retry
        // once via the official gateway, retaining the original file identity.
        let gateway_url = worker.gateway.borrow().clone();
        if result.as_ref().err().and_then(|e| e.downcast_ref::<reqwest::Error>())
            .is_some_and(|e| e.status() == Some(StatusCode::NOT_FOUND)
                && e.url().and_then(|u| u.host_str()).is_some_and(|s| s.starts_with("filecache") && s.ends_with(".gamebanana.com")))
            && !file.checksum.is_empty()
            && let Some(mut gateway) = gateway_url.and_then(|s| reqwest::Url::parse(&s).ok())
            && gateway.host_str() == Some("files.gamebanana.com")
        {
            token.check()?;
            tx.send(Msg::Status("Retrying through GameBanana…".into()))?;
            gateway.query_pairs_mut().append_pair("retry", &file.id.to_string());
            worker.reset(false)?;
            result = interruptible(token, worker.with_status(gateway.as_str(), false)).await;
        }
        worker.record()?;
        result
    })?;
    token.check()?;
    let mut f = File::open(path)?;
    ensure!(f.metadata()?.len() == file.size, "Archive size mismatch");
    if !file.checksum.is_empty() {
        let mut md = Md5::new();
        let mut b = vec![0; 256 * 1024];
        loop {
            token.check()?;
            let n = f.read(&mut b)?;
            if n == 0 {
                break;
            }
            md.update(&b[..n]);
        }
        if !format!("{:x}", md.finalize()).eq_ignore_ascii_case(&file.checksum) {
            drop(f);
            if checkpoint {
                let _ = std::fs::remove_file(path.with_extension("state"));
                std::fs::remove_file(path)?;
                // A stale local fragment must not poison future attempts.
                if previous.done() > 0 {
                    tx.send(Msg::Retrying)?;
                    return fetch_inner(url, path, file, tx, token, parallel, true);
                }
            }
            bail!("Checksum mismatch. Nothing installed");
        }
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_incomplete_transfers_need_local_storage() {
        assert!(!resumable(0, 100));
        assert!(resumable(55, 100));
        assert!(!resumable(100, 100));
        assert!(!resumable(105, 100));
    }

    #[test]
    fn rate_accounts_for_a_stall_and_a_short_burst() {
        let fast = sampled_rate(0., 1_000_000, 0.5);
        assert_eq!(fast, 2_000_000.);
        let stalled = sampled_rate(fast, 32_000, 12.);
        assert!(stalled < 110_000.);
        let burst = sampled_rate(stalled, 500_000, 0.4);
        assert!(burst > stalled && burst < 220_000.);
    }
    #[test]
    fn ranges_and_fallback() {
        for accept in [true, false] {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let url = format!("http://{}/file", listener.local_addr().unwrap());
            let bytes: Vec<u8> = (0..131079).map(|n| (n % 241) as u8).collect();
            let data = bytes.clone();
            let server = std::thread::spawn(move || {
                use std::io::{BufRead, BufReader};
                for _ in 0..if accept { 4 } else { 1 } {
                    let (mut socket, _) = listener.accept().unwrap();
                    let mut range = None;
                    for line in BufReader::new(&socket).lines().map_while(Result::ok) {
                        if line.is_empty() {
                            break;
                        }
                        if let Some(r) = line.to_lowercase().strip_prefix("range: bytes=") {
                            range = Some(r.to_owned())
                        }
                    }
                    let (a, b) = range.as_ref().unwrap().split_once('-').unwrap();
                    let (a, b) = (a.parse::<usize>().unwrap(), b.parse::<usize>().unwrap());
                    let (head, part) = if accept {
                        (
                            format!(
                                "206 Partial Content\r\nContent-Range: bytes {a}-{b}/{}",
                                data.len()
                            ),
                            &data[a..=b],
                        )
                    } else {
                        ("200 OK".to_string(), &data[..])
                    };
                    write!(
                        socket,
                        "HTTP/1.1 {head}\r\nConnection: close\r\nContent-Length: {}\r\n\r\n",
                        part.len()
                    )
                    .unwrap();
                    socket.write_all(part).unwrap()
                }
            });
            let dir = tempfile::tempdir().unwrap();
            let target = dir.path().join("archive");
            let (tx, _rx) = std::sync::mpsc::channel();
            let file = FileChoice {
                id: 1,
                size: bytes.len() as u64,
                added: 0,
                name: "sample".into(),
                checksum: format!("{:x}", Md5::digest(&bytes)),
            };
            fetch_url(&url, &target, &file, &tx, &Transfer::default(), true).unwrap();
            server.join().unwrap();
            assert_eq!(std::fs::read(target).unwrap(), bytes);
        }
    }
}

#[cfg(test)]
mod restart_tests {
    use super::*;
    use std::{
        fs,
        io::{BufRead, BufReader},
        net::TcpListener,
        sync::{Arc, Mutex},
    };
    fn file(bytes: &[u8]) -> FileChoice {
        FileChoice {
            id: 99,
            name: "test.zip".into(),
            size: bytes.len() as u64,
            added: 0,
            checksum: format!("{:x}", Md5::digest(bytes)),
        }
    }
    fn serve(
        bytes: &[u8],
        count: usize,
        hold: bool,
    ) -> (
        String,
        std::thread::JoinHandle<Vec<(usize, usize)>>,
        Arc<Mutex<bool>>,
    ) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let data = bytes.to_vec();
        let url = format!("http://{}/file", listener.local_addr().unwrap());
        let release = Arc::new(Mutex::new(!hold));
        let flag = release.clone();
        let worker = std::thread::spawn(move || {
            let start = Instant::now();
            let mut requests = vec![];
            while requests.len() < count && start.elapsed() < Duration::from_secs(8) {
                let Ok((mut socket, _)) = listener.accept() else {
                    std::thread::sleep(Duration::from_millis(5));
                    continue;
                };
                socket.set_nonblocking(false).unwrap();
                let mut range = None;
                for line in BufReader::new(&socket).lines().map_while(Result::ok) {
                    if line.is_empty() {
                        break;
                    }
                    if let Some(value) = line.to_lowercase().strip_prefix("range: bytes=") {
                        let (a, b) = value.split_once('-').unwrap();
                        range =
                            Some((a.parse::<usize>().unwrap(), b.parse::<usize>().unwrap() + 1));
                    }
                }
                let (a, b) = range.unwrap_or((0, data.len()));
                requests.push((a, b));
                let status = if range.is_none() {
                    "200 OK".into()
                } else {
                    format!(
                        "206 Partial Content\r\nContent-Range: bytes {a}-{}/{}",
                        b - 1,
                        data.len()
                    )
                };
                write!(
                    socket,
                    "HTTP/1.1 {status}\r\nConnection: close\r\nContent-Length: {}\r\n\r\n",
                    b - a
                )
                .unwrap();
                let end = if hold { a + 16384 } else { b };
                socket.write_all(&data[a..end]).unwrap();
                while !*flag.lock().unwrap() && start.elapsed() < Duration::from_secs(5) {
                    std::thread::sleep(Duration::from_millis(5));
                }
            }
            requests.sort();
            requests
        });
        (url, worker, release)
    }
    #[test]
    fn slow_first_headers_do_not_block_other_ranges_and_stalled_body_resumes() -> Result<()> {
        let data = (0..4003).map(|i| (i % 223) as u8).collect::<Vec<_>>();
        let source = data.clone();
        let listener = TcpListener::bind("127.0.0.1:0")?;
        listener.set_nonblocking(true)?;
        let url = format!("http://{}/file", listener.local_addr()?);
        let peer = std::thread::spawn(move || -> Result<Vec<(usize, usize)>> {
            let start = Instant::now();
            let mut first = None;
            let mut requests = vec![];
            while requests.len() < 5 && start.elapsed() < Duration::from_secs(10) {
                let Ok((mut socket, _)) = listener.accept() else {
                    std::thread::sleep(Duration::from_millis(5));
                    continue;
                };
                socket.set_nonblocking(false)?;
                socket.set_read_timeout(Some(Duration::from_secs(2)))?;
                let mut range = None;
                for line in BufReader::new(&socket).lines().map_while(Result::ok) {
                    if line.is_empty() {
                        break;
                    }
                    if let Some(raw) = line.to_lowercase().strip_prefix("range: bytes=") {
                        let (a, b) = raw.split_once('-').unwrap();
                        range = Some((a.parse::<usize>()?, b.parse::<usize>()? + 1));
                    }
                }
                let (a, b) = range.unwrap();
                requests.push((a, b));
                if requests.len() == 1 {
                    // Withhold all headers until the remaining lanes start.
                    first = Some(socket);
                    continue;
                }
                write!(
                    socket,
                    "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {a}-{}/4003\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    b - 1,
                    b - a
                )?;
                socket.write_all(&source[a..b])?;
                if requests.len() == 4 {
                    let stream = first.as_mut().unwrap();
                    write!(
                        stream,
                        "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes 0-999/4003\r\nContent-Length: 1000\r\nConnection: close\r\n\r\n"
                    )?;
                    stream.write_all(&source[..375])?;
                }
            }
            Ok(requests)
        });
        let tmp = tempfile::tempdir()?;
        let file_path = tmp.path().join("archive");
        let (tx, _rx) = std::sync::mpsc::channel();
        fetch_url(
            &url,
            &file_path,
            &file(&data),
            &tx,
            &Transfer::default(),
            true,
        )?;
        let requests = peer.join().unwrap()?;
        assert_eq!(requests.len(), 5);
        assert_eq!(requests[0], (0, 1000));
        assert_eq!(requests[4], (375, 1000));
        assert_eq!(fs::read(file_path)?, data);
        Ok(())
    }

    #[test]
    fn consecutive_files_reuse_one_connection() -> Result<()> {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let url = format!("http://{}/file", listener.local_addr()?);
        let server = std::thread::spawn(move || -> Result<()> {
            let (socket, _) = listener.accept()?;
            socket.set_read_timeout(Some(Duration::from_secs(5)))?;
            let mut reader = BufReader::new(socket);
            for _ in 0..2 {
                let mut header = String::new();
                loop {
                    ensure!(
                        reader.read_line(&mut header)? > 0,
                        "Connection closed early"
                    );
                    if header.ends_with("\r\n\r\n") {
                        break;
                    }
                }
                write!(
                    reader.get_mut(),
                    "HTTP/1.1 200 OK\r\nContent-Length: 4\r\nConnection: keep-alive\r\n\r\nabcd"
                )?;
            }
            Ok(())
        });
        let (tx, _rx) = std::sync::mpsc::channel();
        let d = tempfile::tempdir()?;
        for name in ["a.zip", "b.zip"] {
            let path = d.path().join(name);
            fetch_inner(
                &url,
                &path,
                &file(b"abcd"),
                &tx,
                &Transfer::default(),
                false,
                true,
            )?;
            assert_eq!(fs::read(path)?, b"abcd");
        }
        server.join().unwrap()
    }
    #[test]
    fn late_headers_win_while_the_alternate_is_still_waiting() -> Result<()> {
        use std::io::{BufRead, BufReader};
        let data = vec![42u8; 4000];
        let f = file(&data);
        let tmp = tempfile::tempdir()?;
        let path = tmp.path().join("archive");
        let (tx, _rx) = std::sync::mpsc::channel();
        let http = transport()?;
        let token = Transfer::default();
        let server = |delay: u64| -> Result<_> {
            let listener = TcpListener::bind("127.0.0.1:0")?;
            listener.set_nonblocking(true)?;
            let url = format!("http://{}/file", listener.local_addr()?);
            Ok((
                url,
                std::thread::spawn(move || -> Result<()> {
                    let start = Instant::now();
                    let mut socket = loop {
                        ensure!(start.elapsed() < Duration::from_secs(8), "No range request");
                        if let Ok((socket, _)) = listener.accept() {
                            break socket;
                        }
                        std::thread::sleep(Duration::from_millis(5));
                    };
                    socket.set_nonblocking(false)?;
                    socket.set_read_timeout(Some(Duration::from_secs(3)))?;
                    for line in BufReader::new(&socket).lines().map_while(Result::ok) {
                        if line.is_empty() {
                            break;
                        }
                    }
                    std::thread::sleep(Duration::from_millis(delay));
                    let _ = write!(
                        socket,
                        "HTTP/1.1 206 Partial Content
Content-Range: bytes 0-999/4000
Content-Length: 1000
Connection: close

"
                    );
                    Ok(())
                }),
            ))
        };
        let (url, original) = server(4350)?;
        let (backup, other) = server(2100)?;
        let fetch = Fetch {
            parts: Cell::new(Parts {
                split: true,
                ..Parts::default()
            }),
            gateway: RefCell::new(Some(backup)),
            best: RefCell::default(),
            saved_at: Cell::new(Instant::now()),
            checkpoint: false,
            client: http.client.clone(),
            file: &f,
            path: &path,
            meter: Meter {
                tx: &tx,
                token: &token,
                size: f.size,
                count: Cell::new(0),
                last: Cell::new(None),
                speed: Cell::new(0.),
            },
        };
        let r = http
            .runtime
            .block_on(fetch.headers(fetch.request(&url, 0, 1000), 0, 1000, 0))
            .unwrap()?;
        assert_eq!(r.url().as_str(), url);
        original.join().unwrap()?;
        other.join().unwrap()?;
        Ok(())
    }
    #[test]
    fn replacement_must_deliver_the_exact_remaining_bytes() -> Result<()> {
        let data = vec![42u8; 4000];
        let f = file(&data);
        let tmp = tempfile::tempdir()?;
        let path = tmp.path().join("archive");
        let (tx, _rx) = std::sync::mpsc::channel();
        let http = transport()?;
        let token = Transfer::default();
        let fetch = Fetch {
            parts: Cell::new(Parts {
                split: true,
                ..Parts::default()
            }),
            gateway: RefCell::new(None),
            best: RefCell::default(),
            saved_at: Cell::new(Instant::now()),
            checkpoint: false,
            client: http.client.clone(),
            file: &f,
            path: &path,
            meter: Meter {
                tx: &tx,
                token: &token,
                size: f.size,
                count: Cell::new(0),
                last: Cell::new(None),
                speed: Cell::new(0.),
            },
        };
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let url = format!("http://{}/file", listener.local_addr()?);
        let stalled = std::thread::spawn(move || -> Result<()> {
            let (mut socket, _) = listener.accept()?;
            socket.set_read_timeout(Some(Duration::from_secs(3)))?;
            for line in BufReader::new(&socket).lines().map_while(Result::ok) {
                if line.is_empty() {
                    break;
                }
            }
            write!(
                socket,
                "HTTP/1.1 206 Partial Content
Content-Range: bytes 0-999/4000
Content-Length: 1000
Connection: close

"
            )?;
            std::thread::sleep(Duration::from_millis(800));
            Ok(())
        });
        let (other, server, _) = serve(&data, 1, false);
        http.runtime.block_on(async {
            let mut r = fetch.request(&url, 0, 1000).await?;
            let (winner, bytes) = fetch.rescue(&mut r, &other, 375, 1000).await?.unwrap();
            assert!(winner.is_some());
            assert_eq!(bytes, data[375..1000]);
            Ok::<_, anyhow::Error>(())
        })?;
        assert_eq!(server.join().unwrap(), [(375, 1000)]);
        stalled.join().unwrap()?;
        Ok(())
    }
    #[test]
    fn failed_range_does_not_cancel_healthy_inflight_ranges() -> Result<()> {
        use std::io::{BufRead, BufReader};
        let listener = TcpListener::bind("127.0.0.1:0")?;
        listener.set_nonblocking(true)?;
        let url = format!("http://{}/file", listener.local_addr()?);
        let peer = std::thread::spawn(move || -> Result<()> {
            let until = Instant::now() + Duration::from_secs(8);
            let mut workers = Vec::new();
            while workers.len() < 6 && Instant::now() < until {
                let Ok((mut conn, _)) = listener.accept() else {
                    std::thread::sleep(Duration::from_millis(5));
                    continue;
                };
                conn.set_nonblocking(false)?;
                workers.push(std::thread::spawn(move || -> Result<()> {
                    conn.set_read_timeout(Some(Duration::from_secs(3)))?;
                    let headers = BufReader::new(&conn)
                        .lines()
                        .map_while(Result::ok)
                        .take_while(|line| !line.is_empty())
                        .collect::<Vec<_>>()
                        .join(" ")
                        .to_ascii_lowercase();
                    let from: usize = headers
                        .split("range: bytes=")
                        .nth(1)
                        .unwrap()
                        .split('-')
                        .next()
                        .unwrap()
                        .parse()?;
                    if from == 1000 {
                        write!(
                            conn,
                            "HTTP/1.1 503 Unavailable
Content-Length: 0
Connection: close

"
                        )?;
                    } else {
                        write!(
                            conn,
                            "HTTP/1.1 206 Partial Content
Content-Range: bytes {from}-{}/4000
Content-Length: 1000
Connection: close

",
                            from + 999
                        )?;
                        if from == 3000 {
                            std::thread::sleep(Duration::from_millis(1400));
                        }
                        conn.write_all(&[7; 1000])?;
                    }
                    Ok(())
                }));
            }
            assert_eq!(workers.len(), 6);
            for w in workers {
                w.join().unwrap()?;
            }
            Ok(())
        });
        let tmp = tempfile::tempdir()?;
        let path = tmp.path().join("cache.part");
        let (tx, _rx) = std::sync::mpsc::channel();
        let err = fetch_inner(
            &url,
            &path,
            &file(&[7; 4000]),
            &tx,
            &Transfer::default(),
            true,
            true,
        )
        .unwrap_err();
        peer.join().unwrap()?;
        assert!(matches!(failure(err), Msg::Delayed(_)));
        assert_eq!(cached_parts(&path, 4000, true).bytes, [1000, 0, 1000, 1000]);
        Ok(())
    }
    #[test]
    fn retained_cursor_skips_received_bytes_after_pause() -> Result<()> {
        let data = (0..524287).map(|i| (i % 251) as u8).collect::<Vec<_>>();
        let input = file(&data);
        let temp = tempfile::tempdir()?;
        let cache = cache_path(temp.path(), &input).unwrap();
        let (tx, _rx) = std::sync::mpsc::channel();
        let (url, server, release) = serve(&data, 1, true);
        let token = Transfer::default();
        std::thread::scope(|s| {
            let task = s.spawn(|| fetch_inner(&url, &cache, &input, &tx, &token, false, true));
            let started = Instant::now();
            while fs::metadata(&cache).map_or(0, |m| m.len()) < 16384
                && started.elapsed() < Duration::from_secs(5)
            {
                std::thread::sleep(Duration::from_millis(5));
            }
            assert!(token.pause());
            assert!(task.join().unwrap().is_err());
        });
        *release.lock().unwrap() = true;
        server.join().unwrap();
        assert_eq!(cached_parts(&cache, input.size, false).done(), 16384);
        let (url, server, _) = serve(&data, 1, false);
        fetch_inner(&url, &cache, &input, &tx, &Transfer::default(), false, true)?;
        assert_eq!(server.join().unwrap(), [(16384, data.len())]);
        assert_eq!(fs::read(&cache)?, data);
        Ok(())
    }
    #[test]
    fn partial_outage_preserves_good_ranges_and_only_retries_transient_failures() -> Result<()> {
        let data = (0..4003).map(|i| (i % 223) as u8).collect::<Vec<_>>();
        let temp = tempfile::tempdir()?;
        let cache = temp.path().join("archive.part");
        let p = Parts {
            split: true,
            bytes: [1000, 250, 1000, 1003],
        };
        atomic_for_tests(&cache, p)?;
        let mut sparse = data.clone();
        sparse[1250..2000].fill(0);
        fs::write(&cache, &sparse)?;
        let (tx, _rx) = std::sync::mpsc::channel();
        for (code, transient) in [(503, true), (404, false), (429, false)] {
            let listener = TcpListener::bind("127.0.0.1:0")?;
            listener.set_nonblocking(true)?;
            let url = format!("http://{}/file", listener.local_addr()?);
            let server = std::thread::spawn(move || {
                let start = Instant::now();
                let mut count = 0;
                while count < if transient { 3 } else { 1 }
                    && start.elapsed() < Duration::from_secs(8)
                {
                    let Ok((mut socket, _)) = listener.accept() else {
                        std::thread::sleep(Duration::from_millis(5));
                        continue;
                    };
                    socket.set_nonblocking(false).unwrap();
                    let lines: Vec<_> = BufReader::new(&socket)
                        .lines()
                        .map_while(Result::ok)
                        .take_while(|line| !line.is_empty())
                        .collect();
                    assert!(
                        lines
                            .iter()
                            .any(|line| line.eq_ignore_ascii_case("range: bytes=1250-1999"))
                    );
                    write!(socket,"HTTP/1.1 {code} Unavailable\r\nConnection: close\r\nContent-Length: 0\r\n\r\n").unwrap();
                    count += 1;
                }
                count
            });
            let e = fetch_inner(
                &url,
                &cache,
                &file(&data),
                &tx,
                &Transfer::default(),
                true,
                true,
            )
            .unwrap_err();
            assert_eq!(matches!(failure(e), Msg::Delayed(_)), transient);
            assert_eq!(server.join().unwrap(), if transient { 3 } else { 1 });
            assert_eq!(cached_parts(&cache, data.len() as u64, true), p);
            assert_eq!(fs::read(&cache)?, sparse);
        }
        let (url, server, _) = serve(&data, 1, false);
        fetch_inner(
            &url,
            &cache,
            &file(&data),
            &tx,
            &Transfer::default(),
            true,
            true,
        )?;
        assert_eq!(server.join().unwrap(), [(1250, 2000)]);
        assert_eq!(fs::read(&cache)?, data);
        Ok(())
    }
    #[test]
    fn sparse_resume_fetches_only_missing_ranges() -> Result<()> {
        let data = (0..4003).map(|i| (i % 223) as u8).collect::<Vec<_>>();
        let temp = tempfile::tempdir()?;
        let cache = temp.path().join("archive.part");
        let p = Parts {
            split: true,
            bytes: [1000, 250, 0, 1003],
        };
        atomic_for_tests(&cache, p)?;
        let mut sparse = data.clone();
        sparse[1250..3000].fill(0);
        fs::write(&cache, sparse)?;
        let (url, server, _) = serve(&data, 2, false);
        let (tx, _rx) = std::sync::mpsc::channel();
        fetch_inner(
            &url,
            &cache,
            &file(&data),
            &tx,
            &Transfer::default(),
            true,
            true,
        )?;
        assert_eq!(server.join().unwrap(), [(1250, 2000), (2000, 3000)]);
        assert_eq!(fs::read(&cache)?, data);
        Ok(())
    }
    fn atomic_for_tests(path: &Path, p: Parts) -> Result<()> {
        crate::library::atomic(&path.with_extension("state"), &serde_json::to_vec(&p)?)
    }
    #[test]
    fn corrupted_complete_cache_is_refetched_and_verified() -> Result<()> {
        let data = b"real zip bytes";
        let d = tempfile::tempdir()?;
        let path = d.path().join("item.part");
        atomic_for_tests(
            &path,
            Parts {
                split: false,
                bytes: [data.len() as u64, 0, 0, 0],
            },
        )?;
        fs::write(&path, vec![0; data.len()])?;
        let (url, server, _) = serve(data, 1, false);
        let (tx, _rx) = std::sync::mpsc::channel();
        fetch_inner(
            &url,
            &path,
            &file(data),
            &tx,
            &Transfer::default(),
            false,
            true,
        )?;
        assert_eq!(server.join().unwrap(), [(0, data.len())]);
        assert_eq!(fs::read(path)?, data);
        Ok(())
    }
    #[test]
    fn cursor_is_bound_to_length_and_hash() {
        assert!(
            !Parts {
                split: true,
                bytes: [1, 0, 0, u64::MAX]
            }
            .valid(9, 12, true)
        );
        assert!(
            !Parts {
                split: false,
                bytes: [8, 0, 0, 0]
            }
            .valid(6, 10, false)
        );
        let mut a = file(&[1, 2, 3]);
        let p = cache_path(Path::new("tmp"), &a);
        a.size += 1;
        assert_ne!(p, cache_path(Path::new("tmp"), &a));
        a.checksum.clear();
        assert!(cache_path(Path::new("tmp"), &a).is_none());
    }
}

#[cfg(test)]
#[test]
#[ignore = "Downloads one selected GameBanana archive into a temporary directory, no installation"]
fn measure_public_archive() -> Result<()> {
    let submission = std::env::var("MODSTATION_BENCH_MOD")?.parse::<u64>()?;
    let id = std::env::var("MODSTATION_BENCH_FILE")?.parse::<u64>()?;
    let (files, _, _, _) = crate::store::profile(submission)?;
    let choice = files
        .into_iter()
        .find(|f| f.id == id)
        .ok_or_else(|| anyhow::anyhow!("Check file ID"))?;
    ensure!(!choice.checksum.is_empty(), "Choose a file with a checksum");
    let temp = tempfile::tempdir()?;
    let file = temp.path().join("archive");
    let time = Instant::now();
    let (tx, rx) = std::sync::mpsc::channel();
    let observer = std::thread::spawn(move || {
        let mut last = None;
        for msg in rx {
            match msg {
                Msg::Progress(n, total, _)
                    if n == total || last.is_none_or(|t: Instant| t.elapsed().as_secs() >= 4) =>
                {
                    println!(
                        "At {:.2}s received {n}/{total}",
                        time.elapsed().as_secs_f64()
                    );
                    last = Some(Instant::now());
                }
                Msg::Status(s) => println!("At {:.2}s {s}", time.elapsed().as_secs_f64()),
                Msg::Retrying => println!("At {:.2}s retrying", time.elapsed().as_secs_f64()),
                _ => (),
            }
        }
    });
    let result = run(&file, &choice, &tx, &Transfer::default());
    drop(tx);
    observer.join().unwrap();
    result?;
    let sec = time.elapsed().as_secs_f64();
    println!(
        "Verified {id} · {} bytes in {sec:.2}s · {:.2} MB/s",
        choice.size,
        choice.size as f64 / 1e6 / sec
    );
    Ok(())
}
