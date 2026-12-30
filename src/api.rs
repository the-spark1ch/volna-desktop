use std::collections::HashSet;
use std::sync::{Arc, RwLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use base64::engine::general_purpose::STANDARD_NO_PAD;
use base64::Engine;
use hmac::{Hmac, Mac};
use md5::{Digest, Md5};
use percent_encoding::{utf8_percent_encode, NON_ALPHANUMERIC};
use serde::Deserialize;
use serde_json::Value;
use sha2::Sha256;

use crate::models::{
    AlbumBrief, AlbumDetail, ArtistBrief, ArtistDetail, DeviceAuthStart, LyricLine, LyricsData,
    PlaylistBrief, PlaylistDetail, QualityPreference, SearchResults, StreamInfo, Track,
    UserProfile, WaveBatch, WaveSettings,
};

type HmacSha256 = Hmac<Sha256>;

const API_BASE: &str = "https://api.music.yandex.net";
const OAUTH_DEVICE_URL: &str = "https://oauth.yandex.ru/device/code";
const OAUTH_TOKEN_URL: &str = "https://oauth.yandex.ru/token";
const CLIENT_ID: &str = "23cabbbdc6cd418abb4b39c32c41195d";
const CLIENT_SECRET: &str = "53bc75238f0c4d08a118e51fe9203300";
const YM_CLIENT_HEADER: &str = "YandexMusicDesktopAppWindows/5.95.0";
const DESKTOP_SIGN_KEY: &str = "kzqU4XhfCaY6B6JTHODeq5";
const LYRICS_SIGN_KEY: &str = "p93jhgh689SBReK6ghtw62";
const MP3_SALT: &str = "XGRlBW9FXlekgbPrRHuSiA";

#[derive(Clone)]
pub struct YandexApi {
    http: reqwest::Client,
    token: Arc<RwLock<Option<String>>>,
    uid: Arc<RwLock<Option<String>>>,
    liked_ids: Arc<RwLock<HashSet<String>>>,
}

pub enum PollResult {
    Pending,
    SlowDown,
    Success(String),
    Expired,
    Denied,
    Error(String),
}

impl YandexApi {
    pub fn new(http: reqwest::Client, initial_token: Option<String>) -> Self {
        Self {
            http,
            token: Arc::new(RwLock::new(initial_token)),
            uid: Arc::new(RwLock::new(None)),
            liked_ids: Arc::new(RwLock::new(HashSet::new())),
        }
    }

    pub fn set_token(&self, token: Option<String>) {
        *self.token.write().unwrap() = token;
        if self.token.read().unwrap().is_none() {
            *self.uid.write().unwrap() = None;
            *self.liked_ids.write().unwrap() = HashSet::new();
        }
    }

    pub fn has_token(&self) -> bool {
        self.token.read().unwrap().is_some()
    }

    fn auth_header(&self) -> Result<String, String> {
        let guard = self.token.read().unwrap();
        match guard.as_deref() {
            Some(t) if !t.is_empty() => Ok(format!("OAuth {t}")),
            _ => Err("Не выполнена авторизация".to_string()),
        }
    }

    async fn get_json(&self, path: &str) -> Result<Value, String> {
        let auth = self.auth_header()?;
        let url = format!("{API_BASE}{path}");
        let resp = self
            .http
            .get(&url)
            .header("Authorization", auth)
            .header("X-Yandex-Music-Client", YM_CLIENT_HEADER)
            .header("Accept-Language", "ru")
            .send()
            .await
            .map_err(|e| format!("Ошибка сети: {e}"))?;

        let status = resp.status();
        let bytes = resp
            .bytes()
            .await
            .map_err(|e| format!("Ошибка чтения ответа: {e}"))?;
        if status.as_u16() == 401 {
            return Err("UNAUTHORIZED".to_string());
        }
        if !status.is_success() {
            return Err(format!("API ошибка ({status})"));
        }
        serde_json::from_slice(&bytes).map_err(|e| format!("Ошибка JSON: {e}"))
    }

    async fn post_json(&self, path: &str, body: &Value) -> Result<Value, String> {
        let auth = self.auth_header()?;
        let url = format!("{API_BASE}{path}");
        let resp = self
            .http
            .post(&url)
            .header("Authorization", auth)
            .header("X-Yandex-Music-Client", YM_CLIENT_HEADER)
            .header("Accept-Language", "ru")
            .json(body)
            .send()
            .await
            .map_err(|e| format!("Ошибка сети: {e}"))?;

        let status = resp.status();
        let bytes = resp
            .bytes()
            .await
            .map_err(|e| format!("Ошибка чтения ответа: {e}"))?;
        if status.as_u16() == 401 {
            return Err("UNAUTHORIZED".to_string());
        }
        if !status.is_success() {
            return Err(format!("API ошибка ({status})"));
        }
        serde_json::from_slice(&bytes).map_err(|e| format!("Ошибка JSON: {e}"))
    }

    async fn post_form(&self, path: &str, form: &[(&str, &str)]) -> Result<Value, String> {
        let auth = self.auth_header()?;
        let url = format!("{API_BASE}{path}");
        let resp = self
            .http
            .post(&url)
            .header("Authorization", auth)
            .header("X-Yandex-Music-Client", YM_CLIENT_HEADER)
            .header("Accept-Language", "ru")
            .form(form)
            .send()
            .await
            .map_err(|e| format!("Ошибка сети: {e}"))?;

        let status = resp.status();
        let bytes = resp
            .bytes()
            .await
            .map_err(|e| format!("Ошибка чтения ответа: {e}"))?;
        if status.as_u16() == 401 {
            return Err("UNAUTHORIZED".to_string());
        }
        if !status.is_success() {
            return Err(format!("API ошибка ({status})"));
        }
        serde_json::from_slice(&bytes).map_err(|e| format!("Ошибка JSON: {e}"))
    }

    pub async fn start_device_auth(&self, device_id: &str) -> Result<DeviceAuthStart, String> {
        let params = [
            ("client_id", CLIENT_ID),
            ("device_id", device_id),
            ("device_name", "Volna Desktop"),
        ];
        let resp = self
            .http
            .post(OAUTH_DEVICE_URL)
            .form(&params)
            .send()
            .await
            .map_err(|e| format!("Не удалось связаться с Яндекс ID: {e}"))?;

        let status = resp.status();
        let text = resp
            .text()
            .await
            .map_err(|e| format!("Ошибка чтения ответа: {e}"))?;
        if !status.is_success() {
            return Err(format!("Яндекс ID вернул {status}: {text}"));
        }

        #[derive(Deserialize)]
        struct Raw {
            device_code: String,
            user_code: String,
            verification_url: Option<String>,
            interval: Option<u64>,
            expires_in: Option<u64>,
        }
        let raw: Raw =
            serde_json::from_str(&text).map_err(|e| format!("Ошибка ответа Яндекс ID: {e}"))?;
        Ok(DeviceAuthStart {
            device_code: raw.device_code,
            user_code: raw.user_code,
            verification_url: raw
                .verification_url
                .unwrap_or_else(|| "https://ya.ru/device".to_string()),
            interval: raw.interval.unwrap_or(5).max(3),
            expires_in: raw.expires_in.unwrap_or(300),
        })
    }

    pub async fn poll_device_token(&self, device_code: &str) -> PollResult {
        let params = [
            ("grant_type", "device_code"),
            ("code", device_code),
            ("client_id", CLIENT_ID),
            ("client_secret", CLIENT_SECRET),
        ];
        let resp = match self.http.post(OAUTH_TOKEN_URL).form(&params).send().await {
            Ok(r) => r,
            Err(e) => return PollResult::Error(format!("Ошибка сети: {e}")),
        };
        let text = match resp.text().await {
            Ok(t) => t,
            Err(e) => return PollResult::Error(format!("Ошибка чтения: {e}")),
        };
        let v: Value = match serde_json::from_str(&text) {
            Ok(val) => val,
            Err(_) => return PollResult::Error("Некорректный ответ сервера".to_string()),
        };

        if let Some(tok) = v.get("access_token").and_then(|x| x.as_str()) {
            return PollResult::Success(tok.to_string());
        }
        match v.get("error").and_then(|x| x.as_str()).unwrap_or("") {
            "authorization_pending" => PollResult::Pending,
            "slow_down" => PollResult::SlowDown,
            "expired_token" => PollResult::Expired,
            "access_denied" => PollResult::Denied,
            other => {
                let desc = v
                    .get("error_description")
                    .and_then(|x| x.as_str())
                    .unwrap_or(other);
                PollResult::Error(desc.to_string())
            }
        }
    }

    pub async fn account_status(&self) -> Result<UserProfile, String> {
        let v = self.get_json("/account/status").await?;
        let res = v.get("result").ok_or("Пустой ответ account/status")?;
        let acc = res.get("account").ok_or("Нет данных аккаунта")?;
        let uid = value_to_id(acc.get("uid")).ok_or("Нет uid аккаунта")?;
        let login = acc
            .get("login")
            .and_then(|x| x.as_str())
            .unwrap_or("")
            .to_string();
        let display_name = acc
            .get("displayName")
            .and_then(|x| x.as_str())
            .or_else(|| acc.get("fullName").and_then(|x| x.as_str()))
            .filter(|s| !s.is_empty())
            .unwrap_or(&login)
            .to_string();
        let has_plus = res
            .get("plus")
            .and_then(|p| p.get("hasPlus"))
            .and_then(|b| b.as_bool())
            .unwrap_or(false);
        let avatar_url = acc
            .get("avatarHash")
            .and_then(|x| x.as_str())
            .map(|h| format!("https://avatars.yandex.net/get-yapic/{h}/islands-middle"));

        *self.uid.write().unwrap() = Some(uid.clone());

        Ok(UserProfile {
            uid,
            login,
            display_name,
            has_plus,
            avatar_url,
        })
    }

    pub async fn fetch_liked_ids(&self, limit: usize) -> Result<Vec<String>, String> {
        let uid = self.ensure_uid().await?;
        let v = self.get_json(&format!("/users/{uid}/likes/tracks")).await?;
        let list = v
            .get("result")
            .and_then(|r| r.get("library"))
            .and_then(|l| l.get("tracks"))
            .and_then(|t| t.as_array());

        let count = list.map_or(0, Vec::len);
        let mut ids = Vec::with_capacity(limit.min(count));
        let mut set = HashSet::with_capacity(count);
        if let Some(arr) = list {
            for item in arr {
                if let Some(id) = value_to_id(item.get("id")) {
                    if ids.len() < limit {
                        ids.push(id.clone());
                    }
                    set.insert(id);
                }
            }
        }
        *self.liked_ids.write().unwrap() = set;
        Ok(ids)
    }

    pub async fn fetch_liked_tracks(&self, limit: usize) -> Result<Vec<Track>, String> {
        let ids = self.fetch_liked_ids(limit).await?;
        self.fetch_tracks_by_ids(&ids).await
    }

    pub async fn fetch_tracks_by_ids(&self, ids: &[String]) -> Result<Vec<Track>, String> {
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        let mut out = Vec::with_capacity(ids.len());
        for chunk in ids.chunks(120) {
            let joined = chunk.join(",");
            let v = self
                .post_form("/tracks", &[("track-ids", joined.as_str())])
                .await?;
            let likes = self.liked_ids.read().unwrap();
            if let Some(arr) = v.get("result").and_then(|r| r.as_array()) {
                for raw in arr {
                    if let Some(t) = parse_track(raw, &likes) {
                        out.push(t);
                    }
                }
            }
        }
        Ok(out)
    }

    pub async fn set_track_like(&self, track_id: &str, like: bool) -> Result<bool, String> {
        let uid = self.ensure_uid().await?;
        let clean_id = track_id.split(':').next().unwrap_or(track_id);
        if like {
            self.post_form(
                &format!("/users/{uid}/likes/tracks/add-multiple"),
                &[("track-ids", clean_id)],
            )
            .await?;
            self.liked_ids.write().unwrap().insert(clean_id.to_string());
        } else {
            self.post_form(
                &format!("/users/{uid}/likes/tracks/{clean_id}/remove"),
                &[],
            )
            .await?;
            self.liked_ids.write().unwrap().remove(clean_id);
        }
        Ok(like)
    }

    pub async fn fetch_playlists(&self) -> Result<Vec<PlaylistBrief>, String> {
        let uid = self.ensure_uid().await?;
        let v = self
            .get_json(&format!("/users/{uid}/playlists/list"))
            .await?;
        let mut out = Vec::new();
        if let Some(arr) = v.get("result").and_then(|r| r.as_array()) {
            for item in arr {
                if let Some(p) = parse_playlist_brief(item) {
                    out.push(p);
                }
            }
        }
        Ok(out)
    }

    pub async fn fetch_playlist_detail(
        &self,
        owner_uid: &str,
        kind: &str,
    ) -> Result<PlaylistDetail, String> {
        let v = self
            .get_json(&format!("/users/{owner_uid}/playlists/{kind}"))
            .await?;
        let res = v.get("result").ok_or("Плейлист не найден")?;
        let brief = parse_playlist_brief(res).ok_or("Некорректный плейлист")?;
        let likes = self.liked_ids.read().unwrap();
        let mut tracks = Vec::new();
        if let Some(arr) = res.get("tracks").and_then(|t| t.as_array()) {
            for item in arr {
                let tval = item.get("track").unwrap_or(item);
                if let Some(t) = parse_track(tval, &likes) {
                    tracks.push(t);
                }
            }
        }
        Ok(PlaylistDetail {
            uid: brief.uid,
            kind: brief.kind,
            title: brief.title,
            description: brief.description,
            track_count: brief.track_count,
            cover_url: brief.cover_url,
            revision: brief.revision,
            visibility: brief.visibility,
            tracks,
        })
    }

    pub async fn create_playlist(
        &self,
        title: &str,
        visibility: &str,
        description: Option<&str>,
    ) -> Result<PlaylistBrief, String> {
        let uid = self.ensure_uid().await?;
        let vis = if visibility == "public" {
            "public"
        } else {
            "private"
        };
        let v = self
            .post_form(
                &format!("/users/{uid}/playlists/create"),
                &[("title", title.trim()), ("visibility", vis)],
            )
            .await?;
        let res = v.get("result").ok_or("Не удалось создать плейлист")?;
        let mut brief = parse_playlist_brief(res).ok_or("Ошибка разбора плейлиста")?;
        if let Some(desc) = description.map(str::trim).filter(|s| !s.is_empty()) {
            let _ = self
                .post_form(
                    &format!("/users/{uid}/playlists/{}/description", brief.kind),
                    &[("value", desc)],
                )
                .await;
            brief.description = Some(desc.to_string());
        }
        Ok(brief)
    }

    pub async fn update_playlist(
        &self,
        kind: &str,
        title: &str,
        visibility: &str,
        description: &str,
    ) -> Result<PlaylistDetail, String> {
        let uid = self.ensure_uid().await?;
        let vis = if visibility == "public" {
            "public"
        } else {
            "private"
        };
        self.post_form(
            &format!("/users/{uid}/playlists/{kind}/name"),
            &[("value", title.trim())],
        )
        .await?;
        let _ = self
            .post_form(
                &format!("/users/{uid}/playlists/{kind}/description"),
                &[("value", description.trim())],
            )
            .await;
        let _ = self
            .post_form(
                &format!("/users/{uid}/playlists/{kind}/visibility"),
                &[("value", vis)],
            )
            .await;
        self.fetch_playlist_detail(&uid, kind).await
    }

    pub async fn delete_playlist(&self, kind: &str) -> Result<(), String> {
        let uid = self.ensure_uid().await?;
        self.post_form(&format!("/users/{uid}/playlists/{kind}/delete"), &[])
            .await?;
        Ok(())
    }

    pub async fn add_track_to_playlist(
        &self,
        kind: &str,
        track_id: &str,
        album_id: Option<&str>,
    ) -> Result<PlaylistDetail, String> {
        let uid = self.ensure_uid().await?;
        let current = self.fetch_playlist_detail(&uid, kind).await?;
        let clean_id = track_id.split(':').next().unwrap_or(track_id);
        let track_obj = match album_id.filter(|s| !s.is_empty()) {
            Some(aid) => serde_json::json!({ "id": clean_id, "albumId": aid }),
            None => serde_json::json!({ "id": clean_id }),
        };
        let diff = serde_json::json!([{
            "op": "insert",
            "at": current.tracks.len(),
            "tracks": [track_obj]
        }])
        .to_string();
        let rev_str = current.revision.to_string();
        self.post_form(
            &format!("/users/{uid}/playlists/{kind}/change-relative"),
            &[("diff", diff.as_str()), ("revision", rev_str.as_str())],
        )
        .await?;
        self.fetch_playlist_detail(&uid, kind).await
    }

    pub async fn remove_track_from_playlist(
        &self,
        kind: &str,
        index: usize,
        track_id: &str,
        album_id: Option<&str>,
    ) -> Result<PlaylistDetail, String> {
        let uid = self.ensure_uid().await?;
        let current = self.fetch_playlist_detail(&uid, kind).await?;
        let clean_id = track_id.split(':').next().unwrap_or(track_id);
        let track_obj = match album_id.filter(|s| !s.is_empty()) {
            Some(aid) => serde_json::json!({ "id": clean_id, "albumId": aid }),
            None => serde_json::json!({ "id": clean_id }),
        };
        let diff = serde_json::json!([{
            "op": "delete",
            "from": index,
            "to": index + 1,
            "tracks": [track_obj]
        }])
        .to_string();
        let rev_str = current.revision.to_string();
        self.post_form(
            &format!("/users/{uid}/playlists/{kind}/change-relative"),
            &[("diff", diff.as_str()), ("revision", rev_str.as_str())],
        )
        .await?;
        self.fetch_playlist_detail(&uid, kind).await
    }

    pub async fn fetch_liked_albums(&self) -> Result<Vec<AlbumBrief>, String> {
        let uid = self.ensure_uid().await?;
        let v = self
            .get_json(&format!("/users/{uid}/likes/albums?rich=true"))
            .await?;
        let mut out = Vec::new();
        if let Some(arr) = v.get("result").and_then(|r| r.as_array()) {
            for item in arr {
                let aval = item.get("album").unwrap_or(item);
                if let Some(a) = parse_album_brief(aval) {
                    out.push(a);
                }
            }
        }
        Ok(out)
    }

    pub async fn fetch_liked_artists(&self) -> Result<Vec<ArtistBrief>, String> {
        let uid = self.ensure_uid().await?;
        let v = self
            .get_json(&format!("/users/{uid}/likes/artists"))
            .await?;
        let mut out = Vec::new();
        if let Some(arr) = v.get("result").and_then(|r| r.as_array()) {
            for item in arr {
                if let Some(a) = parse_artist_brief(item) {
                    out.push(a);
                }
            }
        }
        Ok(out)
    }

    pub async fn fetch_wave_settings(&self) -> Result<WaveSettings, String> {
        let v = self
            .get_json("/rotor/station/user:onyourwave/info")
            .await?;
        let s = v
            .get("result")
            .and_then(|r| r.as_array())
            .and_then(|a| a.first())
            .and_then(|x| x.get("settings2"));
        if let Some(s) = s {
            Ok(WaveSettings {
                mood_energy: s
                    .get("moodEnergy")
                    .and_then(|x| x.as_str())
                    .unwrap_or("all")
                    .to_string(),
                diversity: s
                    .get("diversity")
                    .and_then(|x| x.as_str())
                    .unwrap_or("default")
                    .to_string(),
                language: s
                    .get("language")
                    .and_then(|x| x.as_str())
                    .unwrap_or("any")
                    .to_string(),
            })
        } else {
            Ok(WaveSettings::default())
        }
    }

    pub async fn update_wave_settings(&self, settings: &WaveSettings) -> Result<(), String> {
        let body = serde_json::json!({
            "moodEnergy": settings.mood_energy,
            "diversity": settings.diversity,
            "language": settings.language,
            "type": "rotor"
        });
        let _ = self
            .post_json("/rotor/station/user:onyourwave/settings2", &body)
            .await;
        Ok(())
    }

    pub async fn fetch_wave_tracks(&self, last_track_id: Option<&str>) -> Result<WaveBatch, String> {
        let path = match last_track_id {
            Some(id) if !id.is_empty() => {
                format!(
                    "/rotor/station/user:onyourwave/tracks?settings2=true&queue={}",
                    encode_q(id)
                )
            }
            _ => "/rotor/station/user:onyourwave/tracks?settings2=true".to_string(),
        };
        let v = self.get_json(&path).await?;
        let res = v.get("result").ok_or("Пустой ответ Моей Волны")?;
        let batch_id = res
            .get("batchId")
            .and_then(|x| x.as_str())
            .unwrap_or("")
            .to_string();
        let likes = self.liked_ids.read().unwrap();
        let mut tracks = Vec::new();
        if let Some(seq) = res.get("sequence").and_then(|x| x.as_array()) {
            for item in seq {
                if let Some(tval) = item.get("track") {
                    if let Some(t) = parse_track(tval, &likes) {
                        tracks.push(t);
                    }
                }
            }
        }
        Ok(WaveBatch { batch_id, tracks })
    }

    pub async fn send_wave_feedback(
        &self,
        batch_id: &str,
        event_type: &str,
        track_id: Option<&str>,
        total_played_seconds: Option<f64>,
    ) {
        let ts = now_unix_f64();
        let mut body = serde_json::json!({
            "type": event_type,
            "timestamp": ts,
            "from": "desktop-volna-win"
        });
        if let Some(tid) = track_id {
            body["trackId"] = Value::String(tid.to_string());
        }
        if let Some(sec) = total_played_seconds {
            body["totalPlayedSeconds"] = serde_json::json!(sec);
        }
        let path = if batch_id.is_empty() {
            "/rotor/station/user:onyourwave/feedback".to_string()
        } else {
            format!(
                "/rotor/station/user:onyourwave/feedback?batch-id={}",
                encode_q(batch_id)
            )
        };
        let _ = self.post_json(&path, &body).await;
    }

    pub async fn search(&self, query: &str) -> Result<SearchResults, String> {
        let q = encode_q(query.trim());
        let v = self
            .get_json(&format!("/search?text={q}&page=0&type=all&nocorrect=false"))
            .await?;
        let res = v.get("result").ok_or("Пустой результат поиска")?;
        let likes = self.liked_ids.read().unwrap();

        let mut tracks = Vec::new();
        if let Some(arr) = res
            .get("tracks")
            .and_then(|x| x.get("results"))
            .and_then(|x| x.as_array())
        {
            for item in arr {
                if let Some(t) = parse_track(item, &likes) {
                    tracks.push(t);
                }
            }
        }

        let mut albums = Vec::new();
        if let Some(arr) = res
            .get("albums")
            .and_then(|x| x.get("results"))
            .and_then(|x| x.as_array())
        {
            for item in arr {
                if let Some(a) = parse_album_brief(item) {
                    albums.push(a);
                }
            }
        }

        let mut artists = Vec::new();
        if let Some(arr) = res
            .get("artists")
            .and_then(|x| x.get("results"))
            .and_then(|x| x.as_array())
        {
            for item in arr {
                if let Some(a) = parse_artist_brief(item) {
                    artists.push(a);
                }
            }
        }

        let mut playlists = Vec::new();
        if let Some(arr) = res
            .get("playlists")
            .and_then(|x| x.get("results"))
            .and_then(|x| x.as_array())
        {
            for item in arr {
                if let Some(p) = parse_playlist_brief(item) {
                    playlists.push(p);
                }
            }
        }

        Ok(SearchResults {
            query: query.to_string(),
            tracks,
            albums,
            artists,
            playlists,
        })
    }

    pub async fn fetch_album(&self, album_id: &str) -> Result<AlbumDetail, String> {
        let v = self
            .get_json(&format!("/albums/{album_id}/with-tracks"))
            .await?;
        let res = v.get("result").ok_or("Альбом не найден")?;
        let likes = self.liked_ids.read().unwrap();
        let artists = res
            .get("artists")
            .and_then(|a| a.as_array())
            .map(|arr| arr.iter().filter_map(parse_artist_brief).collect())
            .unwrap_or_default();
        let mut tracks = Vec::new();
        if let Some(vols) = res.get("volumes").and_then(|x| x.as_array()) {
            for vol in vols {
                if let Some(arr) = vol.as_array() {
                    for item in arr {
                        if let Some(t) = parse_track(item, &likes) {
                            tracks.push(t);
                        }
                    }
                }
            }
        }
        Ok(AlbumDetail {
            id: value_to_id(res.get("id")).unwrap_or_else(|| album_id.to_string()),
            title: res
                .get("title")
                .and_then(|x| x.as_str())
                .unwrap_or("Без названия")
                .to_string(),
            year: res.get("year").and_then(|x| x.as_i64()).map(|y| y as i32),
            cover_url: extract_cover_url(res, 300),
            artists,
            tracks,
        })
    }

    pub async fn fetch_artist(&self, artist_id: &str) -> Result<ArtistDetail, String> {
        let v = self
            .get_json(&format!("/artists/{artist_id}/brief-info"))
            .await?;
        let res = v.get("result").ok_or("Исполнитель не найден")?;
        let art = res.get("artist").ok_or("Нет данных исполнителя")?;
        let likes = self.liked_ids.read().unwrap();

        let popular_tracks = res
            .get("popularTracks")
            .and_then(|x| x.as_array())
            .map(|arr| arr.iter().filter_map(|t| parse_track(t, &likes)).collect())
            .unwrap_or_default();
        let albums = res
            .get("albums")
            .and_then(|x| x.as_array())
            .map(|arr| arr.iter().filter_map(parse_album_brief).collect())
            .unwrap_or_default();
        let monthly_listeners = res
            .get("stats")
            .and_then(|s| s.get("lastMonthListeners"))
            .and_then(|x| x.as_u64());

        Ok(ArtistDetail {
            id: value_to_id(art.get("id")).unwrap_or_else(|| artist_id.to_string()),
            name: art
                .get("name")
                .and_then(|x| x.as_str())
                .unwrap_or("Исполнитель")
                .to_string(),
            cover_url: extract_cover_url(art, 300),
            monthly_listeners,
            popular_tracks,
            albums,
        })
    }

    pub async fn fetch_lyrics(&self, track_id: &str, _duration_ms: u64) -> Result<LyricsData, String> {
        let clean_id = track_id.split(':').next().unwrap_or(track_id);

        let ts = now_unix_secs();
        let sign_msg = format!("{clean_id}{ts}");
        let sign = encode_q(&hmac_sha256_b64_nopad(LYRICS_SIGN_KEY, &sign_msg));
        let path = format!("/tracks/{clean_id}/lyrics?format=LRC&timeStamp={ts}&sign={sign}");
        if let Ok(v) = self.get_json(&path).await {
            if let Some(res) = v.get("result") {
                if let Some(dl_url) = res.get("downloadUrl").and_then(|x| x.as_str()) {
                    if let Ok(resp) = self.http.get(dl_url).timeout(Duration::from_secs(8)).send().await {
                        if let Ok(lrc_text) = resp.text().await {
                            let lines = parse_lrc(&lrc_text);
                            if !lines.is_empty() {
                                let writers = res
                                    .get("writers")
                                    .and_then(|w| w.as_array())
                                    .map(|a| {
                                        a.iter()
                                            .filter_map(|x| x.as_str().map(String::from))
                                            .collect()
                                    })
                                    .unwrap_or_default();
                                return Ok(LyricsData {
                                    track_id: clean_id.to_string(),
                                    synced: true,
                                    lines,
                                    writers,
                                });
                            }
                        }
                    }
                }
            }
        }

        let v = self
            .get_json(&format!("/tracks/{clean_id}/supplement"))
            .await?;
        let full = v
            .get("result")
            .and_then(|r| r.get("lyrics"))
            .and_then(|l| l.get("fullLyrics"))
            .and_then(|x| x.as_str())
            .unwrap_or("");
        if full.trim().is_empty() {
            return Err("Текст песни недоступен".to_string());
        }
        let lines = full
            .lines()
            .map(|l| LyricLine {
                time_ms: 0,
                text: l.to_string(),
            })
            .collect();
        Ok(LyricsData {
            track_id: clean_id.to_string(),
            synced: false,
            lines,
            writers: Vec::new(),
        })
    }

    pub async fn resolve_stream(
        &self,
        track_id: &str,
        pref: QualityPreference,
    ) -> Result<StreamInfo, String> {
        let clean_id = track_id.split(':').next().unwrap_or(track_id);

        if matches!(pref, QualityPreference::Lossless | QualityPreference::Hq) {
            if let Ok(info) = self.try_get_file_info(clean_id, pref).await {
                return Ok(info);
            }
        }

        self.resolve_mp3_download_info(clean_id, pref).await
    }

    async fn try_get_file_info(
        &self,
        track_id: &str,
        pref: QualityPreference,
    ) -> Result<StreamInfo, String> {
        let ts = now_unix_secs();
        let (quality, codecs) = match pref {
            QualityPreference::Lossless => ("lossless", "flac,flac-mp4,aac,he-aac,mp3"),
            QualityPreference::Hq => ("hq", "aac,he-aac,mp3"),
            QualityPreference::Nq => ("nq", "aac,mp3"),
        };
        let transports = "encraw";
        let codecs_flat = codecs.replace(',', "");
        let sign_msg = format!("{ts}{track_id}{quality}{codecs_flat}{transports}");
        let sign = encode_q(&hmac_sha256_b64_nopad(DESKTOP_SIGN_KEY, &sign_msg));
        let path = format!(
            "/get-file-info?ts={ts}&trackId={track_id}&quality={quality}&codecs={codecs}&transports={transports}&sign={sign}"
        );
        let v = self.get_json(&path).await?;
        let dl = v
            .get("result")
            .and_then(|r| r.get("downloadInfo"))
            .ok_or("No downloadInfo in get-file-info")?;

        let url = dl
            .get("url")
            .and_then(|x| x.as_str())
            .ok_or("Missing url")?
            .to_string();
        let codec = dl
            .get("codec")
            .and_then(|x| x.as_str())
            .unwrap_or("mp3")
            .to_ascii_lowercase();
        let bitrate = dl.get("bitrate").and_then(|x| x.as_u64()).unwrap_or(0);
        let size = dl.get("size").and_then(|x| x.as_u64());
        let transport = dl
            .get("transport")
            .and_then(|x| x.as_str())
            .unwrap_or("raw");

        let decryption_key = if transport == "encraw" {
            let key_hex = dl
                .get("key")
                .and_then(|x| x.as_str())
                .ok_or("Missing encraw key")?;
            let bytes = hex::decode(key_hex).map_err(|_| "Invalid encraw key")?;
            if bytes.len() != 16 {
                return Err("Unsupported key length".to_string());
            }
            let mut arr = [0u8; 16];
            arr.copy_from_slice(&bytes);
            Some(arr)
        } else {
            None
        };

        if !matches!(
            codec.as_str(),
            "flac" | "flac-mp4" | "mp3" | "aac" | "aac-mp4" | "he-aac" | "he-aac-mp4"
        ) {
            return Err(format!("Unsupported codec {codec}"));
        }

        let codec_label = if codec.starts_with("flac") {
            "FLAC".to_string()
        } else if codec.contains("aac") {
            if bitrate > 0 {
                format!("AAC {bitrate}")
            } else {
                "AAC".to_string()
            }
        } else if bitrate > 0 {
            format!("MP3 {bitrate}")
        } else {
            "MP3".to_string()
        };

        Ok(StreamInfo {
            url,
            codec_label,
            decryption_key,
            content_length_hint: size,
        })
    }

    async fn resolve_mp3_download_info(
        &self,
        track_id: &str,
        pref: QualityPreference,
    ) -> Result<StreamInfo, String> {
        let v = self
            .get_json(&format!("/tracks/{track_id}/download-info"))
            .await?;
        let arr = v
            .get("result")
            .and_then(|r| r.as_array())
            .ok_or("Нет ссылок на аудио")?;

        let mut candidates: Vec<(u64, String)> = Vec::new();
        for item in arr {
            let codec = item.get("codec").and_then(|x| x.as_str()).unwrap_or("");
            if codec != "mp3" {
                continue;
            }
            let br = item
                .get("bitrateInKbps")
                .and_then(|x| x.as_u64())
                .unwrap_or(0);
            if let Some(u) = item.get("downloadInfoUrl").and_then(|x| x.as_str()) {
                candidates.push((br, u.to_string()));
            }
        }

        if candidates.is_empty() {
            return Err("Трек недоступен для воспроизведения".to_string());
        }

        candidates.sort_by_key(|(br, _)| *br);
        let (bitrate, info_url) = match pref {
            QualityPreference::Nq => candidates
                .iter()
                .find(|(br, _)| *br >= 128 && *br <= 192)
                .unwrap_or(&candidates[0])
                .clone(),
            _ => candidates.last().unwrap().clone(),
        };

        let xml_resp = self
            .http
            .get(&info_url)
            .send()
            .await
            .map_err(|e| format!("Ошибка загрузки info: {e}"))?;
        let xml = xml_resp
            .text()
            .await
            .map_err(|e| format!("Ошибка чтения XML: {e}"))?;
        let doc =
            roxmltree::Document::parse(&xml).map_err(|e| format!("Ошибка разбора XML: {e}"))?;

        let get_tag = |name: &str| -> Option<String> {
            doc.descendants()
                .find(|n| n.has_tag_name(name))
                .and_then(|n| n.text())
                .map(String::from)
        };

        let host = get_tag("host").ok_or("XML: нет host")?;
        let path = get_tag("path").ok_or("XML: нет path")?;
        let ts = get_tag("ts").ok_or("XML: нет ts")?;
        let s = get_tag("s").ok_or("XML: нет s")?;

        let trimmed = path.strip_prefix('/').unwrap_or(&path);
        let mut hasher = Md5::new();
        hasher.update(MP3_SALT.as_bytes());
        hasher.update(trimmed.as_bytes());
        hasher.update(s.as_bytes());
        let sign = hex::encode(hasher.finalize());

        let url = format!("https://{host}/get-mp3/{sign}/{ts}/{trimmed}");
        Ok(StreamInfo {
            url,
            codec_label: format!("MP3 {bitrate}"),
            decryption_key: None,
            content_length_hint: None,
        })
    }

    async fn ensure_uid(&self) -> Result<String, String> {
        if let Some(uid) = self.uid.read().unwrap().clone() {
            return Ok(uid);
        }
        let profile = self.account_status().await?;
        Ok(profile.uid)
    }
}

fn hmac_sha256_b64_nopad(key: &str, message: &str) -> String {
    let mut mac = HmacSha256::new_from_slice(key.as_bytes()).expect("HMAC key");
    mac.update(message.as_bytes());
    let digest = mac.finalize().into_bytes();
    STANDARD_NO_PAD.encode(digest)
}

fn encode_q(s: &str) -> String {
    utf8_percent_encode(s, NON_ALPHANUMERIC).to_string()
}

fn now_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

fn now_unix_f64() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs_f64()
}

