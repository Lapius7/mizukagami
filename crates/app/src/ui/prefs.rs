//! 設定画面。左で項目を選び、右で変える。変えた内容はすぐに効く。

use super::kit::*;
use super::model::Words;
use super::paint::*;
use receiver_core::layout::Rect;
use receiver_core::settings::*;

/// 選択肢のうち、PC の状態で決まるもの。
#[derive(Clone, Default)]
pub struct Choices {
    /// (保存する値, 見せる名前)
    pub adapters: Vec<(String, String)>,
    pub outputs: Vec<(String, String)>,
    pub gpus: Vec<(String, String)>,
    pub hevc: bool,
    pub folder: String,
}

pub enum Ask {
    PickFolder,
    OpenFolder,
    License,
    Close,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Page {
    Receive,
    Picture,
    Window,
    Sound,
    Save,
    Share,
    Keys,
    General,
}

pub const PAGES: [Page; 8] = [Page::Receive, Page::Picture, Page::Window, Page::Sound, Page::Save, Page::Share, Page::Keys, Page::General];

pub struct Prefs {
    pub page: Page,
    scroll: f32,
    max: f32,
    name: Edit,
    /// 割り当てるキーを待っている操作。
    pub catch: Option<usize>,
    pub asks: Vec<Ask>,
    /// 変換候補を出す場所。入力欄を使っていなければ `None`。
    pub ime: Option<(f32, f32)>,
}

pub fn page_name(p: Page, w: Words) -> &'static str {
    match p {
        Page::Receive => w.t("受信", "Receiving"),
        Page::Picture => w.t("画質", "Quality"),
        Page::Window => w.t("窓と表示", "Window"),
        Page::Sound => w.t("音", "Sound"),
        Page::Save => w.t("録画と静止画", "Recording"),
        Page::Share => w.t("Discord で共有", "Share on Discord"),
        Page::Keys => w.t("ショートカット", "Shortcuts"),
        Page::General => w.t("全般", "General"),
    }
}

fn icon(p: Page) -> u16 {
    match p {
        Page::Receive => 0xE8EA,
        Page::Picture => 0xE7F4,
        Page::Window => 0xE737,
        Page::Sound => glyph::VOLUME,
        Page::Save => glyph::CAMERA,
        Page::Share => 0xE72D,
        Page::Keys => 0xE765,
        Page::General => glyph::SETTINGS,
    }
}

pub fn action_name(a: Action, w: Words) -> &'static str {
    match a {
        Action::Fullscreen => w.t("全画面", "Full screen"),
        Action::Mini => w.t("小窓", "Mini window"),
        Action::Topmost => w.t("いつも手前に置く", "Keep on top"),
        Action::Shot => w.t("静止画を保存", "Save a screenshot"),
        Action::Record => w.t("録画の開始と停止", "Start or stop recording"),
        Action::Mute => w.t("消音", "Mute"),
        Action::VolumeUp => w.t("音量を上げる", "Volume up"),
        Action::VolumeDown => w.t("音量を下げる", "Volume down"),
        Action::Rotate => w.t("90° 回す", "Rotate 90°"),
        Action::Swap => w.t("2台を入れ替える", "Swap screens"),
        Action::HideWipe => w.t("重ねた映像を隠す", "Hide the small screen"),
        Action::Arrange => w.t("2台の並べ方を変える", "Change layout"),
        Action::Stats => w.t("計測を表示", "Show statistics"),
        Action::Settings => w.t("設定", "Settings"),
        Action::Crop => w.t("切り抜きと向き", "Crop and rotate"),
        Action::Camera => w.t("カメラの操作部を隠す", "Hide camera controls"),
    }
}

