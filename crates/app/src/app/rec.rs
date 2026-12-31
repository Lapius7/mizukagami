//! 録画、静止画、直前の保存。

use super::*;
use crate::record::{output_size, Mix, Mixed, Raw, Ring};
use receiver_core::settings::Record;
use windows::Win32::System::SystemInformation::GetLocalTime;

enum Take {
    /// 見えている配置のまま 1 本にする。
    Mix(Arc<Mixed>),
    /// 端末ごとに、受け取ったまま残す。
    Raw(Vec<(u32, Arc<Raw>)>),
}

pub struct Rec {
    take: Take,
    /// 保存先の、端末名などを付ける前の名前。
    base: PathBuf,
    /// 書き始めた時刻。
    from: Option<f64>,
}

/// 直前を残し続けているもの。
pub struct Replay {
    mix: Arc<Mixed>,
    ring: Arc<Mutex<Ring>>,
}

/// 保存し終えたもの。
pub struct Saved {
    pub video: bool,
    pub files: Vec<PathBuf>,
    pub ok: bool,
    pub copied: bool,
}

/// 機種の名前。利用者が付けた端末名は、ファイル名に使わない。
fn kind(model: &str) -> &str {
    ["iPad", "iPhone", "iPod", "Mac"].into_iter().find(|k| model.starts_with(k)).unwrap_or("Device")
}

impl App {
    pub fn folder(&self) -> PathBuf {
        if self.o.test.is_some() && self.set.folder.is_empty() {
            return self.o.dir.join("out");
        }
        if !self.set.folder.is_empty() {
            return self.set.folder.clone().into();
        }
        self.videos.clone().unwrap_or_else(|| self.o.dir.clone()).join(brand::NAME)
    }

    /// 日時を付けた名前。保存先を作れなければ知らせる。
    fn name(&mut self, ext: &str) -> Option<PathBuf> {
        let d = self.folder();
        if let Err(e) = std::fs::create_dir_all(&d) {
            log(format!("save folder: {:?}", e.kind()));
            let w = self.m.w;
            self.toast(w.t("保存先のフォルダーを使えません", "Can’t use the save folder").into(), Tone::Bad, Some((w.t("保存先を変える", "Change folder").into(), Cmd::PickFolder)));
            return None;
        }
        let t = unsafe { GetLocalTime() };
        Some(d.join(format!("{} {:04}-{:02}-{:02} {:02}-{:02}-{:02}.{ext}", brand::NAME, t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond)))
    }

    /// 録画と静止画に使う場面。操作部と計測は入れない。
    pub fn plain(&self) -> Scene {
        let mut s = self.stage.scene.lock().unwrap().clone();
        s.ui = None;
        s
    }

    /// 録画中の場面を、いまの配置に合わせる。
    pub fn film(&self) {
        let s = self.plain();
        if let Some(Rec { take: Take::Mix(m), .. }) = &self.rec {
            *m.scene.lock().unwrap() = s.clone();
        }
        if let Some(r) = &self.ring {
            *r.mix.scene.lock().unwrap() = s;
        }
    }

    /// 音の行き先を、録画と直前の保存の両方につなぐ。
    pub fn wire(&mut self) {
        let mut v: Vec<Arc<Mutex<Mix>>> = vec![];
        if let Some(Rec { take: Take::Mix(m), .. }) = &self.rec {
            v.push(m.mix.clone());
        }
        v.extend(self.ring.as_ref().map(|r| r.mix.mix.clone()));
        for s in &self.sources {
            s.record_mix(v.clone());
            s.keep_gop.store(self.set.record == Record::Raw, Relaxed);
        }
        let Some(Rec { take: Take::Raw(list), base, .. }) = &mut self.rec else { return };
        // 途中でつながった端末も残す
        for s in &self.sources {
            if !s.over() && !list.iter().any(|l| l.0 == s.id) {
                let stem = base.file_stem().unwrap_or_default().to_string_lossy();
                let p = base.with_file_name(format!("{stem} {}.mp4", kind(&s.device.model)));
                // 2 台が同じ機種でも、つなぎ直しても、同じ名前を取り合わない。相手のファイルは、まだできていないことがある
                let mut n = 0;
                let p = loop {
                    let q = crate::record::free_name(&p, n);
                    if !list.iter().any(|l| l.1.base == q) {
                        break q;
                    }
                    n += 1;
                };
                list.push((s.id, s.record_raw(p)));
            }
        }
    }

