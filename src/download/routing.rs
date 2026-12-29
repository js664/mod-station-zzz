//! Spread range requests across the distribution gateway's own DNS results.
//! Keep normal TLS, proxy and redirect checks and never invent a mirror URL.
use reqwest::{
    Url,
    dns::{Addrs, Name, Resolve, Resolving},
};
use std::{
    net::SocketAddr,
    sync::atomic::{AtomicUsize, Ordering},
    time::{Duration, Instant},
};

#[derive(Default)]
pub(super) struct DistributionDns(AtomicUsize);

fn rotate(addrs: &mut [SocketAddr], turn: usize) {
    // Preserve the OS's IPv4/IPv6 preference and fallback addresses.
    if let Some(first) = addrs.first() {
        let n = addrs
            .iter()
            .take_while(|a| a.is_ipv4() == first.is_ipv4())
            .count();
        if n > 1 {
            // Adjacent gateway addresses often point at the same regional
            // cache. Sample one address from each quarter before neighbours.
            let groups = n.min(4);
            let offset = ((turn % groups) * n / groups + (turn / groups) % n) % n;
            addrs[..n].rotate_left(offset);
        }
    }
}
impl Resolve for DistributionDns {
    fn resolve(&self, name: Name) -> Resolving {
        let turn = if name.as_str() == "files.gamebanana.com" {
            self.0.fetch_add(1, Ordering::Relaxed)
        } else {
            0
        };
        Box::pin(async move {
            let mut addrs = tokio::net::lookup_host((name.as_str(), 0))
                .await?
                .collect::<Vec<_>>();
            rotate(&mut addrs, turn);
            Ok(Box::new(addrs.into_iter()) as Addrs)
        })
    }
}

// Per archive only. Never reuse a redirect across different file IDs.
#[derive(Default)]
pub(super) struct Best(Option<(Url, f64, Instant)>);
impl Best {
    pub fn record(&mut self, url: &Url, bytes: u64, elapsed: Duration) {
        if bytes < 64 * 1024
            || !crate::store::trusted_download(url)
            || !url.host_str().is_some_and(|host| {
                host.starts_with("filecache") && host.ends_with(".gamebanana.com")
            })
        {
            return;
        }
        let speed = bytes as f64 / elapsed.as_secs_f64().max(0.1);
        if speed < 96. * 1024. {
            return;
        }
        if self.0.as_ref().is_none_or(|(prev, rate, t)| {
            prev == url || speed > *rate || t.elapsed() > Duration::from_secs(8)
        }) {
            self.0 = Some((url.clone(), speed, Instant::now()));
        }
    }
    pub fn preferred(&self) -> Option<String> {
        self.0
            .as_ref()
            .filter(|(_, _, t)| t.elapsed() < Duration::from_secs(45))
            .map(|(url, _, _)| url.to_string())
    }
    pub fn lagging(&self, url: &Url, bytes: u64, elapsed: Duration) -> bool {
        if elapsed < Duration::from_secs(3) {
            return false;
        }
        let speed = bytes as f64 / elapsed.as_secs_f64();
        self.0.as_ref().is_some_and(|(best, rate, t)| {
            best != url
                && t.elapsed() < Duration::from_secs(15)
                && *rate > 512. * 1024.
                && speed < 128. * 1024.
                && speed * 6. < *rate
        })
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rotates_only_equivalent_gateway_addresses() {
        let mut a = ["192.0.2.1:0", "192.0.2.2:0", "[::1]:0"].map(|s| s.parse().unwrap());
        let before = a;
        rotate(&mut a, 1);
        assert_eq!(a, [before[1], before[0], before[2]]);
        rotate(&mut [], 23);
    }
    #[test]
    fn gateway_choices_span_address_groups() {
        let a = (1..=16)
            .map(|i| format!("192.0.2.{i}:0").parse().unwrap())
            .collect::<Vec<SocketAddr>>();
        for (turn, first) in [0, 4, 8, 12, 1, 5, 9, 13].into_iter().enumerate() {
            let mut candidates = a.clone();
            rotate(&mut candidates, turn);
            assert_eq!(candidates[0], a[first]);
        }
    }
    #[test]
    fn only_select_a_fast_official_cache_for_this_file() {
        let mut best = Best::default();
        for url in [
            "https://example.com/a",
            "https://filecache3.gamebanana.com.evil.example/a",
            "http://filecache3.gamebanana.com/a",
            "https://gamebanana.com/dl/1",
        ] {
            best.record(
                &Url::parse(url).unwrap(),
                1_000_000,
                Duration::from_millis(100),
            );
        }
        assert!(best.preferred().is_none());
        let a = Url::parse("https://filecache3.gamebanana.com/mods/file.zip").unwrap();
        let b = Url::parse("https://filecache4.gamebanana.com/mods/file.zip").unwrap();
        best.record(&a, 3000, Duration::from_secs(2));
        assert!(best.preferred().is_none());
        best.record(&a, 2_000_000, Duration::from_secs(1));
        assert_eq!(best.preferred().as_deref(), Some(a.as_str()));
        assert!(best.lagging(&b, 30_000, Duration::from_secs(4)));
        assert!(!best.lagging(&a, 30_000, Duration::from_secs(4)));
        assert!(!best.lagging(&b, 30_000, Duration::from_secs(1)));
    }
}
