//! 設定の窓、操作パネルの置き場所、小窓、枠なし、通知領域。

use super::*;
use crate::side::{self, Pane, Which};
use crate::ui::deck::WIDTH;
use crate::ui::prefs::{Ask, Choices, Page, Prefs, PAGES};
use crate::ui::kit::VK_ESCAPE;
use receiver_core::settings::Dock;

/// 操作パネルを、いま出している形。
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Seat {
    /// 出していない。
    Off,
    /// 本体の中に、映像に重ねて出す。
    Inside,
    /// 本体の左右に添える。`true` は左。
    Beside(bool),
    /// 切り離した窓。
    Float,
}

pub struct Set {
    pub pane: Pane,
    pub prefs: Prefs,
    pub choices: Choices,
}

/// 小窓にする前の状態。
pub struct Home {
    pub rect: RECT,
    pub area: f32,
}

fn work(h: HWND) -> RECT {
    let mut mi = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
    let _ = unsafe { GetMonitorInfoW(MonitorFromWindow(h, MONITOR_DEFAULTTONEAREST), &mut mi) };
    mi.rcWork
}
fn rect(h: HWND) -> RECT {
    let mut r = RECT::default();
    let _ = unsafe { GetWindowRect(h, &mut r) };
    r
}

/// 本体に添える窓の場所。本体が低いときは、使える高さまで下へ伸ばす。
fn beside(main: HWND, left: bool) -> RECT {
    let k = unsafe { GetDpiForWindow(main) }.max(96) as f32 / 96.0;
    let (r, wa) = (rect(main), work(main));
    let w = (WIDTH * k).round() as i32;
    let mut h = (r.bottom - r.top).max((600.0 * k) as i32);
    let mut y = r.top;
    if !TEST.get() {
        h = h.min(wa.bottom - wa.top);
        y = y.min(wa.bottom - h).max(wa.top);
    }
    let x = if left { r.left - w } else { r.right };
    RECT { left: x, top: y, right: x + w, bottom: y + h }
}

/// 本体が動いたら、添えた窓も動かす。
pub unsafe fn follow_beside(main: HWND) {
    if let Some((h, left)) = BESIDE.get() {
        let r = beside(main, left);
        let _ = SetWindowPos(HWND(h as *mut _), None, r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOOWNERZORDER);
    }
}

impl App {
    // ---- 操作パネル ----

    /// 横に添える余地。選んだ側になければ反対側も見る。
    fn room(&self) -> Option<bool> {
        let want = self.set.dock == Dock::Left;
        if TEST.get() {
            return Some(want);
        }
        let (r, wa, w) = (rect(self.hwnd), work(self.hwnd), (WIDTH * self.dpi) as i32);
        [want, !want].into_iter().find(|l| if *l { r.left - w >= wa.left } else { r.right + w <= wa.right })
    }

    /// 操作パネルを、いまの窓に合った形で出す。
    pub fn seat_deck(&mut self) {
        let hidden = !unsafe { IsWindowVisible(self.hwnd) }.as_bool();
        let want = if !self.set.deck || self.m.exposed || hidden {
            Seat::Off
        } else if self.inside_only {
            Seat::Inside
        } else if self.set.dock == Dock::Float {
            Seat::Float
        } else if self.m.full || self.m.maximized {
            Seat::Inside
        } else if MODAL.get() || self.glide.is_some() {
            // 動いている間は決め直さない
            return;
        } else {
            self.room().map_or(Seat::Inside, Seat::Beside)
        };
        if want == self.seat {
            return;
        }
        log(format!("panel {want:?}"));
        let front = std::mem::take(&mut self.front);
        self.seat = want;
        self.stir();
        self.m.deck = want == Seat::Inside;
        self.m.deck_open = want != Seat::Off;
        let framed = want == Seat::Float;
        BESIDE.set(None);
        self.side = None;
        let (Seat::Beside(_) | Seat::Float) = want else { return };
        let r = match want {
            Seat::Beside(l) => beside(self.hwnd, l),
            _ => self.float_place(),
        };
        let title = format!("{} - {}", self.m.w.t("操作パネル", "Control panel"), brand::NAME);
        match Pane::open(&self.desk.gpu, Which::Deck, self.hwnd, &title, framed, r, self.o.test.is_some()) {
            Ok(mut p) => {
                if !p.look(self.paper(), self.ui.still, true) {
                    // 写さない約束を守れないときは、写らないと確かめてある重ねた窓の中に出す
                    log("panel can not be kept out of shares");
                    self.inside_only = true;
                    drop(p);
                    return self.seat_deck();
                }
                if let Seat::Beside(l) = want {
                    BESIDE.set(Some((p.hwnd.0 as isize, l)));
                }
                self.side = Some(p);
                self.draw_deck(ms());
                if let Some(p) = &self.side {
                    p.show(front);
                }
            }
            Err(e) => {
                log(format!("panel: {:08x}", e.code().0));
                self.inside_only = true;
                self.seat_deck();
            }
        }
    }