    pub fn record(&mut self) {
        if self.rec.is_some() {
            return self.record_stop(false);
        }
        if self.m.phase != Phase::Live {
            return;
        }
        let Some(p) = self.name("mp4") else { return };
        let p = crate::record::free_name(&p, 0);
        let take = match self.set.record {
            Record::Mixed => {
                let s = self.plain();
                let size = output_size(&s);
                Take::Mix(Arc::new(Mixed::start(self.desk.gpu.clone(), p.clone(), s, size, 60)))
            }
            Record::Raw => Take::Raw(vec![]),
        };
        log(format!("recording starts: {}", self.set.record.key()));
        self.rec = Some(Rec { take, base: p, from: None });
        self.wire();
        self.film();
        self.overlay.wake(ms());
        self.stir();
    }

    /// 書き終えるまで待つのは別のスレッド。`wait` なら、その場で待つ(アプリを閉じるとき)。
    pub fn record_stop(&mut self, wait: bool) {
        let Some(r) = self.rec.take() else { return };
        self.m.rec = None;
        if !wait {
            // 止めたボタンの所から、保存の通知へつなぐ
            let from = self.overlay.rec_at;
            self.saving(self.m.w.t("録画を保存しています", "Saving the recording"), None, from);
        }
        self.sources.iter().for_each(|s| s.stop_raw());
        self.wire();
        self.stir();
        let desk = self.desk.clone();
        let done = move || {
            crate::thread_role(crate::Role::Work);
            let (ok, files) = match r.take {
                Take::Mix(m) => {
                    let ok = m.finish();
                    log(format!("recording ends: {ok}, {} ms, {} bytes, skipped {}", m.length.load(Relaxed), m.bytes.load(Relaxed), m.dropped.load(Relaxed)));
                    (ok, if ok { vec![r.base] } else { vec![] })
                }
                Take::Raw(l) => {
                    let mut files = vec![];
                    let mut ok = true;
                    for (_, w) in l {
                        files.extend(w.finish());
                        ok &= !w.failed.load(Relaxed);
                    }
                    log(format!("recording ends: {ok}, {} files", files.len()));
                    (ok && !files.is_empty(), files)
                }
            };
            desk.send(Note::Saved(Saved { video: true, files, ok, copied: false }));
        };
        if wait {
            done();
        } else {
            std::thread::spawn(done);
        }
    }

    pub fn record_pause(&mut self) {
        if let Some(Rec { take: Take::Mix(m), .. }) = &self.rec {
            m.paused.fetch_xor(true, Relaxed);
            self.stir();
        } else if self.rec.is_some() {
            let w = self.m.w;
            self.toast(w.t("元の画質の録画は一時停止できません。止めて保存してください", "Original-quality recording can’t be paused. Stop it instead").into(), Tone::Info, None);
        }
    }

    /// 保存が終わるまでの通知。終わったら `saved` が同じ通知を書き換える。
    pub fn saving(&mut self, text: &str, pic: Option<Arc<crate::gfx::Target>>, from: Option<receiver_core::layout::Rect>) {
        self.m.toasts.retain(|t| !t.busy);
        self.toast(text.into(), Tone::Info, None);
        if let Some(t) = self.m.toasts.last_mut() {
            (t.pic, t.from, t.busy, t.until) = (pic, from, true, ms() + 60_000.0);
        }
    }

