//! 送信元ごとの音声の再生。共有モードの WASAPI で、このプロセス自身の音として鳴らす。
//! Discord の「アプリを共有」は、この音をそのまま拾う。

use crate::util::{log, Event};
use receiver_core::resample::Resampler;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use windows::core::{Result, HSTRING, PWSTR};
use windows::Win32::Devices::FunctionDiscovery::PKEY_Device_FriendlyName;
use windows::Win32::Media::Audio::*;
use windows::Win32::System::Com::*;

pub const RATE: u32 = 44100;

/// 出力先の指定。`none` は鳴らさない(試験用)。
pub const SILENT: &str = "none";

#[derive(Clone, Debug, PartialEq)]
pub struct Output {
    pub id: String,
    pub name: String,
}

unsafe fn take(p: PWSTR) -> String {
    let s = p.to_string().unwrap_or_default();
    CoTaskMemFree(Some(p.0 as _));
    s
}

pub fn outputs() -> Vec<Output> {
    unsafe {
        let r = || -> Result<Vec<Output>> {
            let e: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
            let c = e.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE)?;
            let mut v = vec![];
            for i in 0..c.GetCount()? {
                let d = c.Item(i)?;
                let name = d.OpenPropertyStore(STGM_READ)?.GetValue(&PKEY_Device_FriendlyName)?.to_string();
                v.push(Output { id: take(d.GetId()?), name });
            }
            Ok(v)
        };
        r().unwrap_or_default()
    }
}

/// 試験で、Windows 側を消音にしたまま鳴らす。
pub static HUSH: AtomicBool = AtomicBool::new(false);

/// 試験で、鳴らすはずだった音(48 kHz、2 チャンネル、f32)を残す先。
pub static DUMP: Mutex<Option<std::fs::File>> = Mutex::new(None);

/// 送信元 1 台分の音声。
pub struct Voice {
    queue: Mutex<VecDeque<f32>>,
    /// 音量(0〜1)。
    volume: AtomicU32,
    muted: AtomicBool,
    balance: AtomicU32,
    /// 全体の音量。
    master: AtomicU32,
    /// 溜め方(0: 少なめ、1: 標準、2: 多め)。
    pub hold: AtomicU32,
    /// 端末側の音量(倍率)。
    sender: AtomicU32,
    pub delay_ms: AtomicU32,
    output: Mutex<String>,
    changed: AtomicBool,
    stop: AtomicBool,
    pub underruns: AtomicU64,
    /// 受け取った量と、出力へ渡した量(1/44100 秒単位)。溜まりすぎて捨てた量は `dropped`。
    pub fed: AtomicU64,
    pub played: AtomicU64,
    pub dropped: AtomicU64,
    /// 直近の音の大きさ。操作部のメーターに使う。
    peak: AtomicU32,
    /// 実際に鳴らした左右の大きさ。
    level: [AtomicU32; 2],
    /// いまの遅れ(ミリ秒)。
    pub latency: AtomicU32,
    thread: Mutex<Option<JoinHandle<()>>>,
}

const MIN_TARGET: f64 = 0.012;
const MAX_TARGET: f64 = 0.250;
/// 溜め方ごとの、始めの溜まりと、いちばん減ったときに残しておく余裕(秒)。
const HOLDS: [(f64, f64); 3] = [(0.020, 0.004), (0.030, 0.010), (0.090, 0.045)];

impl Voice {
    pub fn new(output: &str) -> Arc<Voice> {
        Arc::new(Voice {
            queue: Mutex::default(),
            volume: AtomicU32::new(1f32.to_bits()),
            muted: AtomicBool::new(false),
            balance: AtomicU32::new(0),
            master: AtomicU32::new(1f32.to_bits()),
            hold: AtomicU32::new(1),
            sender: AtomicU32::new(1f32.to_bits()),
            delay_ms: AtomicU32::new(0),
            output: Mutex::new(output.into()),
            changed: AtomicBool::new(false),
            stop: AtomicBool::new(true),
            underruns: AtomicU64::new(0),
            fed: AtomicU64::new(0),
            played: AtomicU64::new(0),
            dropped: AtomicU64::new(0),
            peak: AtomicU32::new(0),
            level: Default::default(),
            latency: AtomicU32::new(0),
            thread: Mutex::new(None),
        })
    }

