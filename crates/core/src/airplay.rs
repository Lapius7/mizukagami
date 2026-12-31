//! 受信側として名乗る内容(機能ビット、TXT レコード、/info の応答)。
//! 値は UxPlay の既定(AppleTV3,2 / 220.68)に合わせる。

use crate::bplist::Value;

pub const MODEL: &str = "AppleTV3,2";
pub const SOURCE_VERSION: &str = "220.68";

const FEATURES: u64 = 0x5A7F_FEE6;
/// H.265 を受けられること(SupportsScreenMultiCodec)。
const FEATURE_MULTI_CODEC: u64 = 1 << 42;

#[derive(Clone, Debug, PartialEq)]
pub struct Profile {
    pub name: String,
    /// MAC アドレスの形をした識別子。導入ごとに乱数で決め、以後は変えない。
    pub device_id: [u8; 6],
    pub pi: String,
    pub public_key: [u8; 32],
    pub pin: bool,
    pub hevc: bool,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    /// 切り分け用に、名乗り方や応答を変える印。普段は空。
    pub trial: String,
}

impl Profile {
    pub fn features(&self) -> u64 {
        FEATURES | if self.hevc { FEATURE_MULTI_CODEC } else { 0 }
    }
    pub fn device_id_text(&self) -> String {
        self.device_id.map(|b| format!("{b:02X}")).join(":")
    }
    pub fn raop_instance(&self) -> String {
        format!("{}@{}", self.device_id.map(|b| format!("{b:02X}")).concat(), self.name)
    }
    fn features_text(&self) -> String {
        let f = self.features();
        format!("0x{:X},0x{:X}", f as u32, f >> 32)
    }
    fn pk_text(&self) -> String {
        self.public_key.iter().map(|b| format!("{b:02x}")).collect()
    }

    pub fn txt_airplay(&self) -> Vec<(&'static str, String)> {
        vec![
            ("deviceid", self.device_id_text()),
            ("features", self.features_text()),
            ("pw", self.pin.to_string()),
            ("flags", "0x4".into()),
            ("model", MODEL.into()),
            ("pk", self.pk_text()),
            ("pi", self.pi.clone()),
            ("srcvers", SOURCE_VERSION.into()),
            ("vv", "2".into()),
        ]
    }

    pub fn txt_raop(&self) -> Vec<(&'static str, String)> {
        vec![
            ("ch", "2".into()),
            ("cn", "0,1,2,3".into()),
            ("da", "true".into()),
            ("et", "0,3,5".into()),
            ("vv", "2".into()),
            ("ft", self.features_text()),
            ("am", MODEL.into()),
            ("md", "0,1,2".into()),
            ("rhd", "5.6.0.0".into()),
            ("pw", self.pin.to_string()),
            ("sf", if self.pin { "0x8c" } else { "0x4" }.into()),
            ("sr", "44100".into()),
            ("ss", "16".into()),
            ("sv", "false".into()),
            ("tp", "UDP".into()),
            ("txtvers", "1".into()),
            ("vs", SOURCE_VERSION.into()),
            ("vn", "65537".into()),
            ("pk", self.pk_text()),
        ]
    }

    /// `qualifier` が付いた最初の問い合わせには TXT だけを返す。
    pub fn info(&self, qualifier: Option<&str>, initial_volume_db: f64) -> Value {
        let mut d = Value::dict();
        match qualifier {
            Some(q) => {
                if q == "txtAirPlay" {
                    d.set("txtAirPlay", encode_txt(&self.txt_airplay()));
                } else if q == "txtRAOP" {
                    d.set("txtRAOP", encode_txt(&self.txt_raop()));
                }
                return d;
            }
            None => d
                .set("deviceID", self.device_id_text().as_str())
                .set("macAddress", self.device_id_text().as_str())
                .set("pk", self.public_key.to_vec())
                .set("features", self.features())
                .set("name", self.name.as_str())
                .set("pi", self.pi.as_str())
                .set("vv", 2u64)
                .set("statusFlags", 68u64)
                .set("keepAliveLowPower", true)
                .set("keepAliveSendStatsAsBody", true)
                .set("sourceVersion", SOURCE_VERSION)
                .set("model", MODEL)
                .set("initialVolume", initial_volume_db),
        };
        let latency = |t: u64| {
            let mut l = Value::dict();
            l.set("type", t).set("audioType", "default").set("inputLatencyMicros", 0u64).set("outputLatencyMicros", false);
            l
        };
        let format = |t: u64| {
            let mut f = Value::dict();
            f.set("type", t).set("audioInputFormats", 0x3fffffcu64).set("audioOutputFormats", 0x3fffffcu64);
            f
        };
        let mut disp = Value::dict();
        disp.set("uuid", "e0ff8a27-6738-3d56-8a16-cc53aacee925")
            .set("widthPhysical", 0u64)
            .set("heightPhysical", 0u64)
            .set("width", self.width as u64)
            .set("height", self.height as u64)
            .set("widthPixels", self.width as u64)
            .set("heightPixels", self.height as u64)
            .set("rotation", false)
            .set("refreshRate", 1.0 / self.fps.max(1) as f64)
            .set("maxFPS", self.fps as u64)
            .set("overscanned", false)
            .set("features", 14u64);
        // 端末が実際に開くのは 96 番。既定は UxPlay と同じ 100 と 101 だけ
        let kinds: &[u64] = if self.trial.contains("audio96") { &[96, 100, 101] } else { &[100, 101] };
        d.set("audioLatencies", kinds.iter().map(|t| latency(*t)).collect::<Vec<_>>())
            .set("audioFormats", kinds.iter().map(|t| format(*t)).collect::<Vec<_>>())
            .set("displays", vec![disp]);
        d
    }
}

pub fn encode_txt(kv: &[(&str, String)]) -> Vec<u8> {
    let mut out = Vec::new();
    for (k, v) in kv {
        let s = format!("{k}={v}");
        let b = &s.as_bytes()[..s.len().min(255)];
        out.push(b.len() as u8);
        out.extend_from_slice(b);
    }
    out
}
