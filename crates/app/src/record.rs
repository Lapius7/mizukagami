//! 録画。端末ごとに再圧縮せず残す方法と、画面の合成結果を 1 本に圧縮する方法がある。

use crate::audio::{Voice, RATE};
use crate::gfx::{Compositor, Gpu, Target};
use crate::stage::Scene;
use crate::util::{log, Event};
use receiver_core::bitstream::split_annexb;
use receiver_core::clock::now_ns;
use receiver_core::layout::Rect;
use receiver_core::mirror::{h264_from_params, VideoConfig, VideoPacket};
use receiver_core::mp4::{Media, Writer, VIDEO_SCALE};
use std::collections::VecDeque;
use std::fs::File;
use std::io::BufWriter;
use std::mem::ManuallyDrop;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::*};
use std::sync::mpsc::{sync_channel, Receiver, SyncSender};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use windows::core::{Interface, Result, GUID};
use windows::Win32::Foundation::{E_FAIL, RECT};
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::{CoCreateInstance, CoTaskMemFree, CLSCTX_INPROC_SERVER};
use windows::Win32::System::Variant::{VARIANT, VARIANT_0, VARIANT_0_0, VARIANT_0_0_0, VT_BOOL, VT_UI4};

type Out = Writer<BufWriter<File>>;

fn io<T>(r: std::io::Result<T>) -> Result<T> {
    r.map_err(|e| windows::core::Error::new(E_FAIL, e.to_string()))
}

fn sample(data: &[u8], time: i64, dur: i64) -> Result<IMFSample> {
    unsafe {
        let b = MFCreateMemoryBuffer(data.len() as u32)?;
        let mut p = std::ptr::null_mut();
        b.Lock(&mut p, None, None)?;
        std::ptr::copy_nonoverlapping(data.as_ptr(), p, data.len());
        b.Unlock()?;
        b.SetCurrentLength(data.len() as u32)?;
        let s = MFCreateSample()?;
        s.AddBuffer(&b)?;
        s.SetSampleTime(time)?;
        s.SetSampleDuration(dur)?;
        Ok(s)
    }
}

unsafe fn bytes(s: &IMFSample) -> Result<Vec<u8>> {
    let b = s.ConvertToContiguousBuffer()?;
    let (mut p, mut n) = (std::ptr::null_mut(), 0);
    b.Lock(&mut p, None, Some(&mut n))?;
    let v = std::slice::from_raw_parts(p, n as usize).to_vec();
    b.Unlock()?;
    Ok(v)
}

/// 出来た標本を 1 つ取り出す。`own` は、こちらで用意する領域の大きさ。
unsafe fn take(m: &IMFTransform, own: Option<u32>) -> Result<IMFSample> {
    let mut o = [MFT_OUTPUT_DATA_BUFFER::default()];
    if let Some(n) = own {
        let s = MFCreateSample()?;
        s.AddBuffer(&MFCreateMemoryBuffer(n)?)?;
        o[0].pSample = ManuallyDrop::new(Some(s));
    }
    let mut st = 0;
    let r = m.ProcessOutput(0, &mut o, &mut st);
    let s = ManuallyDrop::take(&mut o[0].pSample);
    drop(ManuallyDrop::take(&mut o[0].pEvents));
    r?;
    s.ok_or_else(|| E_FAIL.into())
}

/// AAC-LC の圧縮(Windows 付属)。44.1kHz ステレオの続いた音を受け取る。
struct Aac {
    /// 圧縮の部品がない Windows では空。そのときは映像だけを残す。
    mft: Option<IMFTransform>,
    asc: Vec<u8>,
    rest: Vec<f32>,
    fed: u64,
    made: u64,
}

const AAC_BITRATE: u32 = 192_000;
/// 直前の録画で、音を残せなかった。
pub static MUTE: AtomicBool = AtomicBool::new(false);

impl Aac {
    fn new() -> Aac {
        let r = Self::open();
        MUTE.store(r.is_err(), Release);
        r.unwrap_or_else(|e| {
            log(format!("no sound encoder: {:08x}, recording video only", e.code().0));
            Aac { mft: None, asc: vec![], rest: vec![], fed: 0, made: 0 }
        })
    }
    fn open() -> Result<Aac> {
        unsafe {
            let m: IMFTransform = CoCreateInstance(&AACMFTEncoder, None, CLSCTX_INPROC_SERVER)?;
            let base = |sub: &GUID| -> Result<IMFMediaType> {
                let t = MFCreateMediaType()?;
                t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
                t.SetGUID(&MF_MT_SUBTYPE, sub)?;
                t.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16)?;
                t.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, RATE)?;
                t.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, 2)?;
                Ok(t)
            };
            let i = base(&MFAudioFormat_PCM)?;
            i.SetUINT32(&MF_MT_AUDIO_BLOCK_ALIGNMENT, 4)?;
            i.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, RATE * 4)?;
            m.SetInputType(0, &i, 0)?;
            let o = base(&MFAudioFormat_AAC)?;
            o.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, AAC_BITRATE / 8)?;
            m.SetOutputType(0, &o, 0)?;
            // 先頭 12 バイトの見出しの後ろに AudioSpecificConfig が続く
            let cur = m.GetOutputCurrentType(0)?;
            let mut b = [0u8; 64];
            let mut n = 0;
            cur.GetBlob(&MF_MT_USER_DATA, &mut b, Some(&mut n))?;
            let asc = b.get(12..n as usize).filter(|a| a.len() >= 2).unwrap_or(&[0x12, 0x10]).to_vec();
            m.ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0)?;
            Ok(Aac { mft: Some(m), asc, rest: vec![], fed: 0, made: 0 })
        }
    }
    /// 音の入れ物。残せないときは作らない。
    fn media(&self) -> Option<Media> {
        self.mft.as_ref()?;
        Some(Media::Audio { asc: self.asc.clone(), rate: RATE, channels: 2, bitrate: AAC_BITRATE })
    }
    /// 圧縮の結果を (標本の位置, 中身) で返す。
    fn push(&mut self, pcm: &[f32], out: &mut Vec<(u64, Vec<u8>)>) -> Result<()> {
        let Some(mft) = self.mft.clone() else { return Ok(()) };
        self.rest.extend_from_slice(pcm);
        while self.rest.len() >= 2048 {
            let b: Vec<u8> =
                self.rest.drain(..2048).flat_map(|v| ((v * 32767.0).clamp(-32768.0, 32767.0) as i16).to_le_bytes()).collect();
            let t = |n: u64| (n * 10_000_000 / RATE as u64) as i64;
            let s = sample(&b, t(self.fed), t(self.fed + 1024) - t(self.fed))?;
            self.fed += 1024;
            unsafe { mft.ProcessInput(0, &s, 0)? };
            self.pull(out)?;
        }
        Ok(())
    }
    fn pull(&mut self, out: &mut Vec<(u64, Vec<u8>)>) -> Result<()> {
        let Some(mft) = &self.mft else { return Ok(()) };
        unsafe {
            loop {
                match take(mft, Some(8192)) {
                    Ok(s) => {
                        out.push((self.made, bytes(&s)?));
                        self.made += 1024;
                    }
                    Err(e) if e.code() == MF_E_TRANSFORM_NEED_MORE_INPUT => return Ok(()),
                    Err(e) => return Err(e),
                }
            }
        }
    }
    fn finish(&mut self, out: &mut Vec<(u64, Vec<u8>)>) -> Result<()> {
        let n = self.rest.len();
        if n > 0 {
            self.push(&vec![0.0; 2048 - n], out)?;
        }
        if let Some(m) = &self.mft {
            unsafe {
                m.ProcessMessage(MFT_MESSAGE_NOTIFY_END_OF_STREAM, 0)?;
                m.ProcessMessage(MFT_MESSAGE_COMMAND_DRAIN, 0)?;
            }
        }
        self.pull(out)
    }
}

