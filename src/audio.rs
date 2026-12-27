use std::fs::{File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicU8, Ordering};
use std::sync::{mpsc, Arc, Condvar, Mutex};
use std::thread;
use std::time::{Duration, Instant};

#[cfg(windows)]
use std::os::windows::fs::OpenOptionsExt;

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use ringbuf::traits::{Consumer, Observer, Producer, Split};
use ringbuf::HeapRb;
use symphonia::core::audio::SampleBuffer;
use symphonia::core::codecs::{DecoderOptions, CODEC_TYPE_NULL};
use symphonia::core::errors::Error as SymphoniaError;
use symphonia::core::formats::{FormatOptions, SeekMode, SeekTo};
use symphonia::core::io::{MediaSource, MediaSourceStream};
use symphonia::core::meta::MetadataOptions;
use symphonia::core::probe::Hint;
use symphonia::core::units::Time;

const RING_SAMPLES: usize = 65_536;
const STREAM_MEM_LIMIT: usize = 512 * 1024;
const READER_BUF_SIZE: usize = 64 * 1024;
static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

#[cfg(windows)]
const FILE_ATTRIBUTE_TEMPORARY: u32 = 0x0000_0100;
#[cfg(windows)]
const FILE_FLAG_DELETE_ON_CLOSE: u32 = 0x0400_0000;

#[derive(Debug, Clone)]
pub enum AudioEvent {
    Playing {
        track_id: String,
        codec_label: String,
        duration_ms: u64,
    },
    Paused,
    Resumed,
    Progress {
        position_ms: u64,
        duration_ms: u64,
    },
    Energy(f32),
    Ended {
        track_id: String,
        played_secs: f64,
    },
    Error {
        track_id: String,
        message: String,
    },
}

fn create_temp_backing() -> Option<File> {
    let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let path = std::env::temp_dir().join(format!("volna-s-{}-{seq}.tmp", std::process::id()));
    let mut opts = OpenOptions::new();
    opts.read(true).write(true).create_new(true);
    #[cfg(windows)]
    opts.custom_flags(FILE_ATTRIBUTE_TEMPORARY | FILE_FLAG_DELETE_ON_CLOSE);
    opts.open(path).ok()
}

enum StreamStore {
    Memory(Vec<u8>),
    TempFile { file: File, len: u64 },
}

impl Default for StreamStore {
    fn default() -> Self {
        Self::Memory(Vec::new())
    }
}

impl StreamStore {
    fn len(&self) -> u64 {
        match self {
            Self::Memory(v) => v.len() as u64,
            Self::TempFile { len, .. } => *len,
        }
    }

    fn is_empty(&self) -> bool {
        self.len() == 0
    }

    fn push(&mut self, chunk: &[u8]) {
        if chunk.is_empty() {
            return;
        }
        match self {
            Self::Memory(v) => {
                if v.len() + chunk.len() > STREAM_MEM_LIMIT {
                    if let Some(mut file) = create_temp_backing() {
                        if file.write_all(v).is_ok() && file.write_all(chunk).is_ok() {
                            let len = (v.len() + chunk.len()) as u64;
                            *self = Self::TempFile { file, len };
                            return;
                        }
                    }
                }
                v.extend_from_slice(chunk);
            }
            Self::TempFile { file, len } => {
                if file.seek(SeekFrom::Start(*len)).is_ok() && file.write_all(chunk).is_ok() {
                    *len += chunk.len() as u64;
                }
            }
        }
    }

    fn read_at(&mut self, pos: u64, dst: &mut [u8]) -> std::io::Result<usize> {
        match self {
            Self::Memory(v) => {
                let p = pos as usize;
                if p >= v.len() {
                    return Ok(0);
                }
                let avail = &v[p..];
                let n = avail.len().min(dst.len());
                dst[..n].copy_from_slice(&avail[..n]);
                Ok(n)
            }
            Self::TempFile { file, len } => {
                if pos >= *len {
                    return Ok(0);
                }
                file.seek(SeekFrom::Start(pos))?;
                let max_n = (*len - pos).min(dst.len() as u64) as usize;
                file.read(&mut dst[..max_n])
            }
        }
    }

    fn release(&mut self) {
        *self = Self::Memory(Vec::new());
    }
}

#[derive(Default)]
pub struct StreamBuffer {
    store: StreamStore,
    pub total_len: Option<u64>,
    pub finished: bool,
    pub failed: Option<String>,
}

#[derive(Clone)]
pub struct ProgressiveStream {
    inner: Arc<(Mutex<StreamBuffer>, Condvar)>,
    cancel: Arc<AtomicBool>,
}