    fn float_place(&self) -> RECT {
        if let Some(p) = self.set.deck_place.filter(|p| p[2] > 200 && p[3] > 200 && self.o.test.is_none()) {
            let r = RECT { left: p[0], top: p[1], right: p[0].saturating_add(p[2]), bottom: p[1].saturating_add(p[3]) };
            // 前に置いた画面がなくなっていたら、本体のそばに出す
            if !unsafe { MonitorFromRect(&r, MONITOR_DEFAULTTONULL) }.is_invalid() {
                return r;
            }
        }
        let (m, wa) = (rect(self.hwnd), work(self.hwnd));
        let (w, h) = Pane::outer(Which::Deck, (380.0 * self.dpi) as i32, (720.0 * self.dpi) as i32, (self.dpi * 96.0) as u32);
        if self.o.test.is_some() {
            return RECT { left: 24000, top: 22000, right: 24000 + w, bottom: 22000 + h };
        }
        let h = h.min(wa.bottom - wa.top);
        let x = (m.right + 12).min(wa.right - w).max(wa.left);
        let y = m.top.min(wa.bottom - h).max(wa.top);
        RECT { left: x, top: y, right: x + w, bottom: y + h }
    }

    /// 切り離した操作パネルの場所を覚える。
    pub fn note_float(&mut self) {
        if let Some(p) = self.side.as_ref().filter(|_| self.seat == Seat::Float) {
            let r = p.rect();
            if unsafe { !IsIconic(p.hwnd).as_bool() } {
                self.set.deck_place = Some([r.left, r.top, r.right - r.left, r.bottom - r.top]);
            }
        }
    }

    /// 開け閉めする。`front` なら、そのままキーボードで操作できるようにする。
    pub fn deck_open(&mut self, on: bool, front: bool) {
        self.front = front && on;
        let was = self.set.deck;
        self.change(|s| s.deck = on);
        if !on {
            self.seat_deck();
            return;
        }
        if !was && self.set.dock != Dock::Float && !self.m.full && !self.m.maximized && self.room().is_none() {
            // 映像を隠さずに済むなら、本体を少しだけずらして横に置く
            let (r, wa, w) = (rect(self.hwnd), work(self.hwnd), (WIDTH * self.dpi).ceil() as i32);
            if r.right - r.left + w <= wa.right - wa.left {
                let left = self.set.dock == Dock::Left;
                let x = if left { r.left.max(wa.left + w) } else { r.left.min(wa.right - w - (r.right - r.left)) };
                let f = |x: i32| [x as f32, r.top as f32, (r.right - r.left) as f32, (r.bottom - r.top) as f32];
                self.glide = Some(Glide { from: f(r.left), to: f(x), start: if self.ui.still { 0.0 } else { ms() } });
                return;
            }
        }
        if self.side.is_some() {
            if let Some(p) = self.side.as_ref().filter(|_| std::mem::take(&mut self.front)) {
                p.show(true);
            }
        } else {
            self.seat_deck();
        }
    }

    pub fn draw_deck(&mut self, now: f64) {
        let Some(mut p) = self.side.take() else { return };
        let (mut s, mut cmds) = (self.set.clone(), vec![]);
        let (d, m, framed) = (&mut self.deck, &self.m, self.seat == Seat::Float);
        p.draw(now, |ui| {
            let (w, h) = ui.p.dips();
            d.draw(ui, m, &mut s, Rect::new(0.0, 0.0, w, h), &mut cmds);
            if !framed && ui.popup.is_none() && ui.key(VK_ESCAPE) {
                cmds.push(Cmd::Deck(false));
            }
        });
        self.side = Some(p);
        self.apply(s);
        cmds.into_iter().for_each(|c| self.run(c));
    }

