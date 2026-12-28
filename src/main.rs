#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod api;
mod audio;
mod cover_cache;
mod models;
mod storage;

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use aes::cipher::{KeyIvInit, StreamCipher};
use percent_encoding::percent_decode_str;
use serde_json::{json, Value};
use tao::dpi::{LogicalSize, Size};
use tao::event::{Event, StartCause, WindowEvent};
use tao::event_loop::{ControlFlow, EventLoopBuilder};
use tao::window::{Icon as WindowIcon, ResizeDirection, WindowBuilder};
use tokio::sync::mpsc;
use tray_icon::menu::{CheckMenuItem, Menu, MenuEvent, MenuId, MenuItem, PredefinedMenuItem, Submenu};
use tray_icon::{Icon as TrayIconImg, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};
use wry::http::{Response, StatusCode};
use wry::{BackgroundThrottlingPolicy, WebContext, WebViewBuilder};

#[cfg(windows)]
use tao::platform::windows::WindowExtWindows;
#[cfg(windows)]
use wry::{MemoryUsageLevel, WebViewBuilderExtWindows, WebViewExtWindows};

use crate::api::{PollResult, YandexApi};
use crate::audio::{AudioEngine, AudioEvent, ProgressiveStream};
use crate::cover_cache::CoverCache;
use crate::models::{AppSettings, EqPreset, MemoryStats, QualityPreference, WaveSettings};
use crate::storage::{webview_data_dir, Storage};

type Aes128Ctr = ctr::Ctr128BE<aes::Aes128>;

static INDEX_HTML: &[u8] = include_bytes!("../assets/index.html");
static STYLE_CSS: &[u8] = include_bytes!("../assets/style.css");
static APP_JS: &[u8] = include_bytes!("../assets/app.js");
static FONT_INTER_CYR: &[u8] = include_bytes!("../assets/fonts/inter-cyrillic.woff2");
static FONT_INTER_LAT: &[u8] = include_bytes!("../assets/fonts/inter-latin.woff2");
static FONT_UNBOUNDED_CYR: &[u8] = include_bytes!("../assets/fonts/unbounded-cyrillic.woff2");
static FONT_UNBOUNDED_LAT: &[u8] = include_bytes!("../assets/fonts/unbounded-latin.woff2");
static ICON_64_RGBA: &[u8] = include_bytes!("../assets/volna_64.rgba");

const WEBVIEW_ARGS: &str = "\
--enable-features=NetworkServiceInProcess2 \
--disable-features=msEdgeTranslate,msSmartScreenProtection,msImplicitSignin,msEdgeCollections,msEdgeSidebarV2,AutofillServerCommunication,InterestFeedContentSuggestions,OptimizationHints,OptimizationGuideModelDownloading,MediaRouter,Translate,BackForwardCache,msWebOOUI,msPdfOOUI,SpareRendererForSitePerProcess,AudioServiceOutOfProcess,SubresourceFilter,PaintHolding,CalculateNativeWinOcclusion,ScriptStreaming,HardwareMediaKeyHandling,MediaSessionService,WebAssemblyTrapHandler,WinrtGeolocationImplementation,msEdgeMouseGesture,msEdgeAutofill \
--enable-low-end-device-mode \
--enable-low-res-tiling \
--disable-extensions \
--disable-component-update \
--disable-background-networking \
--disable-sync \
--disable-default-apps \
--disable-domain-reliability \
--disable-crash-reporter \
--disable-breakpad \
--disable-hang-monitor \
--disable-ipc-flooding-protection \
--disable-gpu \
--disable-software-rasterizer \
--disable-accelerated-2d-canvas \
--disable-webgl \
--disable-webgl2 \
--disable-3d-apis \
--disable-webrtc \
--disable-notifications \
--disable-speech-api \
--disable-print-preview \
--disable-logging \
--log-level=3 \
--no-pings \
--disable-client-side-phishing-detection \
--disable-background-mode \
--disable-site-isolation-trials \
--in-process-gpu \
--process-per-site \
--num-raster-threads=1 \
--no-first-run \
--renderer-process-limit=1 \
--disk-cache-size=2097152 \
--media-cache-size=0 \
--js-flags=\"--max-old-space-size=16 --optimize-for-size\"";

enum UserEvent {
    Js(String),
    WinDrag,
    WinMin,
    WinMax,
    WinClose,
    WinQuit,
    WinShow,
    WinResize(ResizeDirection),
    TrayMenu(MenuId),
    TrayStateUpdate {
        title: String,
        artist: String,
        playing: bool,
        volume: f32,
        muted: bool,
    },
}

struct TrayHandles {
    tray: TrayIcon,
    info_item: MenuItem,
    play_pause_item: MenuItem,
    next_id: MenuId,
    prev_id: MenuId,
    play_pause_id: MenuId,
    vol_up_id: MenuId,
    vol_down_id: MenuId,
    vol_presets: Vec<(u32, CheckMenuItem)>,
    mute_item: CheckMenuItem,
    show_id: MenuId,
    quit_id: MenuId,
}

impl TrayHandles {
    fn sync_playback(&self, title: &str, artist: &str, playing: bool) {
        if title.is_empty() {
            self.info_item.set_text("Ничего не играет");
            let _ = self.tray.set_tooltip(Some("VOLNA"));
        } else {
            let label = if artist.is_empty() {
                title.to_string()
            } else {
                format!("{title} — {artist}")
            };
            self.info_item.set_text(&label);
            let _ = self.tray.set_tooltip(Some(&format!("VOLNA · {label}")));
        }
        self.play_pause_item
            .set_text(if playing { "Пауза" } else { "Воспроизведение" });
    }

    fn sync_volume(&self, volume: f32, muted: bool) {
        let pct = (volume.clamp(0.0, 1.0) * 100.0).round() as i32;
        for (preset, item) in &self.vol_presets {
            let checked = !muted && (pct - *preset as i32).abs() <= 5;
            item.set_checked(checked);
        }
        self.mute_item.set_checked(muted || pct == 0);
    }
}

fn build_tray(initial_volume: f32) -> Option<TrayHandles> {
    let icon = TrayIconImg::from_rgba(ICON_64_RGBA.to_vec(), 64, 64).ok()?;
    let menu = Menu::new();

    let info_item = MenuItem::new("Ничего не играет", false, None);
    let play_pause_item = MenuItem::new("Воспроизведение", true, None);
    let next_item = MenuItem::new("Следующий трек", true, None);
    let prev_item = MenuItem::new("Предыдущий трек", true, None);

    let vol_sub = Submenu::new("Громкость", true);
    let vol_up = MenuItem::new("Громкость +10%", true, None);
    let vol_down = MenuItem::new("Громкость −10%", true, None);
    let _ = vol_sub.append(&vol_up);
    let _ = vol_sub.append(&vol_down);
    let _ = vol_sub.append(&PredefinedMenuItem::separator());

    let mut vol_presets = Vec::new();
    for p in [100u32, 80, 60, 40, 20] {
        let item = CheckMenuItem::new(format!("{p}%"), true, false, None);
        let _ = vol_sub.append(&item);
        vol_presets.push((p, item));
    }
    let _ = vol_sub.append(&PredefinedMenuItem::separator());
    let mute_item = CheckMenuItem::new("Без звука", true, false, None);
    let _ = vol_sub.append(&mute_item);

    let show_item = MenuItem::new("Показать VOLNA", true, None);
    let quit_item = MenuItem::new("Выход", true, None);

    let _ = menu.append(&info_item);
    let _ = menu.append(&PredefinedMenuItem::separator());
    let _ = menu.append(&play_pause_item);
    let _ = menu.append(&next_item);
    let _ = menu.append(&prev_item);
    let _ = menu.append(&PredefinedMenuItem::separator());
    let _ = menu.append(&vol_sub);
    let _ = menu.append(&PredefinedMenuItem::separator());
    let _ = menu.append(&show_item);
    let _ = menu.append(&quit_item);

    let tray = TrayIconBuilder::new()
        .with_menu(Box::new(menu))
        .with_tooltip("VOLNA")
        .with_icon(icon)
        .build()
        .ok()?;

    let handles = TrayHandles {
        tray,
        info_item,
        play_pause_id: play_pause_item.id().clone(),
        play_pause_item,
        next_id: next_item.id().clone(),
        prev_id: prev_item.id().clone(),
        vol_up_id: vol_up.id().clone(),
        vol_down_id: vol_down.id().clone(),
        vol_presets,
        mute_item,
        show_id: show_item.id().clone(),
        quit_id: quit_item.id().clone(),
    };
    handles.sync_volume(initial_volume, false);
    Some(handles)
}

