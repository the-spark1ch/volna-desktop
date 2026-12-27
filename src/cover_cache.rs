use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

const MAX_ITEMS: usize = 128;

struct CacheInner {
    map: HashMap<Arc<str>, (Arc<[u8]>, &'static str)>,
    order: VecDeque<Arc<str>>,
    total_bytes: usize,
}

pub struct CoverCache {
    inner: Mutex<CacheInner>,
    max_bytes: AtomicUsize,
    http: reqwest::Client,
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
                order: VecDeque::new(),
                total_bytes: 0,
            }),
            max_bytes: AtomicUsize::new(cap),
            http,
        }
    }

    pub fn set_limit_mb(&self, limit_mb: u32) {
        let cap = (limit_mb.clamp(3, 64) as usize) * 1024 * 1024;
        self.max_bytes.store(cap, Ordering::Relaxed);
        let mut g = self.inner.lock().unwrap();
        self.evict_locked(&mut g, 0, cap);
        g.map.shrink_to_fit();
        g.order.shrink_to_fit();
    }

    fn evict_locked(&self, g: &mut CacheInner, incoming: usize, cap: usize) {
        while (g.total_bytes + incoming > cap || g.map.len() >= MAX_ITEMS) && !g.order.is_empty() {
            if let Some(old_key) = g.order.pop_front() {
                if let Some((old_bytes, _)) = g.map.remove(&old_key) {
                    g.total_bytes = g.total_bytes.saturating_sub(old_bytes.len());
                }
            }
        }
    }

    pub fn stats(&self) -> (usize, usize) {
        let g = self.inner.lock().unwrap();
        (g.total_bytes / 1024, g.map.len())
    }

    pub fn clear(&self) {
        let mut g = self.inner.lock().unwrap();
        g.map.clear();
        g.order.clear();
        g.map.shrink_to_fit();
        g.order.shrink_to_fit();
        g.total_bytes = 0;
    }

    pub async fn get_or_fetch(&self, url: &str) -> Option<(Arc<[u8]>, &'static str)> {
        if !url.starts_with("https://avatars.yandex.net/")
            && !url.starts_with("https://avatars.mds.yandex.net/")
            && !url.starts_with("https://music-covers")
        {
            return None;
        }

        {
            let mut g = self.inner.lock().unwrap();
            if let Some(entry) = g.map.get(url).cloned() {
                if let Some(pos) = g.order.iter().position(|k| k.as_ref() == url) {
                    if let Some(key) = g.order.remove(pos) {
                        g.order.push_back(key);
                    }
                }
                return Some(entry);
            }
        }

        let resp = self.http.get(url).send().await.ok()?;
        if !resp.status().is_success() {
            return None;
        }
        let mime = resp
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .map(static_mime)
            .unwrap_or("image/jpeg");

        let raw = resp.bytes().await.ok()?;
        if raw.is_empty() || raw.len() > 1024 * 1024 {
            return None;
        }
        let data: Arc<[u8]> = Arc::from(raw.as_ref());

        {
            let cap = self.max_bytes.load(Ordering::Relaxed);
            let mut g = self.inner.lock().unwrap();
            self.evict_locked(&mut g, data.len(), cap);
            if let Some((prev, _)) = g.map.remove(url) {
                g.total_bytes = g.total_bytes.saturating_sub(prev.len());
            }
            if let Some(pos) = g.order.iter().position(|k| k.as_ref() == url) {
                g.order.remove(pos);
            }
            let key: Arc<str> = Arc::from(url);
            g.total_bytes += data.len();
            g.order.push_back(key.clone());
            g.map.insert(key, (data.clone(), mime));
        }

        Some((data, mime))
    }
}