pub fn key_name(k: Key, w: Words) -> String {
    if k.code == 0 {
        return String::new();
    }
    let mut s = String::new();
    for (b, n) in [(1, "Ctrl+"), (2, "Alt+"), (4, "Shift+")] {
        if k.mods & b != 0 {
            s += n;
        }
    }
    s + &match k.code {
        0x30..=0x39 | 0x41..=0x5a => (k.code as u8 as char).to_string(),
        0x70..=0x87 => format!("F{}", k.code - 0x6f),
        0x60..=0x69 => format!("{}{}", w.t("テンキー", "Num "), k.code - 0x60),
        VK_LEFT => "←".into(),
        VK_UP => "↑".into(),
        VK_RIGHT => "→".into(),
        VK_DOWN => "↓".into(),
        VK_SPACE => w.t("スペース", "Space").into(),
        VK_HOME => "Home".into(),
        VK_END => "End".into(),
        0x21 => "PageUp".into(),
        0x22 => "PageDown".into(),
        0x2d => "Insert".into(),
        0x2e => "Delete".into(),
        0xba => ":".into(),
        0xbb => ";".into(),
        0xbc => ",".into(),
        0xbd => "-".into(),
        0xbe => ".".into(),
        0xbf => "/".into(),
        0xc0 => "@".into(),
        0xdb => "[".into(),
        0xdc => "\\".into(),
        0xdd => "]".into(),
        0xde => "^".into(),
        c => format!("0x{c:02X}"),
    }
}

/// 右側の行を上から置いていく。
struct Rows {
    x: f32,
    y: f32,
    w: f32,
    first: bool,
}

const CTL: f32 = 260.0;

impl Rows {
    /// 見出しと説明を左に書き、操作を置く場所を返す。
    fn row(&mut self, ui: &mut Ui, title: &str, note: &str, wide: f32) -> Rect {
        let t = ui.t;
        if !self.first {
            ui.p.line((self.x, self.y), (self.x + self.w, self.y), t.line, 1.0);
        }
        self.first = false;
        let lw = self.w - wide - 28.0;
        let f = Font::new(12.5).wrap();
        let nh = if note.is_empty() { 0.0 } else { ui.p.measure(note, f, lw).1 };
        let h = (24.0 + nh + 28.0).max(64.0);
        let top = self.y + (h - 22.0 - if nh > 0.0 { nh + 2.0 } else { 0.0 }) / 2.0;
        ui.p.text(Rect::new(self.x, top, lw, 22.0), title, Font::new(14.0).weight(500), t.ink);
        if nh > 0.0 {
            ui.p.text(Rect::new(self.x, top + 24.0, lw, nh), note, f, t.soft);
        }
        let r = Rect::new(self.x + self.w - wide, self.y + (h - 34.0) / 2.0, wide, 34.0);
        self.y += h;
        r
    }
    fn head(&mut self, ui: &mut Ui, s: &str) {
        self.y += 30.0;
        ui.p.text(Rect::new(self.x, self.y, self.w, 24.0), s, Font::new(13.0).weight(600), ui.t.accent);
        self.y += 30.0;
        self.first = true;
    }
    fn say(&mut self, ui: &mut Ui, s: &str, c: Color) {
        let f = Font::new(13.0).wrap();
        let h = ui.p.measure(s, f, self.w).1;
        ui.p.text(Rect::new(self.x, self.y + 10.0, self.w, h), s, f, c);
        self.y += h + 22.0;
        self.first = true;
    }
}

impl Prefs {
    pub fn new(s: &Settings) -> Prefs {
        Prefs { page: Page::Receive, scroll: 0.0, max: 0.0, name: Edit::new(&s.name), catch: None, asks: vec![], ime: None }
    }

    /// 入力欄の内容。クリップボードとのやり取りに使う。
    pub fn edit(&mut self) -> &mut Edit {
        &mut self.name
    }

    fn go(&mut self, p: Page) {
        self.page = p;
        self.scroll = 0.0;
        self.catch = None;
    }