    pub fn shot(&mut self) {
        if self.m.phase != Phase::Live {
            return;
        }
        let Some(p) = self.name(if self.set.shot == receiver_core::settings::ShotFormat::Jpeg { "jpg" } else { "png" }) else { return };
        self.overlay.flash(ms());
        self.dirty = true;
        let (gpu, scene, desk) = (self.desk.gpu.clone(), self.plain(), self.desk.clone());
        let each = self.set.shot_each;
        // 利用者のクリップボードを、試験で書き換えない
        let copy = self.set.shot_copy && self.o.test.is_none();
        let kinds: Vec<String> = self.sources.iter().map(|s| kind(&s.device.model).to_string()).collect();
        std::thread::spawn(move || {
            crate::thread_role(crate::Role::Work);
            let mut files = vec![];
            let mut copied = false;
            let why = |e: windows::core::Error| log(format!("screenshot failed: {:08x}", e.code().0));
            let mut run = |r: windows::core::Result<crate::shot::Image>, p: PathBuf| -> windows::core::Result<()> {
                let i = r?;
                if files.is_empty() {
                    if let Ok(t) = crate::shot::small(&gpu, &i) {
                        desk.send(Note::Took(Arc::new(t)));
                    }
                }
                let p = crate::record::free_name(&p, 0);
                crate::shot::save(&i, &p)?;
                log(format!("screenshot {}x{}", i.w, i.h));
                files.push(p);
                if copy && !copied {
                    copied = crate::shot::copy(&i).is_ok();
                }
                Ok(())
            };
            let mut ok = true;
            if each {
                for (i, k) in kinds.iter().enumerate() {
                    if scene.sources[i].as_ref().is_some_and(|s| s.0.picture().is_some()) {
                        let q = p.with_file_name(format!("{} {k}.{}", p.file_stem().unwrap_or_default().to_string_lossy(), p.extension().unwrap_or_default().to_string_lossy()));
                        ok &= run(crate::shot::take_one(&gpu, &scene, i), q).map_err(why).is_ok();
                    }
                }
            } else {
                ok = run(crate::shot::take(&gpu, &scene), p).map_err(why).is_ok();
            }
            desk.send(Note::Saved(Saved { video: false, ok: ok && !files.is_empty(), files, copied }));
        });
    }

    /// 直前を残すかどうかを、設定といまの状態に合わせる。
    pub fn rings(&mut self, now: f64) {
        let on = self.set.replay > 0 && self.live_at.is_some_and(|t| now - t > 1200.0);
        if on && self.ring.is_none() {
            let (m, ring) = Mixed::replay(self.desk.gpu.clone(), self.plain(), self.set.replay);
            self.ring = Some(Replay { mix: Arc::new(m), ring });
            self.wire();
        } else if !on && self.ring.is_some() {
            self.ring_stop();
        }
        if self.ring.as_ref().is_some_and(|r| r.mix.failed.load(Relaxed)) {
            self.ring_stop();
            self.change(|s| s.replay = 0);
            let t = self.m.w.t("直前の映像を残せませんでした。GPU の圧縮機能を使えません", "Instant replay stopped. The GPU encoder is unavailable");
            self.toast(t.into(), Tone::Bad, None);
        }
        // 録画も、始めてから落ち着くまで少し待つ
        if self.auto && self.live_at.is_some_and(|t| now - t > 1000.0) {
            self.auto = false;
            if self.rec.is_none() && self.set.record_auto {
                self.record();
            }
        }
        if self.rec.is_some() && self.sources.is_empty() {
            self.record_stop(false);
        }
        self.meter(now);
    }
    pub fn ring_stop(&mut self) {
        if let Some(r) = self.ring.take() {
            self.wire();
            std::thread::spawn(move || r.mix.finish());
        }
    }

    pub fn replay_save(&mut self) {
        let w = self.m.w;
        let Some(r) = self.ring.as_ref().filter(|r| r.ring.lock().unwrap().length() > 0) else {
            if self.set.replay == 0 {
                self.toast(w.t("直前の保存はオフです。長さを選ぶと使えます", "Instant replay is off. Choose a length to use it").into(), Tone::Info, Some((w.t("選ぶ", "Choose").into(), Cmd::Tab(Tab::Capture))));
            }
            return;
        };
        let (ring, secs, desk) = (r.ring.clone(), self.set.replay, self.desk.clone());
        let Some(p) = self.name("mp4") else { return };
        let p = crate::record::free_name(&p.with_file_name(format!("{} replay.mp4", p.file_stem().unwrap_or_default().to_string_lossy())), 0);
        let q = p.clone();
        ring.lock().unwrap().save(p, secs, move |ok| desk.send(Note::Saved(Saved { video: true, files: vec![q], ok, copied: false })));
    }

