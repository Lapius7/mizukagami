<p align="center"><a href="README.md">English</a> | <b>日本語</b></p>

<h1 align="center">Mizukagami(水鏡)</h1>

<h3 align="center">iPhone と iPad の画面を、2台まとめて Windows に映す。</h3>

<p align="center">ゲームや配信、Discord の画面共有のための、軽い AirPlay ミラーリング受信ソフトです。<br>iPhone と iPad には何も入れません。</p>

<p align="center">
  <a href="https://github.com/Lapius7/mizukagami/releases/latest"><img alt="Release" src="https://img.shields.io/github/v/release/Lapius7/mizukagami?label=release&style=flat-square&color=e8833a&logo=github"></a>
  <a href="https://github.com/Lapius7/mizukagami/releases"><img alt="Downloads" src="https://img.shields.io/github/downloads/Lapius7/mizukagami/total?style=flat-square&color=8b5cf6&logo=github"></a>
  <img alt="Windows 10 and 11" src="https://img.shields.io/badge/Windows-10%20%7C%2011-0078d4?style=flat-square">
  <img alt="Rust" src="https://img.shields.io/badge/Rust-b7410e?style=flat-square&logo=rust&logoColor=white">
  <a href="LICENSE"><img alt="License" src="https://img.shields.io/badge/license-GPL--3.0--or--later-97ca00?style=flat-square"></a>
</p>

<p align="center">
  <a href="#ダウンロード">ダウンロード</a> ·
  <a href="#つなぐ">つなぐ</a> ·
  <a href="#discord-で共有する">Discord</a> ·
  <a href="#ショートカット">ショートカット</a> ·
  <a href="#困ったとき">困ったとき</a>
</p>

<p align="center"><img src="docs/images/hero-ja.png" alt="iPad のゲーム画面の隅に iPhone の手元カメラを重ね、横に操作パネルを開いた画面" width="100%"></p>

## できること

- **60fps・低遅延**: iPad Pro と Wi-Fi でつないだ実測では、PC が映像を受け取ってから表示するまで約 1ms でした。無線とディスプレイの遅れは含みません。
- **2台同時に表示**: 片方を隅に重ねるほか、左右や上下にも並べられます。iPad の音ゲーと、iPhone で撮った手元を1つの窓に収められます。
- **操作部は共有に映らない**: 下のバー、操作パネル、接続の番号、通知は、窓の共有に映りません。
- **映像ごとに調整**: 切り抜き、拡大、回転、反転、色、音量を変えられます。iPhone のカメラに映り込む操作部は、キー1つで隠せます。
- **プロファイル**: 配置と切り抜きを保存し、つないだ端末に合わせて自動で選べます。
- **録画と静止画**: 2台を1本にまとめても、端末ごとに分けても録画できます。直前の15〜60秒の保存と、PNG・JPEG の静止画にも対応しています。
- **切れても慌てない**: 接続が切れると最後の映像を残し、つなぎ直すと同じ場所に戻ります。
- **通信は LAN の中だけ**: アカウントも広告もなく、外部には何も送りません。

## ダウンロード

[Releases](https://github.com/Lapius7/mizukagami/releases/latest) から最新版を入手してください。

| ファイル | 用途 |
|---|---|
| `mizukagami-installer-v*.exe` | 自分のアカウントにインストールします。管理者の権限は要りません |
| `mizukagami-v*.exe` | インストールせず、そのまま起動します |

64 ビットの Windows 10(2004)以降と、同じネットワークにつながった iPhone か iPad が必要です。

> [!NOTE]
> 署名のないファイルなので、Windows の SmartScreen が警告を出すことがあります。リリースのページにある SHA-256 と照合してから、**詳細情報**→**実行** と進んでください。

## つなぐ

1. Mizukagami を起動します。ファイアウォールの確認が出たら、**プライベート ネットワーク**だけを許可します。
2. iPhone か iPad でコントロールセンターを開き、**画面ミラーリング**を押します。
3. **Mizukagami** を選びます。初めての端末では、PC に出た番号を入力します。

2台目も同じ手順でつなぎます。音が混ざらないよう、2台目は消音で始まります。

<p align="center"><img src="docs/images/waiting-ja.png" alt="つなぎ方を3つの手順で示す待機画面" width="80%"></p>

## Discord で共有する

ボイスチャンネルで**画面を共有**を押し、アプリの一覧から **Mizukagami** を選びます。

> [!IMPORTANT]
> 共有中は窓を最小化しないでください。相手の画面が止まります。ほかの窓の後ろに隠れるのは問題ありません。

## ショートカット

| キー | 操作 | キー | 操作 |
|---|---|---|---|
| `D` | 操作パネル | `X` | 2台を入れ替える |
| `F11` | 全画面 | `H` | 重ねた映像を隠す・戻す |
| `P` | 小窓 | `L` | 並べ方を変える |
| `S` | 静止画 | `K` | カメラの操作部を隠す |
| `R` | 録画 | `N` | 次のプロファイル |
| `M` | 消音 | `Ctrl`+`,` | 設定 |

どのショートカットも、設定で変えられます。

<p align="center"><img src="docs/images/panel-ja.png" alt="操作パネルの映像、配置、プロファイルの3つの面" width="100%"></p>

## 困ったとき

<details>
<summary><b>映像は出るのに、音が出ない</b></summary>

一部のゲームでは、1回目の接続で音が出ないことがあります。ミラーリングをつなぎ直すと、音が出ることが多いです。音が届かないときは、Mizukagami にも**つなぎ直す**ボタンの付いた案内が出ます。

</details>

<details>
<summary><b>一覧に Mizukagami が出ない</b></summary>

- 同じネットワークにつながっているか確かめてください。来客用の Wi-Fi では、端末どうしの通信が止められていることがあります。
- Windows のファイアウォールで、プライベート ネットワークでの通信が許可されているか確かめてください。
- PC が複数のネットワークにつながっているときは、**設定→接続**で使うものを選んでください。

</details>

<details>
<summary><b>画面が動かないと fps が下がる</b></summary>

iPhone と iPad は、画面に動きがない間、送る映像の枚数を減らします。動きが出ると 60fps に戻ります。

</details>

<details>
<summary><b>動画アプリの画面が真っ黒になる</b></summary>

著作権保護のある映像を、画面ミラーリングに流さないアプリがあります。Mizukagami の側では変えられません。

</details>

## 知っておいてほしいこと

> [!NOTE]
> 操作部が共有に映らないことは、窓の取り込みで確かめました。画面全体の共有では、まだ確かめていません。

Mizukagami から iPhone や iPad を操作することはできません。できるのは、映像の表示と音の再生だけです。

このソフトは非公式です。Apple が制作、承認、サポートするものではありません。iPhone、iPad、AirPlay は Apple Inc. の商標です。

## ライセンス

[GPL-3.0-or-later](LICENSE) です。UxPlay と FFmpeg のコードを使っています。詳しくは [THIRD_PARTY_NOTICES](THIRD_PARTY_NOTICES) を見てください。