impl ProgressiveStream {
    pub fn new(total_len_hint: Option<u64>) -> Self {
        let mut buf = StreamBuffer::default();
        buf.total_len = total_len_hint;

        if let Some(len) = total_len_hint {
            buf.store = StreamStore::Memory(Vec::with_capacity((len as usize).min(64 * 1024)));
        }
        Self {
            inner: Arc::new((Mutex::new(buf), Condvar::new())),
            cancel: Arc::new(AtomicBool::new(false)),
        }
    }

    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Relaxed);
        let (lock, cvar) = &*self.inner;
        let mut g = lock.lock().unwrap();
        g.finished = true;
        g.store.release();
        cvar.notify_all();
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }

    pub fn set_total_len(&self, len: Option<u64>) {
        let (lock, cvar) = &*self.inner;
        let mut g = lock.lock().unwrap();
        if len.is_some() {
            g.total_len = len;
        }
        cvar.notify_all();
    }

    pub fn push_chunk(&self, chunk: &[u8]) {
        if self.is_cancelled() {
            return;
        }
        let (lock, cvar) = &*self.inner;
        let mut g = lock.lock().unwrap();
        if self.is_cancelled() {
            return;
        }
        g.store.push(chunk);
        cvar.notify_all();
    }

    pub fn finish(&self) {
        let (lock, cvar) = &*self.inner;
        let mut g = lock.lock().unwrap();
        g.total_len = Some(g.store.len());
        g.finished = true;
        cvar.notify_all();
    }

    pub fn fail(&self, msg: String) {
        let (lock, cvar) = &*self.inner;
        let mut g = lock.lock().unwrap();
        g.failed = Some(msg);
        g.finished = true;
        cvar.notify_all();
    }

    pub fn wait_initial(&self, min_bytes: usize, timeout: Duration) -> Result<(), String> {
        let (lock, cvar) = &*self.inner;
        let mut g = lock.lock().unwrap();
        let deadline = Instant::now() + timeout;
        while (g.store.len() as usize) < min_bytes && !g.finished && !self.is_cancelled() {
            let now = Instant::now();
            if now >= deadline {
                break;
            }
            let (ng, _) = cvar.wait_timeout(g, deadline - now).unwrap();
            g = ng;
        }
        if let Some(err) = &g.failed {
            if g.store.is_empty() {
                return Err(err.clone());
            }
        }
        Ok(())
    }

    pub fn reader(&self) -> ProgressiveReader {
        ProgressiveReader {
            stream: self.clone(),
            pos: 0,
            rbuf: vec![0u8; READER_BUF_SIZE].into_boxed_slice(),
            rbuf_start: 0,
            rbuf_len: 0,
        }
    }
}

pub struct ProgressiveReader {
    stream: ProgressiveStream,
    pos: u64,
    rbuf: Box<[u8]>,
    rbuf_start: u64,
    rbuf_len: usize,
}

impl Read for ProgressiveReader {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if self.stream.is_cancelled() {
            return Ok(0);
        }

        let buf_end = self.rbuf_start + self.rbuf_len as u64;
        if self.pos >= self.rbuf_start && self.pos < buf_end {
            let off = (self.pos - self.rbuf_start) as usize;
            let n = (self.rbuf_len - off).min(buf.len());
            buf[..n].copy_from_slice(&self.rbuf[off..off + n]);
            self.pos += n as u64;
            return Ok(n);
        }

        let (lock, cvar) = &*self.stream.inner;
        let mut g = lock.lock().unwrap();
        loop {
            if self.stream.is_cancelled() {
                return Ok(0);
            }
            let avail_len = g.store.len();
            if self.pos < avail_len {
                let n = g.store.read_at(self.pos, &mut self.rbuf)?;
                if n > 0 {
                    self.rbuf_start = self.pos;
                    self.rbuf_len = n;
                    let take = n.min(buf.len());
                    buf[..take].copy_from_slice(&self.rbuf[..take]);
                    self.pos += take as u64;
                    return Ok(take);
                }
            }
            if g.finished {
                if let Some(ref err) = g.failed {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::UnexpectedEof,
                        err.clone(),
                    ));
                }
                return Ok(0);
            }
            g = cvar.wait(g).unwrap();
        }
    }
}