fn value_to_id(v: Option<&Value>) -> Option<String> {
    match v? {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

fn format_cover_uri(uri: &str, size: u32) -> String {
    let clean = uri.replace("%%", &format!("{size}x{size}"));
    if clean.starts_with("http://") || clean.starts_with("https://") {
        clean
    } else {
        format!("https://{clean}")
    }
}

fn extract_cover_url(val: &Value, size: u32) -> Option<String> {
    let cover = &val["cover"];
    [&val["coverUri"], &val["ogImage"], &cover["uri"]]
        .into_iter()
        .chain(cover["itemsUri"].as_array().into_iter().flatten())
        .filter_map(Value::as_str)
        .map(str::trim)
        .find(|uri| !uri.is_empty())
        .map(|uri| format_cover_uri(uri, size))
}

fn parse_artist_brief(v: &Value) -> Option<ArtistBrief> {
    let id = value_to_id(v.get("id"))?;
    let name = v.get("name").and_then(|x| x.as_str())?.to_string();
    Some(ArtistBrief {
        id,
        name,
        cover_url: extract_cover_url(v, 200),
    })
}

fn parse_album_brief(v: &Value) -> Option<AlbumBrief> {
    let id = value_to_id(v.get("id"))?;
    let title = v.get("title").and_then(|x| x.as_str())?.to_string();
    let artists = v
        .get("artists")
        .and_then(|a| a.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|x| x.get("name").and_then(|n| n.as_str()).map(String::from))
                .collect()
        })
        .unwrap_or_default();
    Some(AlbumBrief {
        id,
        title,
        year: v.get("year").and_then(|x| x.as_i64()).map(|y| y as i32),
        cover_url: extract_cover_url(v, 200),
        artists,
        track_count: v.get("trackCount").and_then(|x| x.as_u64()).unwrap_or(0) as u32,
    })
}