/// 途切れのある音を、時刻に合わせて 1 本に並べる。
struct Line {
    start: u64,
    next: u64,
}

impl Line {
    fn new(start: u64) -> Line {
        Line { start, next: 0 }
    }
    /// 時刻 `ts` の音を置く位置(標本)。小さなずれは無視して、前の続きに置く。
    fn place(&mut self, ts: u64, frames: u64) -> Option<u64> {
        let end = (ts.saturating_sub(self.start) as u128 * RATE as u128 / 1_000_000_000) as u64;
        if ts < self.start {
            return None;
        }
        let slack = RATE as u64 / 16;
        if self.next == 0 || end.abs_diff(self.next) > slack {
            if end < self.next {
                // 前の音と重なる分は捨てる
                return None;
            }
            self.next = end;
        }
        let at = self.next;
        self.next += frames;
        Some(at)
    }
}

pub enum Tape {
    Config(Arc<VideoConfig>),
    Video(Arc<VideoPacket>, u64),
    Audio(Vec<f32>, u64),
}

/// 1 台分を、受け取ったまま残す。
pub struct Raw {
    pub base: PathBuf,
    tx: Mutex<Option<SyncSender<Tape>>>,
    thread: Mutex<Option<JoinHandle<Vec<PathBuf>>>>,
    pub started: Arc<AtomicBool>,
    pub bytes: Arc<AtomicU64>,
    pub failed: Arc<AtomicBool>,
}

impl Raw {
    /// `head` は、いまの設定と、直近のキーフレームからのパケット。空ならキーフレームを待つ。
    pub fn start(base: PathBuf, head: Vec<Tape>) -> Raw {
        let (tx, rx) = sync_channel(1024);
        let r = Raw {
            base: base.clone(),
            tx: Mutex::new(Some(tx)),
            thread: Mutex::new(None),
            started: Arc::new(AtomicBool::new(false)),
            bytes: Arc::new(AtomicU64::new(0)),
            failed: Arc::new(AtomicBool::new(false)),
        };
        let (s, b, f) = (r.started.clone(), r.bytes.clone(), r.failed.clone());
        *r.thread.lock().unwrap() = std::thread::Builder::new()
            .name("rec-raw".into())
            .spawn(move || {
                crate::thread_role(crate::Role::Work);
                let mut w = RawWriter { base, files: vec![], cfg: None, open: None, begin: now_ns(), started: s, bytes: b };
                for t in head {
                    if let Err(e) = w.put(t) {
                        log(format!("record: {:08x}", e.code().0));
                        f.store(true, Release);
                    }
                }
                w.run(rx, &f);
                w.files
            })
            .ok();
        r
    }
    pub fn push(&self, t: Tape) {
        if let Some(tx) = &*self.tx.lock().unwrap() {
            // 書き込みが追いつかないときは、映像を待たせず録画の失敗として扱う
            if tx.try_send(t).is_err() {
                self.failed.store(true, Release);
            }
        }
    }
    pub fn finish(&self) -> Vec<PathBuf> {
        *self.tx.lock().unwrap() = None;
        self.thread.lock().unwrap().take().and_then(|t| t.join().ok()).unwrap_or_default()
    }
}

struct Open {
    w: Out,
    t0: u64,
    aac: Aac,
    line: Line,
    fed: u64,
}

struct RawWriter {
    base: PathBuf,
    files: Vec<PathBuf>,
    cfg: Option<Arc<VideoConfig>>,
    open: Option<Open>,
    begin: u64,
    started: Arc<AtomicBool>,
    bytes: Arc<AtomicU64>,
}

impl RawWriter {
    fn run(&mut self, rx: Receiver<Tape>, failed: &AtomicBool) {
        for t in rx {
            if let Err(e) = self.put(t) {
                log(format!("record: {:08x}", e.code().0));
                failed.store(true, Release);
                break;
            }
        }
        if self.close().is_err() {
            failed.store(true, Release);
        }
    }

