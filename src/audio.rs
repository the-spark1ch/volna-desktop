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

fn create_temp_backing() -> std::io::Result<File> {
    let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let path = std::env::temp_dir().join(format!("volna-s-{}-{seq}.tmp", std::process::id()));
    let mut opts = OpenOptions::new();
    opts.read(true).write(true).create_new(true);
    #[cfg(windows)]
    opts.custom_flags(FILE_ATTRIBUTE_TEMPORARY | FILE_FLAG_DELETE_ON_CLOSE);
    opts.open(path)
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

    fn push(&mut self, chunk: &[u8]) -> std::io::Result<()> {
        match self {
            Self::Memory(v) if v.len() + chunk.len() <= STREAM_MEM_LIMIT => {
                v.extend_from_slice(chunk);
            }
            Self::Memory(v) => {
                // A failed spill must not leave the entire stream growing in RAM.
                let mut file = create_temp_backing()?;
                file.write_all(v)?;
                file.write_all(chunk)?;
                let len = (v.len() + chunk.len()) as u64;
                *self = Self::TempFile { file, len };
            }
            Self::TempFile { file, len } => {
                file.seek(SeekFrom::Start(*len))?;
                file.write_all(chunk)?;
                *len += chunk.len() as u64;
            }
        }
        Ok(())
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
        let buf = StreamBuffer {
            total_len: total_len_hint,
            ..StreamBuffer::default()
        };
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

    pub fn push_chunk(&self, chunk: &[u8]) -> bool {
        let (lock, cvar) = &*self.inner;
        let mut g = lock.lock().unwrap();
        if g.finished || self.is_cancelled() {
            return false;
        }
        if let Err(e) = g.store.push(chunk) {
            g.failed = Some(format!("Ошибка записи аудиобуфера: {e}"));
            g.finished = true;
        }
        cvar.notify_all();
        !g.finished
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
                return Err("Истекло время ожидания аудиопотока".into());
            }
            let (ng, _) = cvar.wait_timeout(g, deadline - now).unwrap();
            g = ng;
        }
        if let Some(err) = &g.failed {
            return Err(err.clone());
        }
        if g.store.is_empty() {
            return Err("Пустой аудиопоток".into());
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
        if buf.is_empty() || self.stream.is_cancelled() {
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

pub struct AudioEngine {
    tx: mpsc::Sender<Command>,
    controls: Arc<AudioControls>,
}

struct AudioControls {
    volume_bits: Arc<AtomicU32>,
    muted: Arc<AtomicBool>,
    eq_mode: AtomicU8,
    limiter_enabled: AtomicBool,
    energy_enabled: AtomicBool,
    ui_visible: AtomicBool,
    generation: AtomicU64,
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
        let eq_mode = AtomicU8::new(initial_eq);
        let limiter_enabled = AtomicBool::new(initial_limiter);
        let energy_enabled = AtomicBool::new(true);
        let ui_visible = AtomicBool::new(true);
        let paused = Arc::new(AtomicBool::new(false));
        let generation = AtomicU64::new(0);

        let controls = Arc::new(AudioControls {
            volume_bits,
            muted,
            eq_mode,
            limiter_enabled,
            energy_enabled,
            ui_visible,
            generation,
        });
        let worker_controls = controls.clone();

        thread::Builder::new()
            .name("volna-audio".to_string())
            .stack_size(512 * 1024)
            .spawn(move || {
                audio_thread_main(rx, worker_controls, paused, emit);
            })
            .expect("spawn audio thread");

        Self { tx, controls }
    }

    pub fn set_eq_mode(&self, mode: u8) {
        self.controls.eq_mode.store(mode, Ordering::Relaxed);
    }

    pub fn set_limiter(&self, enabled: bool) {
        self.controls
            .limiter_enabled
            .store(enabled, Ordering::Relaxed);
    }

    pub fn set_energy_enabled(&self, enabled: bool) {
        self.controls
            .energy_enabled
            .store(enabled, Ordering::Relaxed);
    }

    pub fn set_ui_visible(&self, visible: bool) {
        self.controls.ui_visible.store(visible, Ordering::Relaxed);
    }

    pub fn is_current(&self, generation: u64) -> bool {
        self.controls.generation.load(Ordering::SeqCst) == generation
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

    pub fn stop(&self) -> u64 {
        let generation = self.controls.generation.fetch_add(1, Ordering::SeqCst) + 1;
        let _ = self.tx.send(Command::Stop);
        generation
    }

    pub fn seek(&self, ms: u64) {
        let _ = self.tx.send(Command::Seek(ms));
    }

    pub fn set_volume(&self, vol: f32) {
        self.controls
            .volume_bits
            .store(vol.clamp(0.0, 1.0).to_bits(), Ordering::Relaxed);
    }

    pub fn set_muted(&self, mute: bool) {
        self.controls.muted.store(mute, Ordering::Relaxed);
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
    failed: Arc<AtomicBool>,
) -> Option<(cpal::Stream, u32)> {
    let host = cpal::default_host();
    let device = host.default_output_device()?;
    let supported = device.default_output_config().ok()?;
    let out_rate = supported.sample_rate().0;
    let out_channels = supported.channels() as usize;
    let sample_format = supported.sample_format();
    let config: cpal::StreamConfig = supported.into();

    let err_fn = move |_| failed.store(true, Ordering::Release);

    let stream = match sample_format {
        cpal::SampleFormat::F32 => device
            .build_output_stream(
                &config,
                move |data: &mut [f32], _| {
                    fill_f32(
                        data,
                        out_channels,
                        &mut cons,
                        &volume_bits,
                        &muted,
                        &paused,
                        &flush,
                    );
                },
                err_fn,
                None,
            )
            .ok()?,
        cpal::SampleFormat::I16 => device
            .build_output_stream(
                &config,
                move |data: &mut [i16], _| {
                    fill_i16(
                        data,
                        out_channels,
                        &mut cons,
                        &volume_bits,
                        &muted,
                        &paused,
                        &flush,
                    );
                },
                err_fn,
                None,
            )
            .ok()?,
        cpal::SampleFormat::U16 => device
            .build_output_stream(
                &config,
                move |data: &mut [u16], _| {
                    fill_u16(
                        data,
                        out_channels,
                        &mut cons,
                        &volume_bits,
                        &muted,
                        &paused,
                        &flush,
                    );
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
    if flush.load(Ordering::Acquire) {
        let avail = cons.occupied_len();
        cons.skip(avail);
        flush.store(false, Ordering::Release);
    }
    let Some(gain) = next_gain(volume_bits, muted, paused) else {
        data.fill(0.0);
        return;
    };
    if out_channels == 2 {
        // The default Windows format can be copied in one ring-buffer operation.
        let n = cons.pop_slice(data);
        for sample in &mut data[..n] {
            *sample *= gain;
        }
        data[n..].fill(0.0);
        return;
    }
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
    if flush.load(Ordering::Acquire) {
        let avail = cons.occupied_len();
        cons.skip(avail);
        flush.store(false, Ordering::Release);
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
    if flush.load(Ordering::Acquire) {
        let avail = cons.occupied_len();
        cons.skip(avail);
        flush.store(false, Ordering::Release);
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
    output: cpal::Stream,
    output_failed: Arc<AtomicBool>,
    prod: ringbuf::HeapProd<f32>,
    flush: Arc<AtomicBool>,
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
    controls: Arc<AudioControls>,
    paused: Arc<AtomicBool>,
    emit: Arc<dyn Fn(AudioEvent) + Send + Sync>,
) {
    let AudioControls {
        volume_bits,
        muted,
        eq_mode,
        limiter_enabled,
        energy_enabled,
        ui_visible,
        generation,
    } = controls.as_ref();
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
                    paused.store(false, Ordering::Relaxed);
                    emit(AudioEvent::Energy(0.0));
                }
                Command::Pause => {
                    if let Some(ref mut a) = active {
                        paused.store(true, Ordering::Relaxed);
                        let _ = a.output.pause();
                        a.last_energy_sent = 0.0;
                        emit(AudioEvent::Paused);
                        emit(AudioEvent::Energy(0.0));
                    }
                }
                Command::Resume => {
                    if let Some(a) = &active {
                        if a.output.play().is_err() {
                            a.output_failed.store(true, Ordering::Release);
                        }
                        paused.store(false, Ordering::Relaxed);
                        emit(AudioEvent::Resumed);
                    }
                }
                Command::Seek(target_ms) => {
                    if let Some(ref mut a) = active {
                        let clamped = if a.duration_ms == 0 {
                            target_ms
                        } else {
                            target_ms.min(a.duration_ms)
                        };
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
                            a.flush.store(true, Ordering::Release);
                            eof_draining = None;
                            a.prev_l = 0.0;
                            a.prev_r = 0.0;
                            a.lp_l = 0.0;
                            a.lp_r = 0.0;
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
                    if req_gen != generation.load(Ordering::SeqCst) {
                        stream.cancel();
                        continue;
                    }
                    if let Some(old) = active.take() {
                        old.stream.cancel();
                    }
                    eof_draining = None;
                    paused.store(false, Ordering::Relaxed);

                    let initial = stream.wait_initial(64 * 1024, Duration::from_secs(12));
                    if req_gen != generation.load(Ordering::SeqCst) {
                        stream.cancel();
                        continue;
                    }
                    if let Err(message) = initial {
                        stream.cancel();
                        emit(AudioEvent::Error { track_id, message });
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
                        .and_then(|(n, r)| n.saturating_mul(1000).checked_div(r as u64))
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

                    if req_gen != generation.load(Ordering::SeqCst) {
                        stream.cancel();
                        continue;
                    }
                    // Open the device only after probing and release it with the decoder.
                    let (prod, cons) = HeapRb::<f32>::new(RING_SAMPLES).split();
                    let flush = Arc::new(AtomicBool::new(false));
                    let output_failed = Arc::new(AtomicBool::new(false));
                    let Some((output, out_rate)) = build_cpal_output(
                        cons,
                        volume_bits.clone(),
                        muted.clone(),
                        paused.clone(),
                        flush.clone(),
                        output_failed.clone(),
                    ) else {
                        stream.cancel();
                        emit(AudioEvent::Error {
                            track_id,
                            message: "Нет доступного устройства вывода звука".into(),
                        });
                        continue;
                    };
                    emit(AudioEvent::Playing {
                        track_id: track_id.clone(),
                        codec_label,
                        duration_ms,
                    });

                    active = Some(ActiveDecoder {
                        output,
                        output_failed,
                        prod,
                        flush,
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
            if a.stream.is_cancelled() {
                active = None;
                eof_draining = None;
                continue;
            }
            if a.output_failed.load(Ordering::Acquire) {
                a.stream.cancel();
                emit(AudioEvent::Error {
                    track_id: a.track_id.clone(),
                    message: "Устройство вывода звука отключено".into(),
                });
                active = None;
                eof_draining = None;
                continue;
            }
            // Do not feed post-seek samples until the callback has discarded the old ones.
            if a.flush.load(Ordering::Acquire) {
                thread::sleep(Duration::from_millis(5));
                continue;
            }
            let prod = &mut a.prod;
            let free = prod.vacant_len();
            if free >= 2 && a.queue_pos < a.stereo_queue.len() {
                let avail = a.stereo_queue.len() - a.queue_pos;
                let to_push = (avail.min(free)) & !1;
                if to_push > 0 {
                    let pushed =
                        prod.push_slice(&a.stereo_queue[a.queue_pos..a.queue_pos + to_push]);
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

                                if a.sample_buf
                                    .as_ref()
                                    .is_some_and(|buf| buf.capacity() < frames * a.in_channels)
                                {
                                    a.sample_buf = None;
                                }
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
                                a.stereo_in.reserve(needed);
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
                                    if need_energy && count.is_multiple_of(4) {
                                        sum_sq += (l * l + r * r) * 0.5;
                                    }
                                    count += 1;
                                }
                                if need_energy {
                                    let denom = count.div_ceil(4).max(1) as f32;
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
                                            (
                                                a.stereo_in[(idx - 1) * 2],
                                                a.stereo_in[(idx - 1) * 2 + 1],
                                            )
                                        };
                                        let (l1, r1) =
                                            (a.stereo_in[idx * 2], a.stereo_in[idx * 2 + 1]);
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
                            Err(SymphoniaError::DecodeError(_)) => {}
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
                && prod.occupied_len() == 0
            {
                finished_event = eof_draining.take();
            }

            let now = Instant::now();
            let is_vis = ui_visible.load(Ordering::Relaxed);
            if is_vis && now.duration_since(a.last_progress) >= Duration::from_millis(333) {
                a.last_progress = now;
                let ring_buffered_ms = (RING_SAMPLES.saturating_sub(prod.vacant_len()) / 2) as u64
                    * 1000
                    / a.out_rate.max(1) as u64;
                let pushed_ms = a.played_frames * 1000 / a.out_rate.max(1) as u64;
                let cur_ms = a.base_position_ms + pushed_ms.saturating_sub(ring_buffered_ms);
                let clamped = if a.duration_ms > 0 {
                    cur_ms.min(a.duration_ms)
                } else {
                    cur_ms
                };
                if clamped != a.last_progress_sent {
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
                let error = a.stream.inner.0.lock().unwrap().failed.take();
                let cancelled = a.stream.is_cancelled();
                a.stream.cancel();
                if cancelled {
                    continue;
                }
                emit(AudioEvent::Energy(0.0));
                if let Some(message) = error {
                    emit(AudioEvent::Error { track_id, message });
                } else {
                    emit(AudioEvent::Ended {
                        track_id,
                        played_secs,
                    });
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spill_keeps_bytes_and_seek_positions() {
        let stream = ProgressiveStream::new(None);
        assert!(stream.push_chunk(&vec![1; STREAM_MEM_LIMIT]));
        assert!(stream.push_chunk(&[2, 3]));
        assert!(matches!(
            stream.inner.0.lock().unwrap().store,
            StreamStore::TempFile { .. }
        ));
        let mut reader = stream.reader();
        reader
            .seek(SeekFrom::Start(STREAM_MEM_LIMIT as u64 - 1))
            .unwrap();
        let mut bytes = [0; 3];
        reader.read_exact(&mut bytes).unwrap();
        assert_eq!(bytes, [1, 2, 3]);
        assert!(stream.push_chunk(&[4]));
        stream.finish();
        reader.seek(SeekFrom::End(-3)).unwrap();
        reader.read_exact(&mut bytes).unwrap();
        assert_eq!(bytes, [2, 3, 4]);
        assert!(!stream.push_chunk(&[5]));
        stream.cancel();
        assert_eq!(reader.read(&mut bytes).unwrap(), 0);
        assert!(stream.inner.0.lock().unwrap().store.is_empty());
    }

    #[test]
    fn cancellation_unblocks_pending_read() {
        let stream = ProgressiveStream::new(None);
        let mut reader = stream.reader();
        let (tx, rx) = mpsc::channel();
        let worker = thread::spawn(move || {
            tx.send(reader.read(&mut [0; 1]).unwrap()).unwrap();
        });
        stream.cancel();
        assert_eq!(rx.recv_timeout(Duration::from_secs(2)).unwrap(), 0);
        worker.join().unwrap();
        assert!(!stream.push_chunk(&[1]));
    }

    #[test]
    fn startup_timeout_and_partial_failure_are_errors() {
        let stream = ProgressiveStream::new(None);
        assert!(stream.wait_initial(1, Duration::ZERO).is_err());
        assert!(stream.push_chunk(&[1, 2]));
        stream.fail("connection lost".into());
        assert_eq!(
            stream.wait_initial(1, Duration::ZERO).unwrap_err(),
            "connection lost"
        );
        let mut reader = stream.reader();
        assert_eq!(reader.read(&mut [0; 3]).unwrap(), 2);
        assert!(reader.read(&mut [0; 1]).is_err());
    }

    #[test]
    fn stale_commands_do_not_start_decoding() {
        let (tx, rx) = mpsc::channel();
        let engine = AudioEngine::new(
            0.0,
            0,
            false,
            Arc::new(move |event| {
                if let AudioEvent::Error { track_id, .. } = event {
                    tx.send(track_id).unwrap();
                }
            }),
        );
        let previous = engine.stop();
        let current = engine.stop();
        let stale = ProgressiveStream::new(None);
        engine.play_stream("old".into(), "mp3".into(), 0, stale.clone(), previous);
        let latest = ProgressiveStream::new(None);
        latest.fail("expected".into());
        engine.play_stream("current".into(), "mp3".into(), 0, latest, current);
        assert_eq!(rx.recv_timeout(Duration::from_secs(2)).unwrap(), "current");
        assert!(stale.is_cancelled());
    }

    #[test]
    fn seek_discards_only_pending_samples() {
        let (mut prod, mut cons) = HeapRb::<f32>::new(8).split();
        let volume = AtomicU32::new(1.0_f32.to_bits());
        let off = AtomicBool::new(false);
        let flush = AtomicBool::new(true);
        let mut frame = [1.0; 2];
        prod.push_slice(&[0.25, 0.5]);
        fill_f32(&mut frame, 2, &mut cons, &volume, &off, &off, &flush);
        assert_eq!(frame, [0.0, 0.0]);
        assert!(!flush.load(Ordering::Acquire));
        prod.push_slice(&[0.5, 0.25]);
        fill_f32(&mut frame, 2, &mut cons, &volume, &off, &off, &flush);
        assert_eq!(frame, [0.5, 0.25]);
    }

    #[test]
    #[ignore = "requires a Windows output device"]
    fn silent_playback_pause_resume_and_end() {
        // MPEG-1 Layer III, 128 kbps, 44.1 kHz. Zeroed side info and payload give silence.
        let mut frame = [0_u8; 417];
        frame[..4].copy_from_slice(&[0xff, 0xfb, 0x90, 0x00]);
        let stream = ProgressiveStream::new(None);
        assert!(stream.push_chunk(&frame.repeat(80)));
        stream.finish();
        let (tx, rx) = mpsc::channel();
        let engine = AudioEngine::new(
            0.0,
            0,
            false,
            Arc::new(move |e| {
                let _ = tx.send(e);
            }),
        );
        engine.play_stream("silent".into(), "mp3".into(), 0, stream, engine.stop());
        let mut resumed = false;
        let deadline = Instant::now() + Duration::from_secs(8);
        loop {
            match rx
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                .unwrap()
            {
                AudioEvent::Playing { .. } => engine.pause(),
                AudioEvent::Paused => {
                    engine.seek(500);
                    engine.resume();
                }
                AudioEvent::Resumed => resumed = true,
                AudioEvent::Ended { .. } => break,
                AudioEvent::Error { message, .. } => panic!("{message}"),
                _ => {}
            }
        }
        assert!(resumed);
    }
}