impl Seek for ProgressiveReader {
    fn seek(&mut self, pos: SeekFrom) -> std::io::Result<u64> {
        let (lock, cvar) = &*self.stream.inner;
        let mut g = lock.lock().unwrap();
        let target = match pos {
            SeekFrom::Start(n) => n as i64,
            SeekFrom::Current(delta) => self.pos as i64 + delta,
            SeekFrom::End(delta) => {
                while !g.finished && g.total_len.is_none() && !self.stream.is_cancelled() {
                    g = cvar.wait(g).unwrap();
                }
                let len = g.total_len.unwrap_or_else(|| g.store.len()) as i64;
                len + delta
            }
        };
        if target < 0 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "Negative seek position",
            ));
        }
        let target_u = target as u64;

        if g.finished {
            let max_len = g.store.len();
            self.pos = target_u.min(max_len);
        } else {
            self.pos = target_u;
        }
        Ok(self.pos)
    }
}

impl MediaSource for ProgressiveReader {
    fn is_seekable(&self) -> bool {
        let g = self.stream.inner.0.lock().unwrap();
        g.total_len.is_some() || g.finished
    }

    fn byte_len(&self) -> Option<u64> {
        let g = self.stream.inner.0.lock().unwrap();
        g.total_len
    }
}

enum Command {
    Play {
        track_id: String,
        codec_label: String,
        duration_hint_ms: u64,
        stream: ProgressiveStream,
        generation: u64,
    },
    Pause,
    Resume,
    Stop,
    Seek(u64),
    Shutdown,
}

#[derive(Clone)]
pub struct AudioEngine {
    tx: mpsc::Sender<Command>,
    volume_bits: Arc<AtomicU32>,
    muted: Arc<AtomicBool>,
    eq_mode: Arc<AtomicU8>,
    limiter_enabled: Arc<AtomicBool>,
    energy_enabled: Arc<AtomicBool>,
    ui_visible: Arc<AtomicBool>,
    generation: Arc<AtomicU64>,
}

impl AudioEngine {
    pub fn new(
        initial_volume: f32,
        initial_eq: u8,
        initial_limiter: bool,
        emit: Arc<dyn Fn(AudioEvent) + Send + Sync>,
    ) -> Self {
        let (tx, rx) = mpsc::channel::<Command>();
        let volume_bits = Arc::new(AtomicU32::new(initial_volume.clamp(0.0, 1.0).to_bits()));
        let muted = Arc::new(AtomicBool::new(false));
        let eq_mode = Arc::new(AtomicU8::new(initial_eq));
        let limiter_enabled = Arc::new(AtomicBool::new(initial_limiter));
        let energy_enabled = Arc::new(AtomicBool::new(true));
        let ui_visible = Arc::new(AtomicBool::new(true));
        let paused = Arc::new(AtomicBool::new(false));
        let generation = Arc::new(AtomicU64::new(0));
        let position_ms = Arc::new(AtomicU64::new(0));

        let vol_c = volume_bits.clone();
        let mute_c = muted.clone();
        let eq_c = eq_mode.clone();
        let lim_c = limiter_enabled.clone();
        let en_c = energy_enabled.clone();
        let vis_c = ui_visible.clone();
        let pause_c = paused;
        let gen_c = generation.clone();
        let pos_c = position_ms;

        thread::Builder::new()
            .name("volna-audio".to_string())
            .stack_size(512 * 1024)
            .spawn(move || {
                audio_thread_main(rx, vol_c, mute_c, eq_c, lim_c, en_c, vis_c, pause_c, gen_c, pos_c, emit);
            })
            .expect("spawn audio thread");

        Self {
            tx,
            volume_bits,
            muted,
            eq_mode,
            limiter_enabled,
            energy_enabled,
            ui_visible,
            generation,
        }
    }

    pub fn set_eq_mode(&self, mode: u8) {
        self.eq_mode.store(mode, Ordering::Relaxed);
    }

    pub fn set_limiter(&self, enabled: bool) {
        self.limiter_enabled.store(enabled, Ordering::Relaxed);
    }

    pub fn set_energy_enabled(&self, enabled: bool) {
        self.energy_enabled.store(enabled, Ordering::Relaxed);
    }

    pub fn set_ui_visible(&self, visible: bool) {
        self.ui_visible.store(visible, Ordering::Relaxed);
    }

    pub fn next_generation(&self) -> u64 {
        self.generation.fetch_add(1, Ordering::SeqCst) + 1
    }

    pub fn play_stream(
        &self,
        track_id: String,
        codec_label: String,
        duration_hint_ms: u64,
        stream: ProgressiveStream,
        generation: u64,
    ) {
        let _ = self.tx.send(Command::Play {
            track_id,
            codec_label,
            duration_hint_ms,
            stream,
            generation,
        });
    }

    pub fn pause(&self) {
        let _ = self.tx.send(Command::Pause);
    }

    pub fn resume(&self) {
        let _ = self.tx.send(Command::Resume);
    }