    fn put(&mut self, t: Tape) -> Result<()> {
        match t {
            Tape::Config(c) => {
                // 大きさが変わると同じトラックには続けられないので、新しいファイルに分ける
                if self.cfg.as_ref().is_none_or(|o| o.record != c.record) {
                    self.close()?;
                }
                self.cfg = Some(c);
            }
            Tape::Video(p, at) => {
                let Some(c) = self.cfg.clone() else { return Ok(()) };
                if self.open.is_none() {
                    if !p.key {
                        return Ok(());
                    }
                    let path = free_name(&self.base, self.files.len());
                    let aac = Aac::new();
                    let f = io(File::create(&path))?;
                    let mut w = io(Writer::new(BufWriter::with_capacity(1 << 20, f), std::iter::once(Media::from(&*c)).chain(aac.media()).collect()))?;
                    self.files.push(path);
                    w.skip_ms = (self.begin.saturating_sub(at) / 1_000_000) as u32;
                    self.open = Some(Open { w, t0: at, aac, line: Line::new(at), fed: 0 });
                    self.started.store(true, Release);
                }
                let o = self.open.as_mut().unwrap();
                let dts = at.saturating_sub(o.t0) as u128 * VIDEO_SCALE as u128 / 1_000_000_000;
                let d = p.sample();
                self.bytes.fetch_add(d.len() as u64, Relaxed);
                io(o.w.push(0, dts as u64, p.key, d))?;
            }
            Tape::Audio(pcm, at) => {
                let Some(o) = &mut self.open else { return Ok(()) };
                let n = pcm.len() as u64 / 2;
                let Some(pos) = o.line.place(at, n) else { return Ok(()) };
                let mut out = vec![];
                if pos > o.fed {
                    // 無音の区間も、続いた音として圧縮器に渡す
                    let gap = ((pos - o.fed) * 2).min(RATE as u64 * 2 * 3600) as usize;
                    o.aac.push(&vec![0.0; gap], &mut out)?;
                    o.fed = pos;
                }
                o.aac.push(&pcm, &mut out)?;
                o.fed += n;
                Self::sound(o, out)?;
            }
        }
        Ok(())
    }

    fn sound(o: &mut Open, out: Vec<(u64, Vec<u8>)>) -> Result<()> {
        for (dts, d) in out {
            io(o.w.push(1, dts, true, d))?;
        }
        Ok(())
    }

    fn close(&mut self) -> Result<()> {
        if let Some(mut o) = self.open.take() {
            let mut out = vec![];
            o.aac.finish(&mut out)?;
            Self::sound(&mut o, out)?;
            io(o.w.finish())?;
        }
        Ok(())
    }
}

/// 同じ名前があれば番号を付ける。
pub fn free_name(base: &Path, part: usize) -> PathBuf {
    let stem = base.file_stem().unwrap_or_default().to_string_lossy().into_owned();
    let ext = base.extension().unwrap_or_default().to_string_lossy().into_owned();
    for n in part.. {
        let p = if n == 0 { base.to_path_buf() } else { base.with_file_name(format!("{stem} ({}).{ext}", n + 1)) };
        if !p.exists() {
            return p;
        }
    }
    base.to_path_buf()
}

// ---- 合成の録画 ----

/// 各送信元の音を混ぜる場所。
pub struct Mix {
    start: u64,
    /// `buf` の先頭の位置(標本)。
    base: u64,
    buf: VecDeque<f32>,
    lines: Vec<(u32, Line)>,
    paused: bool,
}

impl Mix {
    fn new(start: u64) -> Mix {
        Mix { start, base: 0, buf: VecDeque::new(), lines: vec![], paused: false }
    }
    pub fn add(&mut self, id: u32, pcm: &[f32], at: u64, gain: [f32; 2]) {
        if self.paused {
            return;
        }
        let start = self.start;
        if !self.lines.iter().any(|l| l.0 == id) {
            self.lines.push((id, Line::new(start)));
        }
        let l = &mut self.lines.iter_mut().find(|l| l.0 == id).unwrap().1;
        let Some(pos) = l.place(at, pcm.len() as u64 / 2) else { return };
        if gain == [0.0; 2] {
            return;
        }
        for (i, v) in pcm.iter().enumerate() {
            let p = pos * 2 + i as u64;
            if p < self.base * 2 {
                continue;
            }
            let k = (p - self.base * 2) as usize;
            if k > RATE as usize * 2 * 10 {
                return;
            }
            if self.buf.len() <= k {
                self.buf.resize(k + 1, 0.0);
            }
            self.buf[k] += v * gain[i & 1];
        }
    }
    /// 止めていた間を、なかったことにする。
    fn skip(&mut self, ns: u64) {
        self.start += ns;
        self.lines.iter_mut().for_each(|l| l.1.start += ns);
    }
    /// 位置 `to` までを取り出す。足りない所は無音。
    fn take(&mut self, to: u64) -> Vec<f32> {
        let n = (to.saturating_sub(self.base) * 2) as usize;
        if self.buf.len() < n {
            self.buf.resize(n, 0.0);
        }
        self.base = self.base.max(to);
        self.buf.drain(..n).collect()
    }
}

/// 直前の映像と音。圧縮したまま持ち、古い分から捨てる。
#[derive(Default)]
pub struct Ring {
    media: Option<Vec<Media>>,
    list: VecDeque<(usize, u64, bool, Arc<[u8]>)>,
    bytes: usize,
    /// 残しておく長さ(1/90000 秒)。
    keep: u64,
}