    pub fn draw(&mut self, ui: &mut Ui, w: Words, s: &mut Settings, c: &Choices) {
        let (pw, ph) = ui.p.dips();
        let t = ui.t;
        let side = if pw < 700.0 { 64.0 } else { 212.0 };
        ui.p.fill(Rect::new(0.0, 0.0, side, ph), 0.0, t.water);
        if self.catch.is_none() && ui.popup.is_none() {
            if let Some(d) = [(VK_ESCAPE, 0)].iter().position(|k| ui.key(k.0)) {
                let _ = d;
                self.asks.push(Ask::Close);
            }
        }
        for (i, p) in PAGES.iter().enumerate() {
            let r = Rect::new(10.0, 14.0 + i as f32 * 42.0, side - 20.0, 38.0);
            let k = id(("page", i));
            let (over, down, hit) = ui.press(k, r);
            let on = ui.ease(id((k, "on")), (*p == self.page) as u8 as f32, 130.0);
            let h = ui.ease(id((k, "h")), over as u8 as f32 + down as u8 as f32 * 0.6, 110.0);
            ui.p.fill(r, 8.0, t.panel.a(on).mix(t.hover.a(0.9), h * (1.0 - on) * 0.7));
            let ink = t.soft.mix(t.accent, on);
            ui.p.icon(Rect::new(r.x + 8.0, r.y, 28.0, r.h), icon(*p), 16.0, ink);
            if side > 100.0 {
                let f = Font::new(13.5).weight(if *p == self.page { 600 } else { 400 });
                ui.p.text(Rect::new(r.x + 44.0, r.y, r.w - 48.0, r.h), page_name(*p, w), f, t.soft.mix(t.ink, on.max(h.min(1.0))));
            } else {
                ui.tip(k, r, page_name(*p, w), false);
            }
            ui.focus_ring(k, r, 8.0);
            if hit {
                self.go(*p);
            }
        }
        // 選択中の部品が見えるように送る
        let area = Rect::new(side, 0.0, pw - side, ph);
        if ui.ring {
            if let Some(f) = ui.focus_rect().filter(|f| f.x >= side) {
                if f.bottom() > ph - 24.0 {
                    self.scroll += f.bottom() - ph + 24.0;
                } else if f.y < 24.0 {
                    self.scroll += f.y - 24.0;
                }
            }
        }
        if ui.over(&area) && ui.input.wheel != 0.0 {
            // つまみの上でも、画面を送る方を優先する
            self.scroll -= ui.input.wheel * 64.0;
            ui.input.wheel = 0.0;
        }
        self.scroll = self.scroll.clamp(0.0, self.max);
        let off = ui.ease(id(("scroll", self.page as u32)), self.scroll, 70.0);
        let x = side + 36.0;
        let mut rows = Rows { x, y: 24.0 - (off * ui.p.scale).round() / ui.p.scale, w: (pw - x - 36.0).min(680.0), first: true };
        let top = rows.y;
        ui.p.push_clip(area);
        ui.p.text(Rect::new(x, rows.y, rows.w, 40.0), page_name(self.page, w), Font::new(24.0).weight(600), t.ink);
        rows.y += 54.0;
        self.ime = None;
        match self.page {
            Page::Receive => self.receive(ui, w, s, c, &mut rows),
            Page::Picture => self.picture(ui, w, s, c, &mut rows),
            Page::Window => self.window(ui, w, s, &mut rows),
            Page::Sound => self.sound(ui, w, s, c, &mut rows),
            Page::Save => self.save(ui, w, s, c, &mut rows),
            Page::Share => self.share(ui, w, s, &mut rows),
            Page::Keys => self.keys(ui, w, s, &mut rows),
            Page::General => self.general(ui, w, s, &mut rows),
        }
        ui.p.pop_clip();
        let height = rows.y - top + 48.0;
        self.max = (height - ph).max(0.0);
        if self.max > 0.0 {
            let th = (ph * ph / height).max(32.0);
            ui.p.fill(Rect::new(pw - 7.0, 4.0 + (ph - 8.0 - th) * off / self.max, 3.0, th), 1.5, t.press);
        }
    }

