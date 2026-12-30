use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex};
use tokio::sync::Semaphore;

const MAX_ITEMS: usize = 128;
const MAX_IMAGE_BYTES: usize = 1024 * 1024;
type Cover = (Arc<[u8]>, &'static str);

struct CacheInner {
    map: HashMap<Arc<str>, Cover>,
    max_bytes: usize,
    generation: u64,
    order: VecDeque<Arc<str>>,
    total_bytes: usize,
}

pub struct CoverCache {
    inner: Mutex<CacheInner>,
    downloads: Semaphore,
    http: reqwest::Client,
}

fn is_allowed_cover_url(url: &str) -> bool {
    url.starts_with("https://music-avatars.music.yandex.net/")
        || url.starts_with("https://avatars.yandex.net/")
        || url.starts_with("https://avatars.mds.yandex.net/")
        || url.starts_with("https://music-covers")
}

fn static_mime(raw: &str) -> &'static str {
    let base = raw.split(';').next().unwrap_or("").trim();
    if base.eq_ignore_ascii_case("image/png") {
        "image/png"
    } else if base.eq_ignore_ascii_case("image/webp") {
        "image/webp"
    } else if base.eq_ignore_ascii_case("image/gif") {
        "image/gif"
    } else {
        "image/jpeg"
    }
}

impl CoverCache {
    pub fn new(http: reqwest::Client, initial_limit_mb: u32) -> Self {
        let cap = (initial_limit_mb.clamp(3, 64) as usize) * 1024 * 1024;
        Self {
            inner: Mutex::new(CacheInner {
                map: HashMap::new(),
                max_bytes: cap,
                generation: 0,
                order: VecDeque::new(),
                total_bytes: 0,
            }),
            downloads: Semaphore::new(4),
            http,
        }
    }

    pub fn set_limit_mb(&self, limit_mb: u32) {
        let cap = (limit_mb.clamp(3, 64) as usize) * 1024 * 1024;
        let mut g = self.inner.lock().unwrap();
        if g.max_bytes != cap {
            g.max_bytes = cap;
            Self::evict_locked(&mut g, 0);
        }
    }

    fn evict_locked(g: &mut CacheInner, incoming: usize) {
        while g.total_bytes + incoming > g.max_bytes || (incoming > 0 && g.map.len() >= MAX_ITEMS) {
            if let Some(old_key) = g.order.pop_front() {
                if let Some((old_bytes, _)) = g.map.remove(&old_key) {
                    g.total_bytes = g.total_bytes.saturating_sub(old_bytes.len());
                }
            } else {
                break;
            }
        }
    }

    pub fn stats(&self) -> (usize, usize) {
        let g = self.inner.lock().unwrap();
        (g.total_bytes / 1024, g.map.len())
    }

    pub fn clear(&self) {
        let mut g = self.inner.lock().unwrap();
        g.generation += 1;
        g.map.clear();
        g.order.clear();
        g.map.shrink_to_fit();
        g.order.shrink_to_fit();
        g.total_bytes = 0;
    }

    fn lookup(g: &mut CacheInner, url: &str) -> Option<Cover> {
        let entry = g.map.get(url)?.clone();
        if let Some(pos) = g.order.iter().position(|k| k.as_ref() == url) {
            if let Some(key) = g.order.remove(pos) {
                g.order.push_back(key);
            }
        }
        Some(entry)
    }

    pub async fn get_or_fetch(&self, url: &str) -> Option<Cover> {
        if !is_allowed_cover_url(url) {
            return None;
        }

        let generation = {
            let mut g = self.inner.lock().unwrap();
            if let Some(entry) = Self::lookup(&mut g, url) {
                return Some(entry);
            }
            g.generation
        };
        let _slot = self.downloads.acquire().await.ok()?;
        {
            let mut g = self.inner.lock().unwrap();
            if g.generation != generation {
                return None;
            }
            if let Some(entry) = Self::lookup(&mut g, url) {
                return Some(entry);
            }
        }
        let mut resp = self.http.get(url).send().await.ok()?;
        let size = resp.content_length().unwrap_or_default();
        if !resp.status().is_success() || size > MAX_IMAGE_BYTES as u64 {
            return None;
        }
        let mime = resp
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .map(static_mime)
            .unwrap_or("image/jpeg");

        let mut raw = Vec::with_capacity(size as usize);
        while let Some(chunk) = resp.chunk().await.ok()? {
            if raw.len() + chunk.len() > MAX_IMAGE_BYTES {
                return None;
            }
            raw.extend_from_slice(&chunk);
        }
        if raw.is_empty() {
            return None;
        }
        let data: Arc<[u8]> = raw.into();
        {
            let mut g = self.inner.lock().unwrap();
            if g.generation != generation {
                return None;
            }
            if let Some(entry) = Self::lookup(&mut g, url) {
                return Some(entry);
            }
            Self::evict_locked(&mut g, data.len());
            let key: Arc<str> = Arc::from(url);
            g.total_bytes += data.len();
            g.order.push_back(key.clone());
            g.map.insert(key, (data.clone(), mime));
        }

        Some((data, mime))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn music_avatars_requires_exact_https_host() {
        assert!(is_allowed_cover_url(
            "https://music-avatars.music.yandex.net/get-music-content/108289/08dee433.a.9967-3/100x100"
        ));
        assert!(is_allowed_cover_url(
            "https://music-avatars.music.yandex.net/get-music-user-playlist/11407514/103372440.2131.72334/200x200?1737712772334"
        ));
        assert!(!is_allowed_cover_url(
            "http://music-avatars.music.yandex.net/cover"
        ));
        assert!(!is_allowed_cover_url(
            "https://music-avatars.music.yandex.net.example.org/cover"
        ));
    }

    #[test]
    fn full_cache_keeps_recent_entries_until_next_insert() {
        let cache = CoverCache::new(reqwest::Client::new(), 6);
        {
            let mut g = cache.inner.lock().unwrap();
            for id in 0..MAX_ITEMS {
                let key: Arc<str> = id.to_string().into();
                g.order.push_back(key.clone());
                g.map.insert(key, (Arc::from([0_u8]), "image/png"));
                g.total_bytes += 1;
            }
            assert!(CoverCache::lookup(&mut g, "0").is_some());
        }
        cache.set_limit_mb(3);
        assert_eq!(cache.stats().1, MAX_ITEMS);
        {
            let mut g = cache.inner.lock().unwrap();
            CoverCache::evict_locked(&mut g, 1);
            assert!(g.map.contains_key("0"));
            assert!(!g.map.contains_key("1"));
            assert_eq!(g.total_bytes, MAX_ITEMS - 1);
        }
        cache.clear();
        assert_eq!(cache.stats(), (0, 0));
    }
}