impl Ring {
    fn ms(track: usize, dts: u64) -> u64 {
        dts * 1000 / if track == 0 { VIDEO_SCALE as u64 } else { RATE as u64 }
    }
    fn push(&mut self, track: usize, dts: u64, key: bool, d: Vec<u8>) {
        self.bytes += d.len();
        self.list.push_back((track, dts, key, d.into()));
        if track == 0 && key {
            // 残す範囲より前に区切りの絵があれば、その手前は要らない
            let edge = dts.saturating_sub(self.keep);
            if let Some(n) = self.list.iter().rposition(|x| x.0 == 0 && x.2 && x.1 <= edge) {
                self.bytes -= self.list.drain(..n).map(|x| x.3.len()).sum::<usize>();
            }
        }
    }
    pub fn size(&self) -> usize {
        self.bytes
    }
    /// いまの長さ(ミリ秒)。
    pub fn length(&self) -> u64 {
        let mut v = self.list.iter().filter(|x| x.0 == 0).map(|x| Self::ms(0, x.1));
        v.next().zip(v.next_back()).map_or(0, |(a, b)| b - a)
    }
    /// 最後の `secs` 秒をファイルにする。書き込みは別のスレッドで行う。
    pub fn save(&self, path: PathBuf, secs: u32, done: impl FnOnce(bool) + Send + 'static) {
        let end = self.list.iter().rev().find(|x| x.0 == 0).map_or(0, |x| x.1);
        let edge = end.saturating_sub(secs as u64 * VIDEO_SCALE as u64);
        let from = self.list.iter().rposition(|x| x.0 == 0 && x.2 && x.1 <= edge).or(self.list.iter().position(|x| x.0 == 0 && x.2));
        let (media, list) = (self.media.clone(), from.map(|n| self.list.iter().skip(n).cloned().collect::<Vec<_>>()));
        let _ = std::thread::Builder::new().name("rec-save".into()).spawn(move || {
            crate::thread_role(crate::Role::Work);
            let r = (|| -> Result<()> {
                let (media, list) = media.zip(list).ok_or(E_FAIL)?;
                let zero = list[0].1;
                let sound = (zero as u128 * RATE as u128 / VIDEO_SCALE as u128) as u64;
                let mut w = io(Writer::new(BufWriter::with_capacity(1 << 20, io(File::create(&path))?), media))?;
                w.skip_ms = Ring::ms(0, edge.saturating_sub(zero)) as u32;
                for (t, dts, key, d) in list {
                    let base = if t == 0 { zero } else { sound };
                    if dts >= base {
                        io(w.push(t, dts - base, key, d.to_vec()))?;
                    }
                }
                io(w.finish())?;
                Ok(())
            })();
            if let Err(e) = &r {
                log(format!("replay: {:08x} {}", e.code().0, e.message()));
            }
            done(r.is_ok());
        });
    }
}

/// 圧縮したものの行き先。
enum Sink {
    File { path: PathBuf, w: Option<Out>, early: Vec<(u64, Vec<u8>)>, total: Arc<AtomicU64> },
    Ring(Arc<Mutex<Ring>>),
}

impl Sink {
    fn write(&mut self, video: Vec<(i64, Vec<u8>)>, sound: Vec<(u64, Vec<u8>)>, aac: &Aac) -> Result<()> {
        for (t, d) in video {
            let nals = split_annexb(&d);
            let find = |k: u8| nals.iter().copied().find(|n| n.first().is_some_and(|b| b & 31 == k));
            let head = || find(7).zip(find(8)).and_then(|(s, p)| h264_from_params(s, p)).map(|c| std::iter::once(Media::from(&c)).chain(aac.media()).collect());
            match self {
                Sink::File { path, w: w @ None, .. } => {
                    let Some(m) = head() else { continue };
                    let f = io(File::create(path))?;
                    *w = Some(io(Writer::new(BufWriter::with_capacity(1 << 20, f), m))?);
                }
                Sink::Ring(r) => {
                    let mut r = r.lock().unwrap();
                    if r.media.is_none() {
                        r.media = head();
                    }
                    if r.media.is_none() {
                        continue;
                    }
                }
                _ => {}
            }
            let mut b = Vec::with_capacity(d.len() + 16);
            for n in nals.iter().filter(|n| !matches!(n.first().map(|b| b & 31), None | Some(6..=9))) {
                b.extend_from_slice(&(n.len() as u32).to_be_bytes());
                b.extend_from_slice(n);
            }
            let (dts, key) = (t as u64 * 9 / 1000, find(5).is_some());
            match self {
                Sink::File { w, total, .. } => {
                    total.fetch_add(b.len() as u64, Relaxed);
                    io(w.as_mut().unwrap().push(0, dts, key, b))?;
                }
                Sink::Ring(r) => r.lock().unwrap().push(0, dts, key, b),
            }
        }
        match self {
            Sink::File { w, early, .. } => {
                early.extend(sound);
                if let Some(w) = w {
                    for (t, d) in early.drain(..) {
                        io(w.push(1, t, true, d))?;
                    }
                }
            }
            Sink::Ring(r) => {
                let mut r = r.lock().unwrap();
                sound.into_iter().for_each(|(t, d)| r.push(1, t, true, d));
            }
        }
        Ok(())
    }
    fn finish(self) -> Result<()> {
        match self {
            Sink::File { w: Some(w), .. } => io(w.finish()).map(|_| ()),
            Sink::File { .. } => Err(E_FAIL.into()),
            Sink::Ring(_) => Ok(()),
        }
    }
}

pub struct Mixed {
    stop: Arc<Event>,
    thread: Mutex<Option<JoinHandle<Result<()>>>>,
    pub mix: Arc<Mutex<Mix>>,
    pub scene: Arc<Mutex<Scene>>,
    pub paused: Arc<AtomicBool>,
    pub bytes: Arc<AtomicU64>,
    /// 録った長さ(ミリ秒)。止めていた間は含まない。
    pub length: Arc<AtomicU64>,
    pub dropped: Arc<AtomicU64>,
    pub failed: Arc<AtomicBool>,
}

/// 録画の大きさ。窓と同じ縦横比で、主画面の映像が元の大きさに近くなるようにする。
pub fn output_size(scene: &Scene) -> (u32, u32) {
    let (cw, ch) = (scene.size.0.max(1) as f32, scene.size.1.max(1) as f32);
    let frames = scene.frames();
    let l = scene.layers(&frames, scene.views(&frames), [None, None], (cw, ch), |r| r.map(|r| r.map(|r| (r, 1.0))));
    let two = l.len() > 1;
    let k = l.first().map_or(1.0, |l| l.view.size(l.frame.info.width as f32, l.frame.info.height as f32).1 / l.rect.h.max(1.0));
    // 並べたときは画素が増えるので、圧縮の負荷を抑える
    let k = k.min(if two { 2560.0 } else { 3840.0 } / cw.max(ch)).max(720.0 / cw.max(ch));
    let even = |v: f32| ((v / 2.0).round() as u32 * 2).max(64);
    (even(cw * k), even(ch * k))
}