    fn receive(&mut self, ui: &mut Ui, w: Words, s: &mut Settings, c: &Choices, r: &mut Rows) {
        let q = r.row(ui, w.t("受信名", "Name"), w.t("iPhone の一覧に出る名前です", "Shown in the list on iPhone"), CTL);
        let (_, done, at) = ui.field("name", q, &mut self.name);
        self.ime = at;
        if done {
            let n = clean_name(&self.name.string());
            if !n.is_empty() {
                s.name = n;
            }
            self.name = Edit::new(&s.name);
        } else if at.is_none() && self.name.string() != s.name {
            self.name = Edit::new(&s.name);
        }
        let q = r.row(ui, w.t("初めての端末は番号で確かめる", "Ask for a code the first time"), w.t("切ると、同じネットワークの誰でも映せます", "When off, anyone on this network can connect"), 60.0);
        if ui.toggle("pin", q, s.pin) {
            s.pin = !s.pin;
        }
        let q = r.row(ui, w.t("使うネットワーク", "Network adapter"), w.t("iPhone から見つからないときに選びます", "Change this if iPhone cannot find this PC"), CTL);
        if let Some(n) = pick(ui, "adapter", q, &c.adapters, &s.adapter) {
            s.adapter = n;
        }
        r.head(ui, w.t("番号なしでつながる端末", "Remembered devices"));
        if s.trusted.is_empty() {
            r.say(ui, w.t("まだありません。番号を入力した端末がここに並びます", "None yet. Devices appear here after you enter a code"), ui.t.soft);
        }
        let mut gone = None;
        for (i, (_, n)) in s.trusted.iter().enumerate() {
            let q = r.row(ui, n, "", 92.0);
            if ui.button(("forget", i), q, w.t("解除", "Forget"), Look::Plain) {
                gone = Some(i);
            }
        }
        if let Some(i) = gone {
            s.trusted.remove(i);
        }
    }

    fn picture(&mut self, ui: &mut Ui, w: Words, s: &mut Settings, c: &Choices, r: &mut Rows) {
        let note = match s.quality {
            Quality::Fast => w.t("1920×1080・60 fps。遅れを抑えます", "1920×1080 at 60 fps with the least delay"),
            Quality::Fine => w.t("3840×2160・60 fps。細部を残します", "3840×2160 at 60 fps with the most detail"),
            Quality::Custom => w.t("解像度とコマ数を自分で決めます", "Choose the resolution and frame rate"),
        };
        let q = r.row(ui, w.t("優先するもの", "Priority"), note, 300.0);
        let i = Quality::ALL.iter().position(|q| *q == s.quality).unwrap();
        if let Some(n) = ui.segmented("quality", q, &[w.t("低遅延", "Speed"), w.t("高画質", "Detail"), w.t("指定", "Custom")], i) {
            s.quality = Quality::ALL[n];
        }
        if s.quality == Quality::Custom {
            let q = r.row(ui, w.t("解像度の上限", "Maximum resolution"), "", CTL);
            let items: Vec<String> = RESOLUTIONS.iter().map(|r| format!("{} × {}", r.0, r.1)).collect();
            let i = RESOLUTIONS.iter().position(|r| *r == (s.width, s.height)).unwrap_or(1);
            if let Some(n) = ui.choose("res", q, &items, i) {
                (s.width, s.height) = RESOLUTIONS[n];
            }
            let q = r.row(ui, w.t("コマ数の上限", "Maximum frame rate"), w.t("60 を超える値は、端末が対応する場合だけ効きます", "Above 60 works only if the device supports it"), CTL);
            let items: Vec<String> = RATES.iter().map(|r| format!("{r} fps")).collect();
            let i = RATES.iter().position(|r| *r == s.fps).unwrap_or(1);
            if let Some(n) = ui.choose("fps", q, &items, i) {
                s.fps = RATES[n];
            }
        }
        let note = if c.hevc {
            w.t("同じ通信量で細部が残ります。映らないときは切ってください", "More detail for the same bitrate. Turn off if the video fails")
        } else {
            w.t("この PC には H.265 の復号機能がありません", "This PC has no H.265 decoder")
        };
        let q = r.row(ui, w.t("H.265 を使う", "Use H.265"), note, 60.0);
        if ui.toggle("hevc", q, s.hevc && c.hevc) && c.hevc {
            s.hevc = !s.hevc;
        }
        let q = r.row(ui, w.t("コマの間隔を揃える", "Even frame pacing"), w.t("なめらかになる代わりに、最大 1 コマ分遅れます", "Smoother motion, up to one frame more delay"), 60.0);
        if ui.toggle("smooth", q, s.smooth) {
            s.smooth = !s.smooth;
        }
        let q = r.row(ui, "GPU", w.t("変更は次の起動から効きます", "Takes effect after restart"), CTL);
        if let Some(n) = pick(ui, "gpu", q, &c.gpus, &s.gpu) {
            s.gpu = n;
        }
        r.say(ui, w.t("優先・解像度・コマ数・H.265 は、次に接続したときから効きます", "Priority, resolution, frame rate and H.265 apply from the next connection"), ui.t.soft);
    }