    pub fn set_all(&self, volume: f32, muted: bool, balance: f32, master: f32, hold: u32) {
        self.balance.store(balance.clamp(-1.0, 1.0).to_bits(), Relaxed);
        self.master.store(master.clamp(0.0, 1.0).to_bits(), Relaxed);
        self.hold.store(hold, Relaxed);
        self.set(volume, muted);
    }
    /// 左右それぞれの大きさ(0〜1)。
    pub fn level(&self) -> [f32; 2] {
        self.level.each_ref().map(|l| f32::from_bits(l.load(Relaxed)))
    }
    pub fn set(&self, volume: f32, muted: bool) {
        self.volume.store(volume.clamp(0.0, 1.0).to_bits(), Relaxed);
        self.muted.store(muted, Relaxed);
    }
    pub fn set_sender_db(&self, db: f32) {
        let g = if db <= -144.0 { 0.0 } else { 10f32.powf(db / 20.0) };
        self.sender.store(g.to_bits(), Relaxed);
    }
    pub fn set_output(&self, id: &str) {
        let mut o = self.output.lock().unwrap();
        if *o != id {
            *o = id.into();
            self.changed.store(true, Relaxed);
        }
    }
    /// 左右それぞれの、聞こえる音量。
    pub fn gains(&self) -> [f32; 2] {
        let (g, b) = (self.gain(), f32::from_bits(self.balance.load(Relaxed)));
        [g * (1.0 - b.max(0.0)), g * (1.0 + b.min(0.0))]
    }
    /// 聞こえる音量(端末側と全体の音量も含む)。
    pub fn gain(&self) -> f32 {
        if self.muted.load(Relaxed) {
            return 0.0;
        }
        // 耳の感じ方に近づけるため、つまみの位置を 2 乗する
        let v = f32::from_bits(self.volume.load(Relaxed));
        let m = f32::from_bits(self.master.load(Relaxed));
        v * v * m * m * f32::from_bits(self.sender.load(Relaxed))
    }
    pub fn peak(&self) -> f32 {
        f32::from_bits(self.peak.load(Relaxed))
    }

    pub fn start(self: &Arc<Self>) {
        self.stop();
        self.stop.store(false, Relaxed);
        self.queue.lock().unwrap().clear();
        let s = self.clone();
        *self.thread.lock().unwrap() = std::thread::Builder::new().name("voice".into()).spawn(move || s.run()).ok();
    }
    /// 止めるよう伝えるだけで、鳴り終わりを待たない。次に始めるときに待つ。
    pub fn end(&self) {
        self.stop.store(true, Relaxed);
    }
    pub fn stop(&self) {
        self.stop.store(true, Relaxed);
        if let Some(t) = self.thread.lock().unwrap().take() {
            let _ = t.join();
        }
        self.peak.store(0, Relaxed);
        self.level.iter().for_each(|l| l.store(0, Relaxed));
    }
    /// 出力まで届いた量。音が出ないときに、どこで止まったかを見る。
    pub fn flow(&self) -> String {
        let s = |a: &AtomicU64| a.load(Relaxed) as f32 / RATE as f32;
        format!("to output {:.1} s of {:.1} s, discarded {:.1} s, gain {:.2}", s(&self.played), s(&self.fed), s(&self.dropped), self.gain())
    }
    pub fn flush(&self) {
        self.queue.lock().unwrap().clear();
    }
    pub fn feed(&self, pcm: &[f32]) {
        let mut q = self.queue.lock().unwrap();
        q.extend(pcm);
        self.fed.fetch_add(pcm.len() as u64 / 2, Relaxed);
        // 再生側が止まっていても、際限なく溜めない
        let max = (RATE as usize * 2) * (2000 + self.delay_ms.load(Relaxed) as usize) / 1000;
        if q.len() > max {
            let n = (q.len() - max) & !1;
            q.drain(..n);
            self.dropped.fetch_add(n as u64 / 2, Relaxed);
        }
        let p = pcm.iter().fold(0f32, |a, b| a.max(b.abs()));
        let old = self.peak();
        self.peak.store(p.max(old * 0.9).to_bits(), Relaxed);
    }

    fn run(&self) {
        crate::thread_role(crate::Role::Media);
        while !self.stop.load(Relaxed) {
            self.changed.store(false, Relaxed);
            let id = self.output.lock().unwrap().clone();
            let r = if id == SILENT { self.play_silent() } else { self.play(&id) };
            if let Err(e) = r {
                log(format!("audio output: {:08x}", e.code().0));
                // 出力先がなくなった。既定の機器で鳴らし直すまで少し待つ
                for _ in 0..10 {
                    if self.stop.load(Relaxed) || self.changed.load(Relaxed) {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(100));
                }
            }
        }
        self.peak.store(0, Relaxed);
        self.level.iter().for_each(|l| l.store(0, Relaxed));
    }

    /// 止めるときも、いきなり切らずに下げてから終える。
    fn leaving(&self, m: &mut Mixer, more: &mut u32) -> bool {
        if self.idle() {
            return false;
        }
        m.closing = true;
        *more += 1;
        m.gain == [0.0; 2] || *more > 8
    }

    fn idle(&self) -> bool {
        !self.stop.load(Relaxed) && !self.changed.load(Relaxed)
    }