impl Mixed {
    pub fn start(gpu: Arc<Gpu>, path: PathBuf, scene: Scene, size: (u32, u32), fps: u32) -> Mixed {
        let total = Arc::<AtomicU64>::default();
        let sink = Sink::File { path, w: None, early: vec![], total: total.clone() };
        Self::run(gpu, sink, scene, size, fps, bitrate(size.0, size.1, fps), total)
    }
    /// 直前の `secs` 秒を、いつでも取り出せるように録り続ける。
    pub fn replay(gpu: Arc<Gpu>, scene: Scene, secs: u32) -> (Mixed, Arc<Mutex<Ring>>) {
        let ring = Arc::new(Mutex::new(Ring { keep: secs as u64 * VIDEO_SCALE as u64, ..Default::default() }));
        let (w, h) = output_size(&scene);
        // メモリに置くので、長い辺を 1920 までにする
        let k = (1920.0 / w.max(h) as f32).min(1.0);
        let size = ((w as f32 * k / 2.0).round() as u32 * 2, (h as f32 * k / 2.0).round() as u32 * 2);
        (Self::run(gpu, Sink::Ring(ring.clone()), scene, size, 60, 10_000_000, Arc::default()), ring)
    }

    fn run(gpu: Arc<Gpu>, sink: Sink, scene: Scene, size: (u32, u32), fps: u32, rate: u32, bytes: Arc<AtomicU64>) -> Mixed {
        let t0 = now_ns();
        let m = Mixed {
            stop: Arc::new(Event::new()),
            thread: Mutex::new(None),
            mix: Arc::new(Mutex::new(Mix::new(t0))),
            scene: Arc::new(Mutex::new(scene)),
            paused: Arc::default(),
            bytes,
            length: Arc::default(),
            dropped: Arc::default(),
            failed: Arc::default(),
        };
        let j = Job { gpu, size, fps, rate, t0, stop: m.stop.clone(), mix: m.mix.clone(), scene: m.scene.clone(), paused: m.paused.clone(), length: m.length.clone(), dropped: m.dropped.clone() };
        let f = m.failed.clone();
        *m.thread.lock().unwrap() = std::thread::Builder::new()
            .name("rec-mix".into())
            .spawn(move || {
                crate::thread_role(crate::Role::Media);
                let r = j.run(sink);
                if let Err(x) = &r {
                    log(format!("record: {:08x} {}", x.code().0, x.message()));
                    f.store(true, Release);
                }
                r
            })
            .ok();
        m
    }
    pub fn finish(&self) -> bool {
        self.stop.set();
        let r = self.thread.lock().unwrap().take().and_then(|t| t.join().ok());
        matches!(r, Some(Ok(())))
    }
}

fn u32v(v: u32) -> VARIANT {
    VARIANT {
        Anonymous: VARIANT_0 {
            Anonymous: ManuallyDrop::new(VARIANT_0_0 { vt: VT_UI4, Anonymous: VARIANT_0_0_0 { ulVal: v }, ..Default::default() }),
        },
    }
}
fn boolv(v: bool) -> VARIANT {
    VARIANT {
        Anonymous: VARIANT_0 {
            Anonymous: ManuallyDrop::new(VARIANT_0_0 { vt: VT_BOOL, Anonymous: VARIANT_0_0_0 { boolVal: v.into() }, ..Default::default() }),
        },
    }
}

struct H264 {
    mft: IMFTransform,
    events: Option<IMFMediaEventGenerator>,
    alloc: Option<IMFVideoSampleAllocatorEx>,
    own: Option<u32>,
    need: u32,
    wait: VecDeque<IMFSample>,
    drained: bool,
}

/// BGRA から NV12 への変換。
struct ToNv12 {
    vdev: ID3D11VideoDevice,
    vctx: ID3D11VideoContext,
    en: ID3D11VideoProcessorEnumerator,
    proc: ID3D11VideoProcessor,
    input: ID3D11VideoProcessorInputView,
}

impl ToNv12 {
    fn new(gpu: &Gpu, from: &Target) -> Result<ToNv12> {
        unsafe {
            let vdev: ID3D11VideoDevice = gpu.dev.cast()?;
            let vctx: ID3D11VideoContext = gpu.ctx.cast()?;
            let rate = DXGI_RATIONAL { Numerator: 60, Denominator: 1 };
            let d = D3D11_VIDEO_PROCESSOR_CONTENT_DESC {
                InputFrameFormat: D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
                InputFrameRate: rate,
                InputWidth: from.w,
                InputHeight: from.h,
                OutputFrameRate: rate,
                OutputWidth: from.w,
                OutputHeight: from.h,
                Usage: D3D11_VIDEO_USAGE_PLAYBACK_NORMAL,
            };
            let en = vdev.CreateVideoProcessorEnumerator(&d)?;
            let proc = vdev.CreateVideoProcessor(&en, 0)?;
            vctx.VideoProcessorSetStreamAutoProcessingMode(&proc, 0, false);
            // 入力は RGB の全域、出力は BT.709 の限定域
            vctx.VideoProcessorSetStreamColorSpace(&proc, 0, &D3D11_VIDEO_PROCESSOR_COLOR_SPACE { _bitfield: 0 });
            vctx.VideoProcessorSetOutputColorSpace(&proc, &D3D11_VIDEO_PROCESSOR_COLOR_SPACE { _bitfield: 1 << 2 | 1 << 4 });
            let r = RECT { left: 0, top: 0, right: from.w as i32, bottom: from.h as i32 };
            vctx.VideoProcessorSetOutputTargetRect(&proc, true, Some(&r));
            let mut v = D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC { ViewDimension: D3D11_VPIV_DIMENSION_TEXTURE2D, ..Default::default() };
            v.Anonymous.Texture2D = D3D11_TEX2D_VPIV { MipSlice: 0, ArraySlice: 0 };
            let mut input = None;
            vdev.CreateVideoProcessorInputView(&from.tex, &en, &v, Some(&mut input))?;
            Ok(ToNv12 { vdev, vctx, en, proc, input: input.unwrap() })
        }
    }
    fn run(&self, to: &ID3D11Texture2D, slice: u32) -> Result<()> {
        unsafe {
            let mut d = D3D11_TEXTURE2D_DESC::default();
            to.GetDesc(&mut d);
            let mut v = D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC::default();
            if d.ArraySize > 1 {
                v.ViewDimension = D3D11_VPOV_DIMENSION_TEXTURE2DARRAY;
                v.Anonymous.Texture2DArray = D3D11_TEX2D_ARRAY_VPOV { MipSlice: 0, FirstArraySlice: slice, ArraySize: 1 };
            } else {
                v.ViewDimension = D3D11_VPOV_DIMENSION_TEXTURE2D;
                v.Anonymous.Texture2D = D3D11_TEX2D_VPOV { MipSlice: 0 };
            }
            let mut out = None;
            self.vdev.CreateVideoProcessorOutputView(to, &self.en, &v, Some(&mut out))?;
            let mut s = [D3D11_VIDEO_PROCESSOR_STREAM {
                Enable: true.into(),
                pInputSurface: ManuallyDrop::new(Some(self.input.clone())),
                ..Default::default()
            }];
            let r = self.vctx.VideoProcessorBlt(&self.proc, out.as_ref().unwrap(), 0, &s);
            ManuallyDrop::drop(&mut s[0].pInputSurface);
            r
        }
    }
}