    fn window(&mut self, ui: &mut Ui, w: Words, s: &mut Settings, r: &mut Rows) {
        let note = match s.shape {
            Shape::Fit => w.t("端末を回すと、窓の向きも変わります", "The window turns when the device turns"),
            Shape::Wide => w.t("1920×1080 と同じ形のまま、回しても変えません", "Stays the shape of 1920×1080 when the device turns"),
            Shape::Free => w.t("縦横を自由に変えられます", "Resize to any shape"),
        };
        let q = r.row(ui, w.t("窓の形", "Window shape"), note, 300.0);
        let i = Shape::ALL.iter().position(|q| *q == s.shape).unwrap();
        if let Some(n) = ui.segmented("shape", q, &[w.t("映像に合わせる", "Fit video"), "16:9", w.t("自由", "Free")], i) {
            s.shape = Shape::ALL[n];
        }
        let q = r.row(ui, w.t("余白", "Empty area"), w.t("緑は、配信ソフトで背景を抜くときに使います", "Use green to key it out in streaming software"), 300.0);
        let i = Back::ALL.iter().position(|q| *q == s.back).unwrap();
        if let Some(n) = ui.segmented("back", q, &[w.t("黒", "Black"), w.t("ぼかし", "Blur"), w.t("緑", "Green")], i) {
            s.back = Back::ALL[n];
        }
        let q = r.row(ui, w.t("枠なし", "Frameless"), w.t("影と窓のボタンを消し、映像だけにします", "Removes the shadow and window buttons"), 60.0);
        if ui.toggle("frameless", q, s.frameless) {
            s.frameless = !s.frameless;
        }
        let q = r.row(ui, w.t("いつも手前に置く", "Keep on top"), "", 60.0);
        if ui.toggle("topmost", q, s.topmost) {
            s.topmost = !s.topmost;
        }
        let q = r.row(ui, w.t("計測を表示", "Show statistics"), w.t("解像度、コマ数、コマ落ち、遅れ", "Resolution, frame rate, drops and delay"), 60.0);
        if ui.toggle("stats", q, s.stats) {
            s.stats = !s.stats;
        }
        r.head(ui, w.t("2台を同時に映すとき", "With two devices"));
        let q = r.row(ui, w.t("並べ方", "Layout"), "", 300.0);
        let i = ArrangeKey::ALL.iter().position(|q| *q == s.arrange).unwrap();
        if let Some(n) = ui.segmented("arrange", q, &[w.t("1台だけ", "One"), w.t("重ねる", "Overlay"), w.t("左右", "Side by side")], i) {
            s.arrange = ArrangeKey::ALL[n];
        }
    }

    fn sound(&mut self, ui: &mut Ui, w: Words, s: &mut Settings, c: &Choices, r: &mut Rows) {
        let q = r.row(ui, w.t("音の出力先", "Output device"), w.t("Windows の既定とは別の出力先も選べます", "Can differ from the Windows default"), CTL);
        if let Some(n) = pick(ui, "output", q, &c.outputs, &s.output) {
            s.output = n;
        }
        r.say(ui, w.t("音量と消音は、端末ごとに覚えます。2台を重ねて映すとき、小さい方は最初だけ消音です", "Volume and mute are remembered per device. The small screen starts muted"), ui.t.soft);
    }