struct AppContext {
    storage: Mutex<Storage>,
    api: YandexApi,
    covers: Arc<CoverCache>,
    http_stream: reqwest::Client,
    audio: AudioEngine,
    async_tx: mpsc::UnboundedSender<AsyncTask>,
    auth_gen: Arc<AtomicU64>,
    proxy: tao::event_loop::EventLoopProxy<UserEvent>,
}

// Serialize large library responses directly into the script instead of cloning
// every field into an intermediate JSON tree.
#[derive(serde::Serialize)]
#[serde(tag = "event", rename_all = "snake_case")]
enum LibraryEvent {
    Likes { tracks: Vec<models::Track> },
    LikedAlbums { items: Vec<models::AlbumBrief> },
    LikedArtists { items: Vec<models::ArtistBrief> },
    Playlists { items: Vec<models::PlaylistBrief> },
    SearchResults { query: String, results: models::SearchResults },
    PlaylistDetail { detail: models::PlaylistDetail },
    AlbumDetail { detail: models::AlbumDetail },
    ArtistDetail { detail: models::ArtistDetail },
}

fn ipc_script(payload: impl serde::Serialize) -> Option<String> {
    let mut script = b"window.__volnaReceive&&window.__volnaReceive(".to_vec();
    serde_json::to_writer(&mut script, &payload).ok()?;
    script.extend_from_slice(b");");
    String::from_utf8(script).ok()
}

impl AppContext {
    fn emit_js(&self, payload: impl serde::Serialize) {
        if let Some(script) = ipc_script(payload) {
            let _ = self.proxy.send_event(UserEvent::Js(script));
        }
    }
}

enum AsyncTask {
    Boot,
    StartAuth,
    LoadLikes,
    LoadLikedAlbums,
    LoadLikedArtists,
    LoadWave {
        last_track_id: Option<String>,
        append: bool,
        request_id: u64,
    },
    UpdateWaveSettings(WaveSettings),
    WaveFeedback {
        batch_id: String,
        event_type: String,
        track_id: Option<String>,
        played_secs: Option<f64>,
    },
    Search(String),
    OpenPlaylist {
        uid: String,
        kind: String,
    },
    CreatePlaylist {
        title: String,
        visibility: String,
        description: String,
    },
    UpdatePlaylist {
        kind: String,
        title: String,
        visibility: String,
        description: String,
    },
    DeletePlaylist(String),
    AddTrackToPlaylist {
        kind: String,
        track_id: String,
        album_id: Option<String>,
    },
    RemoveTrackFromPlaylist {
        kind: String,
        index: usize,
        track_id: String,
        album_id: Option<String>,
    },
    OpenAlbum(String),
    OpenArtist(String),
    ToggleLike {
        track_id: String,
        like: bool,
    },
    CancelPlayback,
    PlayTrack {
        generation: u64,
        track_id: String,
        duration_ms: u64,
    },
    LoadLyrics {
        track_id: String,
        duration_ms: u64,
    },
    FetchCover {
        url: String,
        responder: wry::RequestAsyncResponder,
    },
}