    pub fn stop(&self) {
        self.generation.fetch_add(1, Ordering::SeqCst);
        let _ = self.tx.send(Command::Stop);
    }

    pub fn seek(&self, ms: u64) {
        let _ = self.tx.send(Command::Seek(ms));
    }

    pub fn set_volume(&self, vol: f32) {
        self.volume_bits
            .store(vol.clamp(0.0, 1.0).to_bits(), Ordering::Relaxed);
    }

    pub fn set_muted(&self, mute: bool) {
        self.muted.store(mute, Ordering::Relaxed);
    }
}

impl Drop for AudioEngine {
    fn drop(&mut self) {
        let _ = self.tx.send(Command::Shutdown);
    }
}

fn build_cpal_output(
    mut cons: ringbuf::HeapCons<f32>,
    volume_bits: Arc<AtomicU32>,
    muted: Arc<AtomicBool>,
    paused: Arc<AtomicBool>,
    flush: Arc<AtomicBool>,
) -> Option<(cpal::Stream, u32)> {
    let host = cpal::default_host();
    let device = host.default_output_device()?;
    let supported = device.default_output_config().ok()?;
    let out_rate = supported.sample_rate().0;
    let out_channels = supported.channels() as usize;
    let sample_format = supported.sample_format();
    let config: cpal::StreamConfig = supported.into();

    let err_fn = |err| {
        let _ = err;
    };

    let stream = match sample_format {
        cpal::SampleFormat::F32 => device
            .build_output_stream(
                &config,
                move |data: &mut [f32], _| {
                    fill_f32(data, out_channels, &mut cons, &volume_bits, &muted, &paused, &flush);
                },
                err_fn,
                None,
            )
            .ok()?,
        cpal::SampleFormat::I16 => device
            .build_output_stream(
                &config,
                move |data: &mut [i16], _| {
                    fill_i16(data, out_channels, &mut cons, &volume_bits, &muted, &paused, &flush);
                },
                err_fn,
                None,
            )
            .ok()?,
        cpal::SampleFormat::U16 => device
            .build_output_stream(
                &config,
                move |data: &mut [u16], _| {
                    fill_u16(data, out_channels, &mut cons, &volume_bits, &muted, &paused, &flush);
                },
                err_fn,
                None,
            )
            .ok()?,
        _ => return None,
    };

    stream.play().ok()?;
    Some((stream, out_rate))
}

#[inline]
fn soft_limit(x: f32) -> f32 {
    let ax = x.abs();
    if ax <= 0.85 {
        x
    } else {
        let compressed = 0.85 + 0.15 * ((ax - 0.85) / 0.15).tanh();
        compressed.copysign(x)
    }
}

#[inline]
fn next_gain(volume_bits: &AtomicU32, muted: &AtomicBool, paused: &AtomicBool) -> Option<f32> {
    if paused.load(Ordering::Relaxed) {
        return None;
    }
    if muted.load(Ordering::Relaxed) {
        return Some(0.0);
    }
    let v = f32::from_bits(volume_bits.load(Ordering::Relaxed));
    Some(v * v)
}

fn fill_f32(
    data: &mut [f32],
    out_channels: usize,
    cons: &mut ringbuf::HeapCons<f32>,
    volume_bits: &AtomicU32,
    muted: &AtomicBool,
    paused: &AtomicBool,
    flush: &AtomicBool,
) {
    if flush.swap(false, Ordering::AcqRel) {
        let avail = cons.occupied_len();
        cons.skip(avail);
    }
    let Some(gain) = next_gain(volume_bits, muted, paused) else {
        data.fill(0.0);
        return;
    };
    for frame in data.chunks_mut(out_channels.max(1)) {
        let l = cons.try_pop().unwrap_or(0.0) * gain;
        let r = cons.try_pop().unwrap_or(0.0) * gain;
        if out_channels == 1 {
            frame[0] = (l + r) * 0.5;
        } else {
            frame[0] = l;
            frame[1] = r;
            for ch in frame.iter_mut().skip(2) {
                *ch = 0.0;
            }
        }
    }
}

fn fill_i16(
    data: &mut [i16],
    out_channels: usize,
    cons: &mut ringbuf::HeapCons<f32>,
    volume_bits: &AtomicU32,
    muted: &AtomicBool,
    paused: &AtomicBool,
    flush: &AtomicBool,
) {
    if flush.swap(false, Ordering::AcqRel) {
        let avail = cons.occupied_len();
        cons.skip(avail);
    }
    let Some(gain) = next_gain(volume_bits, muted, paused) else {
        data.fill(0);
        return;
    };
    for frame in data.chunks_mut(out_channels.max(1)) {
        let l = (cons.try_pop().unwrap_or(0.0) * gain).clamp(-1.0, 1.0);
        let r = (cons.try_pop().unwrap_or(0.0) * gain).clamp(-1.0, 1.0);
        if out_channels == 1 {
            frame[0] = ((l + r) * 0.5 * 32767.0) as i16;
        } else {
            frame[0] = (l * 32767.0) as i16;
            frame[1] = (r * 32767.0) as i16;
            for ch in frame.iter_mut().skip(2) {
                *ch = 0;
            }
        }
    }
}

