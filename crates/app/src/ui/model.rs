//! 画面に出す内容と、画面から出る指示。描く側は受信や録画を直接触らない。

use crate::gfx::Target;
use receiver_core::layout::{Rect, View, Wipe};
use receiver_core::settings::{Action, ArrangeKey};
use std::sync::Arc;

/// 日本語と英語。対になる文をその場に並べ、片方だけの書き漏らしを防ぐ。
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Words(pub bool);

impl Words {
    pub fn t<'a>(self, ja: &'a str, en: &'a str) -> &'a str {
        if self.0 {
            ja
        } else {
            en
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Phase {
    Waiting,
    Pin(String),
    /// つながったが、まだ映像が来ていない。
    Connecting(String),
    Live,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Problem {
    NoNetwork,
    /// 待ち受けを始められない。
    Port,
    Gpu,
    /// 探してもらうための知らせを出せない。
    Discovery,
}

/// 映るまでの間に待っているもの。
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Hint {
    /// 端末がこの PC を見つけたが、接続はまだ来ていない。
    Found,
    /// 接続は来たが、端末側の準備か操作が終わっていない。
    Reached,
    /// PIN が合い、端末がつなぎ直すのを待っている。
    Paired,
    /// 映像の準備は済んだが、絵が届いていない。
    Slow,
}

#[derive(Clone)]
pub struct Feed {
    pub id: u32,
    pub name: String,
    pub codec: &'static str,
    pub size: (u32, u32),
    pub fps: f32,
    pub shown: f32,
    pub skipped: u64,
    pub failed: u64,
    pub p50: f32,
    pub p95: f32,
    pub mbps: f32,
    pub audio_ms: u32,
    /// 音声の口は開いているのに、しばらく音が届いていない。
    pub quiet: bool,
    /// つながりが切れてからの秒数。戻るのを待っている。
    pub away: Option<f32>,
    pub view: View,
    /// 「カメラの操作部を隠す」を使っている。
    pub camera: bool,
    pub volume: f32,
    pub muted: bool,
    pub delay_ms: u32,
    pub paused: bool,
    /// 窓の中での場所(画素)。
    pub rect: Option<Rect>,
    /// 切り抜く前の絵。
    pub thumb: Option<Arc<Target>>,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Tone {
    Info,
    Good,
    Bad,
}

#[derive(Clone, Debug)]
pub struct Toast {
    pub id: u64,
    pub text: String,
    pub tone: Tone,
    pub action: Option<(String, Cmd)>,
    /// 消える時刻(ミリ秒)。
    pub until: f64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Recording {
    pub secs: u32,
    /// 次のキーフレームを待っている。
    pub waiting: bool,
}

pub struct Model {
    pub w: Words,
    pub name: String,
    pub phase: Phase,
    pub problem: Option<Problem>,
    /// つながっている網の名前。
    pub network: String,
    pub wired: bool,
    /// 主画面、副画面の順。
    pub feeds: [Option<Feed>; 2],
    pub arrange: ArrangeKey,
    pub wipe: Wipe,
    pub rec: Option<Recording>,
    pub toasts: Vec<Toast>,
    pub full: bool,
    pub maximized: bool,
    pub topmost: bool,
    pub mini: bool,
    pub stats: bool,
    pub dark: bool,
    /// 計測表示を、画面共有にも写す。
    pub stats_shared: bool,
    /// 映像の上に出す物を取り込みから外せない PC。写さないために、出さない。
    pub exposed: bool,
    /// 映している間に、ほかの端末へ出している番号。
    pub pin: Option<String>,
    /// つながる途中で、いま何を待っているか。
    pub hint: Option<Hint>,
    pub frameless: bool,
    /// 「映像の調整」を開いている送信元(主 0、副 1)。
    pub panel: Option<usize>,
    /// 切り抜きや向きの変更を、1 つ前に戻せる。
    pub undo: bool,
    pub keys: Vec<(Action, String)>,
}

impl Model {
    pub fn key(&self, a: Action) -> &str {
        self.keys.iter().find(|k| k.0 == a).map_or("", |k| &k.1)
    }
    /// つながっているのに、画面に出していない映像。
    pub fn unseen(&self) -> Option<&Feed> {
        self.feeds[1].as_ref().filter(|_| self.two() && (self.arrange == ArrangeKey::Single || self.arrange == ArrangeKey::Wipe && self.wipe.hidden))
    }
    pub fn two(&self) -> bool {
        self.feeds.iter().all(|f| f.is_some())
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Cmd {
    Do(Action),
    Arrange(ArrangeKey),
    Wipe(Wipe),
    /// ワイプから手を離した。吸着させて覚える。
    WipeDone,
    Volume(usize, f32),
    Mute(usize),
    Delay(usize, u32),
    /// 見せ方を変える。`true` は、ひと続きの操作の始まり。
    View(usize, View, bool),
    /// ひと続きの操作が終わった。覚える。
    ViewDone,
    Camera(usize),
    Undo(usize),
    /// 隠している 2 台目を見えるようにする。
    ShowSub,
    Panel(Option<usize>),
    Disconnect(usize),
    Open(std::path::PathBuf),
    Minimize,
    Maximize,
    Close,
    /// 窓をつかんで動かし始める。
    Drag,
    CancelPin,
    OpenLog,
}

/// 試用版。動作を確かめ終えていない操作は、入口ごと出さない。
pub const TRIAL: bool = true;
