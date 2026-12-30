//! 設定の読み書き。`キー=値` の並びで、知らないキーや壊れた値は無視する。

use crate::layout::{Arrange, View, Views, Wipe};
use std::collections::BTreeMap;

pub struct Store(pub BTreeMap<String, String>);

impl Store {
    pub fn parse(text: &str) -> Store {
        let mut m = BTreeMap::new();
        for l in text.trim_start_matches('\u{feff}').lines().take(4000) {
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
    fn floats<const N: usize>(&self, k: &str) -> Option<[f32; N]> {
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
    Shape { #[default] Fit = "fit", Wide = "16:9", Free = "free" }
);
choice!(Back { #[default] Black = "black", Blur = "blur", Green = "green" });
choice!(
    /// 録画の方法。
    Record { #[default] Mixed = "mixed", Raw = "raw" }
);
choice!(ArrangeKey { Single = "single", #[default] Wipe = "wipe", Side = "side" });

impl From<ArrangeKey> for Arrange {
    fn from(a: ArrangeKey) -> Arrange {
        match a {
            ArrangeKey::Single => Arrange::Single,
            ArrangeKey::Wipe => Arrange::Wipe,
            ArrangeKey::Side => Arrange::Side,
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
    /// 前回、主画面だったか。
    pub main: bool,
}

impl Default for Device {
    fn default() -> Self {
        Device { name: String::new(), views: Default::default(), camera: [false; 2], camera_crop: [None; 2], volume: 1.0, muted: None, delay_ms: 0, main: true }
    }
}

pub const MAX_DELAY: u32 = 2000;
pub const RESOLUTIONS: &[(u32, u32)] = &[(1280, 720), (1920, 1080), (2560, 1440), (2732, 2048), (3840, 2160)];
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
});

/// 仮想キーと修飾(1: Ctrl、2: Alt、4: Shift)。0 は割り当てなし。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Key {
    pub code: u16,
    pub mods: u8,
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
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    pub name: String,
    pub pin: bool,
    pub adapter: String,
    pub quality: Quality,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub hevc: bool,
    pub gpu: String,
    pub smooth: bool,
    pub shape: Shape,
    pub back: Back,
    pub frameless: bool,
    pub topmost: bool,
    pub theme: Theme,
    pub lang: Lang,
    pub reduce_motion: bool,
    pub arrange: ArrangeKey,
    pub wipe: Wipe,
    pub output: String,
    pub folder: String,
    pub record: Record,
    pub record_auto: bool,
    /// 計測表示だけは、画面共有に写すかを選べる。
    pub stats_shared: bool,
    pub tray: bool,
    pub stats: bool,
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
fn safe(id: &str) -> String {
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
        let wipe = s.floats::<3>("wipe").map_or(Wipe::default(), |w| Wipe { x: w[0], y: w[1], size: w[2], hidden: false }.sane());
        let mut devices = BTreeMap::new();
        for id in s.0.keys().filter_map(|k| k.strip_prefix("device.")?.strip_suffix(".name")) {
            let k = |f: &str| format!("device.{id}.{f}");
            let view = |f: &str| {
                let v = s.floats::<9>(&k(f))?;
                Some(View {
                    crop: [v[0], v[1], v[2], v[3]],
                    zoom: v[4],
                    center: (v[5], v[6]),
                    turns: v[7] as u8,
                    mirror: v[8] != 0.0,
                }
                .sane())
            };
            // 縦横を分けていなかった版の値は、両方に使う
            let old = view("view").unwrap_or_default();
            let crop = |f: &str| s.floats::<4>(&k(f)).map(|c| View { crop: c, ..Default::default() }.sane().crop);
            devices.insert(
                id.to_string(),
                Device {
                    name: s.str(&k("name"), ""),
                    views: [view("view.tall").unwrap_or(old), view("view.wide").unwrap_or(old)],
                    camera: [s.get(&k("camera.tall"), false), s.get(&k("camera.wide"), false)],
                    camera_crop: [crop("camera_crop.tall"), crop("camera_crop.wide")],
                    volume: s.get::<f32>(&k("volume"), 1.0).clamp(0.0, 1.0),
                    muted: s.0.get(&k("muted")).and_then(|v| v.parse().ok()),
                    delay_ms: s.get::<u32>(&k("delay"), 0).min(MAX_DELAY),
                    main: s.get(&k("main"), true),
                },
            );
        }
        let trusted = s
            .0
            .iter()
            .filter_map(|(k, v)| Some((unhex::<32>(k.strip_prefix("trusted.")?)?, v.clone())))
            .collect();
        let keys = Action::ALL
            .iter()
            .map(|a| {
                let d = a.default_key();
                let v = s.str(&format!("key.{}", a.key()), "");
                match v.split_once('+').and_then(|(m, c)| Some((m.parse().ok()?, c.parse().ok()?))) {
                    Some((mods, code)) => Key { code, mods },
                    None => d,
                }
            })
            .collect();
        Settings {
            name,
            pin: s.get("pin", true),
            adapter: s.str("adapter", ""),
            quality: s.get("quality", Quality::default()),
            width: s.get::<u32>("width", 1920).clamp(320, 8192),
            height: s.get::<u32>("height", 1080).clamp(240, 8192),
            fps: s.get::<u32>("fps", 60).clamp(10, 240),
            hevc: s.get("hevc", true),
            gpu: s.str("gpu", ""),
            smooth: s.get("smooth", false),
            shape: s.get("shape", Shape::default()),
            back: s.get("back", Back::default()),
            frameless: s.get("frameless", false),
            topmost: s.get("topmost", false),
            theme: s.get("theme", Theme::default()),
            lang: s.get("lang", Lang::default()),
            reduce_motion: s.get("reduce_motion", false),
            arrange: s.get("arrange", ArrangeKey::default()),
            wipe,
            output: s.str("output", ""),
            folder: s.str("folder", ""),
            record: s.get("record", Record::default()),
            record_auto: s.get("record_auto", false),
            stats_shared: s.get("stats_shared", false),
            tray: s.get("tray", false),
            stats: s.get("stats", false),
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
        let list = |v: &[f32]| v.iter().map(|v| format!("{v:.4}")).collect::<Vec<_>>().join(",");
        s.set("name", &self.name);
        s.set("pin", self.pin);
        s.set("adapter", &self.adapter);
        s.set("quality", self.quality.key());
        s.set("width", self.width);
        s.set("height", self.height);
        s.set("fps", self.fps);
        s.set("hevc", self.hevc);
        s.set("gpu", &self.gpu);
        s.set("smooth", self.smooth);
        s.set("shape", self.shape.key());
        s.set("back", self.back.key());
        s.set("frameless", self.frameless);
        s.set("topmost", self.topmost);
        s.set("theme", self.theme.key());
        s.set("lang", self.lang.key());
        s.set("reduce_motion", self.reduce_motion);
        s.set("arrange", self.arrange.key());
        s.set("wipe", list(&[self.wipe.x, self.wipe.y, self.wipe.size]));
        s.set("output", &self.output);
        s.set("folder", &self.folder);
        s.set("record", self.record.key());
        s.set("record_auto", self.record_auto);
        s.set("stats_shared", self.stats_shared);
        s.set("tray", self.tray);
        s.set("stats", self.stats);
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
            let k = |f: &str| format!("device.{id}.{f}");
            s.set(&k("name"), &d.name);
            for (i, n) in ["tall", "wide"].iter().enumerate() {
                let v = &d.views[i];
                let all = [v.crop[0], v.crop[1], v.crop[2], v.crop[3], v.zoom, v.center.0, v.center.1, v.turns as f32, v.mirror as u8 as f32];
                s.set(&k(&format!("view.{n}")), list(&all));
                s.set(&k(&format!("camera.{n}")), d.camera[i]);
                if let Some(c) = &d.camera_crop[i] {
                    s.set(&k(&format!("camera_crop.{n}")), list(c));
                }
            }
            s.set(&k("volume"), format!("{:.3}", d.volume));
            if let Some(m) = d.muted {
                s.set(&k("muted"), m);
            }
            s.set(&k("delay"), d.delay_ms);
            s.set(&k("main"), d.main);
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
        assert!(s.pin && !s.stats_shared && s.name == crate::brand::NAME && s.device_id[0] & 3 == 2);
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
        let b = Settings::from_store(&Store::parse(&s.to_store().text()));
        assert_eq!(s, b);
        assert_eq!(b.device("aa:bb:cc").delay_ms, 0);
        assert_eq!(b.device("AA:BB:CC").delay_ms, 120);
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