fn main() -> wry::Result<()> {

    #[cfg(windows)]
    let _instance_guard = match acquire_single_instance_or_wake() {
        Some(g) => g,
        None => return Ok(()),
    };

    let storage = Storage::load();
    let initial_token = storage.load_token();
    let initial_settings = storage.settings();

    let http_api = reqwest::Client::builder()
        .pool_max_idle_per_host(2)
        .pool_idle_timeout(Duration::from_secs(30))
        .tcp_nodelay(true)
        .connect_timeout(Duration::from_secs(8))
        .timeout(Duration::from_secs(20))
        .user_agent("Volna/0.1")
        .build()
        .expect("build api http client");

    let http_stream = reqwest::Client::builder()
        .pool_max_idle_per_host(1)
        .pool_idle_timeout(Duration::from_secs(20))
        .tcp_nodelay(true)
        .connect_timeout(Duration::from_secs(10))
        .read_timeout(Duration::from_secs(20))
        .user_agent("Volna/0.1")
        .build()
        .expect("build stream http client");

    let api = YandexApi::new(http_api.clone(), initial_token);
    let covers = Arc::new(CoverCache::new(http_api, initial_settings.cover_cache_limit_mb));

    let event_loop = EventLoopBuilder::<UserEvent>::with_user_event().build();
    let proxy = event_loop.create_proxy();

    let win_icon = WindowIcon::from_rgba(ICON_64_RGBA.to_vec(), 64, 64).ok();
    let window = WindowBuilder::new()
        .with_title("VOLNA")
        .with_window_icon(win_icon)
        .with_inner_size(Size::Logical(LogicalSize::new(1160.0, 740.0)))
        .with_min_inner_size(Size::Logical(LogicalSize::new(860.0, 580.0)))
        .with_decorations(false)
        .with_resizable(true)
        .with_visible(false)
        .build(&event_loop)
        .expect("create window");

    #[cfg(windows)]
    apply_win11_dark_frame(window.hwnd());

    let emit_proxy = proxy.clone();
    let audio_emit = move |val: Value| {
        if let Some(script) = ipc_script(val) {
            let _ = emit_proxy.send_event(UserEvent::Js(script));
        }
    };
    let audio_raw_proxy = proxy.clone();
    let initial_eq = eq_preset_to_u8(initial_settings.eq_preset);
    let audio = AudioEngine::new(
        initial_settings.volume,
        initial_eq,
        initial_settings.limiter_enabled,
        Arc::new(move |ev| match ev {
            AudioEvent::Playing {
                track_id,
                codec_label,
                duration_ms,
            } => audio_emit(json!({
                "event": "audio_playing",
                "trackId": track_id,
                "codecLabel": codec_label,
                "durationMs": duration_ms
            })),
            AudioEvent::Paused => {
                let _ = audio_raw_proxy.send_event(UserEvent::Js(
                    "window.__volnaReceive&&window.__volnaReceive({event:'audio_paused'});".to_string(),
                ));
            }
            AudioEvent::Resumed => {
                let _ = audio_raw_proxy.send_event(UserEvent::Js(
                    "window.__volnaReceive&&window.__volnaReceive({event:'audio_resumed'});".to_string(),
                ));
            }
            AudioEvent::Progress {
                position_ms,
                duration_ms,
            } => {
                let s = format!(
                    "window.__volnaReceive&&window.__volnaReceive({{event:'audio_progress',positionMs:{position_ms},durationMs:{duration_ms}}});"
                );
                let _ = audio_raw_proxy.send_event(UserEvent::Js(s));
            }
            AudioEvent::Energy(v) => {
                let s = format!(
                    "window.__volnaReceive&&window.__volnaReceive({{event:'audio_energy',value:{v:.3}}});"
                );
                let _ = audio_raw_proxy.send_event(UserEvent::Js(s));
            }
            AudioEvent::Ended {
                track_id,
                played_secs,
            } => audio_emit(json!({
                "event": "audio_ended",
                "trackId": track_id,
                "playedSecs": played_secs
            })),
            AudioEvent::Error { track_id, message } => audio_emit(json!({
                "event": "audio_error",
                "trackId": track_id,
                "message": message
            })),
        }),
    );

    let (async_tx, async_rx) = mpsc::unbounded_channel::<AsyncTask>();
    let ctx = Arc::new(AppContext {
        storage: Mutex::new(storage),
        api,
        covers,
        http_stream,
        audio,
        async_tx: async_tx.clone(),
        auth_gen: Arc::new(AtomicU64::new(0)),
        proxy: proxy.clone(),
    });

    let rt_ctx = ctx.clone();
    thread::Builder::new()
        .name("volna-async".to_string())
        .stack_size(512 * 1024)
        .spawn(move || {
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("build tokio runtime");
            rt.block_on(async_worker(async_rx, rt_ctx));
        })
        .expect("spawn async thread");

    let mut web_context = WebContext::new(Some(webview_data_dir()));
    let proto_tx = async_tx.clone();
    let ipc_ctx = ctx.clone();
    let ipc_proxy = proxy.clone();

    let builder = WebViewBuilder::new_with_web_context(&mut web_context)
        .with_background_color((3, 3, 4, 255))
        .with_background_throttling(BackgroundThrottlingPolicy::Throttle)
        .with_additional_browser_args(WEBVIEW_ARGS)
        .with_asynchronous_custom_protocol("volna".into(), move |_id, req, responder| {
            let uri = req.uri();
            let path = uri.path();
            if path == "/cover" {
                let target_url = uri
                    .query()
                    .and_then(|q| {
                        q.split('&').find_map(|pair| {
                            let (k, v) = pair.split_once('=')?;
                            if k == "u" {
                                Some(percent_decode_str(v).decode_utf8_lossy().into_owned())
                            } else {
                                None
                            }
                        })
                    })
                    .unwrap_or_default();
                let _ = proto_tx.send(AsyncTask::FetchCover {
                    url: target_url,
                    responder,
                });
                return;
            }

            let (bytes, mime, cache) = match path {
                "/" | "/index.html" => (INDEX_HTML, "text/html; charset=utf-8", "no-cache"),
                "/style.css" => (STYLE_CSS, "text/css; charset=utf-8", "no-cache"),
                "/app.js" => (APP_JS, "application/javascript; charset=utf-8", "no-cache"),
                "/fonts/inter-cyrillic.woff2" => {
                    (FONT_INTER_CYR, "font/woff2", "public, max-age=31536000, immutable")
                }
                "/fonts/inter-latin.woff2" => {
                    (FONT_INTER_LAT, "font/woff2", "public, max-age=31536000, immutable")
                }
                "/fonts/unbounded-cyrillic.woff2" => (
                    FONT_UNBOUNDED_CYR,
                    "font/woff2",
                    "public, max-age=31536000, immutable",
                ),
                "/fonts/unbounded-latin.woff2" => (
                    FONT_UNBOUNDED_LAT,
                    "font/woff2",
                    "public, max-age=31536000, immutable",
                ),
                _ => {
                    let resp = Response::builder()
                        .status(StatusCode::NOT_FOUND)
                        .body(Vec::new())
                        .unwrap();
                    responder.respond(resp);
                    return;
                }
            };

            let resp = Response::builder()
                .status(StatusCode::OK)
                .header("Content-Type", mime)
                .header("Cache-Control", cache)
                .body(bytes)
                .unwrap();
            responder.respond(resp);
        })
        .with_ipc_handler(move |req| {
            handle_ipc(req.body(), &ipc_ctx, &ipc_proxy);
        })
        .with_url("http://volna.localhost/index.html");

    let webview = builder.build(&window)?;
    window.set_visible(true);

    let mut tray_handles = build_tray(initial_settings.volume);
    let tray_click_proxy = proxy.clone();
    TrayIconEvent::set_event_handler(Some(move |ev: TrayIconEvent| {
        if let TrayIconEvent::Click {
            button: MouseButton::Left,
            button_state: MouseButtonState::Up,
            ..
        } = ev
        {
            let _ = tray_click_proxy.send_event(UserEvent::WinShow);
        }
    }));
    let tray_menu_proxy = proxy.clone();
    MenuEvent::set_event_handler(Some(move |ev: MenuEvent| {
        let _ = tray_menu_proxy.send_event(UserEvent::TrayMenu(ev.id));
    }));

    let mut is_muted = false;
    let loop_ctx = ctx;
    let mut ui_visible = true;

    event_loop.run(move |event, _, control_flow| {
        *control_flow = ControlFlow::Wait;
        let mut set_ui_visible = |visible: bool| {
            if ui_visible == visible {
                return;
            }
            ui_visible = visible;
            loop_ctx.audio.set_ui_visible(visible);
            #[cfg(windows)]
            let _ = webview.set_memory_usage_level(if visible {
                MemoryUsageLevel::Normal
            } else {
                MemoryUsageLevel::Low
            });
            let _ = webview.evaluate_script(&format!(
                "window.__volnaReceive&&window.__volnaReceive({{event:'window_hidden',hidden:{}}});",
                !visible
            ));
        };
        match event {
            Event::NewEvents(StartCause::Init) => {}
            Event::UserEvent(ev) => match ev {
                UserEvent::Js(script) => {
                    let _ = webview.evaluate_script(&script);
                }
                UserEvent::WinDrag => {
                    let _ = window.drag_window();
                }
                UserEvent::WinMin => window.set_minimized(true),
                UserEvent::WinMax => window.set_maximized(!window.is_maximized()),
                UserEvent::WinShow => {
                    window.set_visible(true);
                    window.set_minimized(false);
                    window.set_focus();
                    set_ui_visible(true);
                }
                UserEvent::WinClose => {
                    let min_to_tray = loop_ctx.storage.lock().unwrap().settings().minimize_to_tray;
                    if min_to_tray && tray_handles.is_some() {
                        window.set_visible(false);
                        set_ui_visible(false);
                        #[cfg(windows)]
                        trim_process_tree_working_set();
                    } else {
                        loop_ctx.audio.stop();
                        tray_handles.take();
                        *control_flow = ControlFlow::Exit;
                    }
                }
                UserEvent::WinQuit => {
                    loop_ctx.audio.stop();
                    tray_handles.take();
                    *control_flow = ControlFlow::Exit;
                }
                UserEvent::WinResize(dir) => {
                    let _ = window.drag_resize_window(dir);
                }
                UserEvent::TrayStateUpdate {
                    title,
                    artist,
                    playing,
                    volume,
                    muted,
                } => {
                    is_muted = muted;
                    if let Some(ref th) = tray_handles {
                        th.sync_playback(&title, &artist, playing);
                        th.sync_volume(volume, muted);
                    }
                }
                UserEvent::TrayMenu(id) => {
                    let Some(ref th) = tray_handles else {
                        return;
                    };
                    if id == th.show_id {
                        let _ = proxy.send_event(UserEvent::WinShow);
                    } else if id == th.quit_id {
                        loop_ctx.audio.stop();
                        tray_handles.take();
                        *control_flow = ControlFlow::Exit;
                    } else if id == th.play_pause_id {
                        let _ = webview.evaluate_script(
                            "window.__volnaReceive&&window.__volnaReceive({event:'tray_toggle_play'});",
                        );
                    } else if id == th.next_id {
                        let _ = webview.evaluate_script(
                            "window.__volnaReceive&&window.__volnaReceive({event:'tray_next'});",
                        );
                    } else if id == th.prev_id {
                        let _ = webview.evaluate_script(
                            "window.__volnaReceive&&window.__volnaReceive({event:'tray_prev'});",
                        );
                    } else if id == th.mute_item.id() {
                        is_muted = !is_muted;
                        loop_ctx.audio.set_muted(is_muted);
                        let vol = loop_ctx.storage.lock().unwrap().settings().volume;
                        th.sync_volume(vol, is_muted);
                        let js = format!(
                            "window.__volnaReceive&&window.__volnaReceive({{event:'tray_muted',muted:{is_muted}}});"
                        );
                        let _ = webview.evaluate_script(&js);
                    } else if id == th.vol_up_id || id == th.vol_down_id {
                        let delta = if id == th.vol_up_id { 0.1 } else { -0.1 };
                        let mut st = loop_ctx.storage.lock().unwrap();
                        let mut s = st.settings();
                        s.volume = (s.volume + delta).clamp(0.0, 1.0);
                        let nv = s.volume;
                        st.set_settings(s);
                        drop(st);
                        is_muted = false;
                        loop_ctx.audio.set_muted(false);
                        loop_ctx.audio.set_volume(nv);
                        th.sync_volume(nv, false);
                        let js = format!(
                            "window.__volnaReceive&&window.__volnaReceive({{event:'tray_volume',volume:{nv:.2}}});"
                        );
                        let _ = webview.evaluate_script(&js);
                    } else if let Some((preset, _)) =
                        th.vol_presets.iter().find(|(_, item)| item.id() == &id)
                    {
                        let nv = (*preset as f32) / 100.0;
                        let mut st = loop_ctx.storage.lock().unwrap();
                        let mut s = st.settings();
                        s.volume = nv;
                        st.set_settings(s);
                        drop(st);
                        is_muted = false;
                        loop_ctx.audio.set_muted(false);
                        loop_ctx.audio.set_volume(nv);
                        th.sync_volume(nv, false);
                        let js = format!(
                            "window.__volnaReceive&&window.__volnaReceive({{event:'tray_volume',volume:{nv:.2}}});"
                        );
                        let _ = webview.evaluate_script(&js);
                    }
                }
            },
            Event::WindowEvent {
                event: WindowEvent::CloseRequested,
                ..
            } => {
                let _ = proxy.send_event(UserEvent::WinClose);
            }
            Event::WindowEvent {
                event: WindowEvent::Resized(_) | WindowEvent::Focused(true),
                ..
            } => {
                // Includes taskbar minimization and a second instance restoring our window.
                set_ui_visible(window.is_visible() && !window.is_minimized());
            }
            _ => {}
        }
    });
}

