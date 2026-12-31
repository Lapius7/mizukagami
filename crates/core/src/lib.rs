//! AirPlay 画面ミラーリングの受信に必要な処理のうち、OS に依存しない部分。

pub mod aac_eld;
mod aac_tables;
pub mod airplay;
pub mod alac;
pub mod audio_rtp;
pub mod bitstream;
pub mod bplist;
pub mod brand;
pub mod clock;
pub mod crypto;
pub mod fairplay;
pub mod layout;
pub mod mdns;
pub mod mirror;
pub mod motion;
pub mod mp4;
pub mod net;
pub mod ntp;
pub mod pairing;
pub mod profile;
pub mod resample;
pub mod rtsp;
pub mod server;
pub mod settings;
pub mod srp;