    /// 時計だけを進める。
    fn play_silent(&self) -> Result<()> {
        let mut m = Mixer::new(48000);
        let mut out = vec![];
        let t = Instant::now();
        let mut done = 0u64;
        let mut more = 0;
        while !self.leaving(&mut m, &mut more) {
            std::thread::sleep(Duration::from_millis(10));
            let want = (t.elapsed().as_secs_f64() * 48000.0) as u64;
            m.fill(self, (want - done) as usize, 0.0, &mut out);
            done = want;
            if let Some(f) = DUMP.lock().unwrap().as_mut() {
                let b: Vec<u8> = out.iter().flat_map(|v| v.to_le_bytes()).collect();
                let _ = std::io::Write::write_all(f, &b);
            }
        }
        Ok(())
    }

    fn play(&self, id: &str) -> Result<()> {
        unsafe {
            let e: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
            let default = || e.GetDefaultAudioEndpoint(eRender, eConsole);
            // 指定した機器が外されていたら、既定の機器で鳴らす
            let named = if id.is_empty() { None } else { e.GetDevice(&HSTRING::from(id)).ok() };
            let named = named.filter(|d| d.GetState().is_ok_and(|s| s == DEVICE_STATE_ACTIVE));
            let follow = named.is_none();
            let dev = match named {
                Some(d) => d,
                None => default()?,
            };
            let current = take(dev.GetId()?);
            let c: IAudioClient3 = dev.Activate(CLSCTX_ALL, None)?;
            let fmt = c.GetMixFormat()?;
            let (rate, ch, bits) = ((*fmt).nSamplesPerSec, (*fmt).nChannels as usize, (*fmt).wBitsPerSample);
            let ready = Event::new();
            let (mut def, mut unit, mut min, mut max) = (0, 0, 0, 0);
            let short = c.GetSharedModeEnginePeriod(fmt, &mut def, &mut unit, &mut min, &mut max);
            let r = match short {
                Ok(()) => c.InitializeSharedAudioStream(AUDCLNT_STREAMFLAGS_EVENTCALLBACK, min, fmt, None),
                Err(e) => Err(e),
            };
            let c: IAudioClient = match r {
                Ok(()) => windows::core::Interface::cast(&c)?,
                Err(_) => {
                    let c: IAudioClient = dev.Activate(CLSCTX_ALL, None)?;
                    c.Initialize(AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_EVENTCALLBACK, 200_000, 0, fmt, None)?;
                    c
                }
            };
            CoTaskMemFree(Some(fmt as _));
            if bits != 32 {
                return Err(AUDCLNT_E_UNSUPPORTED_FORMAT.into());
            }
            c.SetEventHandle(ready.0)?;
            let size = c.GetBufferSize()?;
            let r: IAudioRenderClient = c.GetService()?;
            let mut m = Mixer::new(rate);
            let mut out: Vec<f32> = vec![];
            if HUSH.load(Relaxed) {
                let v: ISimpleAudioVolume = c.GetService()?;
                v.SetMute(true, std::ptr::null())?;
                if !v.GetMute()?.as_bool() {
                    return Err(windows::Win32::Foundation::E_ABORT.into());
                }
            }
            c.Start()?;
            let mut checked = Instant::now();
            let mut more = 0;
            while !self.leaving(&mut m, &mut more) {
                if !ready.wait(if m.closing { 20 } else { 500 }) {
                    continue;
                }
                let n = size - c.GetCurrentPadding()?;
                if n > 0 {
                    m.fill(self, n as usize, (size - n) as f64 / rate as f64, &mut out);
                    let p = r.GetBuffer(n)? as *mut f32;
                    let d = std::slice::from_raw_parts_mut(p, n as usize * ch);
                    for (o, i) in d.chunks_exact_mut(ch).zip(out.chunks_exact(2)) {
                        o.fill(0.0);
                        if ch == 1 {
                            o[0] = (i[0] + i[1]) * 0.5;
                        } else {
                            o[..2].copy_from_slice(i);
                        }
                    }
                    r.ReleaseBuffer(n, 0)?;
                }
                // 既定の機器が切り替わったら付いていく
                if follow && checked.elapsed() > Duration::from_secs(1) {
                    checked = Instant::now();
                    if default().and_then(|d| d.GetId()).map(|p| take(p)).is_ok_and(|i| i != current) {
                        break;
                    }
                }
            }
            // 下げ終えた音が出きるまで待つ
            for _ in 0..15 {
                if c.GetCurrentPadding()? == 0 {
                    break;
                }
                std::thread::sleep(Duration::from_millis(2));
            }
            c.Stop()?;
            Ok(())
        }
    }
}

