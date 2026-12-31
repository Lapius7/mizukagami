<p align="center"><b>English</b> | <a href="README.ja.md">日本語</a></p>

<h1 align="center">Mizukagami</h1>

<h3 align="center">Show your iPhone and iPad on Windows, two at a time.</h3>

<p align="center">A small AirPlay mirroring receiver for playing, streaming and sharing on Discord.<br>Nothing to install on the iPhone or iPad.</p>

<p align="center">
  <a href="https://github.com/Lapius7/mizukagami/releases/latest"><img alt="Release" src="https://img.shields.io/github/v/release/Lapius7/mizukagami?label=release&style=flat-square&color=e8833a&logo=github"></a>
  <a href="https://github.com/Lapius7/mizukagami/releases"><img alt="Downloads" src="https://img.shields.io/github/downloads/Lapius7/mizukagami/total?style=flat-square&color=8b5cf6&logo=github"></a>
  <img alt="Windows 10 and 11" src="https://img.shields.io/badge/Windows-10%20%7C%2011-0078d4?style=flat-square">
  <img alt="Rust" src="https://img.shields.io/badge/Rust-b7410e?style=flat-square&logo=rust&logoColor=white">
  <a href="LICENSE"><img alt="License" src="https://img.shields.io/badge/license-GPL--3.0--or--later-97ca00?style=flat-square"></a>
</p>

<p align="center">
  <a href="#download">Download</a> ·
  <a href="#connect">Connect</a> ·
  <a href="#share-on-discord">Discord</a> ·
  <a href="#shortcuts">Shortcuts</a> ·
  <a href="#troubleshooting">Troubleshooting</a>
</p>

<p align="center"><img src="docs/images/hero-en.png" alt="An iPad game with an iPhone hand camera in the corner, and the control panel beside it" width="100%"></p>

## Features

- **60 fps, low delay**: about 1 ms from receiving a frame to showing it, measured with an iPad Pro over Wi-Fi. The delay of the wireless link and the display is not included.
- **Two devices at once**: put one in the corner, or place them side by side or stacked. A game on the iPad with your hands on the iPhone camera fits in one window.
- **Controls stay out of the share**: the bar, panel, codes and notices are kept out of window captures.
- **Adjust each screen**: crop, zoom, rotate, flip, color and volume. One key hides the iPhone camera controls.
- **Profiles**: save a layout with its crops, and have it picked by the devices that connect.
- **Record and capture**: record both screens as one video or each on its own, save the last 15 to 60 seconds, and take PNG or JPEG screenshots.
- **Calm reconnects**: the last frame stays when a device drops, and it returns to the same place.
- **Local only**: no account, no ads, and nothing sent outside your network.

## Download

Get the latest version from [Releases](https://github.com/Lapius7/mizukagami/releases/latest).

| File | Use |
|---|---|
| `mizukagami-installer-v*.exe` | Installs for your user account. No administrator rights needed |
| `mizukagami-v*.exe` | Runs as is, without installing |

You need 64-bit Windows 10 (2004) or later, and an iPhone or iPad on the same network.

> [!NOTE]
> The files are not signed, so Windows may show a SmartScreen warning. Compare the SHA-256 on the release page, then choose **More info** and **Run anyway**.

## Connect

1. Start Mizukagami. If the Windows firewall asks, allow **Private networks** only.
2. On the iPhone or iPad, open Control Center and tap **Screen Mirroring**.
3. Pick **Mizukagami**. The first time, enter the code shown on the PC.

Do the same on the second device. It starts muted, so the two sounds do not mix.

<p align="center"><img src="docs/images/waiting-en.png" alt="The waiting screen with the three steps to connect" width="80%"></p>

## Share on Discord

In a voice channel, choose **Share Your Screen**, open the app list and pick **Mizukagami**.

> [!IMPORTANT]
> Do not minimize the window while sharing, or the picture stops for everyone. It can stay behind other windows.

## Shortcuts

| Key | Action | Key | Action |
|---|---|---|---|
| `D` | Control panel | `X` | Swap the two screens |
| `F11` | Full screen | `H` | Hide or show the small screen |
| `P` | Mini window | `L` | Change the layout |
| `S` | Screenshot | `K` | Hide the camera controls |
| `R` | Record | `N` | Next profile |
| `M` | Mute | `Ctrl`+`,` | Settings |

Every shortcut can be changed in the settings.

<p align="center"><img src="docs/images/panel-en.png" alt="Three pages of the control panel: video, layout and profiles" width="100%"></p>

## Troubleshooting

<details>
<summary><b>The picture shows, but there is no sound</b></summary>

This can happen on the first connection with some games. Mirroring again usually fixes it. Mizukagami also shows a notice with a **Reconnect** button when no sound arrives.

</details>

<details>
<summary><b>Mizukagami is not in the list</b></summary>

- Check that both devices are on the same network. Guest Wi-Fi often blocks devices from seeing each other.
- Check that Mizukagami is allowed on private networks in the Windows firewall.
- If the PC has several networks, choose the right one in **Settings > Connection**.

</details>

<details>
<summary><b>The frame rate drops when nothing moves</b></summary>

iPhone and iPad send fewer frames while the picture is still. It returns to 60 fps when something moves.

</details>

<details>
<summary><b>A video app shows a black screen</b></summary>

Some apps do not send protected video over screen mirroring. Mizukagami cannot change that.

</details>

## Good to know

> [!NOTE]
> Keeping the controls out of a share was tested with window capture. Sharing the whole screen has not been tested.

Mizukagami cannot control the iPhone or iPad. It only shows the picture and plays the sound.

This is an unofficial project. It is not made, approved or supported by Apple. iPhone, iPad and AirPlay are trademarks of Apple Inc.

## License

[GPL-3.0-or-later](LICENSE). It uses code from UxPlay and FFmpeg; see [THIRD_PARTY_NOTICES](THIRD_PARTY_NOTICES).
