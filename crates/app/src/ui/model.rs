//! 画面に出す内容と、画面から出る指示。描く側は受信や録画を直接触らない。

use crate::gfx::Target;
use receiver_core::layout::{Rect, View, Wipe};
use receiver_core::settings::{Action, ArrangeKey, Corner, Item, Tab};
use std::collections::VecDeque;
use std::path::PathBuf;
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
    /// 映像を復号できない。
    Broken,
}

/// 1 秒ごとの計測。
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Sample {
    /// 届いた数と、画面に出した数。
    pub got: f32,
    pub shown: f32,
    pub lost: f32,
    /// 受信から表示まで(ミリ秒)。
    pub p95: f32,
    pub mbps: f32,
}

#[derive(Clone)]
pub struct Feed {
    pub id: u32,
    /// 設定に覚えるときの端末の番号。
    pub dev: String,
    /// いまの見せ方で描いた、小さな絵。
    pub pic: Option<Arc<Target>>,
    /// 実際に鳴っている左右の大きさ。
    pub level: [f32; 2],
    /// つながってからの秒数。
    pub secs: u32,
    /// 端末が付けた時刻の間隔(ミリ秒)。
    pub pace: f32,
    pub hist: VecDeque<Sample>,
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

#[derive(Clone)]
pub struct Toast {
    pub id: u64,
    pub text: String,
    pub tone: Tone,
    pub action: Option<(String, Cmd)>,
    /// 消える時刻(ミリ秒)。
    pub until: f64,
    /// 撮った絵。小さく添える。
    pub pic: Option<Arc<Target>>,
    /// 起きた場所(窓の中の画素)。通知は、ここから出てくる。
    pub from: Option<Rect>,
    /// まだ終わっていない。
    pub busy: bool,
}

impl Toast {
    pub fn new(id: u64, text: String, tone: Tone, action: Option<(String, Cmd)>, until: f64) -> Toast {
        Toast { id, text, tone, action, until, pic: None, from: None, busy: false }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Recording {
    pub secs: u32,
    /// 次のキーフレームを待っている。
    pub waiting: bool,
    pub paused: bool,
    pub bytes: u64,
    /// 受け取ったまま残す方法。一時停止はできない。
    pub raw: bool,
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
    /// 待機画面に描く端末が iPad か。
    pub pad: bool,
    /// 前につないだ端末の名前と、いまの見せ方の名前。
    pub recent: Option<(String, String)>,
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
    /// 番号を毎回求める設定。
    pub pin_each: bool,
    /// つながる途中で、いま何を待っているか。
    pub hint: Option<Hint>,
    pub frameless: bool,
    /// 操作パネルで直している送信元(主 0、副 1)。
    pub panel: Option<usize>,
    /// 操作パネルを、この窓の中に重ねて出している。横に置ける場所があるときは、別の窓に描く。
    pub deck: bool,
    /// 操作パネルを、どこかに出している。
    pub deck_open: bool,
    pub bar: Vec<Item>,
    pub hide_after: f32,
    pub stats_items: u32,
    pub stats_corner: Corner,
    pub stats_scale: f32,
    pub profiles: Vec<(u32, String)>,
    pub profile: u32,
    /// 窓の大きさ(画素)。
    pub view: (f32, f32),
    /// 片方だけ聞いている。
    pub solo: Option<usize>,
    /// 直前の映像を残している長さ(秒)とバイト数。
    pub replay: Option<(u32, u64)>,
    /// 名前を付けた状態から変わっている。
    pub changed: bool,
    /// 音の出力先(保存する値、名前)。
    pub outputs: Vec<(String, String)>,
    /// 最近保存したもの。
    pub saved: Vec<PathBuf>,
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
    /// 案内に書く、端末の種類。
    pub fn kind(&self) -> &'static str {
        if self.pad { "iPad" } else { "iPhone" }
    }
    pub fn two(&self) -> bool {
        self.feeds.iter().all(|f| f.is_some())
    }
}

/// プロファイルの操作。
#[derive(Clone, Debug, PartialEq)]
pub enum Pro {
    Use(u32),
    /// いまの状態を、新しい名前で残す。
    New,
    Over(u32),
    Rename(u32, String),
    Copy(u32),
    Delete(u32),
    /// 消したものを戻す。
    Undelete,
    Move(u32, i32),
    /// 切り替える前に戻す。
    Back,
    /// 初めの見せ方に戻す。
    Reset,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Cmd {
    Do(Action),
    Pro(Pro),
    /// 片方だけ聞く。`None` でやめる。
    Solo(Option<usize>),
    OpenFolder,
    PickFolder,
    PickImage,
    /// 操作パネルを開け閉めする。
    Deck(bool),
    Arrange(ArrangeKey),
    Wipe(Wipe),
    /// ワイプから手を離した。吸着させて覚える。
    /// 渡すのは、離したときの速さ(1 秒あたりの画素)。
    WipeDone([f32; 2]),
    Volume(usize, f32),
    Mute(usize),
    /// 見せ方を変える。`true` は、ひと続きの操作の始まり。
    View(usize, View, bool),
    /// ひと続きの操作が終わった。覚える。
    ViewDone,
    Camera(usize),
    Undo(usize),
    /// 隠している 2 台目を見えるようにする。
    ShowSub,
    /// 操作パネルで、この端末を見る。
    Look(usize),
    /// 操作パネルの、この端末の切り抜きを開く。
    Crop(usize),
    /// 操作パネルの面を開く。
    Tab(Tab),
    Disconnect(usize),
    /// 音が届かない端末をいったん切り、選び直してもらう。
    Again(u64),
    Open(std::path::PathBuf),
    Minimize,
    Maximize,
    Close,
    /// 窓をつかんで動かし始める。
    Drag,
    CancelPin,
}

