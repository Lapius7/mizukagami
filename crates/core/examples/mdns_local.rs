//! 127.0.0.1 の中だけで mDNS に答える。独立した実装から見つかるかを確かめるため。
use receiver_core::{airplay::Profile, mdns::Mdns};
use std::sync::{Arc, RwLock};
fn main() {
    let p = Profile { name: "水鏡 Test".into(), device_id: [2, 1, 2, 3, 4, 5], pi: "00000000-0000-4000-8000-020102030405".into(), public_key: [7; 32], pin: true, hevc: true, trial: String::new(), width: 3840, height: 2160, fps: 60 };
    let m = Mdns::start(&["127.0.0.1".parse().unwrap()], 7000, Arc::new(RwLock::new(p)), Arc::new(|l: &str| println!("{l}"))).unwrap();
    std::thread::sleep(std::time::Duration::from_secs(9));
    println!("name {:?} heard {:?} asked {:?}", m.status.name.lock().unwrap(), m.status.heard, m.status.asked);
}