impl H264 {
    fn new(gpu: &Gpu, w: u32, h: u32, fps: u32, bitrate: u32) -> Result<(H264, String)> {
        unsafe {
            let ty = |s: GUID| MFT_REGISTER_TYPE_INFO { guidMajorType: MFMediaType_Video, guidSubtype: s };
            let (i, o) = (ty(MFVideoFormat_NV12), ty(MFVideoFormat_H264));
            let (mut list, mut n) = (std::ptr::null_mut(), 0);
            MFTEnumEx(MFT_CATEGORY_VIDEO_ENCODER, MFT_ENUM_FLAG_HARDWARE | MFT_ENUM_FLAG_SORTANDFILTER, Some(&i), Some(&o), &mut list, &mut n)?;
            let mut found = None;
            for k in 0..n as usize {
                let Some(a) = std::ptr::read(list.add(k)) else { continue };
                if found.is_some() {
                    continue;
                }
                let mut p = windows::core::PWSTR::null();
                let mut len = 0;
                let name = match a.GetAllocatedString(&MFT_FRIENDLY_NAME_Attribute, &mut p, &mut len) {
                    Ok(()) => {
                        let s = p.to_string().unwrap_or_default();
                        CoTaskMemFree(Some(p.0 as _));
                        s
                    }
                    Err(_) => String::new(),
                };
                match a.ActivateObject::<IMFTransform>().and_then(|m| Self::setup(m, gpu, w, h, fps, bitrate, true)) {
                    Ok(e) => found = Some((e, name)),
                    Err(e) => {
                        log(format!("encoder {name}: {:08x}", e.code().0));
                        let _ = a.ShutdownObject();
                    }
                }
            }
            CoTaskMemFree(Some(list as _));
            if let Some(f) = found {
                return Ok(f);
            }
            // ハードウェアが使えない PC では、Windows 付属のソフトウェア圧縮を使う
            let m: IMFTransform = CoCreateInstance(&CLSID_MSH264EncoderMFT, None, CLSCTX_INPROC_SERVER)?;
            Ok((Self::setup(m, gpu, w, h, fps, bitrate, false)?, "software".into()))
        }
    }