    /// 本体のほかの窓に届いた操作。
    pub fn aside(&mut self, which: Which, e: Ev) {
        let edge = matches!(e, Ev::Down(..) | Ev::Up(..) | Ev::Double(..) | Ev::Key(_) | Ev::Resized);
        let mods = mods();
        match which {
            Which::Prefs => {
                let Some(p) = &mut self.prefs else { return };
                match e {
                    Ev::Close => return self.prefs_close(),
                    e => p.pane.event(e, mods),
                }
                if edge {
                    self.draw_prefs(ms());
                }
            }
            Which::Deck => {
                let Some(p) = &mut self.side else { return };
                let typing = p.ui.typing();
                match e {
                    Ev::Close => return self.deck_open(false, false),
                    Ev::Key(c) if !typing && p.ui.popup.is_none() => {
                        let arrow = p.ui.focus != 0 && (0x25..=0x28).contains(&c);
                        match self.bound(Key { code: c, mods }).filter(|_| !arrow) {
                            Some(c) => return self.run(c),
                            None => self.side.as_mut().unwrap().event(Ev::Key(c), mods),
                        }
                    }
                    Ev::Resized => {
                        self.note_float();
                        self.save();
                        self.side.as_mut().unwrap().dirty = true;
                    }
                    e => p.event(e, mods),
                }
                if edge {
                    self.draw_deck(ms());
                }
            }
        }
    }

    // ---- 設定 ----

    pub fn prefs_open(&mut self, page: Option<Page>) {
        if let Some(s) = &mut self.prefs {
            if let Some(p) = page {
                s.prefs.go(p);
            }
            s.pane.dirty = true;
            return s.pane.show(true);
        }
        let (k, wa, m) = (self.dpi, work(self.hwnd), rect(self.hwnd));
        let (w, h) = Pane::outer(Which::Prefs, (920.0 * k) as i32, (680.0 * k) as i32, (k * 96.0) as u32);
        let (w, h) = (w.min(wa.right - wa.left), h.min(wa.bottom - wa.top));
        let (x, y) = if self.o.test.is_some() { (24000, 20000) } else { (((m.left + m.right - w) / 2).clamp(wa.left, wa.right - w), ((m.top + m.bottom - h) / 2).clamp(wa.top, wa.bottom - h)) };
        let title = self.prefs_title();
        match Pane::open(&self.desk.gpu, Which::Prefs, self.hwnd, &title, true, RECT { left: x, top: y, right: x + w, bottom: y + h }, self.o.test.is_some()) {
            Ok(pane) => {
                let mut prefs = Prefs::new();
                prefs.go(page.unwrap_or(self.page_was));
                self.prefs = Some(Set { pane, prefs, choices: Choices::default() });
                self.choices();
                self.prefs_look();
                self.draw_prefs(ms());
                if let Some(s) = &self.prefs {
                    s.pane.show(true);
                }
            }
            Err(e) => log(format!("settings: {:08x}", e.code().0)),
        }
        self.listen();
    }
    fn prefs_title(&self) -> String {
        format!("{} - {}", self.m.w.t("設定", "Settings"), brand::NAME)
    }
    pub fn prefs_close(&mut self) {
        if let Some(s) = self.prefs.take() {
            self.page_was = s.prefs.page;
        }
        if self.o.test.is_none() {
            let _ = unsafe { SetForegroundWindow(self.hwnd) };
        }
    }
    /// 配色と、共有に写すかを合わせる。
    pub fn prefs_look(&mut self) {
        let (t, still, hide, title) = (self.paper(), self.ui.still, self.set.hide_settings, self.prefs_title());
        if let Some(s) = &mut self.prefs {
            let ok = s.pane.look(t, still, hide);
            s.choices.seen = !(hide && ok);
            s.pane.title(&title);
        }
        if let Some(p) = &mut self.side {
            p.look(t, still, true);
            p.title(&format!("{} - {}", self.m.w.t("操作パネル", "Control panel"), brand::NAME));
        }
    }