fn fill_u16(
    data: &mut [u16],
    out_channels: usize,
    cons: &mut ringbuf::HeapCons<f32>,
    volume_bits: &AtomicU32,
    muted: &AtomicBool,
    paused: &AtomicBool,
    flush: &AtomicBool,
) {
    if flush.swap(false, Ordering::AcqRel) {
        let avail = cons.occupied_len();
        cons.skip(avail);
    }
    let Some(gain) = next_gain(volume_bits, muted, paused) else {
        data.fill(32768);
        return;
    };
    for frame in data.chunks_mut(out_channels.max(1)) {
        let l = (cons.try_pop().unwrap_or(0.0) * gain).clamp(-1.0, 1.0);
        let r = (cons.try_pop().unwrap_or(0.0) * gain).clamp(-1.0, 1.0);
        if out_channels == 1 {
            frame[0] = ((((l + r) * 0.5) + 1.0) * 32767.5) as u16;
        } else {
            frame[0] = ((l + 1.0) * 32767.5) as u16;
            frame[1] = ((r + 1.0) * 32767.5) as u16;
            for ch in frame.iter_mut().skip(2) {
                *ch = 32768;
            }
        }
    }
}

struct ActiveDecoder {
    track_id: String,
    duration_ms: u64,
    stream: ProgressiveStream,
    format: Box<dyn symphonia::core::formats::FormatReader>,
    decoder: Box<dyn symphonia::core::codecs::Decoder>,
    sym_track_id: u32,
    in_rate: u32,
    in_channels: usize,
    out_rate: u32,
    sample_buf: Option<SampleBuffer<f32>>,
    stereo_in: Vec<f32>,
    stereo_queue: Vec<f32>,
    queue_pos: usize,
    resample_phase: f64,
    prev_l: f32,
    prev_r: f32,
    lp_l: f32,
    lp_r: f32,
    played_frames: u64,
    base_position_ms: u64,
    started_at: Instant,
    energy_smooth: f32,
    last_energy_sent: f32,
    last_progress_sent: u64,
    last_progress: Instant,
    last_energy: Instant,
}