fn handle_ipc(body: &str, ctx: &Arc<AppContext>, proxy: &tao::event_loop::EventLoopProxy<UserEvent>) {
    let Ok(v) = serde_json::from_str::<Value>(body) else {
        return;
    };
    let Some(kind) = v.get("type").and_then(|x| x.as_str()) else {
        return;
    };

    match kind {
        "win_drag" => {
            let _ = proxy.send_event(UserEvent::WinDrag);
        }
        "win_min" => {
            let _ = proxy.send_event(UserEvent::WinMin);
        }
        "win_max" => {
            let _ = proxy.send_event(UserEvent::WinMax);
        }
        "win_close" => {
            let _ = proxy.send_event(UserEvent::WinClose);
        }
        "win_quit" => {
            let _ = proxy.send_event(UserEvent::WinQuit);
        }
        "tray_state" => {
            let title = v.get("title").and_then(|x| x.as_str()).unwrap_or("").to_string();
            let artist = v.get("artist").and_then(|x| x.as_str()).unwrap_or("").to_string();
            let playing = v.get("playing").and_then(|x| x.as_bool()).unwrap_or(false);
            let volume = v.get("volume").and_then(|x| x.as_f64()).unwrap_or(0.8) as f32;
            let muted = v.get("muted").and_then(|x| x.as_bool()).unwrap_or(false);
            let _ = proxy.send_event(UserEvent::TrayStateUpdate {
                title,
                artist,
                playing,
                volume,
                muted,
            });
        }
        "win_resize" => {
            let dir = match v.get("dir").and_then(|x| x.as_str()).unwrap_or("") {
                "North" => ResizeDirection::North,
                "South" => ResizeDirection::South,
                "East" => ResizeDirection::East,
                "West" => ResizeDirection::West,
                "NorthWest" => ResizeDirection::NorthWest,
                "NorthEast" => ResizeDirection::NorthEast,
                "SouthWest" => ResizeDirection::SouthWest,
                "SouthEast" => ResizeDirection::SouthEast,
                _ => return,
            };
            let _ = proxy.send_event(UserEvent::WinResize(dir));
        }
        "open_url" => {
            if let Some(url) = v.get("url").and_then(|x| x.as_str()) {
                if url.starts_with("https://") || url.starts_with("http://") {
                    let _ = open::that(url);
                }
            }
        }
        "copy_text" => {

        }
        "app_ready" => {
            let _ = ctx.async_tx.send(AsyncTask::Boot);
        }
        "auth_start" => {
            let _ = ctx.async_tx.send(AsyncTask::StartAuth);
        }
        "logout" => {
            ctx.auth_gen.fetch_add(1, Ordering::SeqCst);
            ctx.audio.stop();
            let _ = ctx.async_tx.send(AsyncTask::CancelPlayback);
            ctx.api.set_token(None);
            ctx.covers.clear();
            ctx.storage.lock().unwrap().clear_token();
            ctx.emit_js(json!({ "event": "logged_out" }));
        }
        "load_likes" => {
            let _ = ctx.async_tx.send(AsyncTask::LoadLikes);
        }
        "load_liked_albums" => {
            let _ = ctx.async_tx.send(AsyncTask::LoadLikedAlbums);
        }
        "load_liked_artists" => {
            let _ = ctx.async_tx.send(AsyncTask::LoadLikedArtists);
        }
        "load_wave" => {
            let last_track_id = v
                .get("lastTrackId")
                .and_then(|x| x.as_str())
                .filter(|s| !s.is_empty())
                .map(String::from);
            let append = v.get("append").and_then(|x| x.as_bool()).unwrap_or(false);
            let request_id = v.get("requestId").and_then(Value::as_u64).unwrap_or_default();
            let _ = ctx.async_tx.send(AsyncTask::LoadWave {
                last_track_id,
                append,
                request_id,
            });
        }
        "update_wave_settings" => {
            if let Some(s) = v.get("settings") {
                if let Ok(ws) = serde_json::from_value::<WaveSettings>(s.clone()) {
                    {
                        let mut st = ctx.storage.lock().unwrap();
                        let mut cur = st.settings();
                        cur.wave = ws.clone();
                        st.set_settings(cur);
                    }
                    let _ = ctx.async_tx.send(AsyncTask::UpdateWaveSettings(ws));
                }
            }
        }
        "wave_feedback" => {
            let batch_id = v
                .get("batchId")
                .and_then(|x| x.as_str())
                .unwrap_or("")
                .to_string();
            let event_type = v
                .get("eventType")
                .and_then(|x| x.as_str())
                .unwrap_or("")
                .to_string();
            let track_id = v.get("trackId").and_then(|x| x.as_str()).map(String::from);
            let played_secs = v.get("playedSecs").and_then(|x| x.as_f64());
            let _ = ctx.async_tx.send(AsyncTask::WaveFeedback {
                batch_id,
                event_type,
                track_id,
                played_secs,
            });
        }
        "search" => {
            if let Some(q) = v.get("query").and_then(|x| x.as_str()) {
                let _ = ctx.async_tx.send(AsyncTask::Search(q.to_string()));
            }
        }
        "open_playlist" => {
            let uid = v.get("uid").and_then(|x| x.as_str()).unwrap_or("").to_string();
            let kind = v.get("kind").and_then(|x| x.as_str()).unwrap_or("").to_string();
            if !uid.is_empty() && !kind.is_empty() {
                let _ = ctx.async_tx.send(AsyncTask::OpenPlaylist { uid, kind });
            }
        }
        "create_playlist" => {
            let title = v.get("title").and_then(|x| x.as_str()).unwrap_or("").trim().to_string();
            let visibility = v.get("visibility").and_then(|x| x.as_str()).unwrap_or("private").to_string();
            let description = v.get("description").and_then(|x| x.as_str()).unwrap_or("").to_string();
            if !title.is_empty() {
                let _ = ctx.async_tx.send(AsyncTask::CreatePlaylist {
                    title,
                    visibility,
                    description,
                });
            }
        }
        "update_playlist" => {
            let kind = v.get("kind").and_then(|x| x.as_str()).unwrap_or("").to_string();
            let title = v.get("title").and_then(|x| x.as_str()).unwrap_or("").trim().to_string();
            let visibility = v.get("visibility").and_then(|x| x.as_str()).unwrap_or("private").to_string();
            let description = v.get("description").and_then(|x| x.as_str()).unwrap_or("").to_string();
            if !kind.is_empty() && !title.is_empty() {
                let _ = ctx.async_tx.send(AsyncTask::UpdatePlaylist {
                    kind,
                    title,
                    visibility,
                    description,
                });
            }
        }
        "delete_playlist" => {
            let kind = v.get("kind").and_then(|x| x.as_str()).unwrap_or("").to_string();
            if !kind.is_empty() {
                let _ = ctx.async_tx.send(AsyncTask::DeletePlaylist(kind));
            }
        }
        "add_track_to_playlist" => {
            let kind = v.get("kind").and_then(|x| x.as_str()).unwrap_or("").to_string();
            let track_id = v.get("trackId").and_then(|x| x.as_str()).unwrap_or("").to_string();
            let album_id = v
                .get("albumId")
                .and_then(|x| x.as_str())
                .filter(|s| !s.is_empty())
                .map(String::from);
            if !kind.is_empty() && !track_id.is_empty() {
                let _ = ctx.async_tx.send(AsyncTask::AddTrackToPlaylist {
                    kind,
                    track_id,
                    album_id,
                });
            }
        }
        "remove_track_from_playlist" => {
            let kind = v.get("kind").and_then(|x| x.as_str()).unwrap_or("").to_string();
            let index = v.get("index").and_then(|x| x.as_u64()).unwrap_or(0) as usize;
            let track_id = v.get("trackId").and_then(|x| x.as_str()).unwrap_or("").to_string();
            let album_id = v
                .get("albumId")
                .and_then(|x| x.as_str())
                .filter(|s| !s.is_empty())
                .map(String::from);
            if !kind.is_empty() && !track_id.is_empty() {
                let _ = ctx.async_tx.send(AsyncTask::RemoveTrackFromPlaylist {
                    kind,
                    index,
                    track_id,
                    album_id,
                });
            }
        }
        "open_album" => {
            if let Some(id) = v.get("albumId").and_then(|x| x.as_str()) {
                let _ = ctx.async_tx.send(AsyncTask::OpenAlbum(id.to_string()));
            }
        }
        "open_artist" => {
            if let Some(id) = v.get("artistId").and_then(|x| x.as_str()) {
                let _ = ctx.async_tx.send(AsyncTask::OpenArtist(id.to_string()));
            }
        }
        "toggle_like" => {
            let track_id = v
                .get("trackId")
                .and_then(|x| x.as_str())
                .unwrap_or("")
                .to_string();
            let like = v.get("like").and_then(|x| x.as_bool()).unwrap_or(true);
            if !track_id.is_empty() {
                let _ = ctx.async_tx.send(AsyncTask::ToggleLike { track_id, like });
            }
        }
        "play_track" => {
            let track_id = v
                .get("trackId")
                .and_then(|x| x.as_str())
                .unwrap_or("")
                .to_string();
            let duration_ms = v.get("durationMs").and_then(|x| x.as_u64()).unwrap_or(0);
            if !track_id.is_empty() {
                let _ = ctx.async_tx.send(AsyncTask::PlayTrack {
                    generation: ctx.audio.stop(),
                    track_id,
                    duration_ms,
                });
            }
        }
        "pause" => ctx.audio.pause(),
        "resume" => ctx.audio.resume(),
        "seek" => {
            if let Some(ms) = v.get("positionMs").and_then(|x| x.as_u64()) {
                ctx.audio.seek(ms);
            }
        }
        "set_volume" => {
            if let Some(vol) = v.get("volume").and_then(|x| x.as_f64()) {
                let vf = vol.clamp(0.0, 1.0) as f32;
                ctx.audio.set_volume(vf);
                let mut st = ctx.storage.lock().unwrap();
                let mut s = st.settings();
                s.volume = vf;
                st.set_settings_in_memory(s);
            }
        }
        "commit_volume" => {
            ctx.storage.lock().unwrap().flush();
        }
        "set_muted" => {
            if let Some(m) = v.get("muted").and_then(|x| x.as_bool()) {
                ctx.audio.set_muted(m);
            }
        }
        "set_energy_enabled" => {
            if let Some(en) = v.get("enabled").and_then(|x| x.as_bool()) {
                ctx.audio.set_energy_enabled(en);
            }
        }
        "set_quality" => {
            if let Some(q) = v.get("quality").and_then(|x| x.as_str()) {
                let pref = match q {
                    "nq" => QualityPreference::Nq,
                    "hq" => QualityPreference::Hq,
                    _ => QualityPreference::Lossless,
                };
                let mut st = ctx.storage.lock().unwrap();
                let mut s = st.settings();
                s.quality = pref;
                st.set_settings(s);
            }
        }
        "update_settings" => {
            if let Some(obj) = v.get("settings") {
                if let Ok(new_s) = serde_json::from_value::<AppSettings>(obj.clone()) {
                    ctx.audio.set_volume(new_s.volume.clamp(0.0, 1.0));
                    ctx.audio.set_eq_mode(eq_preset_to_u8(new_s.eq_preset));
                    ctx.audio.set_limiter(new_s.limiter_enabled);
                    ctx.covers.set_limit_mb(new_s.cover_cache_limit_mb);
                    ctx.storage.lock().unwrap().set_settings(new_s);
                    emit_memory_stats(ctx);
                }
            }
        }
        "reset_settings" => {
            let def = AppSettings::default();
            ctx.audio.set_volume(def.volume);
            ctx.audio.set_eq_mode(eq_preset_to_u8(def.eq_preset));
            ctx.audio.set_limiter(def.limiter_enabled);
            ctx.covers.set_limit_mb(def.cover_cache_limit_mb);
            ctx.storage.lock().unwrap().set_settings(def.clone());
            ctx.emit_js(json!({ "event": "settings_updated", "settings": def }));
            emit_memory_stats(ctx);
            ctx.emit_js(json!({ "event": "toast", "message": "Настройки сброшены" }));
        }
        "load_lyrics" => {
            let track_id = v
                .get("trackId")
                .and_then(|x| x.as_str())
                .unwrap_or("")
                .to_string();
            let duration_ms = v.get("durationMs").and_then(|x| x.as_u64()).unwrap_or(0);
            if !track_id.is_empty() {
                let _ = ctx.async_tx.send(AsyncTask::LoadLyrics {
                    track_id,
                    duration_ms,
                });
            }
        }
        "get_memory_stats" => {
            emit_memory_stats(ctx);
        }
        "clear_cover_cache" => {
            ctx.covers.clear();
            emit_memory_stats(ctx);
            ctx.emit_js(json!({ "event": "toast", "message": "Кэш обложек очищен" }));
        }
        _ => {}
    }
}