fn parse_playlist_brief(v: &Value) -> Option<PlaylistBrief> {
    let kind = value_to_id(v.get("kind"))?;
    let uid = value_to_id(v.get("uid"))
        .or_else(|| v.get("owner").and_then(|o| value_to_id(o.get("uid"))))?;
    let title = v.get("title").and_then(|x| x.as_str())?.to_string();
    let track_count = v.get("trackCount").and_then(|x| x.as_u64()).unwrap_or(0) as u32;
    let description = v
        .get("description")
        .and_then(|x| x.as_str())
        .filter(|s| !s.is_empty())
        .map(String::from);
    let revision = v.get("revision").and_then(|x| x.as_i64()).unwrap_or(0);
    let visibility = v
        .get("visibility")
        .and_then(|x| x.as_str())
        .unwrap_or("private")
        .to_string();
    Some(PlaylistBrief {
        uid,
        kind,
        title,
        track_count,
        cover_url: extract_cover_url(v, 200),
        description,
        revision,
        visibility,
    })
}

fn parse_track(v: &Value, likes: &HashSet<String>) -> Option<Track> {
    let id = value_to_id(v.get("id"))?;
    let title = v.get("title").and_then(|x| x.as_str())?.to_string();
    let version = v
        .get("version")
        .and_then(|x| x.as_str())
        .filter(|s| !s.is_empty());
    let full_title = match version {
        Some(ver) => format!("{title} ({ver})"),
        None => title,
    };
    let artists = v
        .get("artists")
        .and_then(|a| a.as_array())
        .map(|arr| arr.iter().filter_map(parse_artist_brief).collect())
        .unwrap_or_default();
    let first_album = v
        .get("albums")
        .and_then(|a| a.as_array())
        .and_then(|a| a.first());
    let album_id = first_album.and_then(|a| value_to_id(a.get("id")));
    let album_title = first_album
        .and_then(|a| a.get("title"))
        .and_then(|x| x.as_str())
        .map(String::from);
    let cover_url = extract_cover_url(v, 100)
        .or_else(|| first_album.and_then(|a| extract_cover_url(a, 100)));
    let duration_ms = v.get("durationMs").and_then(|x| x.as_u64()).unwrap_or(0);
    let explicit = v
        .get("contentWarning")
        .and_then(|x| x.as_str())
        .map(|s| s == "explicit")
        .unwrap_or(false);
    let available = v.get("available").and_then(|x| x.as_bool()).unwrap_or(true);
    let clean_id = id.split(':').next().unwrap_or(&id);
    let liked = likes.contains(clean_id);

    Some(Track {
        id,
        title: full_title,
        artists,
        album_id,
        album_title,
        cover_url,
        duration_ms,
        explicit,
        available,
        liked,
    })
}