    /// 選択肢を、いまの PC の状態で作り直す。
    pub fn choices(&mut self) {
        let w = self.m.w;
        let auto = |s: &str| vec![(String::new(), s.to_string())];
        let mut adapters = auto(w.t("自動", "Automatic"));
        adapters.extend(crate::net::adapters().into_iter().map(|a| (a.id, format!("{}({})", a.name, if a.fake { w.t("仮想", "virtual") } else if a.wired { w.t("有線", "wired") } else { "Wi-Fi" }))));
        let mut gpus = auto(w.t("自動(画面を出している GPU)", "Automatic (display GPU)"));
        gpus.extend(crate::gfx::adapters().into_iter().map(|a| (a.name.clone(), a.name)));
        let mut mons = auto(w.t("窓のある画面", "The one with the window"));
        mons.extend(side::monitors(w).into_iter().map(|m| (m.0, m.1)));
        let (outputs, folder) = (self.m.outputs.clone(), self.folder().display().to_string());
        let port = self.net.as_ref().map_or(0, |n| n.server.port());
        let (busy, auto) = (!self.sources.is_empty(), self.startup.get());
        if let Some(s) = &mut self.prefs {
            let seen = s.choices.seen;
            s.choices = Choices { adapters, outputs, gpus, monitors: mons, hevc: crate::decode::has_hevc(), folder, port, autostart: auto, busy, seen, gpu: self.gpu_was.clone() };
        }
    }
    /// 音の出力先を調べる。時間が掛かることがあるので、画面を待たせない。
    pub fn listen(&mut self) {
        self.listen_at = ms();
        let desk = self.desk.clone();
        std::thread::spawn(move || {
            crate::thread_role(crate::Role::Work);
            desk.send(Note::Outputs(crate::audio::outputs().into_iter().map(|o| (o.id, o.name)).collect()));
        });
    }
    pub fn heard(&mut self, list: Vec<(String, String)>) {
        let mut v = vec![(String::new(), self.m.w.t("Windows の既定", "Windows default").to_string())];
        v.extend(list);
        if !self.set.output.is_empty() && !v.iter().any(|o| o.0 == self.set.output) {
            // 外してある出力先も、選んだことを忘れたように見せない
            v.push((self.set.output.clone(), self.m.w.t("接続されていない出力先", "Disconnected device").into()));
        }
        if v != self.m.outputs {
            self.m.outputs = v.clone();
            if let Some(s) = &mut self.prefs {
                s.choices.outputs = v;
            }
            self.stir();
        }
    }

    pub fn draw_prefs(&mut self, now: f64) {
        let port = self.net.as_ref().map_or(0, |n| n.server.port());
        let folder = self.folder().display().to_string();
        let Some(mut p) = self.prefs.take() else { return };
        (p.choices.busy, p.choices.port, p.choices.folder) = (!self.sources.is_empty(), port, folder);
        let mut s = self.set.clone();
        let (w, prefs, c) = (self.m.w, &mut p.prefs, &p.choices);
        p.pane.draw(now, |ui| prefs.draw(ui, w, &mut s, c));
        let asks = std::mem::take(&mut p.prefs.asks);
        self.prefs = Some(p);
        self.apply(s);
        for a in asks {
            match a {
                Ask::Close => self.prefs_close(),
                Ask::Reopen => (self.again, self.quit) = (true, true),
                Ask::PickFolder => self.run(Cmd::PickFolder),
                Ask::OpenFolder => self.run(Cmd::OpenFolder),
                Ask::PickImage => self.run(Cmd::PickImage),
                Ask::Log => self.run(Cmd::Open(self.o.dir.clone())),
                Ask::Source => self.run(Cmd::Open(receiver_core::brand::SOURCE.into())),
                Ask::License => {
                    let p = self.o.dir.join("licenses.txt");
                    let _ = std::fs::write(&p, concat!(include_str!("../../../../THIRD_PARTY_NOTICES"), "\n\n", include_str!("../../../../LICENSE")).replace('\n', "\r\n"));
                    self.run(Cmd::Open(p));
                }
                Ask::Autostart(on) => {
                    let ok = self.startup.set(on);
                    log(format!("start with windows: {on} {ok}"));
                    let on = self.startup.get();
                    if let Some(p) = &mut self.prefs {
                        p.choices.autostart = on;
                        p.pane.dirty = true;
                    }
                }
                Ask::Deck(t) => self.run(Cmd::Tab(t)),
                Ask::Drop => (0..self.sources.len()).for_each(|i| self.run(Cmd::Disconnect(i))),
            }
        }
    }
    /// 試験で、ページを番号で開く。
    pub fn prefs_page(&mut self, n: usize) {
        self.prefs_open(PAGES.get(n).copied());
    }

    // ---- 本体の窓 ----

    /// 小窓や全画面にする前の場所。普段はいまの場所。
    pub fn home(&self) -> Option<RECT> {
        unsafe {
            let (mut p, mut r) = (WINDOWPLACEMENT { length: size_of::<WINDOWPLACEMENT>() as u32, ..Default::default() }, rect(self.hwnd));
            if let Some(h) = &self.small {
                r = h.rect;
            } else if let Some(b) = self.before {
                r = b.rcNormalPosition;
            } else if IsZoomed(self.hwnd).as_bool() || IsIconic(self.hwnd).as_bool() {
                let _ = GetWindowPlacement(self.hwnd, &mut p);
                r = p.rcNormalPosition;
            }
            (r.right > r.left && r.bottom > r.top).then_some(r)
        }
    }