fn eq_preset_to_u8(preset: EqPreset) -> u8 {
    match preset {
        EqPreset::Flat => 0,
        EqPreset::Bass => 1,
        EqPreset::Vocal => 2,
    }
}

fn emit_memory_stats(ctx: &AppContext) {
    let (kb, count) = ctx.covers.stats();
    let stats = MemoryStats {
        process_mb: current_process_memory_mb(),
        cover_cache_kb: kb,
        cover_cache_count: count,
    };
    ctx.emit_js(json!({
        "event": "memory_stats",
        "processMb": stats.process_mb,
        "coverCacheKb": stats.cover_cache_kb,
        "coverCacheCount": stats.cover_cache_count
    }));
}

async fn async_worker(mut rx: mpsc::UnboundedReceiver<AsyncTask>, ctx: Arc<AppContext>) {
    let mut download: Option<(tokio::task::JoinHandle<()>, ProgressiveStream)> = None;
    let mut search: Option<tokio::task::JoinHandle<()>> = None;
    let mut lyrics: Option<tokio::task::JoinHandle<()>> = None;
    while let Some(task) = rx.recv().await {
        // Wake a decoder blocked on data even if the HTTP request is still pending.
        if matches!(task, AsyncTask::PlayTrack { .. } | AsyncTask::CancelPlayback) {
            if let Some((handle, stream)) = download.take() {
                handle.abort();
                stream.cancel();
            }
        }
        if matches!(task, AsyncTask::Search(_) | AsyncTask::CancelPlayback) {
            if let Some(handle) = search.take() {
                handle.abort();
            }
        }
        if matches!(task, AsyncTask::LoadLyrics { .. } | AsyncTask::PlayTrack { .. } | AsyncTask::CancelPlayback) {
            if let Some(handle) = lyrics.take() {
                handle.abort();
            }
        }
        let c = ctx.clone();
        match task {
            AsyncTask::FetchCover { url, responder } => {
                tokio::spawn(async move {
                    match c.covers.get_or_fetch(&url).await {
                        Some((bytes, mime)) => {
                            let resp = Response::builder()
                                .status(StatusCode::OK)
                                .header("Content-Type", mime)
                                .header("Cache-Control", "public, max-age=86400")
                                .body(bytes.to_vec())
                                .unwrap();
                            responder.respond(resp);
                        }
                        None => {
                            let resp = Response::builder()
                                .status(StatusCode::NOT_FOUND)
                                .body(Vec::new())
                                .unwrap();
                            responder.respond(resp);
                        }
                    }
                });
            }
            AsyncTask::Boot => {
                tokio::spawn(async move {
                    if !c.api.has_token() {
                        c.emit_js(json!({ "event": "init_auth_required" }));
                        return;
                    }
                    bootstrap_authenticated(&c).await;
                });
            }
            AsyncTask::StartAuth => {
                let gen = c.auth_gen.fetch_add(1, Ordering::SeqCst) + 1;
                let device_id = c.storage.lock().unwrap().device_id().to_string();
                tokio::spawn(async move {
                    match c.api.start_device_auth(&device_id).await {
                        Ok(start) => {
                            if c.auth_gen.load(Ordering::SeqCst) != gen {
                                return;
                            }
                            c.emit_js(json!({
                                "event": "auth_code",
                                "userCode": start.user_code,
                                "verificationUrl": start.verification_url,
                                "expiresIn": start.expires_in
                            }));
                            let mut interval = Duration::from_secs(start.interval.max(3));
                            let deadline =
                                tokio::time::Instant::now() + Duration::from_secs(start.expires_in);
                            loop {
                                tokio::time::sleep(interval).await;
                                if c.auth_gen.load(Ordering::SeqCst) != gen {
                                    return;
                                }
                                if tokio::time::Instant::now() >= deadline {
                                    c.emit_js(json!({
                                        "event": "auth_error",
                                        "message": "Срок действия кода истёк"
                                    }));
                                    return;
                                }
                                match c.api.poll_device_token(&start.device_code).await {
                                    PollResult::Pending => continue,
                                    PollResult::SlowDown => {
                                        interval += Duration::from_secs(2);
                                        continue;
                                    }
                                    PollResult::Success(token) => {
                                        if c.auth_gen.load(Ordering::SeqCst) != gen {
                                            return;
                                        }
                                        c.storage.lock().unwrap().save_token(&token);
                                        c.api.set_token(Some(token));
                                        c.emit_js(json!({ "event": "auth_success" }));
                                        bootstrap_authenticated(&c).await;
                                        return;
                                    }
                                    PollResult::Expired => {
                                        c.emit_js(json!({
                                            "event": "auth_error",
                                            "message": "Срок действия кода истёк"
                                        }));
                                        return;
                                    }
                                    PollResult::Denied => {
                                        c.emit_js(json!({
                                            "event": "auth_error",
                                            "message": "Доступ отклонён"
                                        }));
                                        return;
                                    }
                                    PollResult::Error(msg) => {
                                        c.emit_js(json!({
                                            "event": "auth_error",
                                            "message": msg
                                        }));
                                        return;
                                    }
                                }
                            }
                        }
                        Err(e) => {
                            c.emit_js(json!({ "event": "auth_error", "message": e }));
                        }
                    }
                });
            }
            AsyncTask::LoadLikes => {
                tokio::spawn(async move {
                    if let Ok(tracks) = c.api.fetch_liked_tracks(300).await {
                        c.emit_js(LibraryEvent::Likes { tracks });
                    }
                });
            }
            AsyncTask::LoadLikedAlbums => {
                tokio::spawn(async move {
                    if let Ok(items) = c.api.fetch_liked_albums().await {
                        c.emit_js(LibraryEvent::LikedAlbums { items });
                    }
                });
            }
            AsyncTask::LoadLikedArtists => {
                tokio::spawn(async move {
                    if let Ok(items) = c.api.fetch_liked_artists().await {
                        c.emit_js(LibraryEvent::LikedArtists { items });
                    }
                });
            }
            AsyncTask::LoadWave {
                last_track_id,
                append,
                request_id,
            } => {
                tokio::spawn(async move {
                    match c.api.fetch_wave_tracks(last_track_id.as_deref()).await {
                        Ok(batch) => c.emit_js(json!({
                            "event": "wave_tracks",
                            "batchId": batch.batch_id,
                            "tracks": batch.tracks,
                            "append": append,
                            "requestId": request_id
                        })),
                        Err(e) => c.emit_js(json!({
                            "event": "wave_error",
                            "message": e,
                            "requestId": request_id,
                        })),
                    }
                });
            }
            AsyncTask::UpdateWaveSettings(ws) => {
                tokio::spawn(async move {
                    let _ = c.api.update_wave_settings(&ws).await;
                });
            }
            AsyncTask::WaveFeedback {
                batch_id,
                event_type,
                track_id,
                played_secs,
            } => {
                tokio::spawn(async move {
                    c.api
                        .send_wave_feedback(
                            &batch_id,
                            &event_type,
                            track_id.as_deref(),
                            played_secs,
                        )
                        .await;
                });
            }
            AsyncTask::Search(q) => {
                search = Some(tokio::spawn(async move {
                    match c.api.search(&q).await {
                        Ok(results) => c.emit_js(LibraryEvent::SearchResults { query: q, results }),
                        Err(e) => c.emit_js(json!({ "event": "toast", "message": e })),
                    }
                }));
            }
            AsyncTask::OpenPlaylist { uid, kind } => {
                tokio::spawn(async move {
                    match c.api.fetch_playlist_detail(&uid, &kind).await {
                        Ok(detail) => c.emit_js(LibraryEvent::PlaylistDetail { detail }),
                        Err(e) => c.emit_js(json!({ "event": "toast", "message": e })),
                    }
                });
            }
            AsyncTask::CreatePlaylist {
                title,
                visibility,
                description,
            } => {
                tokio::spawn(async move {
                    match c
                        .api
                        .create_playlist(
                            &title,
                            &visibility,
                            Some(description.as_str()),
                        )
                        .await
                    {
                        Ok(pl) => {
                            if let Ok(pls) = c.api.fetch_playlists().await {
                                c.emit_js(LibraryEvent::Playlists { items: pls });
                            }
                            if let Ok(detail) = c.api.fetch_playlist_detail(&pl.uid, &pl.kind).await
                            {
                                c.emit_js(LibraryEvent::PlaylistDetail { detail });
                            }
                            c.emit_js(json!({ "event": "toast", "message": "Плейлист создан" }));
                        }
                        Err(e) => c.emit_js(json!({ "event": "toast", "message": e })),
                    }
                });
            }
            AsyncTask::UpdatePlaylist {
                kind,
                title,
                visibility,
                description,
            } => {
                tokio::spawn(async move {
                    match c
                        .api
                        .update_playlist(&kind, &title, &visibility, &description)
                        .await
                    {
                        Ok(detail) => {
                            if let Ok(pls) = c.api.fetch_playlists().await {
                                c.emit_js(LibraryEvent::Playlists { items: pls });
                            }
                            c.emit_js(LibraryEvent::PlaylistDetail { detail });
                            c.emit_js(json!({ "event": "toast", "message": "Плейлист обновлён" }));
                        }
                        Err(e) => c.emit_js(json!({ "event": "toast", "message": e })),
                    }
                });
            }
            AsyncTask::DeletePlaylist(kind) => {
                tokio::spawn(async move {
                    match c.api.delete_playlist(&kind).await {
                        Ok(()) => {
                            if let Ok(pls) = c.api.fetch_playlists().await {
                                c.emit_js(LibraryEvent::Playlists { items: pls });
                            }
                            c.emit_js(json!({ "event": "playlist_deleted", "kind": kind }));
                            c.emit_js(json!({ "event": "toast", "message": "Плейлист удалён" }));
                        }
                        Err(e) => c.emit_js(json!({ "event": "toast", "message": e })),
                    }
                });
            }
            AsyncTask::AddTrackToPlaylist {
                kind,
                track_id,
                album_id,
            } => {
                tokio::spawn(async move {
                    match c
                        .api
                        .add_track_to_playlist(&kind, &track_id, album_id.as_deref())
                        .await
                    {
                        Ok(detail) => {
                            if let Ok(pls) = c.api.fetch_playlists().await {
                                c.emit_js(LibraryEvent::Playlists { items: pls });
                            }
                            c.emit_js(json!({
                                "event": "toast",
                                "message": format!("Добавлено в «{}»", detail.title)
                            }));
                        }
                        Err(e) => c.emit_js(json!({ "event": "toast", "message": e })),
                    }
                });
            }
            AsyncTask::RemoveTrackFromPlaylist {
                kind,
                index,
                track_id,
                album_id,
            } => {
                tokio::spawn(async move {
                    match c
                        .api
                        .remove_track_from_playlist(&kind, index, &track_id, album_id.as_deref())
                        .await
                    {
                        Ok(detail) => {
                            if let Ok(pls) = c.api.fetch_playlists().await {
                                c.emit_js(LibraryEvent::Playlists { items: pls });
                            }
                            c.emit_js(LibraryEvent::PlaylistDetail { detail });
                            c.emit_js(json!({ "event": "toast", "message": "Трек убран из плейлиста" }));
                        }
                        Err(e) => c.emit_js(json!({ "event": "toast", "message": e })),
                    }
                });
            }
            AsyncTask::OpenAlbum(id) => {
                tokio::spawn(async move {
                    match c.api.fetch_album(&id).await {
                        Ok(detail) => c.emit_js(LibraryEvent::AlbumDetail { detail }),
                        Err(e) => c.emit_js(json!({ "event": "toast", "message": e })),
                    }
                });
            }
            AsyncTask::OpenArtist(id) => {
                tokio::spawn(async move {
                    match c.api.fetch_artist(&id).await {
                        Ok(detail) => c.emit_js(LibraryEvent::ArtistDetail { detail }),
                        Err(e) => c.emit_js(json!({ "event": "toast", "message": e })),
                    }
                });
            }
            AsyncTask::ToggleLike { track_id, like } => {
                tokio::spawn(async move {
                    match c.api.set_track_like(&track_id, like).await {
                        Ok(liked) => c.emit_js(json!({
                            "event": "like_updated",
                            "trackId": track_id,
                            "liked": liked
                        })),
                        Err(e) => c.emit_js(json!({ "event": "toast", "message": e })),
                    }
                });
            }
            AsyncTask::CancelPlayback => {}
            AsyncTask::PlayTrack {
                generation: gen,
                track_id,
                duration_ms,
            } => {
                if !c.audio.is_current(gen) {
                    continue;
                }
                let pending = ProgressiveStream::new(None);
                let stream = pending.clone();
                let pref = c.storage.lock().unwrap().settings().quality;
                let handle = tokio::spawn(async move {
                    let result = c.api.resolve_stream(&track_id, pref).await;
                    if !c.audio.is_current(gen) {
                        return;
                    }
                    let info = match result {
                        Ok(i) => i,
                        Err(e) => {
                            c.emit_js(json!({
                                "event": "audio_error",
                                "trackId": track_id,
                                "message": e
                            }));
                            return;
                        }
                    };

                    stream.set_total_len(info.content_length_hint);
                    c.audio.play_stream(
                        track_id.clone(),
                        info.codec_label,
                        duration_ms,
                        stream.clone(),
                        gen,
                    );

                    let mut resp = match c.http_stream.get(&info.url).send().await {
                        Ok(r) if r.status().is_success() => r,
                        Ok(r) => {
                            stream.fail(format!("CDN вернул {}", r.status()));
                            return;
                        }
                        Err(e) => {
                            stream.fail(format!("Ошибка загрузки аудио: {e}"));
                            return;
                        }
                    };
                    stream.set_total_len(resp.content_length().or(info.content_length_hint));

                    let mut cipher = info
                        .decryption_key
                        .map(|k| Aes128Ctr::new(&k.into(), &[0u8; 16].into()));
                    let mut scratch = Vec::<u8>::with_capacity(if cipher.is_some() { 64 * 1024 } else { 0 });

                    loop {
                        if stream.is_cancelled() {
                            return;
                        }
                        match resp.chunk().await {
                            Ok(Some(chunk)) => {
                                if let Some(ref mut cip) = cipher {
                                    scratch.clear();
                                    scratch.extend_from_slice(&chunk);
                                    cip.apply_keystream(&mut scratch);
                                    if !stream.push_chunk(&scratch) {
                                        return;
                                    }
                                } else if !stream.push_chunk(&chunk) {
                                    return;
                                }
                            }
                            Ok(None) => {
                                stream.finish();
                                return;
                            }
                            Err(e) => {
                                stream.fail(format!("Обрыв потока: {e}"));
                                return;
                            }
                        }
                    }
                });
                download = Some((handle, pending));
            }
            AsyncTask::LoadLyrics {
                track_id,
                duration_ms,
            } => {
                lyrics = Some(tokio::spawn(async move {
                    match c.api.fetch_lyrics(&track_id, duration_ms).await {
                        Ok(data) => c.emit_js(json!({ "event": "lyrics", "trackId": track_id, "data": data })),
                        Err(e) => c.emit_js(json!({ "event": "lyrics_error", "trackId": track_id, "message": e })),
                    }
                }));
            }
        }
    }
}