    fn save(&mut self, ui: &mut Ui, w: Words, s: &mut Settings, c: &Choices, r: &mut Rows) {
        let q = r.row(ui, w.t("保存先", "Save to"), &c.folder, 188.0);
        if ui.button("pick", Rect::new(q.x, q.y, 90.0, 34.0), w.t("変更", "Change"), Look::Plain) {
            self.asks.push(Ask::PickFolder);
        }
        if ui.button("open", Rect::new(q.x + 98.0, q.y, 90.0, 34.0), w.t("開く", "Open"), Look::Plain) {
            self.asks.push(Ask::OpenFolder);
        }
        let note = match s.record {
            Record::Mixed => w.t("窓に見えている配置のまま、1 本の MP4 にします", "One MP4 with the layout you see"),
            Record::Raw => w.t("受け取った映像を再圧縮せず、端末ごとの MP4 にします", "One MP4 per device, without re-encoding"),
        };
        let q = r.row(ui, w.t("録画の方法", "Recording"), note, 300.0);
        let i = Record::ALL.iter().position(|q| *q == s.record).unwrap();
        if let Some(n) = ui.segmented("record", q, &[w.t("見たまま 1 本", "As shown"), w.t("端末ごとに元の画質", "Original")], i) {
            s.record = Record::ALL[n];
        }
        if s.record == Record::Raw {
            r.say(
                ui,
                w.t(
                    "録画を始めた時点より少し前の映像が、再生では見えない形でファイルに残ることがあります。元の画質の録画は、端末を回すか、つなぎ直すまで始まらないことがあります",
                    "The file may keep a little video from before you pressed record, hidden during playback. Recording may wait until you turn or reconnect the device",
                ),
                ui.t.soft,
            );
        }
        let q = r.row(ui, w.t("つながったら自動で録画", "Record when a device connects"), "", 60.0);
        if ui.toggle("auto", q, s.record_auto) {
            s.record_auto = !s.record_auto;
        }
        r.say(ui, w.t("静止画は PNG で保存し、クリップボードにも入れます", "Screenshots are saved as PNG and copied to the clipboard"), ui.t.soft);
    }

    fn share(&mut self, ui: &mut Ui, w: Words, s: &mut Settings, r: &mut Rows) {
        let steps = [
            w.t("ボイスチャンネルで「画面を共有」を押す", "In a voice channel, click Share Your Screen"),
            w.t("「アプリ」から Mizukagami を選ぶ", "Under Applications, choose Mizukagami"),
            w.t("画質を 1080p・60 fps にして始める", "Pick 1080p at 60 fps and go live"),
        ];
        for (i, l) in steps.iter().enumerate() {
            let y = r.y + 34.0 * i as f32;
            ui.p.text(Rect::new(r.x, y, 24.0, 34.0), &(i + 1).to_string(), Font::new(14.0).weight(600).tabular(), ui.t.accent);
            ui.p.text(Rect::new(r.x + 26.0, y, r.w - 26.0, 34.0), l, Font::new(14.0), ui.t.ink);
        }
        r.y += 34.0 * 3.0 + 14.0;
        r.first = false;
        let q = r.row(
            ui,
            w.t("計測の表示を共有にも写す", "Show statistics in shares"),
            w.t("画面全体を共有しても、番号・受信名・計測・設定は相手に見えません", "Codes, names, statistics and settings stay private even when sharing the whole screen"),
            60.0,
        );
        if ui.toggle("safe", q, s.stats_shared) {
            s.stats_shared = !s.stats_shared;
        }
        r.say(
            ui,
            w.t(
                "ほかの窓の後ろに隠れても、映像と音は止まりません。共有中に窓を最小化すると、相手の画面が止まります",
                "Video and sound keep going behind other windows. Minimizing the window freezes what viewers see",
            ),
            ui.t.soft,
        );
    }