    /// 録画の経過と大きさを画面に渡す。
    fn meter(&mut self, now: f64) {
        let rec = self.rec.as_mut().map(|r| match &r.take {
            Take::Mix(m) => (Recording { secs: (m.length.load(Relaxed) / 1000) as u32, waiting: false, paused: m.paused.load(Relaxed), bytes: m.bytes.load(Relaxed), raw: false }, m.failed.load(Relaxed)),
            Take::Raw(l) => {
                let on = l.iter().any(|l| l.1.started.load(Relaxed));
                if on {
                    r.from.get_or_insert(now);
                }
                let secs = r.from.map_or(0, |t| ((now - t) / 1000.0) as u32);
                (Recording { secs, waiting: !on, paused: false, bytes: l.iter().map(|l| l.1.bytes.load(Relaxed)).sum(), raw: true }, l.iter().any(|l| l.1.failed.load(Relaxed)))
            }
        });
        if rec.is_some_and(|r| r.1) {
            // 書けなくなったら、そこまでを閉じて知らせる
            self.record_stop(false);
            return;
        }
        let mut rec = rec.map(|r| r.0);
        // 大きさは 1 秒に 1 回だけ書き換え、描き直しを増やさない
        if let (Some(a), Some(b)) = (&mut rec, &self.m.rec) {
            if a.secs == b.secs {
                a.bytes = b.bytes;
            }
        }
        if rec != self.m.rec {
            self.m.rec = rec;
            self.stir();
        }
        let rep = (self.set.replay > 0).then(|| self.ring.as_ref().map_or((0, 0), |r| { let r = r.ring.lock().unwrap(); ((r.length() / 1000) as u32, r.size() as u64) }));
        if rep.map(|r| r.0) != self.m.replay.map(|r| r.0) {
            self.m.replay = rep;
            self.stir();
        }
    }

    pub fn saved(&mut self, s: Saved) {
        let w = self.m.w;
        let open = Some((w.t("フォルダーを開く", "Open folder").to_string(), Cmd::OpenFolder));
        let (t, tone) = match (s.video, s.ok) {
            (true, true) if crate::record::MUTE.load(Relaxed) => (w.t("録画を保存しました。この Windows には音の圧縮機能がないため、映像だけです", "Recording saved without sound. This Windows has no audio encoder"), Tone::Info),
            (true, true) => (w.t("録画を保存しました", "Recording saved"), Tone::Good),
            (true, false) if s.files.is_empty() => (w.t("録画できませんでした。区切りになる映像が届く前に終わったか、保存先に書き込めません", "Nothing was recorded. It ended before a key frame arrived, or the folder isn’t writable"), Tone::Bad),
            (true, false) => (w.t("録画が途中で止まりました。そこまでの映像は残っています", "Recording stopped early. The part so far was kept"), Tone::Bad),
            (false, true) if s.copied => (w.t("静止画を保存し、クリップボードにも入れました", "Screenshot saved and copied"), Tone::Good),
            (false, true) => (w.t("静止画を保存しました", "Screenshot saved"), Tone::Good),
            (false, false) => (w.t("静止画を保存できませんでした。保存先を確かめてください", "Couldn’t save the screenshot. Check the folder"), Tone::Bad),
        };
        self.m.saved.extend(s.files);
        let n = self.m.saved.len().saturating_sub(20);
        self.m.saved.drain(..n);
        // 途中の通知があれば、同じ場所で書き換える
        if let Some(b) = self.m.toasts.iter_mut().rev().find(|t| t.busy) {
            (b.text, b.tone, b.action, b.busy, b.until) = (t.into(), tone, open, false, ms() + 5000.0);
            self.dirty = true;
        } else {
            self.toast(t.into(), tone, open);
        }
    }
}