    /// 映像を見ながらほかの作業をするための、画面の隅の小さな窓。
    pub fn mini(&mut self) {
        self.stir();
        if let Some(h) = self.small.take() {
            self.m.mini = false;
            self.area = h.area;
            let r = h.rect;
            let f = |r: RECT| [r.left as f32, r.top as f32, (r.right - r.left) as f32, (r.bottom - r.top) as f32];
            self.glide = Some(Glide { from: f(rect(self.hwnd)), to: f(r), start: if self.ui.still { 0.0 } else { ms() } });
            // 小さくしている間に端末を回していたら、戻した後で形を合わせる
            let a = (r.right - r.left) as f32 / (r.bottom - r.top).max(1) as f32;
            if self.shape.is_some_and(|s| (s.0 / s.1 - a).abs() > 0.02) {
                self.shape = Some((a, 1.0));
            }
            return self.topmost(self.set.topmost);
        }
        if self.m.full {
            self.fullscreen();
        }
        if self.m.maximized {
            self.run(Cmd::Maximize);
            self.m.maximized = false;
        }
        let r = rect(self.hwnd);
        self.small = Some(Home { rect: r, area: self.area });
        self.m.mini = true;
        self.area = 78_000.0 * self.dpi * self.dpi;
        let s = self.shape.unwrap_or((self.px.0 as f32, self.px.1 as f32));
        self.fit(s);
        self.topmost(true);
    }

    /// 枠なしのときは、Windows が付ける影も消す。
    pub fn frame(&self) {
        let on = !self.set.frameless;
        let policy = if on { DWMNCRP_USEWINDOWSTYLE } else { DWMNCRP_DISABLED };
        unsafe {
            let _ = DwmExtendFrameIntoClientArea(self.hwnd, &MARGINS { cyBottomHeight: on as i32, ..Default::default() });
            let _ = DwmSetWindowAttribute(self.hwnd, DWMWA_NCRENDERING_POLICY, &policy as *const _ as *const _, 4);
            let _ = SetWindowPos(self.hwnd, None, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED);
        }
    }

    // ---- 通知領域 ----

    /// 通知領域の印を、設定に合わせる。試験では、利用者の通知領域に出さない。
    pub fn tray(&mut self, again: bool) {
        let want = self.set.tray;
        if want == self.icon && !(again && want) {
            return;
        }
        let ok = self.o.test.is_some() || side::tray(self.hwnd, want);
        self.icon = want && ok;
        log(format!("tray {}", self.icon));
    }
    /// 窓を閉じる。通知領域で待つ設定なら、隠すだけ。
    pub fn close(&mut self) {
        if !self.icon {
            self.quit = true;
            return;
        }
        log("waiting in the notification area");
        // 見えない窓に映し続けないよう、つながっている端末も切る
        (0..self.sources.len()).for_each(|i| self.run(Cmd::Disconnect(i)));
        self.record_stop(false);
        self.prefs = None;
        if self.m.full {
            self.fullscreen();
        }
        self.write();
        if let Some(h) = self.over {
            let _ = unsafe { ShowWindow(h, SW_HIDE) };
        }
        let _ = unsafe { ShowWindow(self.hwnd, SW_HIDE) };
        self.seat_deck();
        self.voices();
    }
    pub fn hidden(&self) -> bool {
        !unsafe { IsWindowVisible(self.hwnd) }.as_bool()
    }
    /// 隠していた窓を出す。端末がつながったときは、いま使っている窓の手前には割り込まない。
    pub fn appear(&mut self, front: bool) {
        if !self.hidden() {
            return;
        }
        log("window appears");
        self.dirty = true;
        self.drawn = 0.0;
        let front = front && self.o.test.is_none();
        unsafe {
            let _ = ShowWindow(self.hwnd, if front { SW_SHOW } else { SW_SHOWNOACTIVATE });
            if front {
                let _ = SetForegroundWindow(self.hwnd);
            }
        }
        self.voices();
    }
    pub fn tray_menu(&mut self) {
        match side::tray_menu(self.hwnd, self.m.w) {
            1 => self.appear(true),
            2 => {
                self.appear(true);
                self.prefs_open(None);
            }
            3 => self.quit = true,
            _ => {}
        }
    }
}
