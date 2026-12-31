//! 設定の読み書き。`キー=値` の並びで、知らないキーや壊れた値は無視する。

use crate::layout::{Arrange, View, Views, Wipe};
use crate::profile::{Look, Profile};
use std::collections::BTreeMap;

pub struct Store(pub BTreeMap<String, String>);

impl Store {
    pub fn parse(text: &str) -> Store {
        let mut m = BTreeMap::new();
        for l in text.trim_start_matches('\u{feff}').lines().take(20_000) {
            if let Some((k, v)) = l.split_once('=') {
                if !l.starts_with('#') && k.len() < 200 && v.len() < 4000 {
                    m.insert(k.trim().to_string(), v.trim().to_string());
                }
            }
        }
        Store(m)
    }
    pub fn text(&self) -> String {
        self.0.iter().map(|(k, v)| format!("{k}={}\n", v.replace(['\r', '\n'], " "))).collect()
    }
    pub fn get<T: std::str::FromStr>(&self, k: &str, d: T) -> T {
        self.0.get(k).and_then(|v| v.parse().ok()).unwrap_or(d)
    }
    pub fn str(&self, k: &str, d: &str) -> String {
        self.0.get(k).cloned().unwrap_or_else(|| d.to_string())
    }
    pub fn set(&mut self, k: &str, v: impl ToString) {
        self.0.insert(k.to_string(), v.to_string());
    }
    pub(crate) fn floats<const N: usize>(&self, k: &str) -> Option<[f32; N]> {
        let v: Vec<f32> = self.0.get(k)?.split(',').filter_map(|x| x.trim().parse().ok()).collect();
        v.try_into().ok()
    }
}