async fn bootstrap_authenticated(c: &Arc<AppContext>) {
    let profile = match c.api.account_status().await {
        Ok(p) => p,
        Err(e) if e == "UNAUTHORIZED" => {
            c.storage.lock().unwrap().clear_token();
            c.api.set_token(None);
            c.emit_js(json!({ "event": "init_auth_required" }));
            return;
        }
        Err(e) => {
            c.emit_js(json!({ "event": "init_auth_required" }));
            c.emit_js(json!({ "event": "auth_error", "message": e }));
            return;
        }
    };

    let settings = c.storage.lock().unwrap().settings();
    c.emit_js(json!({
        "event": "ready",
        "user": profile,
        "settings": settings
    }));

    let c1 = c.clone();
    tokio::spawn(async move {
        let _ = c1.api.fetch_liked_ids(0).await;
        if let Ok(pls) = c1.api.fetch_playlists().await {
            c1.emit_js(LibraryEvent::Playlists { items: pls });
        }
        if let Ok(ws) = c1.api.fetch_wave_settings().await {
            c1.emit_js(json!({ "event": "wave_settings", "settings": ws }));
        }
    });
}

#[cfg(windows)]
fn apply_win11_dark_frame(hwnd: isize) {
    use windows_sys::Win32::Graphics::Dwm::{
        DwmSetWindowAttribute, DWMWA_BORDER_COLOR, DWMWA_USE_IMMERSIVE_DARK_MODE,
        DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND,
    };
    unsafe {
        let dark: i32 = 1;
        DwmSetWindowAttribute(
            hwnd as _,
            DWMWA_USE_IMMERSIVE_DARK_MODE as u32,
            &dark as *const _ as _,
            std::mem::size_of::<i32>() as u32,
        );
        let corner: i32 = DWMWCP_ROUND;
        DwmSetWindowAttribute(
            hwnd as _,
            DWMWA_WINDOW_CORNER_PREFERENCE as u32,
            &corner as *const _ as _,
            std::mem::size_of::<i32>() as u32,
        );

        let border_color: u32 = 0x00181616;
        DwmSetWindowAttribute(
            hwnd as _,
            DWMWA_BORDER_COLOR as u32,
            &border_color as *const _ as _,
            std::mem::size_of::<u32>() as u32,
        );
    }
}