    unsafe fn setup(m: IMFTransform, gpu: &Gpu, w: u32, h: u32, fps: u32, bitrate: u32, hard: bool) -> Result<H264> {
        let events = if hard {
            let a = m.GetAttributes()?;
            a.SetUINT32(&MF_TRANSFORM_ASYNC_UNLOCK, 1)?;
            m.ProcessMessage(MFT_MESSAGE_SET_D3D_MANAGER, gpu.manager.as_raw() as usize)?;
            Some(m.cast::<IMFMediaEventGenerator>()?)
        } else {
            None
        };
        let ty = |s: &GUID| -> Result<IMFMediaType> {
            let t = MFCreateMediaType()?;
            t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
            t.SetGUID(&MF_MT_SUBTYPE, s)?;
            t.SetUINT64(&MF_MT_FRAME_SIZE, (w as u64) << 32 | h as u64)?;
            t.SetUINT64(&MF_MT_FRAME_RATE, (fps as u64) << 32 | 1)?;
            t.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, 1 << 32 | 1)?;
            t.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
            t.SetUINT32(&MF_MT_VIDEO_PRIMARIES, MFVideoPrimaries_BT709.0 as u32)?;
            t.SetUINT32(&MF_MT_TRANSFER_FUNCTION, MFVideoTransFunc_709.0 as u32)?;
            t.SetUINT32(&MF_MT_YUV_MATRIX, MFVideoTransferMatrix_BT709.0 as u32)?;
            t.SetUINT32(&MF_MT_VIDEO_NOMINAL_RANGE, MFNominalRange_16_235.0 as u32)?;
            Ok(t)
        };
        let o = ty(&MFVideoFormat_H264)?;
        o.SetUINT32(&MF_MT_AVG_BITRATE, bitrate)?;
        o.SetUINT32(&MF_MT_MPEG2_PROFILE, eAVEncH264VProfile_High.0 as u32)?;
        if let Ok(c) = m.cast::<ICodecAPI>() {
            let _ = c.SetValue(&CODECAPI_AVEncCommonRateControlMode, &u32v(eAVEncCommonRateControlMode_PeakConstrainedVBR.0 as u32));
            let _ = c.SetValue(&CODECAPI_AVEncCommonMeanBitRate, &u32v(bitrate));
            let _ = c.SetValue(&CODECAPI_AVEncCommonMaxBitRate, &u32v(bitrate / 2 * 3));
            let _ = c.SetValue(&CODECAPI_AVEncMPVGOPSize, &u32v(fps * 2));
            let _ = c.SetValue(&CODECAPI_AVEncMPVDefaultBPictureCount, &u32v(0));
            let _ = c.SetValue(&CODECAPI_AVLowLatencyMode, &boolv(false));
        }
        m.SetOutputType(0, &o, 0)?;
        let i = ty(&MFVideoFormat_NV12)?;
        m.SetInputType(0, &i, 0)?;
        let alloc = if hard {
            let mut p = std::ptr::null_mut();
            MFCreateVideoSampleAllocatorEx(&IMFVideoSampleAllocatorEx::IID, &mut p)?;
            let a = IMFVideoSampleAllocatorEx::from_raw(p);
            a.SetDirectXManager(&gpu.manager)?;
            let mut at = None;
            MFCreateAttributes(&mut at, 2)?;
            let at = at.unwrap();
            at.SetUINT32(&MF_SA_D3D11_BINDFLAGS, (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_VIDEO_ENCODER.0) as u32)?;
            at.SetUINT32(&MF_SA_D3D11_USAGE, D3D11_USAGE_DEFAULT.0 as u32)?;
            a.InitializeSampleAllocatorEx(4, 16, &at, &i)?;
            Some(a)
        } else {
            None
        };
        let info = m.GetOutputStreamInfo(0)?;
        let provides = info.dwFlags & (MFT_OUTPUT_STREAM_PROVIDES_SAMPLES.0 | MFT_OUTPUT_STREAM_CAN_PROVIDE_SAMPLES.0) as u32 != 0;
        let own = (!provides).then_some(info.cbSize.max(w * h * 2));
        m.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0)?;
        m.ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0)?;
        Ok(H264 { mft: m, events, alloc, own, need: 0, wait: VecDeque::new(), drained: false })
    }

    /// 1 枚分の NV12 を作る。空きがなければ `None`。
    fn make(&self, gpu: &Gpu, conv: &ToNv12, from: &Target, time: i64, dur: i64) -> Result<Option<IMFSample>> {
        unsafe {
            let s = match &self.alloc {
                Some(a) => {
                    let s = match a.AllocateSample() {
                        Ok(s) => s,
                        Err(e) if e.code() == MF_E_SAMPLEALLOCATOR_EMPTY => return Ok(None),
                        Err(e) => return Err(e),
                    };
                    let b = s.GetBufferByIndex(0)?;
                    let d: IMFDXGIBuffer = b.cast()?;
                    let mut p = std::ptr::null_mut();
                    d.GetResource(&ID3D11Texture2D::IID, &mut p)?;
                    let t = ID3D11Texture2D::from_raw(p);
                    conv.run(&t, d.GetSubresourceIndex()?)?;
                    b.SetCurrentLength(b.GetMaxLength()?)?;
                    s
                }
                None => {
                    let t = nv12(gpu, from.w, from.h, D3D11_USAGE_DEFAULT)?;
                    conv.run(&t, 0)?;
                    let c = nv12(gpu, from.w, from.h, D3D11_USAGE_STAGING)?;
                    gpu.ctx.CopyResource(&c, &t);
                    let mut m = D3D11_MAPPED_SUBRESOURCE::default();
                    gpu.ctx.Map(&c, 0, D3D11_MAP_READ, 0, Some(&mut m))?;
                    let (w, h) = (from.w as usize, from.h as usize);
                    let mut v = Vec::with_capacity(w * h * 3 / 2);
                    for y in 0..h * 3 / 2 {
                        v.extend_from_slice(std::slice::from_raw_parts((m.pData as *const u8).add(y * m.RowPitch as usize), w));
                    }
                    gpu.ctx.Unmap(&c, 0);
                    sample(&v, 0, 0)?
                }
            };
            s.SetSampleTime(time)?;
            s.SetSampleDuration(dur)?;
            Ok(Some(s))
        }
    }

    fn pump(&mut self, out: &mut Vec<(i64, Vec<u8>)>) -> Result<()> {
        unsafe {
            let Some(ev) = self.events.clone() else {
                while let Some(s) = self.wait.pop_front() {
                    self.mft.ProcessInput(0, &s, 0)?;
                    self.pull(out)?;
                }
                return Ok(());
            };
            loop {
                while self.need > 0 {
                    let Some(s) = self.wait.pop_front() else { break };
                    self.mft.ProcessInput(0, &s, 0)?;
                    self.need -= 1;
                }
                let e = match ev.GetEvent(MF_EVENT_FLAG_NO_WAIT) {
                    Ok(e) => e,
                    Err(e) if e.code() == MF_E_NO_EVENTS_AVAILABLE => return Ok(()),
                    Err(e) => return Err(e),
                };
                match MF_EVENT_TYPE(e.GetType()? as i32) {
                    x if x == METransformNeedInput => self.need += 1,
                    x if x == METransformHaveOutput => match take(&self.mft, self.own) {
                        Ok(s) => out.push((s.GetSampleTime()?, bytes(&s)?)),
                        Err(e) if e.code() == MF_E_TRANSFORM_STREAM_CHANGE => {
                            let t = self.mft.GetOutputAvailableType(0, 0)?;
                            self.mft.SetOutputType(0, &t, 0)?;
                        }
                        Err(e) => return Err(e),
                    },
                    x if x == METransformDrainComplete => self.drained = true,
                    _ => {}
                }
            }
        }
    }

    unsafe fn pull(&self, out: &mut Vec<(i64, Vec<u8>)>) -> Result<()> {
        loop {
            match take(&self.mft, self.own) {
                Ok(s) => out.push((s.GetSampleTime()?, bytes(&s)?)),
                Err(e) if e.code() == MF_E_TRANSFORM_NEED_MORE_INPUT => return Ok(()),
                Err(e) => return Err(e),
            }
        }
    }

    fn finish(&mut self, out: &mut Vec<(i64, Vec<u8>)>) -> Result<()> {
        let t = now_ns();
        while !self.wait.is_empty() && now_ns() - t < 1_000_000_000 {
            self.pump(out)?;
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        unsafe {
            self.mft.ProcessMessage(MFT_MESSAGE_NOTIFY_END_OF_STREAM, 0)?;
            self.mft.ProcessMessage(MFT_MESSAGE_COMMAND_DRAIN, 0)?;
            if self.events.is_none() {
                return self.pull(out);
            }
        }
        while !self.drained && now_ns() - t < 3_000_000_000 {
            self.pump(out)?;
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        Ok(())
    }
}

fn nv12(gpu: &Gpu, w: u32, h: u32, usage: D3D11_USAGE) -> Result<ID3D11Texture2D> {
    let read = usage == D3D11_USAGE_STAGING;
    let d = D3D11_TEXTURE2D_DESC {
        Width: w,
        Height: h,
        MipLevels: 1,
        ArraySize: 1,
        Format: DXGI_FORMAT_NV12,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Usage: usage,
        BindFlags: if read { 0 } else { D3D11_BIND_RENDER_TARGET.0 as u32 },
        CPUAccessFlags: if read { D3D11_CPU_ACCESS_READ.0 as u32 } else { 0 },
        ..Default::default()
    };
    let mut t = None;
    unsafe { gpu.dev.CreateTexture2D(&d, None, Some(&mut t))? };
    Ok(t.unwrap())
}

/// 映像の量に合わせたビットレート。
fn bitrate(w: u32, h: u32, fps: u32) -> u32 {
    ((w as f64 * h as f64 * fps as f64 * 0.13) as u32).clamp(6_000_000, 60_000_000)
}

/// 合成して圧縮する 1 本分の仕事。
struct Job {
    gpu: Arc<Gpu>,
    size: (u32, u32),
    fps: u32,
    rate: u32,
    t0: u64,
    stop: Arc<Event>,
    mix: Arc<Mutex<Mix>>,
    scene: Arc<Mutex<Scene>>,
    paused: Arc<AtomicBool>,
    length: Arc<AtomicU64>,
    dropped: Arc<AtomicU64>,
}

impl Job {
    fn run(self, mut sink: Sink) -> Result<()> {
        let (gpu, size, fps, mut t0) = (&*self.gpu, self.size, self.fps as u64, self.t0);
        let comp = Compositor::new(gpu)?;
        let target = gpu.target(size.0, size.1, DXGI_FORMAT_B8G8R8A8_UNORM)?;
        let conv = ToNv12::new(gpu, &target)?;
        let (mut enc, name) = H264::new(gpu, size.0, size.1, self.fps, self.rate)?;
        log(format!("recording {}x{} with {name}", size.0, size.1));
        let mut aac = Aac::new();
        let step = 10_000_000 / fps as i64;
        let sound = |now: u64, t0: u64| (now.saturating_sub(t0) as u128 * RATE as u128 / 1_000_000_000) as u64;
        let mut i = 0u64;
        loop {
            if self.paused.load(Relaxed) {
                // 止めている間は時計も止める。再開すると、続きからつながる
                let from = now_ns();
                self.mix.lock().unwrap().paused = true;
                while self.paused.load(Relaxed) && !self.stop.wait(10) {}
                let over = self.paused.load(Relaxed);
                let gap = now_ns() - from;
                let mut m = self.mix.lock().unwrap();
                m.skip(gap);
                m.paused = false;
                t0 += gap;
                if over {
                    break;
                }
            }
            // 決まった間隔で 1 枚ずつ。遅れたら、その分は飛ばす
            let due = t0 + i * 1_000_000_000 / fps;
            let now = now_ns();
            if self.stop.wait(if due > now { ((due - now) / 1_000_000) as u32 } else { 0 }) {
                break;
            }
            let late = now_ns().saturating_sub(due) * fps / 1_000_000_000;
            if late > 0 {
                self.dropped.fetch_add(late, Relaxed);
                i += late;
            }
            let time = i as i64 * 10_000_000 / fps as i64;
            self.length.store(i * 1000 / fps, Relaxed);
            i += 1;
            let scene = self.scene.lock().unwrap().clone();
            draw(gpu, &comp, &target.rtv, (size.0 as f32, size.1 as f32), &scene);
            match enc.make(gpu, &conv, &target, time, step)? {
                Some(s) if enc.wait.len() < 8 => enc.wait.push_back(s),
                _ => {
                    self.dropped.fetch_add(1, Relaxed);
                }
            }
            let (mut v, mut a) = (vec![], vec![]);
            enc.pump(&mut v)?;
            // 音は、遅れて届く分を待ってから混ぜる
            let pcm = self.mix.lock().unwrap().take(sound(now_ns(), t0 + 300_000_000));
            aac.push(&pcm, &mut a)?;
            sink.write(v, a, &aac)?;
        }
        let (mut v, mut a) = (vec![], vec![]);
        enc.finish(&mut v)?;
        // 音は、最後の絵のところで終える
        let pcm = self.mix.lock().unwrap().take(sound(t0 + i * 1_000_000_000 / fps, t0));
        aac.push(&pcm, &mut a)?;
        aac.finish(&mut a)?;
        sink.write(v, a, &aac)?;
        sink.finish()
    }
}

/// 場面を、指定の大きさで描く。動きの途中ではなく、落ち着いた配置を使う。
pub fn draw(gpu: &Gpu, comp: &Compositor, rtv: &ID3D11RenderTargetView, size: (f32, f32), scene: &Scene) {
    let frames = scene.frames();
    let layers = scene.layers(&frames, scene.views(&frames), [None, None], size, |r: [Option<Rect>; 2]| r.map(|r| r.map(|r| (r, 1.0))));
    comp.draw(gpu, rtv, size.0, size.1, &scene.back, &layers, None);
}

/// 音の届いた時刻。映像に足した遅延と揃える。
pub fn sound_time(v: &Voice) -> u64 {
    now_ns() + v.delay_ms.load(Relaxed) as u64 * 1_000_000
}