fn audio_thread_main(
    rx: mpsc::Receiver<Command>,
    volume_bits: Arc<AtomicU32>,
    muted: Arc<AtomicBool>,
    eq_mode: Arc<AtomicU8>,
    limiter_enabled: Arc<AtomicBool>,
    energy_enabled: Arc<AtomicBool>,
    ui_visible: Arc<AtomicBool>,
    paused: Arc<AtomicBool>,
    generation: Arc<AtomicU64>,
    position_ms: Arc<AtomicU64>,
    emit: Arc<dyn Fn(AudioEvent) + Send + Sync>,
) {
    let rb = HeapRb::<f32>::new(RING_SAMPLES);
    let (mut prod, cons) = rb.split();
    let flush = Arc::new(AtomicBool::new(false));

    let output = build_cpal_output(cons, volume_bits, muted, paused.clone(), flush.clone());
    let (_cpal_stream, out_rate) = match output {
        Some((s, r)) => (Some(s), r),
        None => (None, 48_000),
    };

    let mut active: Option<ActiveDecoder> = None;
    let mut eof_draining: Option<(String, f64)> = None;
    let mut pending_cmds: Vec<Command> = Vec::with_capacity(8);

    loop {

        let block_wait = active.is_none() || paused.load(Ordering::Relaxed);
        let first_cmd = if block_wait {
            match rx.recv() {
                Ok(c) => Some(c),
                Err(_) => break,
            }
        } else {
            rx.try_recv().ok()
        };

        pending_cmds.clear();
        if let Some(c) = first_cmd {
            pending_cmds.push(c);
            while let Ok(more) = rx.try_recv() {
                pending_cmds.push(more);
            }
        }

        let mut should_exit = false;
        for cmd in pending_cmds.drain(..) {
            match cmd {
                Command::Shutdown => {
                    if let Some(a) = active.take() {
                        a.stream.cancel();
                    }
                    should_exit = true;
                    break;
                }
                Command::Stop => {
                    if let Some(a) = active.take() {
                        a.stream.cancel();
                    }
                    eof_draining = None;
                    flush.store(true, Ordering::Release);
                    paused.store(false, Ordering::Relaxed);
                    position_ms.store(0, Ordering::Relaxed);
                    emit(AudioEvent::Energy(0.0));
                }
                Command::Pause => {
                    if let Some(ref mut a) = active {
                        paused.store(true, Ordering::Relaxed);
                        a.last_energy_sent = 0.0;
                        emit(AudioEvent::Paused);
                        emit(AudioEvent::Energy(0.0));
                    }
                }
                Command::Resume => {
                    if active.is_some() {
                        paused.store(false, Ordering::Relaxed);
                        emit(AudioEvent::Resumed);
                    }
                }
                Command::Seek(target_ms) => {
                    if let Some(ref mut a) = active {
                        let clamped = target_ms.min(a.duration_ms.max(target_ms));
                        let secs = clamped as f64 / 1000.0;
                        let seek_to = SeekTo::Time {
                            time: Time::from(secs),
                            track_id: Some(a.sym_track_id),
                        };
                        if a.format.seek(SeekMode::Coarse, seek_to).is_ok() {
                            a.decoder.reset();
                            a.stereo_queue.clear();
                            a.queue_pos = 0;
                            a.resample_phase = 0.0;
                            a.base_position_ms = clamped;
                            a.played_frames = 0;
                            a.last_progress_sent = clamped;
                            flush.store(true, Ordering::Release);
                            position_ms.store(clamped, Ordering::Relaxed);
                            emit(AudioEvent::Progress {
                                position_ms: clamped,
                                duration_ms: a.duration_ms,
                            });
                        }
                    }
                }
                Command::Play {
                    track_id,
                    codec_label,
                    duration_hint_ms,
                    stream,
                    generation: req_gen,
                } => {
                    if let Some(old) = active.take() {
                        old.stream.cancel();
                    }
                    eof_draining = None;
                    flush.store(true, Ordering::Release);
                    paused.store(false, Ordering::Relaxed);
                    position_ms.store(0, Ordering::Relaxed);

                    if req_gen != generation.load(Ordering::SeqCst) {
                        stream.cancel();
                        continue;
                    }

                    if let Err(e) = stream.wait_initial(64 * 1024, Duration::from_secs(12)) {
                        emit(AudioEvent::Error {
                            track_id,
                            message: e,
                        });
                        continue;
                    }
                    if req_gen != generation.load(Ordering::SeqCst) {
                        stream.cancel();
                        continue;
                    }

                    let mut hint = Hint::new();
                    let lower = codec_label.to_ascii_lowercase();
                    if lower.contains("flac") {
                        hint.with_extension("flac");
                    } else if lower.contains("aac") {
                        hint.with_extension("m4a");
                    } else {
                        hint.with_extension("mp3");
                    }

                    let mss = MediaSourceStream::new(Box::new(stream.reader()), Default::default());
                    let probed = match symphonia::default::get_probe().format(
                        &hint,
                        mss,
                        &FormatOptions {
                            enable_gapless: true,
                            ..Default::default()
                        },
                        &MetadataOptions::default(),
                    ) {
                        Ok(p) => p,
                        Err(e) => {
                            stream.cancel();
                            emit(AudioEvent::Error {
                                track_id,
                                message: format!("Не удалось открыть аудиопоток: {e}"),
                            });
                            continue;
                        }
                    };

                    let format = probed.format;
                    let track = match format
                        .tracks()
                        .iter()
                        .find(|t| t.codec_params.codec != CODEC_TYPE_NULL)
                    {
                        Some(t) => t,
                        None => {
                            stream.cancel();
                            emit(AudioEvent::Error {
                                track_id,
                                message: "Аудиодорожка не найдена".to_string(),
                            });
                            continue;
                        }
                    };

                    let sym_track_id = track.id;
                    let codec_params = track.codec_params.clone();
                    let in_rate = codec_params.sample_rate.unwrap_or(44_100);
                    let in_channels = codec_params.channels.map(|c| c.count()).unwrap_or(2);
                    let probed_duration_ms = codec_params
                        .n_frames
                        .zip(codec_params.sample_rate)
                        .map(|(n, r)| n * 1000 / r as u64)
                        .unwrap_or(0);
                    let duration_ms = if duration_hint_ms > 0 {
                        duration_hint_ms
                    } else {
                        probed_duration_ms
                    };

                    let decoder = match symphonia::default::get_codecs()
                        .make(&codec_params, &DecoderOptions::default())
                    {
                        Ok(d) => d,
                        Err(e) => {
                            stream.cancel();
                            emit(AudioEvent::Error {
                                track_id,
                                message: format!("Кодек не поддерживается: {e}"),
                            });
                            continue;
                        }
                    };

                    emit(AudioEvent::Playing {
                        track_id: track_id.clone(),
                        codec_label,
                        duration_ms,
                    });

                    active = Some(ActiveDecoder {
                        track_id,
                        duration_ms,
                        stream,
                        format,
                        decoder,
                        sym_track_id,
                        in_rate,
                        in_channels,
                        out_rate,
                        sample_buf: None,
                        stereo_in: Vec::with_capacity(4096),
                        stereo_queue: Vec::with_capacity(8192),
                        queue_pos: 0,
                        resample_phase: 0.0,
                        prev_l: 0.0,
                        prev_r: 0.0,
                        lp_l: 0.0,
                        lp_r: 0.0,
                        played_frames: 0,
                        base_position_ms: 0,
                        started_at: Instant::now(),
                        energy_smooth: 0.0,
                        last_energy_sent: -1.0,
                        last_progress_sent: u64::MAX,
                        last_progress: Instant::now(),
                        last_energy: Instant::now(),
                    });
                }
            }
        }

        if should_exit {
            break;
        }

        if paused.load(Ordering::Relaxed) {
            continue;
        }

        let mut finished_event: Option<(String, f64)> = None;

        if let Some(ref mut a) = active {

            let free = prod.vacant_len();
            if free >= 2 && a.queue_pos < a.stereo_queue.len() {
                let avail = a.stereo_queue.len() - a.queue_pos;
                let to_push = (avail.min(free)) & !1;
                if to_push > 0 {
                    let pushed = prod.push_slice(&a.stereo_queue[a.queue_pos..a.queue_pos + to_push]);
                    a.queue_pos += pushed;
                    a.played_frames += (pushed / 2) as u64;
                }
                if a.queue_pos >= a.stereo_queue.len() {
                    a.stereo_queue.clear();
                    a.queue_pos = 0;
                }
            }

            if eof_draining.is_none()
                && a.queue_pos >= a.stereo_queue.len()
                && prod.vacant_len() >= 4096
            {
                match a.format.next_packet() {
                    Ok(packet) => {
                        if packet.track_id() != a.sym_track_id {
                            continue;
                        }
                        match a.decoder.decode(&packet) {
                            Ok(audio_buf) => {
                                let spec = *audio_buf.spec();
                                let frames = audio_buf.frames();
                                if frames == 0 {
                                    continue;
                                }
                                a.in_rate = spec.rate;
                                a.in_channels = spec.channels.count().max(1);

                                let buf = a.sample_buf.get_or_insert_with(|| {
                                    SampleBuffer::<f32>::new(audio_buf.capacity() as u64, spec)
                                });
                                buf.copy_interleaved_ref(audio_buf);
                                let raw = buf.samples();

                                let ch = a.in_channels;
                                let eq = eq_mode.load(Ordering::Relaxed);
                                let use_lim = limiter_enabled.load(Ordering::Relaxed);
                                let need_energy = ui_visible.load(Ordering::Relaxed)
                                    && energy_enabled.load(Ordering::Relaxed);
                                let mut sum_sq = 0.0f32;
                                let mut count = 0usize;
                                a.stereo_in.clear();
                                let needed = frames * 2;
                                if a.stereo_in.capacity() < needed {
                                    a.stereo_in.reserve(needed - a.stereo_in.capacity());
                                }
                                for frame in raw.chunks_exact(ch) {
                                    let (mut l, mut r) = if ch == 1 {
                                        (frame[0], frame[0])
                                    } else {
                                        (frame[0], frame[1])
                                    };
                                    if eq != 0 {
                                        a.lp_l += 0.045 * (l - a.lp_l);
                                        a.lp_r += 0.045 * (r - a.lp_r);
                                        if eq == 1 {
                                            l = (l + a.lp_l * 0.44) * 0.84;
                                            r = (r + a.lp_r * 0.44) * 0.84;
                                        } else {
                                            l = (l - a.lp_l * 0.30) * 1.04;
                                            r = (r - a.lp_r * 0.30) * 1.04;
                                        }
                                    }
                                    if use_lim {
                                        l = soft_limit(l);
                                        r = soft_limit(r);
                                    }
                                    a.stereo_in.push(l);
                                    a.stereo_in.push(r);
                                    if need_energy && count % 4 == 0 {
                                        sum_sq += (l * l + r * r) * 0.5;
                                    }
                                    count += 1;
                                }
                                if need_energy {
                                    let denom = (count / 4).max(1) as f32;
                                    let rms = (sum_sq / denom).sqrt().clamp(0.0, 1.0);
                                    let alpha = if rms > a.energy_smooth { 0.35 } else { 0.14 };
                                    a.energy_smooth = a.energy_smooth * (1.0 - alpha) + rms * alpha;
                                }

                                a.stereo_queue.clear();
                                a.queue_pos = 0;
                                if a.in_rate == a.out_rate || a.in_rate == 0 {
                                    std::mem::swap(&mut a.stereo_queue, &mut a.stereo_in);
                                } else {
                                    let step = a.in_rate as f64 / a.out_rate as f64;
                                    let in_frames = a.stereo_in.len() / 2;
                                    let mut pos = a.resample_phase;
                                    while pos < in_frames as f64 {
                                        let idx = pos.floor() as usize;
                                        let frac = (pos - idx as f64) as f32;
                                        let (l0, r0) = if idx == 0 {
                                            (a.prev_l, a.prev_r)
                                        } else {
                                            (a.stereo_in[(idx - 1) * 2], a.stereo_in[(idx - 1) * 2 + 1])
                                        };
                                        let (l1, r1) = (a.stereo_in[idx * 2], a.stereo_in[idx * 2 + 1]);
                                        a.stereo_queue.push(l0 + (l1 - l0) * frac);
                                        a.stereo_queue.push(r0 + (r1 - r0) * frac);
                                        pos += step;
                                    }
                                    a.resample_phase = pos - in_frames as f64;
                                    if in_frames > 0 {
                                        a.prev_l = a.stereo_in[(in_frames - 1) * 2];
                                        a.prev_r = a.stereo_in[(in_frames - 1) * 2 + 1];
                                    }
                                }
                            }
                            Err(SymphoniaError::DecodeError(_)) => {

                            }
                            Err(_) => {
                                let played = a.started_at.elapsed().as_secs_f64();
                                eof_draining = Some((a.track_id.clone(), played));
                            }
                        }
                    }
                    Err(SymphoniaError::IoError(ref e))
                        if e.kind() == std::io::ErrorKind::UnexpectedEof =>
                    {
                        let played = a.started_at.elapsed().as_secs_f64();
                        eof_draining = Some((a.track_id.clone(), played));
                    }
                    Err(SymphoniaError::ResetRequired) => {
                        a.decoder.reset();
                    }
                    Err(_) => {
                        let played = a.started_at.elapsed().as_secs_f64();
                        eof_draining = Some((a.track_id.clone(), played));
                    }
                }
            } else {

                thread::sleep(Duration::from_millis(24));
            }

            if eof_draining.is_some()
                && a.queue_pos >= a.stereo_queue.len()
                && prod.vacant_len() >= RING_SAMPLES.saturating_sub(1024)
            {
                finished_event = eof_draining.take();
            }

            let now = Instant::now();
            let is_vis = ui_visible.load(Ordering::Relaxed);
            if now.duration_since(a.last_progress) >= Duration::from_millis(333) {
                a.last_progress = now;
                let ring_buffered_ms =
                    (RING_SAMPLES.saturating_sub(prod.vacant_len()) / 2) as u64 * 1000
                        / a.out_rate.max(1) as u64;
                let pushed_ms = a.played_frames * 1000 / a.out_rate.max(1) as u64;
                let cur_ms = a.base_position_ms + pushed_ms.saturating_sub(ring_buffered_ms);
                let clamped = if a.duration_ms > 0 {
                    cur_ms.min(a.duration_ms)
                } else {
                    cur_ms
                };
                position_ms.store(clamped, Ordering::Relaxed);
                if is_vis && clamped != a.last_progress_sent {
                    a.last_progress_sent = clamped;
                    emit(AudioEvent::Progress {
                        position_ms: clamped,
                        duration_ms: a.duration_ms,
                    });
                }
            }
            if is_vis
                && energy_enabled.load(Ordering::Relaxed)
                && now.duration_since(a.last_energy) >= Duration::from_millis(66)
            {
                a.last_energy = now;
                let val = if a.energy_smooth < 0.003 {
                    0.0
                } else {
                    a.energy_smooth
                };
                if (val - a.last_energy_sent).abs() >= 0.004
                    || (val == 0.0 && a.last_energy_sent != 0.0)
                {
                    a.last_energy_sent = val;
                    emit(AudioEvent::Energy(val));
                }
            }
        }

        if let Some((track_id, played_secs)) = finished_event {
            if let Some(a) = active.take() {
                a.stream.cancel();
            }
            emit(AudioEvent::Energy(0.0));
            emit(AudioEvent::Ended {
                track_id,
                played_secs,
            });
        }
    }
}