/// 選択肢を、設定ファイルでの名前と行き来させる。
macro_rules! choice {
    ($(#[$m:meta])* $n:ident { $($(#[$d:meta])* $v:ident = $s:literal),+ $(,)? }) => {
        $(#[$m])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
        pub enum $n { $($(#[$d])* $v),+ }
        impl $n {
            pub const ALL: &'static [$n] = &[$($n::$v),+];
            pub fn key(self) -> &'static str { match self { $($n::$v => $s),+ } }
        }
        impl std::str::FromStr for $n {
            type Err = ();
            fn from_str(s: &str) -> Result<Self, ()> { Self::ALL.iter().copied().find(|v| v.key() == s).ok_or(()) }
        }
    };
}

choice!(Quality { Fast = "fast", #[default] Fine = "fine", Custom = "custom" });
choice!(Theme { #[default] System = "system", Light = "light", Dark = "dark" });
choice!(Lang { #[default] System = "system", Ja = "ja", En = "en" });
choice!(
    /// 窓の形。
    Shape { #[default] Fit = "fit", Wide = "16:9", Tall = "9:16", Classic = "4:3", Square = "1:1", Free = "free" }
);
choice!(Back { #[default] Color = "color", Blur = "blur", Image = "image" });
choice!(
    /// 録画の方法。
    Record { #[default] Mixed = "mixed", Raw = "raw" }
);
choice!(
    /// 初めての端末を確かめる方法。
    Pin { #[default] Once = "once", Always = "always", Off = "off" }
);
choice!(
    /// 拡大と縮小の仕方。
    Scaling { #[default] Fine = "fine", Fast = "fast" }
);
choice!(
    /// 操作パネルの面。
    Tab { #[default] Video = "video", Layout = "layout", Profiles = "profiles", Sound = "sound", Capture = "capture", Status = "status", Bar = "bar" }
);
choice!(
    /// 操作パネルの置き場所。
    Dock { #[default] Right = "right", Left = "left", Float = "float" }
);
choice!(
    /// 下のバーに並べる操作。
    Item {
        #[default]
        Mute = "mute",
        Volume = "volume",
        Arrange = "arrange",
        Swap = "swap",
        Shot = "shot",
        Record = "record",
        Replay = "replay",
        Crop = "crop",
        Camera = "camera",
        Rotate = "rotate",
        Profile = "profile",
        Mini = "mini",
        Top = "top",
        Stats = "stats",
        Settings = "settings",
        Deck = "deck",
        Full = "full",
    }
);
choice!(
    /// 音の溜め方。
    Buffer { Low = "low", #[default] Normal = "normal", Safe = "safe" }
);
choice!(ShotFormat { #[default] Png = "png", Jpeg = "jpeg" });
choice!(
    /// 計測を出す角。
    Corner { #[default] TopLeft = "top_left", TopRight = "top_right", BottomLeft = "bottom_left", BottomRight = "bottom_right" }
);
choice!(ArrangeKey { Single = "single", #[default] Wipe = "wipe", Side = "side", Stack = "stack" });

impl From<ArrangeKey> for Arrange {
    fn from(a: ArrangeKey) -> Arrange {
        match a {
            ArrangeKey::Single => Arrange::Single,
            ArrangeKey::Wipe => Arrange::Wipe,
            ArrangeKey::Side => Arrange::Side,
            ArrangeKey::Stack => Arrange::Stack,
        }
    }
}

/// 端末ごとに覚える見せ方と音。
#[derive(Clone, Debug, PartialEq)]
pub struct Device {
    pub name: String,
    /// 端末の画面が縦長のときと横長のとき。
    pub views: Views,
    /// 「カメラの操作部を隠す」を使っているか。向きごと。
    pub camera: [bool; 2],
    /// そのときの切り抜き。直していれば、その値を覚える。端末が送ってきた向きで表す。
    pub camera_crop: [Option<[f32; 4]>; 2],
    pub volume: f32,
    /// `None` は、主画面なら鳴らし、ワイプなら消す。
    pub muted: Option<bool>,
    pub delay_ms: u32,
    /// 映像に対して音をずらす量。正なら音を遅らせ、負なら映像を遅らせる。
    pub lag_ms: i32,
    /// 左右のかたより(-1〜1)。
    pub balance: f32,
    /// 明るさ、コントラスト、彩度、色温度(-1〜1)、鮮鋭さ(0〜1)。0 は受け取ったまま。
    pub tone: [f32; 5],
    /// 前回、主画面だったか。
    pub main: bool,
    /// 小さく重ねたときの場所。
    pub wipe: Option<Wipe>,
    /// iPad なら、案内の絵も iPad にする。
    pub pad: bool,
    /// 最後につながった順。大きいほど新しい。
    pub seen: u32,
}

impl Default for Device {
    fn default() -> Self {
        Device { name: String::new(), views: Default::default(), camera: [false; 2], camera_crop: [None; 2], volume: 1.0, muted: None, delay_ms: 0, lag_ms: 0, balance: 0.0, tone: [0.0; 5], main: true, wipe: None, pad: false, seen: 0 }
    }
}

impl Device {
    /// 映像と音に足す遅延(ミリ秒)。
    pub fn delays(&self) -> (u32, u32) {
        (self.delay_ms + (-self.lag_ms).max(0) as u32, self.delay_ms + self.lag_ms.max(0) as u32)
    }
}

/// 映像の縁取り。主画面と副画面で分けて覚える。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Style {
    /// 角の丸み(0〜1)。`None` は、小さく重ねたときだけ少し丸める。
    pub round: Option<f32>,
    /// 枠の太さ(0〜1)と色。
    pub edge: f32,
    pub color: u32,
    pub shadow: f32,
    pub alpha: f32,
}

impl Default for Style {
    fn default() -> Self {
        Style { round: None, edge: 0.0, color: 0xffffff, shadow: 0.0, alpha: 1.0 }
    }
}

impl Style {
    pub(crate) fn read(s: &Store, k: &str) -> Style {
        let Some(v) = s.floats::<4>(k).filter(|v| v.iter().all(|v| v.is_finite())) else { return Style::default() };
        let c = |v: f32| v.clamp(0.0, 1.0);
        Style { round: (v[0] >= 0.0).then_some(c(v[0])), edge: c(v[1]), shadow: c(v[2]), alpha: v[3].clamp(0.1, 1.0), color: color(&s.str(&format!("{k}.color"), "")).unwrap_or(0xffffff) }
    }
    pub(crate) fn write(&self, s: &mut Store, k: &str) {
        s.set(k, list(&[self.round.unwrap_or(-1.0), self.edge, self.shadow, self.alpha]));
        s.set(&format!("{k}.color"), format!("{:06x}", self.color));
    }
}

/// `rrggbb` の色。
pub fn color(s: &str) -> Option<u32> {
    let s = s.trim().trim_start_matches('#');
    (s.len() == 6 && s.is_ascii()).then(|| u32::from_str_radix(s, 16).ok()).flatten()
}

pub(crate) fn list(v: &[f32]) -> String {
    v.iter().map(|v| format!("{v:.4}")).collect::<Vec<_>>().join(",")
}
fn place(s: &Store, k: &str) -> Option<Wipe> {
    s.floats::<3>(k).map(|w| Wipe { x: w[0], y: w[1], size: w[2], hidden: false }.sane())
}

impl Device {
    pub(crate) fn read(s: &Store, p: &str) -> Device {
        let k = |f: &str| format!("{p}.{f}");
        let view = |f: &str| {
            let v = s.floats::<9>(&k(f))?;
            Some(View { crop: [v[0], v[1], v[2], v[3]], zoom: v[4], center: (v[5], v[6]), turns: v[7] as u8, mirror: v[8] != 0.0 }.sane())
        };
        // 縦横を分けていなかった版の値は、両方に使う
        let old = view("view").unwrap_or_default();
        let crop = |f: &str| s.floats::<4>(&k(f)).map(|c| View { crop: c, ..Default::default() }.sane().crop);
        Device {
            name: s.str(&k("name"), ""),
            views: [view("view.tall").unwrap_or(old), view("view.wide").unwrap_or(old)],
            camera: [s.get(&k("camera.tall"), false), s.get(&k("camera.wide"), false)],
            camera_crop: [crop("camera_crop.tall"), crop("camera_crop.wide")],
            volume: Some(s.get::<f32>(&k("volume"), 1.0)).filter(|v| v.is_finite()).unwrap_or(1.0).clamp(0.0, 1.0),
            muted: s.0.get(&k("muted")).and_then(|v| v.parse().ok()),
            delay_ms: s.get::<u32>(&k("delay"), 0).min(MAX_DELAY),
            lag_ms: s.get::<i32>(&k("lag"), 0).clamp(-MAX_LAG, MAX_LAG),
            balance: Some(s.get::<f32>(&k("balance"), 0.0)).filter(|v| v.is_finite()).unwrap_or(0.0).clamp(-1.0, 1.0),
            tone: s.floats::<5>(&k("tone")).filter(|t| t.iter().all(|v| v.is_finite())).map(|t| [t[0].clamp(-1.0, 1.0), t[1].clamp(-1.0, 1.0), t[2].clamp(-1.0, 1.0), t[3].clamp(-1.0, 1.0), t[4].clamp(0.0, 1.0)]).unwrap_or_default(),
            main: s.get(&k("main"), true),
            wipe: place(s, &k("wipe")),
            pad: s.get(&k("pad"), false),
            seen: s.get(&k("seen"), 0),
        }
    }
    pub(crate) fn write(&self, s: &mut Store, p: &str) {
        let k = |f: &str| format!("{p}.{f}");
        s.set(&k("name"), &self.name);
        for (i, n) in ["tall", "wide"].iter().enumerate() {
            let v = &self.views[i];
            let all = [v.crop[0], v.crop[1], v.crop[2], v.crop[3], v.zoom, v.center.0, v.center.1, v.turns as f32, v.mirror as u8 as f32];
            s.set(&k(&format!("view.{n}")), list(&all));
            s.set(&k(&format!("camera.{n}")), self.camera[i]);
            if let Some(c) = &self.camera_crop[i] {
                s.set(&k(&format!("camera_crop.{n}")), list(c));
            }
        }
        s.set(&k("volume"), format!("{:.3}", self.volume));
        if let Some(m) = self.muted {
            s.set(&k("muted"), m);
        }
        s.set(&k("delay"), self.delay_ms);
        s.set(&k("lag"), self.lag_ms);
        s.set(&k("balance"), format!("{:.3}", self.balance));
        s.set(&k("tone"), list(&self.tone));
        s.set(&k("main"), self.main);
        if self.pad {
            s.set(&k("pad"), true);
        }
        if self.seen > 0 {
            s.set(&k("seen"), self.seen);
        }
        if let Some(w) = &self.wipe {
            s.set(&k("wipe"), list(&[w.x, w.y, w.size]));
        }
    }
}

pub const MAX_DELAY: u32 = 2000;
pub const MAX_LAG: i32 = 500;
/// 直前を残す長さの選択肢(秒)。0 は使わない。
pub const REPLAY: &[u32] = &[0, 15, 30, 60];
/// 初めの下のバー。
pub const BAR: &[Item] = &[Item::Mute, Item::Volume, Item::Arrange, Item::Swap, Item::Shot, Item::Record, Item::Profile, Item::Mini, Item::Settings, Item::Deck, Item::Full];
pub const RESOLUTIONS: &[(u32, u32)] = &[(1280, 720), (1920, 1080), (2560, 1440), (2732, 2048), (3840, 2160)];
pub const STATS: usize = 7;
pub const HIDE_AFTER: (f32, f32) = (1.0, 10.0);
pub const RATES: &[u32] = &[30, 60, 90, 120];

choice!(
/// 操作の種類。並びは設定画面の並び。
Action {
    #[default]
    Fullscreen = "fullscreen",
    Mini = "mini",
    Topmost = "topmost",
    Shot = "shot",
    Record = "record",
    Mute = "mute",
    VolumeUp = "volume_up",
    VolumeDown = "volume_down",
    Rotate = "rotate",
    Swap = "swap",
    HideWipe = "hide_wipe",
    Arrange = "arrange",
    Stats = "stats",
    Settings = "settings",
    Crop = "crop",
    Camera = "camera",
    NextProfile = "next_profile",
    Deck = "deck",
    Pause = "pause",
    Replay = "replay",
    Frameless = "frameless",
});

/// 仮想キーと修飾(1: Ctrl、2: Alt、4: Shift)。0 は割り当てなし。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Key {
    pub code: u16,
    pub mods: u8,
}

impl Key {
    pub fn parse(s: &str) -> Option<Key> {
        let (m, c) = s.split_once('+')?;
        Some(Key { mods: m.parse().ok()?, code: c.parse().ok()? })
    }
}

impl Action {
    pub fn default_key(self) -> Key {
        let k = |code: u16, mods: u8| Key { code, mods };
        match self {
            Action::Fullscreen => k(0x7a, 0), // F11
            Action::Mini => k(b'P' as u16, 0),
            Action::Topmost => k(b'T' as u16, 0),
            Action::Shot => k(b'S' as u16, 0),
            Action::Record => k(b'R' as u16, 0),
            Action::Mute => k(b'M' as u16, 0),
            Action::VolumeUp => k(0x26, 0),
            Action::VolumeDown => k(0x28, 0),
            Action::Rotate => k(b'O' as u16, 0),
            Action::Swap => k(b'X' as u16, 0),
            Action::HideWipe => k(b'H' as u16, 0),
            Action::Arrange => k(b'L' as u16, 0),
            Action::Stats => k(b'I' as u16, 0),
            Action::Settings => k(0xbc, 1), // Ctrl+,
            Action::Crop => k(b'C' as u16, 0),
            Action::Camera => k(b'K' as u16, 0),
            Action::NextProfile => k(b'N' as u16, 0),
            Action::Deck => k(b'D' as u16, 0),
            Action::Pause => k(b'R' as u16, 4),
            Action::Replay => k(b'B' as u16, 0),
            Action::Frameless => k(0, 0),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    pub name: String,
    pub pin: Pin,
    pub adapter: String,
    /// 待ち受けるポート。0 は自動。
    pub port: u16,
    pub quality: Quality,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub hevc: bool,
    /// 切り分け用の印。設定画面には出さない。
    pub trial: String,
    /// 音が届かないときに知らせる。
    pub sound_notice: bool,
    pub gpu: String,
    pub smooth: bool,
    pub scaling: Scaling,
    pub shape: Shape,
    pub back: Back,
    pub back_color: u32,
    pub back_image: String,
    pub frameless: bool,
    pub topmost: bool,
    pub theme: Theme,
    pub lang: Lang,
    pub reduce_motion: bool,
    /// 映像の場所と大きさも、動かして移す。共有する相手にも見える。
    pub video_motion: bool,
    pub arrange: ArrangeKey,
    pub wipe: Wipe,
    /// 主画面、副画面の縁取り。
    pub styles: [Style; 2],
    pub master: f32,
    /// 2 台目を、最初は消音にする。
    pub sub_muted: bool,
    pub buffer: Buffer,
    pub output: String,
    pub folder: String,
    pub record: Record,
    pub record_auto: bool,
    pub shot: ShotFormat,
    pub shot_copy: bool,
    /// 静止画を、映像ごとに分けて残す。
    pub shot_each: bool,
    /// 計測表示だけは、画面共有に写すかを選べる。
    pub stats_shared: bool,
    pub tray: bool,
    pub stats: bool,
    /// 計測に出す項目(下の桁から STATS の順)。
    pub stats_items: u32,
    pub stats_corner: Corner,
    pub stats_scale: f32,
    /// 設定の窓を、画面共有に写さない。
    pub hide_settings: bool,
    /// 前に閉じた場所と大きさで開く。
    pub keep_place: bool,
    /// 全画面にするモニター。空なら、窓のあるモニター。
    pub monitor: String,
    /// 操作部が消えるまでの秒数。
    pub hide_after: f32,
    pub profiles: Vec<Profile>,
    /// 使っているプロファイル。0 は、名前を付けていない状態。
    pub profile: u32,
    pub profile_auto: bool,
    pub deck: bool,
    pub dock: Dock,
    pub tab: Tab,
    /// 切り離した操作パネルの場所と大きさ。
    pub deck_place: Option<[i32; 4]>,
    pub bar: Vec<Item>,
    /// 直前を残しておく秒数。0 なら残さない。
    pub replay: u32,
    /// 切り替える直前の見せ方と、そのとき使っていたプロファイル。
    pub before: Option<(u32, Look)>,
    /// 切れた端末が戻るのを待つ秒数。
    pub hold: u32,
    pub keys: Vec<Key>,
    /// 窓の位置と大きさ。面積と中心を覚え、縦横が変わっても置き直せるようにする。
    pub place: Option<[i32; 4]>,
    pub device_id: [u8; 6],
    pub seed: [u8; 32],
    pub trusted: Vec<([u8; 32], String)>,
    pub devices: BTreeMap<String, Device>,
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|b| format!("{b:02x}")).collect()
}
fn unhex<const N: usize>(s: &str) -> Option<[u8; N]> {
    if s.len() != N * 2 || !s.is_ascii() {
        return None;
    }
    let v: Option<Vec<u8>> = (0..N).map(|i| u8::from_str_radix(&s[i * 2..i * 2 + 2], 16).ok()).collect();
    v?.try_into().ok()
}

/// 端末の識別子を、キーに使える形にする。
pub fn safe(id: &str) -> String {
    id.chars().filter(|c| c.is_ascii_alphanumeric()).take(40).collect()
}

/// mDNS の名前の長さ(63 バイト)に収める。
pub fn clean_name(s: &str) -> String {
    let mut o = String::new();
    for c in s.trim().chars().filter(|c| !c.is_control()) {
        // raop 側は「識別子@」が付くので、その分も空けておく
        if o.len() + c.len_utf8() > 46 {
            break;
        }
        o.push(c);
    }
    o.trim_end().to_string()
}

/// 余白の色。前の版は、黒と緑の 2 色だった。
pub(crate) fn back_color(s: &Store, p: &str) -> u32 {
    color(&s.str(&format!("{p}back_color"), "")).unwrap_or(if s.str(&format!("{p}back"), "") == "green" { 0x00b140 } else { 0 })
}

impl Settings {
    pub fn from_store(s: &Store) -> Settings {
        let mut name = clean_name(&s.str("name", crate::brand::NAME));
        if name.is_empty() {
            name = crate::brand::NAME.into();
        }
        // 識別子は導入ごとに乱数で決める。実際の MAC アドレスは使わない
        let device_id = unhex(&s.str("id", "")).unwrap_or_else(|| {
            let mut b = crate::crypto::random::<6>();
            b[0] = b[0] & 0xfc | 2;
            b
        });
        let wipe = place(s, "wipe").unwrap_or_default();
        let mut devices = BTreeMap::new();
        for id in s.0.keys().filter_map(|k| k.strip_prefix("device.")?.strip_suffix(".name")) {
            devices.insert(id.to_string(), Device::read(s, &format!("device.{id}")));
        }
        let trusted = s
            .0
            .iter()
            .filter_map(|(k, v)| Some((unhex::<32>(k.strip_prefix("trusted.")?)?, v.clone())))
            .collect();
        let keys = Action::ALL
            .iter()
            .map(|a| {
                let own = |a: &Action| Key::parse(&s.str(&format!("key.{}", a.key()), ""));
                own(a).unwrap_or_else(|| {
                    // 後の版で増えた操作に、利用者がほかへ割り当てたキーを使わない
                    let d = a.default_key();
                    if Action::ALL.iter().any(|o| own(o) == Some(d)) {
                        Key::default()
                    } else {
                        d
                    }
                })
            })
            .collect();
        let num = |k: &str, d: f32, a: f32, b: f32| Some(s.get(k, d)).filter(|v: &f32| v.is_finite()).unwrap_or(d).clamp(a, b);
        // 並び順にない番号も拾い、名前を付けたものを失わせない
        let mut ids: Vec<u32> = s.str("profiles", "").split(',').filter_map(|v| v.trim().parse().ok()).collect();
        let mut rest: Vec<u32> = s.0.keys().filter_map(|k| k.strip_prefix("profile.")?.strip_suffix(".name")?.parse().ok()).collect();
        rest.sort_unstable();
        ids.extend(rest);
        let mut profiles: Vec<Profile> = vec![];
        for id in ids {
            if id > 0 && profiles.len() < crate::profile::MAX_PROFILES && !profiles.iter().any(|p| p.id == id) {
                profiles.extend(Profile::read(s, id));
            }
        }
        Settings {
            name,
            // 前の版は、確かめるかどうかの 2 通りだった
            pin: match s.str("pin", "").as_str() {
                "false" => Pin::Off,
                v => v.parse().unwrap_or_default(),
            },
            port: s.get("port", 0),
            adapter: s.str("adapter", ""),
            quality: s.get("quality", Quality::default()),
            width: s.get::<u32>("width", 1920).clamp(320, 8192),
            height: s.get::<u32>("height", 1080).clamp(240, 8192),
            fps: s.get::<u32>("fps", 60).clamp(10, 240),
            hevc: s.get("hevc", true),
            trial: s.str("trial", ""),
            sound_notice: s.get("sound_notice", true),
            gpu: s.str("gpu", ""),
            smooth: s.get("smooth", false),
            scaling: s.get("scaling", Scaling::default()),
            shape: s.get("shape", Shape::default()),
            back: s.get("back", Back::default()),
            back_color: back_color(s, ""),
            back_image: s.str("back_image", ""),
            frameless: s.get("frameless", false),
            topmost: s.get("topmost", false),
            theme: s.get("theme", Theme::default()),
            lang: s.get("lang", Lang::default()),
            reduce_motion: s.get("reduce_motion", false),
            video_motion: s.get("video_motion", true),
            arrange: s.get("arrange", ArrangeKey::default()),
            wipe,
            styles: [Style::read(s, "style.main"), Style::read(s, "style.sub")],
            master: num("master", 1.0, 0.0, 1.0),
            sub_muted: s.get("sub_muted", true),
            buffer: s.get("buffer", Buffer::default()),
            output: s.str("output", ""),
            folder: s.str("folder", ""),
            record: s.get("record", Record::default()),
            record_auto: s.get("record_auto", false),
            shot: s.get("shot", ShotFormat::default()),
            shot_copy: s.get("shot_copy", true),
            shot_each: s.get("shot_each", false),
            stats_shared: s.get("stats_shared", false),
            tray: s.get("tray", false),
            stats: s.get("stats", false),
            stats_items: s.get("stats_items", (1 << STATS) - 1),
            stats_corner: s.get("stats_corner", Corner::default()),
            stats_scale: num("stats_scale", 1.0, 0.8, 1.8),
            hide_settings: s.get("hide_settings", true),
            keep_place: s.get("keep_place", true),
            monitor: s.str("monitor", ""),
            hide_after: num("hide_after", 2.2, HIDE_AFTER.0, HIDE_AFTER.1),
            profile: profiles.iter().map(|p| p.id).find(|p| *p == s.get("profile", 0)).unwrap_or(0),
            profiles,
            profile_auto: s.get("profile_auto", true),
            deck: s.get("deck", false),
            dock: s.get("dock", Dock::default()),
            tab: s.get("tab", Tab::default()),
            deck_place: s.floats::<4>("deck_place").map(|v| v.map(|v| v as i32)),
            bar: s.0.get("bar").map_or(BAR.to_vec(), |v| {
                let mut b: Vec<Item> = vec![];
                for i in v.split(',').filter_map(|i| i.trim().parse().ok()) {
                    if !b.contains(&i) {
                        b.push(i);
                    }
                }
                b
            }),
            replay: Some(s.get("replay", 0)).filter(|r| REPLAY.contains(r)).unwrap_or(0),
            before: s.0.contains_key("before.arrange").then(|| (s.get("before.profile", 0), Look::read(s, "before"))),
            hold: s.get::<u32>("hold", 25).min(600),
            keys,
            place: s.floats::<4>("place").map(|p| p.map(|v| v as i32)),
            device_id,
            seed: unhex(&s.str("seed", "")).unwrap_or_else(crate::crypto::random),
            trusted,
            devices,
        }
    }

    pub fn to_store(&self) -> Store {
        let mut s = Store(BTreeMap::new());
        s.set("name", &self.name);
        s.set("pin", self.pin.key());
        s.set("port", self.port);
        s.set("adapter", &self.adapter);
        s.set("quality", self.quality.key());
        s.set("width", self.width);
        s.set("height", self.height);
        s.set("fps", self.fps);
        s.set("hevc", self.hevc);
        if !self.trial.is_empty() {
            s.set("trial", &self.trial);
        }
        s.set("sound_notice", self.sound_notice);
        s.set("gpu", &self.gpu);
        s.set("smooth", self.smooth);
        s.set("scaling", self.scaling.key());
        s.set("shape", self.shape.key());
        s.set("back", self.back.key());
        s.set("frameless", self.frameless);
        s.set("topmost", self.topmost);
        s.set("theme", self.theme.key());
        s.set("lang", self.lang.key());
        s.set("reduce_motion", self.reduce_motion);
        s.set("video_motion", self.video_motion);
        s.set("arrange", self.arrange.key());
        s.set("wipe", list(&[self.wipe.x, self.wipe.y, self.wipe.size]));
        s.set("back_color", format!("{:06x}", self.back_color));
        s.set("back_image", &self.back_image);
        self.styles[0].write(&mut s, "style.main");
        self.styles[1].write(&mut s, "style.sub");
        s.set("master", self.master);
        s.set("sub_muted", self.sub_muted);
        s.set("buffer", self.buffer.key());
        s.set("output", &self.output);
        s.set("folder", &self.folder);
        s.set("record", self.record.key());
        s.set("record_auto", self.record_auto);
        s.set("shot", self.shot.key());
        s.set("shot_copy", self.shot_copy);
        s.set("shot_each", self.shot_each);
        s.set("stats_shared", self.stats_shared);
        s.set("tray", self.tray);
        s.set("stats", self.stats);
        s.set("stats_items", self.stats_items);
        s.set("stats_corner", self.stats_corner.key());
        s.set("stats_scale", self.stats_scale);
        s.set("hide_settings", self.hide_settings);
        s.set("keep_place", self.keep_place);
        s.set("monitor", &self.monitor);
        s.set("hide_after", self.hide_after);
        s.set("profile", self.profile);
        s.set("profile_auto", self.profile_auto);
        s.set("deck", self.deck);
        s.set("dock", self.dock.key());
        s.set("tab", self.tab.key());
        if let Some(p) = &self.deck_place {
            s.set("deck_place", p.map(|v| v.to_string()).join(","));
        }
        s.set("bar", self.bar.iter().map(|b| b.key()).collect::<Vec<_>>().join(","));
        s.set("replay", self.replay);
        s.set("profiles", self.profiles.iter().map(|p| p.id.to_string()).collect::<Vec<_>>().join(","));
        for p in &self.profiles {
            p.write(&mut s);
        }
        if let Some((id, l)) = &self.before {
            s.set("before.profile", id);
            l.write(&mut s, "before");
        }
        s.set("hold", self.hold);
        for (a, k) in Action::ALL.iter().zip(&self.keys) {
            if *k != a.default_key() {
                s.set(&format!("key.{}", a.key()), format!("{}+{}", k.mods, k.code));
            }
        }
        if let Some(p) = self.place {
            s.set("place", p.map(|v| v.to_string()).join(","));
        }
        s.set("id", hex(&self.device_id));
        s.set("seed", hex(&self.seed));
        for (k, n) in &self.trusted {
            s.set(&format!("trusted.{}", hex(k)), n);
        }
        for (id, d) in &self.devices {
            d.write(&mut s, &format!("device.{id}"));
        }
        s
    }

    pub fn device(&self, id: &str) -> Device {
        self.devices.get(&safe(id)).cloned().unwrap_or_default()
    }
    pub fn device_mut(&mut self, id: &str) -> &mut Device {
        // 覚える端末は 32 台まで
        let k = safe(id);
        if self.devices.len() >= 32 && !self.devices.contains_key(&k) {
            self.devices.pop_first();
        }
        self.devices.entry(k).or_default()
    }
    pub fn key(&self, a: Action) -> Key {
        self.keys[Action::ALL.iter().position(|x| *x == a).unwrap()]
    }
    /// 端末に求める解像度と fps。
    pub fn request(&self) -> (u32, u32, u32, bool) {
        match self.quality {
            Quality::Fast => (1920, 1080, 60, true),
            Quality::Fine => (3840, 2160, 60, true),
            Quality::Custom => (self.width, self.height, self.fps, self.hevc),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip() {
        let mut s = Settings::from_store(&Store::parse(""));
        assert!(s.pin == Pin::Once && !s.stats_shared && s.name == crate::brand::NAME && s.device_id[0] & 3 == 2);
        s.name = "居間の PC=1".into();
        s.trusted.push(([7; 32], "iPad = 手元".into()));
        s.shape = Shape::Wide;
        s.keys[2] = Key { code: 0x70, mods: 5 };
        s.place = Some([-1900, 30, 960, 540]);
        let d = s.device_mut("AA:BB:CC");
        d.name = "iPad".into();
        d.views[1] = View { crop: [0.1, 0.0, 0.2, 0.0], zoom: 1.5, center: (0.25, 0.75), turns: 3, mirror: true };
        d.camera[0] = true;
        d.camera_crop[0] = Some([0.0, 0.125, 0.0, 0.25]);
        d.muted = Some(true);
        d.delay_ms = 120;
        d.wipe = Some(Wipe { x: 0.0, y: 0.5, size: 0.25, hidden: false });
        let b = Settings::from_store(&Store::parse(&s.to_store().text()));
        assert_eq!(s, b);
        assert_eq!(b.device("aa:bb:cc").delay_ms, 0);
        assert_eq!(b.device("AA:BB:CC").delay_ms, 120);
    }

    #[test]
    fn settings_of_the_first_versions_carry_over() {
        let k = "ab".repeat(32);
        let s = Settings::from_store(&Store::parse(&format!("pin=true\ntrusted.{k}=iPad\nid=020304050607\nseed={k}\nstats=true\nplace=10,20,900,500\ndevice.a.name=x\ndevice.a.view.wide=0,0.1,0,0,1,0.5,0.5,1,0\n")));
        assert_eq!((s.pin, s.trusted.len(), s.device_id, s.seed[0], s.stats), (Pin::Once, 1, [2, 3, 4, 5, 6, 7], 0xab, true));
        assert_eq!((s.devices["a"].views[1].turns, s.place, s.profiles.len()), (1, Some([10, 20, 900, 500]), 0));
        assert_eq!(Settings::from_store(&Store::parse("pin=false")).pin, Pin::Off);
        assert_eq!(Settings::from_store(&Store::parse("pin=???")).pin, Pin::Once);
    }

    #[test]
    fn broken_values_fall_back() {
        let s = Settings::from_store(&Store::parse(
            "\u{feff}name=\nfps=99999\nwidth=abc\nwipe=nan,2,9\nid=zz\nplace=1,2\nkey.mute=x+y\nfoo\n=\ndevice.a.name=x\ndevice.a.view=9,9,9,9,99,nan,0,77,1\ntrusted.12=x\n",
        ));
        assert_eq!((s.fps, s.width, s.wipe.size, s.place), (240, 1920, crate::layout::WIPE_MAX, None));
        assert_eq!(s.name, crate::brand::NAME);
        assert!(s.trusted.is_empty() && s.key(Action::Mute) == Action::Mute.default_key());
        let v = s.devices["a"].views[1];
        assert!(v.zoom == crate::layout::MAX_ZOOM && v.turns < 4 && v.center.0 == 0.5);
    }

    #[test]
    fn long_names_fit_dns() {
        let n = clean_name(&"あ".repeat(50));
        assert!(n.len() <= 46 && n.chars().count() == 15);
        assert_eq!(clean_name("  a\tb\n "), "ab");
    }
}