#[cfg(windows)]
fn current_process_memory_mb() -> f64 {
    use windows_sys::Win32::System::ProcessStatus::{
        GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS_EX,
    };
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    unsafe {
        let mut pmc: PROCESS_MEMORY_COUNTERS_EX = std::mem::zeroed();
        pmc.cb = std::mem::size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32;
        if GetProcessMemoryInfo(
            GetCurrentProcess(),
            &mut pmc as *mut _ as *mut _,
            pmc.cb,
        ) != 0
        {
            pmc.PrivateUsage as f64 / (1024.0 * 1024.0)
        } else {
            0.0
        }
    }
}

#[cfg(windows)]
fn acquire_single_instance_or_wake() -> Option<isize> {
    use std::ptr;
    use windows_sys::Win32::Foundation::{GetLastError, ERROR_ALREADY_EXISTS};
    use windows_sys::Win32::System::Threading::CreateMutexW;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        FindWindowW, SetForegroundWindow, ShowWindow, SW_RESTORE, SW_SHOW,
    };

    let mutex_name: Vec<u16> = "Local\\VolnaSingleInstance\0".encode_utf16().collect();
    unsafe {
        let handle = CreateMutexW(ptr::null(), 0, mutex_name.as_ptr());
        if handle.is_null() {
            return Some(0);
        }
        if GetLastError() == ERROR_ALREADY_EXISTS {
            let title: Vec<u16> = "VOLNA\0".encode_utf16().collect();
            let hwnd = FindWindowW(ptr::null(), title.as_ptr());
            if !hwnd.is_null() {
                ShowWindow(hwnd, SW_SHOW);
                ShowWindow(hwnd, SW_RESTORE);
                SetForegroundWindow(hwnd);
            }
            return None;
        }
        Some(handle as isize)
    }
}