    fn keys(&mut self, ui: &mut Ui, w: Words, s: &mut Settings, r: &mut Rows) {
        if let Some(i) = self.catch {
            for k in std::mem::take(&mut ui.input.keys) {
                match k.code {
                    // 修飾キーだけでは決めない
                    0x10..=0x12 | 0x5b | 0x5c | 0xa0..=0xa5 => continue,
                    VK_ESCAPE if k.mods == 0 => {}
                    0x08 | 0x2e if k.mods == 0 => s.keys[i] = Key::default(),
                    _ => {
                        let n = Key { code: k.code, mods: k.mods };
                        // 同じキーは 1 つの操作だけに割り当てる
                        s.keys.iter_mut().filter(|o| **o == n).for_each(|o| *o = Key::default());
                        s.keys[i] = n;
                    }
                }
                self.catch = None;
                break;
            }
        }
        r.say(ui, w.t("押すと変えられます。Delete で割り当てを外し、Esc でやめます", "Click to change. Delete clears, Esc cancels"), ui.t.soft);
        for (i, a) in Action::ALL.iter().enumerate() {
            let t = ui.t;
            if i > 0 {
                ui.p.line((r.x, r.y), (r.x + r.w, r.y), t.line, 1.0);
            }
            ui.p.text(Rect::new(r.x, r.y, r.w - 180.0, 46.0), action_name(*a, w), Font::new(14.0), t.ink);
            let q = Rect::new(r.x + r.w - 160.0, r.y + 6.0, 160.0, 34.0);
            let on = self.catch == Some(i);
            let k = key_name(s.keys[i], w);
            let label = if on { w.t("キーを押す", "Press a key") } else if k.is_empty() { w.t("なし", "None") } else { &k };
            if ui.button(("key", i), q, label, if on { Look::Primary } else { Look::Plain }) {
                self.catch = if on { None } else { Some(i) };
            }
            r.y += 46.0;
        }
        r.y += 14.0;
        let q = Rect::new(r.x, r.y, 160.0, 34.0);
        if ui.button("defaults", q, w.t("初期設定に戻す", "Restore defaults"), Look::Plain) {
            s.keys = Action::ALL.iter().map(|a| a.default_key()).collect();
        }
        r.y += 34.0;
    }

    fn general(&mut self, ui: &mut Ui, w: Words, s: &mut Settings, r: &mut Rows) {
        let q = r.row(ui, w.t("言語", "Language"), "", CTL);
        let items = [w.t("Windows に合わせる", "Match Windows").to_string(), "日本語".into(), "English".into()];
        if let Some(n) = ui.choose("lang", q, &items, Lang::ALL.iter().position(|l| *l == s.lang).unwrap()) {
            s.lang = Lang::ALL[n];
        }
        let q = r.row(ui, w.t("テーマ", "Theme"), "", CTL);
        let items = [w.t("Windows に合わせる", "Match Windows").to_string(), w.t("明るい", "Light").into(), w.t("暗い", "Dark").into()];
        if let Some(n) = ui.choose("theme", q, &items, Theme::ALL.iter().position(|l| *l == s.theme).unwrap()) {
            s.theme = Theme::ALL[n];
        }
        let q = r.row(ui, w.t("動きを減らす", "Reduce motion"), w.t("Windows でアニメーションを切っているときは、いつも減らします", "Always on when Windows animations are off"), 60.0);
        if ui.toggle("still", q, s.reduce_motion) {
            s.reduce_motion = !s.reduce_motion;
        }
        let q = r.row(ui, w.t("閉じても通知領域で待つ", "Keep running in the notification area"), w.t("端末がつながると、窓が自動で開きます", "The window opens when a device connects"), 60.0);
        if ui.toggle("tray", q, s.tray) {
            s.tray = !s.tray;
        }
        r.head(ui, w.t("このアプリについて", "About"));
        let v = format!("{} {}", receiver_core::brand::NAME, receiver_core::brand::VERSION);
        let q = r.row(ui, &v, w.t("GPL-3.0-or-later。通信は LAN の中だけで、外部には何も送りません", "GPL-3.0-or-later. Works only inside your LAN and sends nothing outside"), 120.0);
        if ui.button("license", q, w.t("ライセンス", "Licenses"), Look::Plain) {
            self.asks.push(Ask::License);
        }
    }
}

fn pick(ui: &mut Ui, key: &str, r: Rect, list: &[(String, String)], now: &str) -> Option<String> {
    let names: Vec<String> = list.iter().map(|l| l.1.clone()).collect();
    let i = list.iter().position(|l| l.0 == now).unwrap_or(0);
    ui.choose(key, r, &names, i).map(|n| list[n].0.clone())
}