/// 待ち行列から取り出し、速さを微調整しながら出力の周波数に直す。
struct Mixer {
    rs: Resampler,
    rate: f64,
    ready: Vec<f32>,
    /// 目標の溜まり具合(秒)。途切れたら増やし、安定していれば少しずつ戻す。
    target: f64,
    level: f64,
    running: bool,
    gain: [f32; 2],
    /// この 1 秒ほどで、いちばん減ったときの残り(秒)と、測り始めてからの時間。
    floor: (f64, f64),
    closing: bool,
    chunk: Vec<f32>,
}

impl Mixer {
    fn new(rate: u32) -> Mixer {
        Mixer {
            rs: Resampler::new(RATE, rate),
            rate: rate as f64,
            ready: vec![],
            target: 0.0,
            level: 0.0,
            running: false,
            gain: [0.0; 2],
            floor: (f64::MAX, 0.0),
            closing: false,
            chunk: vec![],
        }
    }

    fn fill(&mut self, v: &Voice, frames: usize, pending: f64, out: &mut Vec<f32>) {
        out.clear();
        let (first, spare) = HOLDS[v.hold.load(Relaxed).min(2) as usize];
        if self.target == 0.0 {
            self.target = first;
        }
        let want = self.target + v.delay_ms.load(Relaxed) as f64 / 1000.0;
        let mut q = v.queue.lock().unwrap();
        let held = (q.len() / 2) as f64 / RATE as f64;
        if !self.running {
            if held >= want {
                self.running = true;
                self.level = held;
                self.floor = (f64::MAX, 0.0);
            }
        } else {
            self.level += (held - self.level) * 0.02;
            // 溜まりすぎたら、少しずつではなく一度に戻す
            if held > want + 0.15 {
                let n = ((held - want) * RATE as f64) as usize * 2;
                q.drain(..n);
                v.dropped.fetch_add(n as u64 / 2, Relaxed);
                self.level = want;
            }
        }
        if self.running {
            let trim = 1.0 + ((self.level - want) * 0.2).clamp(-0.005, 0.005);
            while self.ready.len() < frames * 2 {
                let need = ((frames * 2 - self.ready.len()) as f64 / 2.0 * self.rs.step * trim).ceil() as usize + 1;
                let n = (need * 2).min(q.len());
                if n == 0 {
                    // 途切れた。次からは多めに溜める
                    v.underruns.fetch_add(1, Relaxed);
                    self.running = false;
                    self.target = (self.target + 0.010).min(MAX_TARGET);
                    break;
                }
                self.chunk.clear();
                self.chunk.extend(q.drain(..n));
                v.played.fetch_add(n as u64 / 2, Relaxed);
                self.rs.process(&self.chunk, trim, &mut self.ready);
            }
            if self.running {
                // 届き方の揺れに合わせる。いちばん減ったときの残りが、いつも余裕より多ければ縮める
                let rest = (q.len() / 2) as f64 / RATE as f64 - (want - self.target);
                let t = frames as f64 / self.rate;
                self.floor = (self.floor.0.min(rest), self.floor.1 + t);
                if rest < spare {
                    self.target = (self.target + (spare - rest) * 0.25).min(MAX_TARGET);
                }
                if self.floor.1 >= 1.5 {
                    let more = self.floor.0 - spare;
                    if more > 0.0 {
                        self.target = (self.target - (more * 0.5).min(0.006)).max(MIN_TARGET);
                    }
                    self.floor = (f64::MAX, 0.0);
                }
            }
        }
        drop(q);
        v.latency.store(((held + pending) * 1000.0) as u32, Relaxed);
        let n = self.ready.len().min(frames * 2);
        out.extend(self.ready.drain(..n));
        // 途切れ目は、最後の値から滑らかに 0 へ下げる
        let (mut l, mut r) = if n >= 2 { (out[n - 2], out[n - 1]) } else { (0.0, 0.0) };
        while out.len() < frames * 2 {
            l *= 0.97;
            r *= 0.97;
            out.extend([l, r]);
        }
        if !self.running && n == 0 {
            // 途切れている間に 0 へ戻し、戻ったときは短く上げる
            self.gain = [0.0; 2];
        }
        let to = if self.closing { [0.0; 2] } else { v.gains() };
        let step = 1.0 / (self.rate as f32 * 0.015);
        for s in out.chunks_exact_mut(2) {
            for i in 0..2 {
                self.gain[i] += (to[i] - self.gain[i]).clamp(-step, step);
                s[i] = (s[i] * self.gain[i]).clamp(-1.0, 1.0);
            }
        }
        let fall = (-(frames as f32 / self.rate as f32) * 6.0).exp();
        for (i, l) in v.level.iter().enumerate() {
            let p = out.iter().skip(i).step_by(2).fold(0f32, |a, b| a.max(b.abs()));
            l.store(p.max(f32::from_bits(l.load(Relaxed)) * fall).to_bits(), Relaxed);
        }
    }
}