#[cfg(windows)]
fn trim_process_tree_working_set() {
    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W,
        TH32CS_SNAPPROCESS,
    };
    use windows_sys::Win32::System::ProcessStatus::K32EmptyWorkingSet;
    use windows_sys::Win32::System::Threading::{
        GetCurrentProcess, GetCurrentProcessId, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
        PROCESS_SET_QUOTA,
    };
    unsafe {
        let self_pid = GetCurrentProcessId();
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snap != INVALID_HANDLE_VALUE {
            let mut entries: Vec<(u32, u32)> = Vec::with_capacity(64);
            let mut pe: PROCESSENTRY32W = std::mem::zeroed();
            pe.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
            if Process32FirstW(snap, &mut pe) != 0 {
                loop {
                    entries.push((pe.th32ProcessID, pe.th32ParentProcessID));
                    if Process32NextW(snap, &mut pe) == 0 {
                        break;
                    }
                }
            }
            CloseHandle(snap);

            let mut tree = vec![self_pid];
            let mut i = 0;
            while i < tree.len() {
                let parent = tree[i];
                for &(pid, ppid) in &entries {
                    if ppid == parent && !tree.contains(&pid) {
                        tree.push(pid);
                    }
                }
                i += 1;
            }
            for pid in tree.into_iter().skip(1) {
                let h = OpenProcess(PROCESS_SET_QUOTA | PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
                if !h.is_null() {
                    K32EmptyWorkingSet(h);
                    CloseHandle(h);
                }
            }
        }
        K32EmptyWorkingSet(GetCurrentProcess());
    }
}

#[cfg(not(windows))]
fn current_process_memory_mb() -> f64 {
    0.0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn library_event_keeps_ui_schema_and_escapes_text() {
        let detail = models::PlaylistDetail {
            uid: "1".into(),
            kind: "2".into(),
            title: "Тест \"playlist\"\n".into(),
            description: None,
            track_count: 0,
            cover_url: None,
            revision: 1,
            visibility: "private".into(),
            tracks: vec![],
        };
        let expected = json!({ "event": "playlist_detail", "detail": detail });
        let script = ipc_script(LibraryEvent::PlaylistDetail { detail }).unwrap();
        let body = script.strip_prefix("window.__volnaReceive&&window.__volnaReceive(")
            .unwrap().strip_suffix(");").unwrap();
        assert_eq!(serde_json::from_str::<Value>(body).unwrap(), expected);
    }
}