fn parse_lrc(raw: &str) -> Vec<LyricLine> {
    let mut out = Vec::new();
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix('[') {
            if let Some(close) = rest.find(']') {
                let tag = &rest[..close];
                let text = rest[close + 1..].trim();
                if let Some(ms) = parse_lrc_time(tag) {
                    out.push(LyricLine {
                        time_ms: ms,
                        text: text.to_string(),
                    });
                    continue;
                }
            }
        }

        if !trimmed.starts_with('[') {
            out.push(LyricLine {
                time_ms: 0,
                text: trimmed.to_string(),
            });
        }
    }
    out.sort_by_key(|line| line.time_ms);
    out
}

fn parse_lrc_time(tag: &str) -> Option<u64> {
    let mut parts = tag.split(':');
    let mins: u64 = parts.next()?.parse().ok()?;
    let sec_part = parts.next()?;
    let (secs_str, frac_str) = match sec_part.split_once('.') {
        Some((s, f)) => (s, f),
        None => (sec_part, "0"),
    };
    let secs: u64 = secs_str.parse().ok()?;
    let frac_ms: u64 = match frac_str.len() {
        0 => 0,
        1 => frac_str.parse::<u64>().ok()? * 100,
        2 => frac_str.parse::<u64>().ok()? * 10,
        _ => frac_str.get(..3)?.parse::<u64>().ok()?,
    };
    mins.checked_mul(60_000)?.checked_add(secs.checked_mul(1000)?)?.checked_add(frac_ms)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_cover_fields_allow_fallbacks() {
        let artist = serde_json::json!({"ogImage": "", "cover": null});
        assert_eq!(extract_cover_url(&artist, 200), None);

        let playlist = serde_json::json!({
            "coverUri": " ", "ogImage": "",
            "cover": {"itemsUri": ["", "music-avatars.music.yandex.net/cover/%%?123"]}
        });
        assert_eq!(
            extract_cover_url(&playlist, 200).as_deref(),
            Some("https://music-avatars.music.yandex.net/cover/200x200?123")
        );
    }

    #[test]
    fn lyric_timestamps_are_sorted_and_invalid_tags_are_safe() {
        let lines = parse_lrc("[00:02.03]second\n[00:01.5]first");
        assert_eq!(lines[0].time_ms, 1500);
        assert_eq!(lines[1].time_ms, 2030);
        assert_eq!(parse_lrc_time("00:01.яя"), None);
        assert_eq!(parse_lrc_time("18446744073709551615:12"), None);
    }
}
