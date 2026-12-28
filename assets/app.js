(() => {
  'use strict';

  const VIEW_TITLES = {
    wave: 'Моя Волна',
    search: 'Поиск',
    likes: 'Мне нравится',
    collection: 'Коллекция',
    detail: 'Обзор',
    settings: 'Настройки',
  };

  const SVG_HEART = '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><path d="M19 14c1.49-1.46 3-3.21 3-5.5A5.5 5.5 0 0 0 16.5 3c-1.76 0-3 .5-4.5 2-1.5-1.5-2.74-2-4.5-2A5.5 5.5 0 0 0 2 8.5c0 2.3 1.5 4.05 3 5.5l7 7Z"/></svg>';
  const SVG_NOTE = '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5"><path d="M9 18V5l12-2v13"/><circle cx="6" cy="18" r="3"/><circle cx="18" cy="16" r="3"/></svg>';
  const SVG_PLAY = '<svg viewBox="0 0 24 24" fill="currentColor"><path d="M7.5 5.6v12.8c0 .8.9 1.3 1.6.8l10.2-6.4a1 1 0 0 0 0-1.7L9.1 4.8c-.7-.5-1.6 0-1.6.8Z"/></svg>';
  const SVG_PAUSE = '<svg viewBox="0 0 24 24" fill="currentColor"><rect x="6.5" y="5" width="4" height="14" rx="1.2"/><rect x="13.5" y="5" width="4" height="14" rx="1.2"/></svg>';
  const SVG_PLUS = '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round"><path d="M12 5v14M5 12h14"/></svg>';
  const SVG_X = '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round"><path d="M18 6 6 18M6 6l12 12"/></svg>';
  const SVG_EDIT = '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><path d="M12 20h9"/><path d="M16.5 3.5a2.12 2.12 0 1 1 3 3L7 19l-4 1 1-4Z"/></svg>';
  const SVG_TRASH = '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><path d="M3 6h18"/><path d="M8 6V4h8v2"/><path d="M19 6l-1 14H6L5 6"/></svg>';

  const state = {
    user: null,
    view: 'wave',
    prevView: 'wave',
    drawer: null,
    likedTracks: [],
    likesRenderCount: 80,
    likesFilter: '',
    playlists: [],
    likedAlbums: [],
    likedArtists: [],
    collectionTab: 'playlists',
    searchTab: 'all',
    searchResults: null,
    detailTracks: [],
    detailSource: null,
    detailContextKey: null,
    queue: [],
    queueIndex: -1,
    queueSource: 'list',
    queueContextKey: null,
    waveSettings: { moodEnergy: 'all', diversity: 'default', language: 'any' },
    currentTrack: null,
    isPlaying: false,
    positionMs: 0,
    durationMs: 0,
    seeking: false,
    volume: 0.8,
    muted: false,
    shuffle: false,
    repeat: 'off',
    lastCodecLabel: '',
    settings: {
      quality: 'lossless',
      volume: 0.8,
      wave: { moodEnergy: 'all', diversity: 'default', language: 'any' },
      eqPreset: 'flat',
      limiterEnabled: true,
      seekStepSecs: 5,
      autoplayWave: false,
      glowEnabled: true,
      glowSpeed: 'normal',
      glowIntensity: 100,
      glowReactive: true,
      showCodecBadge: true,
      ecoMode: false,
      coverCacheLimitMb: 6,
      minimizeToTray: true,
    },
    lyrics: null,
    activeLyricIdx: -1,
    auth: { url: 'https://ya.ru/device', code: '', timerId: null, expiresAt: 0 },
  };

  let toastTimer = null;
  let searchDebounce = null;
  const activeTracksViewMap = new Map();
  const TRACK_HEIGHT = 52;
  const QUEUE_HEIGHT = 48;
  const WAVE_HISTORY = 100;
  let waveRequestId = 0;
  let wavePending = null;
  let playEnded = false;
  let currentEnergyTarget = 0;
  let energySmooth = 0;
  let waveLoopActive = false;
  let wavePhase = 0;
  let waveLastTs = 0;
  let plModalMode = 'create';
  let plModalKind = null;
  let plModalVis = 'private';
  let addTrackTarget = null;
  let deleteConfirmTimer = null;
  let volCommitTimer = null;
  let lastPlayerCoverKey = null;
  let lastActiveLyricEl = null;

  const $ = (id) => document.getElementById(id);
  const dom = {
    seekFill: $('seek-fill'),
    seekWrap: $('seek-wrap'),
    timeCur: $('time-cur'),
    timeDur: $('time-dur'),
    playerCover: $('player-cover'),
    playerTitle: $('player-title'),
    playerArtist: $('player-artist'),
    waveNowTitle: $('wave-now-title'),
    waveNowArtist: $('wave-now-artist'),
    btnPlayerLike: $('btn-player-like'),
    btnWaveLike: $('btn-wave-like'),
    waveStage: document.querySelector('.wave-stage'),
    appShell: $('app-shell'),
    drawerLyrics: $('drawer-lyrics'),
    drawerQueue: $('drawer-queue'),
  };

  function ipc(type, payload = {}) {
    if (window.ipc && typeof window.ipc.postMessage === 'function') {
      window.ipc.postMessage(JSON.stringify({ type, ...payload }));
    }
  }

  function esc(str) {
    if (str == null) return '';
    return String(str)
      .replace(/&/g, '&amp;')
      .replace(/</g, '&lt;')
      .replace(/>/g, '&gt;')
      .replace(/"/g, '&quot;');
  }

  function fmtTime(ms) {
    const s = Math.max(0, Math.floor((ms || 0) / 1000));
    const m = Math.floor(s / 60);
    const r = s % 60;
    return `${m}:${r < 10 ? '0' : ''}${r}`;
  }

  function artistsText(artists) {
    if (!artists || !artists.length) return 'Неизвестный исполнитель';
    if (typeof artists[0] === 'string') return artists.join(', ');
    return artists.map((a) => a.name).join(', ');
  }

  function artistsLinksHtml(artists) {
    if (!artists || !artists.length) return 'Неизвестный исполнитель';
    if (typeof artists[0] === 'string') return esc(artists.join(', '));
    return artists
      .map((a) =>
        a.id
          ? `<span class="tr-artist-link" data-open-artist="${esc(a.id)}">${esc(a.name)}</span>`
          : esc(a.name)
      )
      .join(', ');
  }

  function coverProxy(url) {
    if (!url) return '';
    return `http://volna.localhost/cover?u=${encodeURIComponent(url)}`;
  }

  function showToast(msg) {
    const el = $('toast');
    el.textContent = msg;
    el.classList.remove('hidden');
    clearTimeout(toastTimer);
    toastTimer = setTimeout(() => el.classList.add('hidden'), 2600);
  }

  function switchView(viewName, customTitle) {
    const leavingView = state.view;
    if (leavingView !== 'detail' && viewName === 'detail') {
      state.prevView = leavingView;
    }
    state.view = viewName;
    document.querySelectorAll('.view').forEach((v) => v.classList.remove('active'));
    const target = $(`view-${viewName}`);
    if (target) target.classList.add('active');

    document.querySelectorAll('.nav-item').forEach((b) => {
      b.classList.toggle('active', b.dataset.view === viewName);
    });
    $('titlebar-sep').classList.remove('hidden');
    $('titlebar-context').classList.remove('hidden');
    $('titlebar-context').textContent = customTitle || VIEW_TITLES[viewName] || '';
    $('content').scrollTop = 0;

    if (viewName === 'settings') {
      ipc('get_memory_stats');
    } else if (viewName === 'wave') {
      requestAnimationFrame(updateWaveIndicators);
      startWaveCanvas();
    } else if (viewName === 'collection') {
      ensureCollectionTab(state.collectionTab);
    } else if (viewName === 'likes') {
      if (!state.likedTracks.length) ipc('load_likes');
      else renderLikes();
    } else if (viewName === 'detail') {
      renderDetailWindow();
    } else if (viewName === 'search') {
      renderSearch();
      setTimeout(() => $('search-input').focus(), 40);
    }

    if (viewName !== 'likes' && leavingView === 'likes') {
      activeTracksViewMap.delete('likes');
      $('likes-list').replaceChildren();
    }
    if (viewName !== 'search') {
      activeTracksViewMap.delete('search');
      if (state.searchResults) $('search-results').innerHTML = '';
    }
    if (viewName !== 'detail' && leavingView === 'detail') {
      activeTracksViewMap.delete('detail');
      $('detail-content').innerHTML = '';
      state.detailTracks = [];
      state.detailSource = null;
      state.detailContextKey = null;
    }
    syncEnergyEnabled();
  }

  let lastEnergyFlag = null;
  function syncEnergyEnabled() {
    const enabled =
      state.view === 'wave' &&
      !document.hidden &&
      !document.body.classList.contains('window-hidden') &&
      !!state.settings.glowEnabled &&
      !!state.settings.glowReactive;
    if (enabled !== lastEnergyFlag) {
      lastEnergyFlag = enabled;
      ipc('set_energy_enabled', { enabled });
    }
  }

  function formatAuthCode(code) {
    if (!code) return '---- ----';
    const clean = code.toUpperCase().replace(/\s+/g, '');
    if (clean.length === 8) return `${clean.slice(0, 4)} ${clean.slice(4)}`;
    return clean;
  }

  function startAuthCountdown(expiresIn) {
    clearInterval(state.auth.timerId);
    state.auth.expiresAt = Date.now() + expiresIn * 1000;
    const tick = () => {
      const rem = Math.max(0, Math.floor((state.auth.expiresAt - Date.now()) / 1000));
      const m = Math.floor(rem / 60);
      const s = rem % 60;
      $('auth-timer').textContent = `${String(m).padStart(2, '0')}:${String(s).padStart(2, '0')}`;
      if (rem <= 0) clearInterval(state.auth.timerId);
    };
    tick();
    state.auth.timerId = setInterval(tick, 1000);
  }

  function renderSidebarPlaylists() {
    const host = $('sidebar-playlists');
    if (!state.playlists.length) {
      host.innerHTML = '';
      return;
    }
    host.innerHTML = state.playlists
      .map(
        (p) =>
          `<button class="pl-nav-item" data-uid="${esc(p.uid)}" data-kind="${esc(p.kind)}" title="${esc(p.title)}">${esc(p.title)}</button>`
      )
      .join('');
  }

  function updateWaveIndicators() {
    document.querySelectorAll('.seg-track').forEach((track) => {
      const ind = track.querySelector('.seg-indicator');
      const active = track.querySelector('.seg-pill.active');
      if (!ind || !active || !active.offsetWidth) {
        if (ind) ind.style.opacity = '0';
        return;
      }
      ind.style.width = `${active.offsetWidth}px`;
      ind.style.transform = `translateX(${active.offsetLeft}px)`;
      ind.style.opacity = '1';
    });
  }

  function renderWaveSettings() {
    document.querySelectorAll('[data-wave-key]').forEach((btn) => {
      const k = btn.dataset.waveKey;
      btn.classList.toggle('active', state.waveSettings[k] === btn.dataset.val);
    });
    const customized =
      state.waveSettings.moodEnergy !== 'all' ||
      state.waveSettings.diversity !== 'default' ||
      state.waveSettings.language !== 'any';
    const dot = $('wave-filter-dot');
    if (dot) dot.classList.toggle('hidden', !customized);
    requestAnimationFrame(updateWaveIndicators);
  }

  function setWaveModalOpen(open) {
    const modal = $('wave-modal');
    if (!modal) return;
    modal.classList.toggle('hidden', !open);
    if (open) {
      renderWaveSettings();
      requestAnimationFrame(updateWaveIndicators);
    }
  }

  // Keep the full scroll range, but only build rows in and around the viewport.
  function rowWindow(el, length, height, offset, viewport) {
    // Move the rendered window in blocks to avoid rebuilding rows for every pixel.
    const block = 6;
    const first = Math.floor(offset / (height * block)) * block;
    const start = Math.max(0, Math.min(length, first - block));
    const end = Math.max(start, Math.min(length, first + Math.ceil(viewport / height) + 2 * block));
    const key = start + ':' + end + ':' + length;
    if (el.dataset.range === key) return null;
    el.dataset.range = key;
    return { start, end };
  }

  function spacer(count, height) {
    return count ? '<div aria-hidden="true" style="flex:none;height:' + count * height + 'px"></div>' : '';
  }

  function renderDetailWindow() {
    if (state.view !== 'detail') return;
    const host = $('detail-content').querySelector('[data-track-window]');
    if (!host) return;
    const tracks = state.detailTracks;
    const viewport = $('content');
    const offset = viewport.getBoundingClientRect().top - host.getBoundingClientRect().top;
    const range = rowWindow(host, tracks.length, TRACK_HEIGHT, offset, viewport.clientHeight);
    if (!range) return;
    const { start, end } = range;
    host.innerHTML = spacer(start, TRACK_HEIGHT) +
      renderTrackRows(tracks, 'detail', end, host.dataset.owner || null, start) +
      spacer(tracks.length - end, TRACK_HEIGHT);
  }

  function renderTrackRows(tracks, listKey, limit = tracks.length, ownerPlaylistKind = null, start = null) {
    activeTracksViewMap.set(listKey, tracks);
    if (listKey === 'detail' && limit > 60 && start === null) {
      return '<div data-track-window data-owner="' + esc(ownerPlaylistKind || '') + '"></div>';
    }
    start ??= 0;
    const slice = tracks.slice(start, limit);
    if (!slice.length && tracks.length) return '';
    if (!slice.length) {
      return '<div class="empty-state">Список пуст</div>';
    }
    const curId = state.currentTrack ? state.currentTrack.id : null;
    return slice
      .map((t, index) => {
        const i = start + index;
        const playing = curId === t.id;
        const cover = t.coverUrl
          ? `<img src="${coverProxy(t.coverUrl)}" loading="lazy" decoding="async" alt="">`
          : SVG_NOTE;
        const removeBtn = ownerPlaylistKind
          ? `<button class="icon-btn sm tr-act tr-remove" data-rm-pl="${esc(ownerPlaylistKind)}" data-rm-idx="${i}" data-rm-tid="${esc(t.id)}" data-rm-aid="${esc(t.albumId || '')}" title="Убрать из плейлиста" aria-label="Убрать из плейлиста">${SVG_X}</button>`
          : '';
        return `<div class="track-row${playing ? ' playing' : ''}${!t.available ? ' unavailable' : ''}" data-list="${esc(listKey)}" data-idx="${i}">
          <div class="tr-idx">${i + 1}</div>
          <div class="tr-cover">${cover}</div>
          <div class="tr-main">
            <div class="tr-title">${esc(t.title)}</div>
            <div class="tr-artist">${artistsLinksHtml(t.artists)}</div>
          </div>
          <div class="tr-album">${esc(t.albumTitle || '')}</div>
          <div class="tr-actions">
            <button class="icon-btn sm tr-act" data-add-tid="${esc(t.id)}" data-add-aid="${esc(t.albumId || '')}" data-add-title="${esc(t.title)}" title="Добавить в плейлист" aria-label="Добавить в плейлист">${SVG_PLUS}</button>
            ${removeBtn}
            <button class="icon-btn sm tr-like${t.liked ? ' liked' : ''}" data-like-id="${esc(t.id)}" title="Мне нравится" aria-label="Мне нравится">${SVG_HEART}</button>
          </div>
          <div class="tr-dur">${fmtTime(t.durationMs)}</div>
        </div>`;
      })
      .join('');
  }

  function renderLikes() {
    const q = state.likesFilter.trim().toLowerCase();
    const filtered = q
      ? state.likedTracks.filter(
          (t) =>
            t.title.toLowerCase().includes(q) ||
            artistsText(t.artists).toLowerCase().includes(q)
        )
      : state.likedTracks;
    $('likes-count').textContent = `${filtered.length} ${pluralTracks(filtered.length)}`;
    $('likes-list').innerHTML = renderTrackRows(filtered, 'likes', state.likesRenderCount);
    $('btn-likes-more').classList.toggle('hidden', filtered.length <= state.likesRenderCount);
  }

  function pluralTracks(n) {
    const mod10 = n % 10;
    const mod100 = n % 100;
    if (mod10 === 1 && mod100 !== 11) return 'трек';
    if (mod10 >= 2 && mod10 <= 4 && (mod100 < 12 || mod100 > 14)) return 'трека';
    return 'треков';
  }

  function ensureCollectionTab(tab) {
    state.collectionTab = tab;
    document.querySelectorAll('#collection-tabs .tab').forEach((b) => {
      b.classList.toggle('active', b.dataset.ctab === tab);
    });
    if (tab === 'playlists') {
      renderCollectionPlaylists();
    } else if (tab === 'albums') {
      if (!state.likedAlbums.length) ipc('load_liked_albums');
      renderCollectionAlbums();
    } else if (tab === 'artists') {
      if (!state.likedArtists.length) ipc('load_liked_artists');
      renderCollectionArtists();
    }
  }

  function renderCollectionPlaylists() {
    const el = $('collection-content');
    if (!state.playlists.length) {
      el.innerHTML = '<div class="empty-state">Плейлистов пока нет</div>';
      return;
    }
    el.innerHTML = state.playlists
      .map(
        (p) => `<button class="media-card" data-open-playlist="${esc(p.uid)}:${esc(p.kind)}">
          <div class="media-cover">${p.coverUrl ? `<img src="${coverProxy(p.coverUrl)}" loading="lazy" decoding="async" alt="">` : SVG_NOTE}</div>
          <div class="media-title">${esc(p.title)}</div>
          <div class="media-sub">${p.trackCount} ${pluralTracks(p.trackCount)}</div>
        </button>`
      )
      .join('');
  }

  function renderCollectionAlbums() {
    const el = $('collection-content');
    if (!state.likedAlbums.length) {
      el.innerHTML = '<div class="empty-state">Сохранённых альбомов нет</div>';
      return;
    }
    el.innerHTML = state.likedAlbums
      .map(
        (a) => `<button class="media-card" data-open-album="${esc(a.id)}">
          <div class="media-cover">${a.coverUrl ? `<img src="${coverProxy(a.coverUrl)}" loading="lazy" decoding="async" alt="">` : SVG_NOTE}</div>
          <div class="media-title">${esc(a.title)}</div>
          <div class="media-sub">${esc(artistsText(a.artists))}${a.year ? ' · ' + a.year : ''}</div>
        </button>`
      )
      .join('');
  }

  function renderCollectionArtists() {
    const el = $('collection-content');
    if (!state.likedArtists.length) {
      el.innerHTML = '<div class="empty-state">Любимых исполнителей нет</div>';
      return;
    }
    el.innerHTML = state.likedArtists
      .map(
        (a) => `<button class="media-card" data-open-artist="${esc(a.id)}">
          <div class="media-cover round">${a.coverUrl ? `<img src="${coverProxy(a.coverUrl)}" loading="lazy" decoding="async" alt="">` : SVG_NOTE}</div>
          <div class="media-title">${esc(a.name)}</div>
          <div class="media-sub">Исполнитель</div>
        </button>`
      )
      .join('');
  }

  function renderSearch() {
    const res = state.searchResults;
    const host = $('search-results');
    if (!res) return;
    activeTracksViewMap.delete('search');
    const tab = state.searchTab;
    let html = '';

    if ((tab === 'all' || tab === 'tracks') && res.tracks.length) {
      const lim = tab === 'all' ? 8 : res.tracks.length;
      html += `<div class="search-section"><div class="section-title">Треки</div><div class="track-list">${renderTrackRows(res.tracks, 'search', lim)}</div></div>`;
    }
    if ((tab === 'all' || tab === 'artists') && res.artists.length) {
      const lim = tab === 'all' ? 6 : res.artists.length;
      html += `<div class="search-section"><div class="section-title">Исполнители</div><div class="card-grid">${res.artists
        .slice(0, lim)
        .map(
          (a) => `<button class="media-card" data-open-artist="${esc(a.id)}">
            <div class="media-cover round">${a.coverUrl ? `<img src="${coverProxy(a.coverUrl)}" loading="lazy" decoding="async" alt="">` : SVG_NOTE}</div>
            <div class="media-title">${esc(a.name)}</div>
            <div class="media-sub">Исполнитель</div>
          </button>`
        )
        .join('')}</div></div>`;
    }
    if ((tab === 'all' || tab === 'albums') && res.albums.length) {
      const lim = tab === 'all' ? 6 : res.albums.length;
      html += `<div class="search-section"><div class="section-title">Альбомы</div><div class="card-grid">${res.albums
        .slice(0, lim)
        .map(
          (a) => `<button class="media-card" data-open-album="${esc(a.id)}">
            <div class="media-cover">${a.coverUrl ? `<img src="${coverProxy(a.coverUrl)}" loading="lazy" decoding="async" alt="">` : SVG_NOTE}</div>
            <div class="media-title">${esc(a.title)}</div>
            <div class="media-sub">${esc(artistsText(a.artists))}${a.year ? ' · ' + a.year : ''}</div>
          </button>`
        )
        .join('')}</div></div>`;
    }
    if ((tab === 'all' || tab === 'playlists') && res.playlists.length) {
      const lim = tab === 'all' ? 6 : res.playlists.length;
      html += `<div class="search-section"><div class="section-title">Плейлисты</div><div class="card-grid">${res.playlists
        .slice(0, lim)
        .map(
          (p) => `<button class="media-card" data-open-playlist="${esc(p.uid)}:${esc(p.kind)}">
            <div class="media-cover">${p.coverUrl ? `<img src="${coverProxy(p.coverUrl)}" loading="lazy" decoding="async" alt="">` : SVG_NOTE}</div>
            <div class="media-title">${esc(p.title)}</div>
            <div class="media-sub">${p.trackCount} ${pluralTracks(p.trackCount)}</div>
          </button>`
        )
        .join('')}</div></div>`;
    }

    host.innerHTML = html || '<div class="empty-state">Ничего не найдено</div>';
  }

  function renderQueue() {
    if (state.drawer !== 'queue') return;
    const el = dom.drawerQueue;
    if (!state.queue.length) {
      el.innerHTML = '<div class="empty-state">Очередь пуста</div>';
      return;
    }
    const range = rowWindow(el, state.queue.length, QUEUE_HEIGHT, el.scrollTop, el.clientHeight);
    if (!range) {
      el.querySelector('.current')?.classList.remove('current');
      el.querySelector('[data-queue-idx="' + state.queueIndex + '"]')?.classList.add('current');
      return;
    }
    const { start, end } = range;
    el.innerHTML = spacer(start, QUEUE_HEIGHT) + state.queue.slice(start, end)
      .map((t, index) => {
        const i = start + index;
        const cur = i === state.queueIndex;
        return `<div class="queue-item${cur ? ' current' : ''}" data-queue-idx="${i}">
          <div class="queue-cover">${t.coverUrl ? `<img src="${coverProxy(t.coverUrl)}" loading="lazy" decoding="async" alt="">` : ''}</div>
          <div class="queue-meta">
            <div class="queue-title">${esc(t.title)}</div>
            <div class="queue-artist">${esc(artistsText(t.artists))}</div>
          </div>
        </div>`;
      })
      .join('') + spacer(state.queue.length - end, QUEUE_HEIGHT);
  }

  function renderLyrics() {
    lastActiveLyricEl = null;
    state.activeLyricIdx = -1;
    const el = dom.drawerLyrics;
    if (state.drawer !== 'lyrics') {
      el.replaceChildren();
      return;
    }
    if (!state.lyrics) {
      el.innerHTML = '<div class="empty-state">Выберите трек, чтобы загрузить текст</div>';
      return;
    }
    if (state.lyrics.error) {
      el.innerHTML = `<div class="empty-state">${esc(state.lyrics.error)}</div>`;
      return;
    }
    if (!state.lyrics.synced) {
      el.innerHTML = `<div class="lyric-plain">${esc(state.lyrics.lines.map((l) => l.text).join('\n'))}</div>`;
      return;
    }
    el.innerHTML = state.lyrics.lines
      .map(
        (l, i) =>
          `<div class="lyric-line synced${i === state.activeLyricIdx ? ' active' : ''}" data-ms="${l.timeMs}">${esc(l.text || '···')}</div>`
      )
      .join('');
  }

  function syncLyricHighlight() {
    if (!state.lyrics?.synced || state.drawer !== 'lyrics') return;
    const lines = state.lyrics.lines;
    let low = 0, high = lines.length;
    while (low < high) {
      const mid = (low + high) >>> 1;
      if (lines[mid].timeMs <= state.positionMs + 250) low = mid + 1;
      else high = mid;
    }
    const idx = low - 1;
    if (idx !== state.activeLyricIdx) {
      state.activeLyricIdx = idx;
      if (lastActiveLyricEl) {
        lastActiveLyricEl.classList.remove('active');
        lastActiveLyricEl = null;
      }
      if (idx >= 0) {
        const nextEl = dom.drawerLyrics.children[idx];
        if (nextEl) {
          nextEl.classList.add('active');
          nextEl.scrollIntoView({ block: 'center', behavior: 'smooth' });
          lastActiveLyricEl = nextEl;
        }
      }
    }
  }

  function updateProgressUI() {
    if (state.seeking) return;
    const pct = state.durationMs > 0 ? Math.min(100, (state.positionMs / state.durationMs) * 100) : 0;
    dom.seekFill.style.width = `${pct}%`;
    dom.seekWrap.setAttribute('aria-valuenow', String(Math.round(pct)));
    const current = fmtTime(state.positionMs);
    const duration = fmtTime(state.durationMs);
    if (dom.timeCur.textContent !== current) dom.timeCur.textContent = current;
    if (dom.timeDur.textContent !== duration) dom.timeDur.textContent = duration;
  }

  function contextForList(listKey) {
    if (listKey === 'detail') return state.detailContextKey;
    if (listKey === 'likes') return 'likes';
    if (listKey === 'search') return 'search';
    return null;
  }

  function isContextPlaying(contextKey) {
    return !!(contextKey && state.currentTrack && state.isPlaying && state.queueContextKey === contextKey);
  }

  function setPlayButtonState(btn, playing) {
    if (!btn) return;
    const next = playing ? '1' : '0';
    if (btn.dataset.playing === next) return;
    btn.dataset.playing = next;
    btn.innerHTML = playing ? `${SVG_PAUSE}<span>Пауза</span>` : `${SVG_PLAY}<span>Слушать</span>`;
    btn.setAttribute('aria-label', playing ? 'Пауза' : 'Слушать');
  }

  function updateContextPlayButtons() {
    setPlayButtonState($('btn-detail-play'), isContextPlaying(state.detailContextKey));
    setPlayButtonState($('btn-likes-play'), isContextPlaying('likes'));
  }

  function updatePlayerUI() {
    const t = state.currentTrack;
    if (t) {
      const artists = artistsText(t.artists);
      dom.playerTitle.textContent = t.title;
      dom.playerArtist.textContent = artists;
      dom.playerArtist.classList.toggle('clickable', !!(t.artists && t.artists[0] && t.artists[0].id));
      const coverKey = t.coverUrl || '';
      if (coverKey !== lastPlayerCoverKey) {
        lastPlayerCoverKey = coverKey;
        dom.playerCover.innerHTML = coverKey
          ? `<img src="${coverProxy(coverKey)}" decoding="async" alt="">`
          : SVG_NOTE;
      }
      dom.waveNowTitle.textContent = t.title;
      dom.waveNowArtist.textContent = artists;
      dom.btnPlayerLike.classList.toggle('liked', !!t.liked);
      dom.btnWaveLike.classList.toggle('liked', !!t.liked);
    }

    document.querySelectorAll('.icon-play').forEach((el) => el.classList.toggle('hidden', state.isPlaying));
    document.querySelectorAll('.icon-pause').forEach((el) => el.classList.toggle('hidden', !state.isPlaying));
    updateContextPlayButtons();

    if (dom.waveStage) dom.waveStage.classList.toggle('paused', !state.isPlaying);

    updateProgressUI();

    const curId = t ? t.id : null;
    document.querySelectorAll('.track-row').forEach((row) => {
      const list = activeTracksViewMap.get(row.dataset.list);
      const item = list && list[Number(row.dataset.idx)];
      row.classList.toggle('playing', !!(item && item.id === curId));
    });

    syncTrayState();
  }

  let lastTraySig = '';
  function syncTrayState() {
    const t = state.currentTrack;
    const title = t ? t.title : '';
    const artist = t ? artistsText(t.artists) : '';
    const vol = Math.round(state.volume * 100);
    const sig = `${title}|${artist}|${state.isPlaying ? 1 : 0}|${vol}|${state.muted ? 1 : 0}`;
    if (sig === lastTraySig) return;
    lastTraySig = sig;
    ipc('tray_state', {
      title,
      artist,
      playing: !!state.isPlaying,
      volume: state.volume,
      muted: !!state.muted,
    });
  }

  function playTrackFromList(tracks, idx, source = 'list', contextKey = null) {
    if (!tracks || !tracks.length || idx < 0 || idx >= tracks.length) return;
    wavePending = null;
    delete dom.drawerQueue.dataset.range;
    dom.drawerQueue.scrollTop = 0;
    state.queue = tracks.slice();
    state.queueIndex = idx;
    state.queueSource = source;
    state.queueContextKey = contextKey;
    playCurrentQueueItem();
  }

  function playCurrentQueueItem() {
    const track = state.queue[state.queueIndex];
    if (!track) return;
    playEnded = false;
    if (wavePending?.append) wavePending.autoPlayNext = false;
    if (state.queueSource === 'wave' && state.queueIndex > WAVE_HISTORY) {
      const dropped = state.queueIndex - WAVE_HISTORY;
      state.queue.splice(0, dropped);
      state.queueIndex -= dropped;
      delete dom.drawerQueue.dataset.range;
      dom.drawerQueue.scrollTop -= dropped * QUEUE_HEIGHT;
    }
    state.currentTrack = track;
    state.durationMs = track.durationMs || 0;
    state.positionMs = 0;
    state.isPlaying = true;
    state.lyrics = null;
    renderLyrics();
    updatePlayerUI();
    renderQueue();
    ipc('play_track', { trackId: track.id, durationMs: track.durationMs || 0 });
    if (state.drawer === 'lyrics') {
      ipc('load_lyrics', { trackId: track.id, durationMs: track.durationMs || 0 });
    }
    if (state.queueSource === 'wave' && state.queueIndex >= state.queue.length - 2) {
      requestWave({ lastTrackId: track.id, append: true });
    }
  }

  function requestWave(options) {
    if (options.append && wavePending) {
      if (options.autoPlayNext && wavePending.append) wavePending.autoPlayNext = true;
      return;
    }
    wavePending = { ...options, requestId: ++waveRequestId };
    ipc('load_wave', wavePending);
  }

  function nextTrack(manual = false) {
    if (state.queueSource === 'wave' && state.currentTrack && manual) {
      ipc('wave_feedback', {
        batchId: state.currentTrack?.waveBatchId || '',
        eventType: 'skip',
        trackId: state.currentTrack.id,
        playedSecs: state.positionMs / 1000,
      });
    }
    if (!state.queue.length) return;
    if (state.repeat === 'one' && !manual) {
      playCurrentQueueItem();
      return;
    }
    if (state.shuffle && state.queueSource !== 'wave' && state.queue.length > 1) {
      state.queueIndex = Math.floor(Math.random() * state.queue.length);
      playCurrentQueueItem();
      return;
    }
    if (state.queueIndex + 1 < state.queue.length) {
      state.queueIndex++;
      playCurrentQueueItem();
    } else if (state.queueSource === 'wave') {
      const lastId = state.currentTrack ? state.currentTrack.id : '';
      requestWave({ lastTrackId: lastId, append: true, autoPlayNext: true });
    } else if (state.repeat === 'all') {
      state.queueIndex = 0;
      playCurrentQueueItem();
    } else if (!manual) {
      state.isPlaying = false;
      updatePlayerUI();
    }
  }

  function prevTrack() {
    if (!playEnded && state.positionMs > 4000) {
      ipc('seek', { positionMs: 0 });
      return;
    }
    if (state.queueIndex > 0) {
      state.queueIndex--;
      playCurrentQueueItem();
    }
  }

  function togglePlayPause() {
    if (!state.currentTrack) {

      requestWave({ append: false, autoPlay: true });
      return;
    }
    if (playEnded) {
      playCurrentQueueItem();
    } else if (state.isPlaying) {
      ipc('pause');
    } else {
      ipc('resume');
    }
  }

  function toggleLike(trackId) {
    const cleanId = trackId.split(':')[0];
    let targetLike = true;
    const findTrack = (t) => t && t.id.split(':')[0] === cleanId;
    if (findTrack(state.currentTrack)) {
      targetLike = !state.currentTrack.liked;
    } else {
      const found =
        state.likedTracks.find(findTrack) ||
        state.queue.find(findTrack) ||
        (state.searchResults && state.searchResults.tracks.find(findTrack)) ||
        state.detailTracks.find(findTrack);
      if (found) targetLike = !found.liked;
    }
    ipc('toggle_like', { trackId: cleanId, like: targetLike });
  }

  function applyLikeState(trackId, liked) {
    const cleanId = trackId.split(':')[0];
    const match = (t) => t && t.id.split(':')[0] === cleanId;
    if (match(state.currentTrack)) state.currentTrack.liked = liked;
    state.queue.forEach((t) => { if (match(t)) t.liked = liked; });
    state.likedTracks.forEach((t) => { if (match(t)) t.liked = liked; });
    state.detailTracks.forEach((t) => { if (match(t)) t.liked = liked; });
    if (state.searchResults) {
      state.searchResults.tracks.forEach((t) => { if (match(t)) t.liked = liked; });
    }
    document.querySelectorAll(`[data-like-id]`).forEach((btn) => {
      if (btn.dataset.likeId.split(':')[0] === cleanId) {
        btn.classList.toggle('liked', liked);
      }
    });
    updatePlayerUI();
  }

  function setDrawer(tab) {
    const drawer = $('right-drawer');
    delete dom.drawerQueue.dataset.range;
    if (state.drawer === tab) {
      state.drawer = null;
      renderLyrics();
      drawer.classList.add('hidden');
      dom.drawerQueue.innerHTML = '';
      $('btn-queue').classList.remove('active');
      $('btn-lyrics').classList.remove('active');
      return;
    }
    state.drawer = tab;
    drawer.classList.remove('hidden');
    dom.drawerQueue.classList.toggle('hidden', tab !== 'queue');
    dom.drawerLyrics.classList.toggle('hidden', tab !== 'lyrics');
    renderLyrics();
    syncLyricHighlight();
    document.querySelectorAll('#drawer-tabs .tab').forEach((b) => {
      b.classList.toggle('active', b.dataset.dtab === tab);
    });
    $('btn-queue').classList.toggle('active', tab === 'queue');
    $('btn-lyrics').classList.toggle('active', tab === 'lyrics');
    if (tab === 'queue') {
      renderQueue();
    } else if (tab === 'lyrics') {
      dom.drawerQueue.innerHTML = '';
      if (state.currentTrack && !state.lyrics) {
        ipc('load_lyrics', { trackId: state.currentTrack.id, durationMs: state.currentTrack.durationMs || 0 });
      }
    }
  }

  function applyVolumeUI() {
    const v = state.muted ? 0 : Math.round(state.volume * 100);
    $('vol-fill').style.width = `${v}%`;
    $('volume-wrap').setAttribute('aria-valuenow', String(v));
    document.querySelector('.icon-vol-on').classList.toggle('hidden', state.muted || state.volume === 0);
    document.querySelector('.icon-vol-off').classList.toggle('hidden', !(state.muted || state.volume === 0));
  }

  function applySettingsUI() {
    const s = state.settings;
    document.querySelectorAll('[data-setting-seg]').forEach((group) => {
      const key = group.dataset.settingSeg;
      const curVal = String(s[key]);
      group.querySelectorAll('.seg-btn').forEach((btn) => {
        btn.classList.toggle('active', btn.dataset.val === curVal);
      });
    });
    document.querySelectorAll('[data-setting-toggle]').forEach((sw) => {
      const key = sw.dataset.settingToggle;
      sw.setAttribute('aria-checked', s[key] ? 'true' : 'false');
    });
    const pct = Math.min(150, Math.max(30, Number(s.glowIntensity) || 100));
    $('glow-intensity-val').textContent = `${pct}%`;
    $('glow-intensity-fill').style.width = `${((pct - 30) / 120) * 100}%`;
    $('glow-intensity-wrap').setAttribute('aria-valuenow', String(pct));

    document.body.classList.toggle('eco-mode', !!s.ecoMode);
    const badge = $('codec-badge');
    if (badge) {
      const show = !!s.showCodecBadge && !!state.lastCodecLabel;
      badge.classList.toggle('hidden', !show);
    }

    const wrap = $('wave-glow-wrap');
    if (wrap) {
      wrap.classList.toggle('hidden', !s.glowEnabled);
    }
    if (s.glowEnabled && state.view === 'wave' && !document.hidden) {
      startWaveCanvas();
    }
    syncEnergyEnabled();
  }

  function pushSettings() {
    state.settings.volume = state.volume;
    state.settings.wave = state.waveSettings;
    ipc('update_settings', { settings: state.settings });
  }

  function setWaveEnergy(val) {
    currentEnergyTarget = Math.min(1, Math.max(0, val));
  }

  function startWaveCanvas() {
    if (waveLoopActive || !state.settings.glowEnabled || document.hidden || state.view !== 'wave') return;
    const canvas = $('wave-canvas');
    if (!canvas) return;
    const ctx = canvas.getContext('2d', { alpha: false });
    if (!ctx) return;

    waveLoopActive = true;
    waveLastTs = performance.now();

    const S = canvas.width;
    const img = ctx.createImageData(S, S);
    const data32 = new Uint32Array(img.data.buffer);
    const BG_PIXEL = 0xFF040303;

    const ditherLut = new Float32Array(S * S);
    const fadeLut = new Float32Array(S * S);
    for (let py = 0; py < S; py++) {
      const rowOff = py * S;
      for (let px = 0; px < S; px++) {
        const ign = (52.9829189 * (((px * 0.06711056 + py * 0.00583715)) % 1)) % 1;
        ditherLut[rowOff + px] = (ign - 0.5) * 1.4;
        const d2 = (2 * px / S - 1) ** 2 + (2 * py / S - 1) ** 2;
        fadeLut[rowOff + px] = Math.exp(-d2 * 3.85) * (1 - smoothstep(0.72, 1, Math.sqrt(d2)));
      }
    }

    const perm = new Uint8Array(512);
    const vals = new Float32Array(256);
    let seed = 1337;
    for (let i = 0; i < 256; i++) {
      seed = (seed * 1664525 + 1013904223) >>> 0;
      vals[i] = seed / 4294967295;
      perm[i] = i;
    }
    for (let i = 255; i > 0; i--) {
      seed = (seed * 1664525 + 1013904223) >>> 0;
      const j = seed % (i + 1);
      const tmp = perm[i];
      perm[i] = perm[j];
      perm[j] = tmp;
    }
    for (let i = 0; i < 256; i++) perm[i + 256] = perm[i];

    function noise2(x, y) {
      const fx = Math.floor(x);
      const fy = Math.floor(y);
      const xi = fx & 255;
      const yi = fy & 255;
      const xf = x - fx;
      const yf = y - fy;
      const u = xf * xf * (3 - 2 * xf);
      const v = yf * yf * (3 - 2 * yf);
      const pxi = perm[xi] + yi;
      const pxi1 = perm[xi + 1] + yi;
      const a = vals[perm[pxi]];
      const c = vals[perm[pxi + 1]];
      const x1 = a + (vals[perm[pxi1]] - a) * u;
      const x2 = c + (vals[perm[pxi1 + 1]] - c) * u;
      return x1 + (x2 - x1) * v;
    }

    function fbm(x, y) {
      let val = 0;
      let amp = 0.55;
      let rx = x, ry = y;
      for (let o = 0; o < 3; o++) {
        val += amp * noise2(rx, ry);
        const nx = (0.8 * rx + 0.6 * ry) * 2.02 + 13.7;
        const ny = (-0.6 * rx + 0.8 * ry) * 2.02 + 7.1;
        rx = nx; ry = ny;
        amp *= 0.48;
      }
      return val;
    }

    function smoothstep(edge0, edge1, x) {
      const t = x <= edge0 ? 0 : (x >= edge1 ? 1 : (x - edge0) / (edge1 - edge0));
      return t * t * (3 - 2 * t);
    }

    function renderFrame(ts) {
      if (
        !state.settings.glowEnabled ||
        state.view !== 'wave' ||
        document.hidden ||
        document.body.classList.contains('window-hidden') ||
        dom.appShell.classList.contains('hidden')
      ) {
        waveLoopActive = false;
        return;
      }

      const elapsed = ts - waveLastTs;
      const minFrameMs = state.isPlaying ? (state.settings.ecoMode ? 65 : 33) : 82;
      if (elapsed < minFrameMs) {
        requestAnimationFrame(renderFrame);
        return;
      }
      const dt = Math.min(0.12, elapsed / 1000);
      waveLastTs = ts;

      const reactive = !!state.settings.glowReactive;
      energySmooth += ((reactive ? currentEnergyTarget : 0) - energySmooth) * 0.08;
      const speedMul =
        state.settings.glowSpeed === 'slow' ? 0.55 :
        state.settings.glowSpeed === 'fast' ? 1.65 : 1.0;
      const audioBoost = reactive ? energySmooth * 0.8 : 0.0;
      wavePhase += dt * (0.24 + audioBoost * 0.18) * speedMul;

      const t = wavePhase;
      const invS = 2.0 / S;
      const intensityMul = Math.min(150, Math.max(30, state.settings.glowIntensity || 100)) / 100;
      const baseMul = (0.96 + audioBoost * 0.14) * intensityMul;
      const tx1 = t * 0.85, ty1 = -t * 0.55;
      const tx2 = 5.2 - t * 0.65, ty2 = 1.3 + t * 0.72;
      const tx3 = t * 0.35, ty3 = -t * 0.28;
      const kSecR = 12 * intensityMul, kSecG = 6 * intensityMul, kSecB = 24 * intensityMul;
      const kHiR = 70 * intensityMul, kHiG = 118 * intensityMul, kHiB = 148 * intensityMul;
      const kCoreR = 10 * intensityMul, kCoreG = 26 * intensityMul, kCoreB = 46 * intensityMul;
      let pIdx = 0;

      for (let py = 0; py < S; py++) {
        const ny = py * invS - 1.0;
        const ny2 = ny * ny;
        const sy = ny * 1.45;
        for (let px = 0; px < S; px++) {
          const nx = px * invS - 1.0;
          const distSq = nx * nx + ny2;

          if (distSq >= 1.0) {
            data32[pIdx++] = BG_PIXEL;
            continue;
          }

          const dist = Math.sqrt(distSq);
          const sx = nx * 1.45;
          const qx = fbm(sx + tx1, sy + ty1);
          const qy = fbm(sx + tx2, sy + ty2);
          const f = fbm(sx + 1.75 * qx + tx3, sy + 1.75 * qy + ty3);

          const warpedDist = dist + (f - 0.52) * 0.28;
          const outerFade = fadeLut[pIdx];
          const orbBody = 1.0 - smoothstep(0.16, 0.80, warpedDist);
          const softCore = Math.exp(-warpedDist * warpedDist * 5.2);

          const ribbon = smoothstep(0.26, 0.78, f);
          const secondary = smoothstep(0.32, 0.82, qx * 0.55 + qy * 0.45);
          const highlight = smoothstep(0.54, 0.90, f) * (0.48 + softCore * 0.58);
          const intensity =
            (outerFade * (0.34 + ribbon * 0.68 + secondary * 0.18) + orbBody * (0.26 + qx * 0.38)) *
            baseMul;

          const secFade = secondary * outerFade;
          const hiFade = highlight * outerFade;
          const dither = ditherLut[pIdx];
          const r = 3 + intensity * 16 + secFade * kSecR + hiFade * kHiR + softCore * kCoreR + dither;
          const g = 3 + intensity * 44 + secFade * kSecG + hiFade * kHiG + softCore * kCoreG + dither;
          const b = 4 + intensity * 146 + secFade * kSecB + hiFade * kHiB + softCore * kCoreB + dither;

          const ri = r < 0 ? 0 : (r > 255 ? 255 : r | 0);
          const gi = g < 0 ? 0 : (g > 255 ? 255 : g | 0);
          const bi = b < 0 ? 0 : (b > 255 ? 255 : b | 0);
          data32[pIdx++] = 0xFF000000 | (bi << 16) | (gi << 8) | ri;
        }
      }

      ctx.putImageData(img, 0, 0);
      requestAnimationFrame(renderFrame);
    }

    requestAnimationFrame(renderFrame);
  }

  window.__volnaReceive = function (msg) {
    if (msg.event.startsWith('audio_') && msg.trackId && msg.trackId !== state.currentTrack?.id) return;
    switch (msg.event) {
      case 'init_auth_required':
        $('boot-screen').classList.add('hidden');
        $('app-shell').classList.add('hidden');
        $('auth-screen').classList.remove('hidden');
        $('titlebar-sep').classList.add('hidden');
        $('titlebar-context').classList.add('hidden');
        ipc('auth_start');
        break;

      case 'auth_code':
        state.auth.url = msg.verificationUrl || 'https://ya.ru/device';
        state.auth.code = msg.userCode || '';
        $('auth-url-text').textContent = state.auth.url.replace(/^https?:\/\//, '');
        $('auth-code').textContent = formatAuthCode(state.auth.code);
        $('auth-dot').classList.remove('error');
        $('auth-status-text').textContent = 'Ожидаем подтверждения...';
        startAuthCountdown(msg.expiresIn || 300);
        break;

      case 'auth_error':
        clearInterval(state.auth.timerId);
        $('auth-dot').classList.add('error');
        $('auth-status-text').textContent = msg.message || 'Ошибка авторизации';
        break;

      case 'auth_success':
        clearInterval(state.auth.timerId);
        $('auth-screen').classList.add('hidden');
        $('boot-screen').classList.add('hidden');
        $('app-shell').classList.remove('hidden');
        break;

      case 'ready':
        $('boot-screen').classList.add('hidden');
        $('auth-screen').classList.add('hidden');
        $('app-shell').classList.remove('hidden');
        state.user = msg.user;
        if (msg.settings) {
          state.settings = { ...state.settings, ...msg.settings };
          state.volume = state.settings.volume;
          if (state.settings.wave) state.waveSettings = state.settings.wave;
        }
        if (msg.user) {
          $('account-name').textContent = msg.user.displayName || msg.user.login;
          $('account-sub').textContent = msg.user.hasPlus ? 'Яндекс Плюс' : 'Без подписки';
          $('settings-account-text').textContent = `${msg.user.displayName} (${msg.user.login})`;
          const av = $('account-avatar');
          if (msg.user.avatarUrl) {
            av.innerHTML = `<img src="${coverProxy(msg.user.avatarUrl)}" alt="">`;
          } else {
            av.textContent = (msg.user.displayName || 'V').slice(0, 1).toUpperCase();
          }
        }
        applyVolumeUI();
        applySettingsUI();
        renderWaveSettings();
        syncTrayState();
        switchView('wave');
        if (state.settings.autoplayWave && !state.currentTrack) {
          requestWave({ append: false, autoPlay: true });
        }
        break;

      case 'settings_updated':
        if (msg.settings) {
          state.settings = { ...state.settings, ...msg.settings };
          state.volume = state.settings.volume;
          if (state.settings.wave) state.waveSettings = state.settings.wave;
          applyVolumeUI();
          applySettingsUI();
          renderWaveSettings();
        }
        break;

      case 'wave_settings':
        if (msg.settings) {
          state.waveSettings = msg.settings;
          renderWaveSettings();
        }
        break;

      case 'wave_tracks':
      case 'wave_error': {
        if (!wavePending || msg.requestId !== wavePending.requestId) break;
        const request = wavePending;
        wavePending = null;
        const tracks = msg.tracks || [];
        for (const track of tracks) track.waveBatchId = msg.batchId || '';
        if (request.append) {
          const existing = new Set(state.queue.map((t) => t.id));
          for (const track of tracks) {
            if (existing.has(track.id)) continue;
            existing.add(track.id);
            state.queue.push(track);
          }
          if (request.autoPlayNext) {
            if (state.queueIndex + 1 < state.queue.length) {
              state.queueIndex++;
              playCurrentQueueItem();
            } else if (playEnded) {
              state.isPlaying = false;
              updatePlayerUI();
            }
          }
          renderQueue();
        } else if (tracks.length) {
          playTrackFromList(tracks, 0, 'wave');
          ipc('wave_feedback', { batchId: msg.batchId, eventType: 'radioStarted' });
        }
        if (msg.message) showToast(msg.message);
        break;
      }

      case 'playlists':
        state.playlists = msg.items || [];
        renderSidebarPlaylists();
        if (state.view === 'collection' && state.collectionTab === 'playlists') {
          renderCollectionPlaylists();
        }
        break;

      case 'likes':
        state.likedTracks = msg.tracks || [];
        state.likesRenderCount = 80;
        if (state.view === 'likes') renderLikes();
        break;

      case 'liked_albums':
        state.likedAlbums = msg.items || [];
        if (state.view === 'collection' && state.collectionTab === 'albums') {
          renderCollectionAlbums();
        }
        break;

      case 'liked_artists':
        state.likedArtists = msg.items || [];
        if (state.view === 'collection' && state.collectionTab === 'artists') {
          renderCollectionArtists();
        }
        break;

      case 'like_updated':
        applyLikeState(msg.trackId, msg.liked);
        break;

      case 'search_results':
        if (msg.query !== $('search-input').value || !state.user) break;
        state.searchResults = msg.results;
        if (state.view === 'search') renderSearch();
        break;

      case 'playlist_detail': {
        const d = msg.detail;
        state.detailTracks = d.tracks || [];
        state.detailSource = d;
        state.detailContextKey = `playlist:${d.uid}:${d.kind}`;
        const isOwner = !!(state.user && String(d.uid) === String(state.user.uid) && String(d.kind) !== '3');
        const visLabel = d.visibility === 'public' ? 'Публичный' : 'Приватный';
        const ownerBtns = isOwner
          ? `<button class="btn btn-ghost" id="btn-pl-edit">${SVG_EDIT}<span>Изменить</span></button>
             <button class="btn btn-danger" id="btn-pl-delete" data-confirm="0">${SVG_TRASH}<span>Удалить</span></button>`
          : '';
        const descHtml = d.description ? `<div class="detail-meta" style="margin-top:4px">${esc(d.description)}</div>` : '';
        $('detail-content').innerHTML = `
          <div class="detail-hero">
            <div class="detail-cover">${d.coverUrl ? `<img src="${coverProxy(d.coverUrl)}" alt="">` : SVG_NOTE}</div>
            <div>
              <div class="detail-kind">Плейлист · ${visLabel}</div>
              <div class="detail-title">${esc(d.title)}</div>
              <div class="detail-meta">${d.tracks.length} ${pluralTracks(d.tracks.length)}</div>
              ${descHtml}
              <div class="detail-actions">
                <button class="btn btn-primary" id="btn-detail-play">${SVG_PLAY}<span>Слушать</span></button>
                ${ownerBtns}
              </div>
            </div>
          </div>
          <div class="track-list">${renderTrackRows(d.tracks, 'detail', d.tracks.length, isOwner ? d.kind : null)}</div>
        `;
        switchView('detail', d.title);
        updateContextPlayButtons();
        break;
      }

      case 'playlist_deleted':
        state.detailSource = null;
        state.detailContextKey = null;
        state.detailTracks = [];
        switchView('collection');
        break;

      case 'album_detail': {
        const d = msg.detail;
        state.detailTracks = d.tracks || [];
        state.detailSource = null;
        state.detailContextKey = `album:${d.id}`;
        $('detail-content').innerHTML = `
          <div class="detail-hero">
            <div class="detail-cover">${d.coverUrl ? `<img src="${coverProxy(d.coverUrl)}" alt="">` : SVG_NOTE}</div>
            <div>
              <div class="detail-kind">Альбом</div>
              <div class="detail-title">${esc(d.title)}</div>
              <div class="detail-meta">${esc(artistsText(d.artists))}${d.year ? ' · ' + d.year : ''} · ${d.tracks.length} ${pluralTracks(d.tracks.length)}</div>
              <div class="detail-actions">
                <button class="btn btn-primary" id="btn-detail-play">${SVG_PLAY}<span>Слушать</span></button>
              </div>
            </div>
          </div>
          <div class="track-list">${renderTrackRows(d.tracks, 'detail')}</div>
        `;
        switchView('detail', d.title);
        updateContextPlayButtons();
        break;
      }

      case 'artist_detail': {
        const d = msg.detail;
        state.detailTracks = d.popularTracks || [];
        state.detailSource = null;
        state.detailContextKey = `artist:${d.id}`;
        const albumsHtml = d.albums && d.albums.length
          ? `<div class="search-section" style="margin-top:28px"><div class="section-title">Альбомы</div><div class="card-grid">${d.albums
              .map(
                (a) => `<button class="media-card" data-open-album="${esc(a.id)}">
                  <div class="media-cover">${a.coverUrl ? `<img src="${coverProxy(a.coverUrl)}" loading="lazy" decoding="async" alt="">` : SVG_NOTE}</div>
                  <div class="media-title">${esc(a.title)}</div>
                  <div class="media-sub">${a.year || ''}</div>
                </button>`
              )
              .join('')}</div></div>`
          : '';
        $('detail-content').innerHTML = `
          <div class="detail-hero">
            <div class="detail-cover round">${d.coverUrl ? `<img src="${coverProxy(d.coverUrl)}" alt="">` : SVG_NOTE}</div>
            <div>
              <div class="detail-kind">Исполнитель</div>
              <div class="detail-title">${esc(d.name)}</div>
              <div class="detail-meta">${d.monthlyListeners ? d.monthlyListeners.toLocaleString('ru-RU') + ' слушателей в месяц' : ''}</div>
              <div class="detail-actions">
                <button class="btn btn-primary" id="btn-detail-play">${SVG_PLAY}<span>Слушать</span></button>
              </div>
            </div>
          </div>
          <div class="section-title">Популярные треки</div>
          <div class="track-list">${renderTrackRows(d.popularTracks || [], 'detail')}</div>
          ${albumsHtml}
        `;
        switchView('detail', d.name);
        updateContextPlayButtons();
        break;
      }

      case 'lyrics':
        if (msg.trackId !== state.currentTrack?.id) break;
        state.lyrics = msg.data;
        renderLyrics();
        syncLyricHighlight();
        break;

      case 'lyrics_error':
        if (msg.trackId !== state.currentTrack?.id) break;
        state.lyrics = { error: msg.message || 'Текст недоступен' };
        renderLyrics();
        break;

      case 'audio_playing':
        state.isPlaying = true;
        if (msg.durationMs > 0) state.durationMs = msg.durationMs;
        if (msg.codecLabel) {
          state.lastCodecLabel = msg.codecLabel;
          const badge = $('codec-badge');
          badge.textContent = msg.codecLabel;
          badge.classList.toggle('hidden', !state.settings.showCodecBadge);
        }
        if (state.queueSource === 'wave' && state.currentTrack) {
          ipc('wave_feedback', {
            batchId: state.currentTrack?.waveBatchId || '',
            eventType: 'trackStarted',
            trackId: state.currentTrack.id,
          });
        }
        updatePlayerUI();
        break;

      case 'audio_paused':
        state.isPlaying = false;
        setWaveEnergy(0);
        updatePlayerUI();
        break;

      case 'audio_resumed':
        state.isPlaying = true;
        updatePlayerUI();
        break;

      case 'audio_progress':
        state.positionMs = msg.positionMs || 0;
        if (msg.durationMs > 0) state.durationMs = msg.durationMs;
        updateProgressUI();
        syncLyricHighlight();
        break;

      case 'audio_energy':
        setWaveEnergy(msg.value || 0);
        break;

      case 'audio_ended':
        playEnded = true;
        if (state.queueSource === 'wave' && msg.trackId) {
          ipc('wave_feedback', {
            batchId: state.currentTrack?.waveBatchId || '',
            eventType: 'trackFinished',
            trackId: msg.trackId,
            playedSecs: msg.playedSecs || 0,
          });
        }
        nextTrack(false);
        break;

      case 'audio_error':
        playEnded = true;
        showToast(msg.message || 'Ошибка воспроизведения');
        state.isPlaying = false;
        updatePlayerUI();
        break;

      case 'memory_stats':
        $('mem-stats-text').textContent = `ОЗУ процесса: ${msg.processMb.toFixed(1)} МБ · Кэш обложек: ${msg.coverCacheKb} КБ (${msg.coverCacheCount} шт.)`;
        break;

      case 'toast':
        showToast(msg.message);
        break;

      case 'logged_out':
        // Discard all account-specific DOM, timers and in-flight UI state.
        state.currentTrack = null;
        state.isPlaying = false;
        syncTrayState();
        window.location.reload();
        break;

      case 'window_hidden':
        document.body.classList.toggle('window-hidden', !!msg.hidden);
        if (!msg.hidden && state.view === 'wave' && state.settings.glowEnabled) {
          startWaveCanvas();
        }
        syncEnergyEnabled();
        break;

      case 'tray_toggle_play':
        togglePlayPause();
        break;

      case 'tray_next':
        nextTrack(true);
        break;

      case 'tray_prev':
        prevTrack();
        break;

      case 'tray_volume':
        if (typeof msg.volume === 'number') {
          state.volume = Math.max(0, Math.min(1, msg.volume));
          state.muted = false;
          state.settings.volume = state.volume;
          applyVolumeUI();
          lastTraySig = `${state.currentTrack ? state.currentTrack.title : ''}|${state.currentTrack ? artistsText(state.currentTrack.artists) : ''}|${state.isPlaying ? 1 : 0}|${Math.round(state.volume * 100)}|0`;
        }
        break;

      case 'tray_muted':
        state.muted = !!msg.muted;
        applyVolumeUI();
        lastTraySig = `${state.currentTrack ? state.currentTrack.title : ''}|${state.currentTrack ? artistsText(state.currentTrack.artists) : ''}|${state.isPlaying ? 1 : 0}|${Math.round(state.volume * 100)}|${state.muted ? 1 : 0}`;
        break;
    }
  };

  function bindEvents() {

    $('titlebar-drag').addEventListener('mousedown', (e) => {
      if (e.button === 0) {
        if (e.detail === 2) ipc('win_max');
        else ipc('win_drag');
      }
    });
    $('btn-win-min').addEventListener('click', () => ipc('win_min'));
    $('btn-win-max').addEventListener('click', () => ipc('win_max'));
    $('btn-win-close').addEventListener('click', () => ipc('win_close'));

    document.querySelectorAll('.resize-edge').forEach((el) => {
      el.addEventListener('mousedown', (e) => {
        if (e.button === 0) ipc('win_resize', { dir: el.dataset.dir });
      });
    });

    $('btn-auth-open').addEventListener('click', () => ipc('open_url', { url: state.auth.url }));
    $('btn-auth-copy').addEventListener('click', () => {
      if (!state.auth.code) return;
      if (navigator.clipboard) navigator.clipboard.writeText(state.auth.code).catch(() => {});
      ipc('copy_text', { text: state.auth.code });
      showToast('Код скопирован');
    });
    $('btn-auth-refresh').addEventListener('click', () => {
      $('auth-status-text').textContent = 'Запрашиваем новый код...';
      $('auth-dot').classList.remove('error');
      ipc('auth_start');
    });

    document.querySelectorAll('.nav-item').forEach((btn) => {
      btn.addEventListener('click', () => switchView(btn.dataset.view));
    });
    $('btn-open-settings').addEventListener('click', () => switchView('settings'));
    $('btn-detail-back').addEventListener('click', () => switchView(state.prevView || 'collection'));

    $('sidebar-playlists').addEventListener('click', (e) => {
      const btn = e.target.closest('.pl-nav-item');
      if (!btn) return;
      ipc('open_playlist', { uid: btn.dataset.uid, kind: btn.dataset.kind });
    });

    $('btn-wave-toggle').addEventListener('click', () => {
      if (state.queueSource === 'wave' && state.currentTrack) {
        togglePlayPause();
      } else {
        requestWave({ append: false, autoPlay: true });
      }
    });
    $('btn-wave-dislike').addEventListener('click', () => nextTrack(true));
    $('btn-wave-like').addEventListener('click', () => {
      if (state.currentTrack) toggleLike(state.currentTrack.id);
    });
    $('btn-wave-settings').addEventListener('click', () => setWaveModalOpen(true));
    $('btn-wave-modal-close').addEventListener('click', () => setWaveModalOpen(false));
    $('wave-modal').addEventListener('click', (e) => {
      if (e.target === $('wave-modal')) setWaveModalOpen(false);
    });

    document.querySelectorAll('[data-wave-key]').forEach((btn) => {
      btn.addEventListener('click', () => {
        const key = btn.dataset.waveKey;
        const val = btn.dataset.val;
        state.waveSettings[key] = val;
        renderWaveSettings();
        ipc('update_wave_settings', { settings: state.waveSettings });
        if (state.queueSource === 'wave') {
          requestWave({ append: false, autoPlay: state.isPlaying });
        }
      });
    });

    $('search-input').addEventListener('input', (e) => {
      const q = e.target.value;
      $('btn-search-clear').classList.toggle('hidden', !q);
      clearTimeout(searchDebounce);
      activeTracksViewMap.delete('search');
      if (!q.trim()) {
        state.searchResults = null;
        $('search-results').innerHTML = '<div class="empty-state">Начните вводить запрос для поиска в каталоге Яндекс Музыки</div>';
        return;
      }
      searchDebounce = setTimeout(() => ipc('search', { query: q }), 320);
    });
    $('btn-search-clear').addEventListener('click', () => {
      clearTimeout(searchDebounce);
      activeTracksViewMap.delete('search');
      $('search-input').value = '';
      $('btn-search-clear').classList.add('hidden');
      state.searchResults = null;
      $('search-results').innerHTML = '<div class="empty-state">Начните вводить запрос для поиска в каталоге Яндекс Музыки</div>';
      $('search-input').focus();
    });
    document.querySelectorAll('#search-tabs .tab').forEach((btn) => {
      btn.addEventListener('click', () => {
        state.searchTab = btn.dataset.tab;
        document.querySelectorAll('#search-tabs .tab').forEach((b) => b.classList.toggle('active', b === btn));
        renderSearch();
      });
    });

    $('likes-filter').addEventListener('input', (e) => {
      state.likesFilter = e.target.value;
      state.likesRenderCount = 80;
      renderLikes();
    });
    $('btn-likes-more').addEventListener('click', () => {
      state.likesRenderCount += 120;
      renderLikes();
    });
    $('btn-likes-play').addEventListener('click', () => {
      if (state.currentTrack && state.queueContextKey === 'likes') {
        togglePlayPause();
      } else if (state.likedTracks.length) {
        playTrackFromList(state.likedTracks, 0, 'list', 'likes');
      }
    });
    $('btn-likes-shuffle').addEventListener('click', () => {
      if (!state.likedTracks.length) return;
      state.shuffle = true;
      $('btn-shuffle').classList.add('active');
      playTrackFromList(state.likedTracks, Math.floor(Math.random() * state.likedTracks.length), 'list', 'likes');
    });

    document.querySelectorAll('#collection-tabs .tab').forEach((btn) => {
      btn.addEventListener('click', () => ensureCollectionTab(btn.dataset.ctab));
    });

    $('content').addEventListener('click', (e) => {
      const artLink = e.target.closest('[data-open-artist]');
      if (artLink) {
        e.stopPropagation();
        ipc('open_artist', { artistId: artLink.dataset.openArtist });
        return;
      }
      const addPlBtn = e.target.closest('[data-add-tid]');
      if (addPlBtn) {
        e.stopPropagation();
        openAddToPlaylistModal(addPlBtn.dataset.addTid, addPlBtn.dataset.addAid, addPlBtn.dataset.addTitle);
        return;
      }
      const rmPlBtn = e.target.closest('[data-rm-pl]');
      if (rmPlBtn) {
        e.stopPropagation();
        ipc('remove_track_from_playlist', {
          kind: rmPlBtn.dataset.rmPl,
          index: Number(rmPlBtn.dataset.rmIdx),
          trackId: rmPlBtn.dataset.rmTid,
          albumId: rmPlBtn.dataset.rmAid,
        });
        return;
      }
      const editPlBtn = e.target.closest('#btn-pl-edit');
      if (editPlBtn && state.detailSource) {
        openPlaylistModal('edit', state.detailSource);
        return;
      }
      const delPlBtn = e.target.closest('#btn-pl-delete');
      if (delPlBtn && state.detailSource) {
        if (delPlBtn.dataset.confirm === '1') {
          clearTimeout(deleteConfirmTimer);
          ipc('delete_playlist', { kind: state.detailSource.kind });
        } else {
          delPlBtn.dataset.confirm = '1';
          const span = delPlBtn.querySelector('span');
          if (span) span.textContent = 'Подтвердить?';
          clearTimeout(deleteConfirmTimer);
          deleteConfirmTimer = setTimeout(() => {
            if (delPlBtn.isConnected) {
              delPlBtn.dataset.confirm = '0';
              if (span) span.textContent = 'Удалить';
            }
          }, 3500);
        }
        return;
      }
      const likeBtn = e.target.closest('[data-like-id]');
      if (likeBtn) {
        e.stopPropagation();
        toggleLike(likeBtn.dataset.likeId);
        return;
      }
      const playDetail = e.target.closest('#btn-detail-play');
      if (playDetail) {
        if (state.detailContextKey && state.currentTrack && state.queueContextKey === state.detailContextKey) {
          togglePlayPause();
        } else if (state.detailTracks.length) {
          playTrackFromList(state.detailTracks, 0, 'list', state.detailContextKey);
        }
        return;
      }
      const trackRow = e.target.closest('.track-row');
      if (trackRow) {
        const list = activeTracksViewMap.get(trackRow.dataset.list);
        const idx = Number(trackRow.dataset.idx);
        if (list) playTrackFromList(list, idx, 'list', contextForList(trackRow.dataset.list));
        return;
      }
      const plCard = e.target.closest('[data-open-playlist]');
      if (plCard) {
        const [uid, kind] = plCard.dataset.openPlaylist.split(':');
        ipc('open_playlist', { uid, kind });
        return;
      }
      const albCard = e.target.closest('[data-open-album]');
      if (albCard) {
        ipc('open_album', { albumId: albCard.dataset.openAlbum });
      }
    });

    $('btn-sidebar-create-pl').addEventListener('click', () => openPlaylistModal('create'));
    $('btn-collection-create-pl').addEventListener('click', () => openPlaylistModal('create'));
    $('btn-pl-modal-close').addEventListener('click', () => $('playlist-modal').classList.add('hidden'));
    $('btn-pl-modal-cancel').addEventListener('click', () => $('playlist-modal').classList.add('hidden'));
    $('playlist-modal').addEventListener('click', (e) => {
      if (e.target === $('playlist-modal')) $('playlist-modal').classList.add('hidden');
    });
    document.querySelectorAll('#pl-visibility-seg .seg-btn').forEach((btn) => {
      btn.addEventListener('click', () => {
        plModalVis = btn.dataset.vis;
        document.querySelectorAll('#pl-visibility-seg .seg-btn').forEach((b) => b.classList.toggle('active', b === btn));
      });
    });
    $('btn-pl-modal-save').addEventListener('click', submitPlaylistModal);
    $('pl-input-title').addEventListener('keydown', (e) => {
      if (e.key === 'Enter') submitPlaylistModal();
    });

    $('btn-add-pl-close').addEventListener('click', () => $('add-pl-modal').classList.add('hidden'));
    $('add-pl-modal').addEventListener('click', (e) => {
      if (e.target === $('add-pl-modal')) $('add-pl-modal').classList.add('hidden');
    });
    $('add-pl-list').addEventListener('click', (e) => {
      const item = e.target.closest('[data-pick-kind]');
      if (!item || !addTrackTarget) return;
      ipc('add_track_to_playlist', {
        kind: item.dataset.pickKind,
        trackId: addTrackTarget.trackId,
        albumId: addTrackTarget.albumId,
      });
      $('add-pl-modal').classList.add('hidden');
      addTrackTarget = null;
    });

    $('player-artist').addEventListener('click', () => {
      const first = state.currentTrack && state.currentTrack.artists && state.currentTrack.artists[0];
      if (first && first.id) ipc('open_artist', { artistId: first.id });
    });

    $('btn-queue').addEventListener('click', () => setDrawer('queue'));
    $('btn-lyrics').addEventListener('click', () => setDrawer('lyrics'));
    $('btn-drawer-close').addEventListener('click', () => setDrawer(state.drawer));
    dom.drawerQueue.addEventListener('scroll', renderQueue, { passive: true });
    $('content').addEventListener('scroll', renderDetailWindow, { passive: true });
    const listResize = new ResizeObserver(() => {
      renderQueue();
      renderDetailWindow();
    });
    listResize.observe(dom.drawerQueue);
    listResize.observe($('content'));
    document.querySelectorAll('#drawer-tabs .tab').forEach((btn) => {
      btn.addEventListener('click', () => {
        state.drawer = null;
        setDrawer(btn.dataset.dtab);
      });
    });
    $('drawer-queue').addEventListener('click', (e) => {
      const item = e.target.closest('[data-queue-idx]');
      if (!item) return;
      state.queueIndex = Number(item.dataset.queueIdx);
      playCurrentQueueItem();
    });
    $('drawer-lyrics').addEventListener('click', (e) => {
      const line = e.target.closest('.lyric-line.synced');
      if (!line) return;
      ipc('seek', { positionMs: Number(line.dataset.ms) });
    });

    $('btn-play-pause').addEventListener('click', togglePlayPause);
    $('btn-next').addEventListener('click', () => nextTrack(true));
    $('btn-prev').addEventListener('click', prevTrack);
    $('btn-player-like').addEventListener('click', () => {
      if (state.currentTrack) toggleLike(state.currentTrack.id);
    });
    $('btn-shuffle').addEventListener('click', () => {
      state.shuffle = !state.shuffle;
      $('btn-shuffle').classList.toggle('active', state.shuffle);
    });
    $('btn-repeat').addEventListener('click', () => {
      const order = ['off', 'all', 'one'];
      state.repeat = order[(order.indexOf(state.repeat) + 1) % order.length];
      $('btn-repeat').classList.toggle('active', state.repeat !== 'off');
      showToast(
        state.repeat === 'off'
          ? 'Повтор выключен'
          : state.repeat === 'all'
          ? 'Повтор списка'
          : 'Повтор трека'
      );
    });

    function bindExactSlider(el, onInput, onCommit) {
      let dragging = false;
      const ratioFromEvent = (e) => {
        const rect = el.getBoundingClientRect();
        if (rect.width <= 0) return 0;
        return Math.max(0, Math.min(1, (e.clientX - rect.left) / rect.width));
      };
      el.addEventListener('pointerdown', (e) => {
        if (e.button !== 0) return;
        e.preventDefault();
        dragging = true;
        el.classList.add('dragging');
        el.setPointerCapture(e.pointerId);
        onInput(ratioFromEvent(e));
      });
      el.addEventListener('pointermove', (e) => {
        if (!dragging) return;
        onInput(ratioFromEvent(e));
      });
      const finish = (e) => {
        if (!dragging) return;
        dragging = false;
        el.classList.remove('dragging');
        if (onCommit) onCommit(ratioFromEvent(e));
      };
      el.addEventListener('pointerup', finish);
      el.addEventListener('pointercancel', finish);
    }

    bindExactSlider(
      $('seek-wrap'),
      (ratio) => {
        state.seeking = true;
        $('seek-fill').style.width = `${ratio * 100}%`;
        $('seek-wrap').setAttribute('aria-valuenow', String(Math.round(ratio * 100)));
        $('time-cur').textContent = fmtTime(state.durationMs * ratio);
      },
      (ratio) => {
        const target = Math.round(state.durationMs * ratio);
        state.seeking = false;
        ipc('seek', { positionMs: target });
      }
    );

    const volWrap = $('volume-wrap');
    bindExactSlider(
      volWrap,
      (ratio) => {
        state.volume = ratio;
        state.muted = false;
        applyVolumeUI();
        ipc('set_volume', { volume: state.volume });
      },
      () => {
        ipc('commit_volume');
        syncTrayState();
      }
    );
    volWrap.addEventListener(
      'wheel',
      (e) => {
        e.preventDefault();
        const step = e.deltaY < 0 ? 0.05 : -0.05;
        state.volume = Math.max(0, Math.min(1, state.volume + step));
        state.muted = false;
        applyVolumeUI();
        ipc('set_volume', { volume: state.volume });
        clearTimeout(volCommitTimer);
        volCommitTimer = setTimeout(() => ipc('commit_volume'), 300);
        syncTrayState();
      },
      { passive: false }
    );
    $('btn-mute').addEventListener('click', () => {
      state.muted = !state.muted;
      applyVolumeUI();
      ipc('set_muted', { muted: state.muted });
      syncTrayState();
    });

    document.querySelectorAll('[data-setting-seg]').forEach((group) => {
      group.addEventListener('click', (e) => {
        const btn = e.target.closest('.seg-btn');
        if (!btn) return;
        const key = group.dataset.settingSeg;
        const raw = btn.dataset.val;
        state.settings[key] =
          key === 'seekStepSecs' || key === 'coverCacheLimitMb' ? Number(raw) : raw;
        applySettingsUI();
        pushSettings();
      });
    });
    document.querySelectorAll('[data-setting-toggle]').forEach((sw) => {
      sw.addEventListener('click', () => {
        const key = sw.dataset.settingToggle;
        state.settings[key] = !state.settings[key];
        applySettingsUI();
        pushSettings();
      });
    });
    bindExactSlider(
      $('glow-intensity-wrap'),
      (ratio) => {
        const pct = Math.round((30 + ratio * 120) / 5) * 5;
        state.settings.glowIntensity = pct;
        $('glow-intensity-val').textContent = `${pct}%`;
        $('glow-intensity-fill').style.width = `${((pct - 30) / 120) * 100}%`;
        $('glow-intensity-wrap').setAttribute('aria-valuenow', String(pct));
      },
      () => pushSettings()
    );

    $('btn-refresh-mem').addEventListener('click', () => ipc('get_memory_stats'));
    $('btn-clear-cache').addEventListener('click', () => ipc('clear_cover_cache'));
    $('btn-reset-settings').addEventListener('click', () => ipc('reset_settings'));
    $('btn-logout').addEventListener('click', () => ipc('logout'));

    document.addEventListener('contextmenu', (e) => {
      if (!e.target.matches('input, textarea')) e.preventDefault();
    });

    document.addEventListener('keydown', (e) => {
      if (e.key === 'Escape') {
        setWaveModalOpen(false);
        $('playlist-modal').classList.add('hidden');
        $('add-pl-modal').classList.add('hidden');
        return;
      }
      const inInput = e.target.matches('input, textarea');
      if (e.ctrlKey && e.key.toLowerCase() === 'k') {
        e.preventDefault();
        switchView('search');
        return;
      }
      if (inInput) return;
      if (e.code === 'Space') {
        e.preventDefault();
        togglePlayPause();
      } else if (e.key === '/') {
        e.preventDefault();
        switchView('search');
      } else if (e.ctrlKey && e.key === 'ArrowRight') {
        e.preventDefault();
        nextTrack(true);
      } else if (e.ctrlKey && e.key === 'ArrowLeft') {
        e.preventDefault();
        prevTrack();
      } else if (e.key === 'ArrowRight') {
        const stepMs = (state.settings.seekStepSecs || 5) * 1000;
        ipc('seek', { positionMs: Math.min(state.durationMs, state.positionMs + stepMs) });
      } else if (e.key === 'ArrowLeft') {
        const stepMs = (state.settings.seekStepSecs || 5) * 1000;
        ipc('seek', { positionMs: Math.max(0, state.positionMs - stepMs) });
      } else if (e.key.toLowerCase() === 'm') {
        state.muted = !state.muted;
        applyVolumeUI();
        ipc('set_muted', { muted: state.muted });
        syncTrayState();
      } else if (e.ctrlKey && e.key.toLowerCase() === 'l' && state.currentTrack) {
        e.preventDefault();
        toggleLike(state.currentTrack.id);
      }
    });

    document.addEventListener('visibilitychange', () => {
      document.body.classList.toggle('window-hidden', document.hidden);
      if (!document.hidden && state.view === 'wave') startWaveCanvas();
      syncEnergyEnabled();
    });

    window.addEventListener('resize', () => {
      if (state.view === 'wave') updateWaveIndicators();
    });
    if (document.fonts && document.fonts.ready) {
      document.fonts.ready.then(() => {
        if (state.view === 'wave') updateWaveIndicators();
      });
    }
    const dock = $('wave-dock');
    if (dock && typeof ResizeObserver !== 'undefined') {
      new ResizeObserver(() => {
        if (state.view === 'wave') updateWaveIndicators();
      }).observe(dock);
    }
  }

  function openPlaylistModal(mode, detail = null) {
    plModalMode = mode;
    plModalKind = detail ? detail.kind : null;
    plModalVis = detail && detail.visibility === 'public' ? 'public' : 'private';
    $('playlist-modal-title').textContent = mode === 'edit' ? 'Редактировать плейлист' : 'Новый плейлист';
    $('btn-pl-modal-save').textContent = mode === 'edit' ? 'Сохранить' : 'Создать';
    $('pl-input-title').value = detail ? detail.title || '' : '';
    $('pl-input-desc').value = detail ? detail.description || '' : '';
    document.querySelectorAll('#pl-visibility-seg .seg-btn').forEach((b) => {
      b.classList.toggle('active', b.dataset.vis === plModalVis);
    });
    $('playlist-modal').classList.remove('hidden');
    setTimeout(() => $('pl-input-title').focus(), 40);
  }

  function submitPlaylistModal() {
    const title = $('pl-input-title').value.trim();
    const description = $('pl-input-desc').value.trim();
    if (!title) {
      showToast('Введите название плейлиста');
      $('pl-input-title').focus();
      return;
    }
    if (plModalMode === 'edit' && plModalKind) {
      ipc('update_playlist', { kind: plModalKind, title, visibility: plModalVis, description });
    } else {
      ipc('create_playlist', { title, visibility: plModalVis, description });
    }
    $('playlist-modal').classList.add('hidden');
  }

  function openAddToPlaylistModal(trackId, albumId, title) {
    addTrackTarget = { trackId, albumId };
    $('add-pl-track-name').textContent = title || 'Выберите плейлист';
    const uid = state.user ? String(state.user.uid) : '';
    const own = state.playlists.filter((p) => String(p.uid) === uid && String(p.kind) !== '3');
    const host = $('add-pl-list');
    if (!own.length) {
      host.innerHTML = '<div class="empty-state" style="padding:22px 10px">Сначала создайте свой плейлист</div>';
    } else {
      host.innerHTML = own
        .map(
          (p) => `<button class="add-pl-item" data-pick-kind="${esc(p.kind)}">
            <span class="add-pl-name">${esc(p.title)}</span>
            <span class="add-pl-count">${p.trackCount}</span>
          </button>`
        )
        .join('');
    }
    $('add-pl-modal').classList.remove('hidden');
  }

  bindEvents();
  ipc('app_ready');
})();
