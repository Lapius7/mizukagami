//! 端末の並べ方や切り抜きを、名前を付けて使い回す。

use crate::layout::Wipe;
use crate::settings::{ArrangeKey, Back, Device, Key, Settings, Shape, Store, Style};

/// 主画面か副画面に置く端末と、その見せ方。
#[derive(Clone, Debug, PartialEq)]
pub struct Role {
    /// 端末の識別子。表示名では見分けない。
    pub id: String,
    pub device: Device,
}

/// 1 つのプロファイルに入る見せ方。
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Look {
    pub arrange: ArrangeKey,
    pub wipe: Wipe,
    /// 主画面、副画面。
    pub roles: [Option<Role>; 2],
    pub shape: Shape,
    pub back: Back,
    pub back_color: u32,
    pub back_image: String,
    pub styles: [Style; 2],
    pub stats: bool,
    pub stats_shared: bool,
    /// 窓の幅と高さ。
    pub size: Option<[i32; 2]>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Profile {
    pub id: u32,
    pub name: String,
    pub key: Key,
    /// 最後に使った順。大きいほど新しい。
    pub used: u64,
    pub look: Look,
}

pub const MAX_PROFILES: usize = 40;
pub const MAX_NAME: usize = 40;

pub fn clean(name: &str) -> String {
    name.trim().chars().filter(|c| !c.is_control()).take(MAX_NAME).collect::<String>().trim_end().to_string()
}

impl Look {
    pub(crate) fn write(&self, s: &mut Store, p: &str) {
        let k = |f: &str| format!("{p}.{f}");
        s.set(&k("arrange"), self.arrange.key());
        let w = &self.wipe;
        s.set(&k("wipe"), format!("{:.4},{:.4},{:.4}", w.x, w.y, w.size));
        s.set(&k("hidden"), w.hidden);
        s.set(&k("shape"), self.shape.key());
        s.set(&k("back"), self.back.key());
        s.set(&k("back_color"), format!("{:06x}", self.back_color));
        s.set(&k("back_image"), &self.back_image);
        self.styles[0].write(s, &k("style.main"));
        self.styles[1].write(s, &k("style.sub"));
        s.set(&k("stats"), self.stats);
        s.set(&k("stats_shared"), self.stats_shared);
        if let Some([w, h]) = self.size {
            s.set(&k("size"), format!("{w},{h}"));
        }
        for (r, n) in self.roles.iter().zip(["main", "sub"]) {
            if let Some(r) = r {
                s.set(&k(&format!("{n}.id")), &r.id);
                r.device.write(s, &k(n));
            }
        }
    }

    pub(crate) fn read(s: &Store, p: &str) -> Look {
        let k = |f: &str| format!("{p}.{f}");
        let role = |n: &str| {
            let id: String = crate::settings::safe(&s.str(&k(&format!("{n}.id")), ""));
            (!id.is_empty()).then(|| Role { id, device: Device::read(s, &k(n)) })
        };
        let mut wipe = s.floats::<3>(&k("wipe")).map_or(Wipe::default(), |w| Wipe { x: w[0], y: w[1], size: w[2], hidden: false }.sane());
        wipe.hidden = s.get(&k("hidden"), false);
        let roles = [role("main"), role("sub")];
        Look {
            arrange: s.get(&k("arrange"), ArrangeKey::default()),
            wipe,
            // 同じ端末を両方に置いた壊れた内容は、主画面だけを使う
            roles: match roles {
                [Some(a), Some(b)] if a.id == b.id => [Some(a), None],
                r => r,
            },
            shape: s.get(&k("shape"), Shape::default()),
            back: s.get(&k("back"), Back::default()),
            back_color: crate::settings::back_color(s, &format!("{p}.")),
            back_image: s.str(&k("back_image"), ""),
            styles: [Style::read(s, &k("style.main")), Style::read(s, &k("style.sub"))],
            stats: s.get(&k("stats"), false),
            stats_shared: s.get(&k("stats_shared"), false),
            size: s.floats::<2>(&k("size")).map(|v| v.map(|v| v as i32)).filter(|v| v.iter().all(|v| (100..20_000).contains(v))),
        }
    }

    /// 見た目が同じか。端末の表示名と、手で変えることの多い窓の大きさは比べない。
    pub fn same(&self, o: &Look) -> bool {
        let text = |l: &Look| {
            let mut l = l.clone();
            l.size = None;
            for r in l.roles.iter_mut().flatten() {
                r.device.name.clear();
                (r.device.wipe, r.device.pad, r.device.seen) = (None, false, 0);
            }
            let mut s = Store(Default::default());
            l.write(&mut s, "l");
            s.text()
        };
        text(self) == text(o)
    }
}

impl Profile {
    pub(crate) fn write(&self, s: &mut Store) {
        let p = format!("profile.{}", self.id);
        s.set(&format!("{p}.name"), &self.name);
        s.set(&format!("{p}.used"), self.used);
        if self.key != Key::default() {
            s.set(&format!("{p}.key"), format!("{}+{}", self.key.mods, self.key.code));
        }
        self.look.write(s, &p);
    }
    pub(crate) fn read(s: &Store, id: u32) -> Option<Profile> {
        let p = format!("profile.{id}");
        let name = clean(s.0.get(&format!("{p}.name"))?);
        Some(Profile {
            id,
            name: if name.is_empty() { format!("{id}") } else { name },
            key: Key::parse(&s.str(&format!("{p}.key"), "")).unwrap_or_default(),
            used: s.get(&format!("{p}.used"), 0),
            look: Look::read(s, &p),
        })
    }
}

/// いまつながっている端末(主画面、副画面)。
pub type Here<'a> = [Option<&'a str>; 2];

impl Settings {
    pub fn profile(&self, id: u32) -> Option<&Profile> {
        self.profiles.iter().find(|p| p.id == id)
    }

    /// いまの見せ方を写し取る。つながっていない役には、使っているプロファイルの端末を残す。
    pub fn look(&self, here: Here, hidden: bool, size: Option<[i32; 2]>) -> Look {
        let old = self.profile(self.profile).map(|p| &p.look.roles);
        let mut ids: [Option<String>; 2] = here.map(|h| h.map(crate::settings::safe));
        for i in 0..2 {
            if ids[i].is_none() {
                let o = old.and_then(|o| o[i].as_ref()).map(|r| r.id.clone());
                ids[i] = o.filter(|o| ids[1 - i].as_ref() != Some(o));
            }
        }
        let mut n = 0;
        Look {
            arrange: self.arrange,
            wipe: Wipe { hidden, ..self.wipe },
            roles: ids.map(|id| {
                n += 1;
                id.map(|id| {
                    let mut device = self.devices.get(&id).cloned().unwrap_or_default();
                    device.main = n == 1;
                    Role { id, device }
                })
            }),
            shape: self.shape,
            back: self.back,
            back_color: self.back_color,
            back_image: self.back_image.clone(),
            styles: self.styles,
            stats: self.stats,
            stats_shared: self.stats_shared,
            size,
        }
    }

    /// 見せ方を当てはめる。返すのは、主画面と副画面を入れ替えるべきか。
    /// 覚えている端末はその端末に、知らない端末には空いている役の見せ方を使う。
    pub fn wear(&mut self, l: &Look, here: Here) -> bool {
        self.arrange = l.arrange;
        self.wipe = Wipe { hidden: false, ..l.wipe };
        self.shape = l.shape;
        self.back = l.back;
        self.back_color = l.back_color;
        self.back_image = l.back_image.clone();
        self.styles = l.styles;
        self.stats = l.stats;
        self.stats_shared = l.stats_shared;
        for (i, r) in l.roles.iter().enumerate() {
            if let Some(r) = r {
                self.put(&r.id, &r.device, i == 0);
            }
        }
        let here = here.map(|h| h.map(crate::settings::safe));
        let place = |id: &Option<String>| l.roles.iter().position(|r| r.as_ref().map(|r| &r.id) == id.as_ref().filter(|_| r.is_some()));
        let mut at = [place(&here[0]).filter(|_| here[0].is_some()), place(&here[1]).filter(|_| here[1].is_some())];
        for i in 0..2 {
            let Some(id) = &here[i] else { continue };
            if at[i].is_none() {
                let other = at[1 - i];
                let free = if other == Some(i) { 1 - i } else { i };
                at[i] = Some(free);
                if let Some(r) = &l.roles[free] {
                    let d = r.device.clone();
                    self.put(id, &d, free == 0);
                }
            }
        }
        matches!((at[0], at[1]), (Some(1), Some(0)))
    }

    fn put(&mut self, id: &str, d: &Device, main: bool) {
        let e = self.device_mut(id);
        let name = std::mem::take(&mut e.name);
        *e = Device { name: if name.is_empty() { d.name.clone() } else { name }, main, ..d.clone() };
    }

    /// 新しい端末がつながったとき、使っているプロファイルの空いた役を引き継ぐ。
    pub fn lend(&mut self, id: &str, taken: Option<&str>) {
        let Some(p) = self.profile(self.profile) else { return };
        let taken = taken.map(crate::settings::safe);
        let r = p.look.roles.iter().enumerate().find_map(|(i, r)| r.as_ref().filter(|r| Some(&r.id) != taken.as_ref()).map(|r| (i, r.device.clone())));
        if let Some((i, d)) = r {
            self.put(&crate::settings::safe(id), &d, i == 0);
        }
    }

    /// いまの見せ方を、新しい名前で残す。
    pub fn add_profile(&mut self, name: &str, look: Look) -> Option<u32> {
        if self.profiles.len() >= MAX_PROFILES {
            return None;
        }
        let id = self.profiles.iter().map(|p| p.id).max().unwrap_or(0) + 1;
        let name = self.unique(&clean(name), id);
        let used = self.newest() + 1;
        self.profiles.push(Profile { id, name, key: Key::default(), used, look });
        Some(id)
    }
    pub fn newest(&self) -> u64 {
        self.profiles.iter().map(|p| p.used).max().unwrap_or(0)
    }
    /// 同じ名前があれば番号を付ける。
    pub fn unique(&self, name: &str, id: u32) -> String {
        let taken = |n: &str| self.profiles.iter().any(|p| p.id != id && p.name == n);
        if !name.is_empty() && !taken(name) {
            return name.into();
        }
        (2..).map(|i| format!("{name} {i}").trim().to_string()).find(|n| !taken(n)).unwrap()
    }

    /// つながった端末の組にちょうど合うもの。いくつかあれば、最後に使ったもの。
    pub fn suits(&self, here: Here) -> Option<u32> {
        let set = |v: [Option<String>; 2]| {
            let mut v: Vec<String> = v.into_iter().flatten().collect();
            v.sort();
            v
        };
        let now = set(here.map(|h| h.map(crate::settings::safe)));
        if now.is_empty() {
            return None;
        }
        let ids = |p: &Profile| set(p.look.roles.each_ref().map(|r| r.as_ref().map(|r| r.id.clone())));
        self.profiles.iter().filter(|p| ids(p) == now).max_by_key(|p| p.used).map(|p| p.id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout::View;

    fn two() -> Settings {
        let mut s = Settings::from_store(&Store::parse(""));
        for (id, n) in [("AA", "iPad"), ("BB", "iPhone")] {
            s.device_mut(id).name = n.into();
        }
        s.device_mut("BB").views[0] = View { crop: [0.0, 0.13, 0.0, 0.335], turns: 1, ..View::default() };
        s.device_mut("BB").volume = 0.25;
        s.wipe.x = 0.0;
        s
    }

    #[test]
    fn saved_look_comes_back_after_a_restart() {
        let mut s = two();
        let l = s.look([Some("AA"), Some("BB")], true, Some([1200, 700]));
        let id = s.add_profile(" 音ゲー+手元\n", l.clone()).unwrap();
        s.profile = id;
        s.profiles[0].key = Key { code: 0x31, mods: 1 };
        let mut b = Settings::from_store(&Store::parse(&s.to_store().text()));
        assert_eq!(b, s);
        assert_eq!(b.profile(id).unwrap().name, "音ゲー+手元");
        // 変えると違いが分かり、選び直すと元へ戻る
        b.arrange = ArrangeKey::Side;
        b.device_mut("BB").volume = 1.0;
        b.device_mut("BB").views[0] = View::default();
        let now = b.look([Some("AA"), Some("BB")], false, None);
        assert!(!now.same(&l));
        assert!(!b.wear(&l, [Some("AA"), Some("BB")]));
        let back = b.look([Some("AA"), Some("BB")], true, Some([10, 10]));
        assert!(back.same(&l));
        assert_eq!(b.device("BB").views[0].turns, 1);
    }

    #[test]
    fn roles_follow_the_device_and_fall_back_to_the_seat() {
        let mut s = two();
        let l = s.look([Some("AA"), Some("BB")], false, None);
        // 逆に並んでいれば入れ替える
        assert!(s.wear(&l, [Some("BB"), Some("AA")]));
        // 知らない端末は、空いている役の見せ方を使う
        assert!(!s.wear(&l, [Some("AA"), Some("CC")]));
        assert_eq!(s.device("CC").volume, 0.25);
        assert!(!s.device("CC").main);
        assert!(s.wear(&l, [Some("DD"), Some("AA")]));
        assert_eq!(s.device("DD").volume, 0.25);
        // 片方だけなら、入れ替えは起きない
        assert!(!s.wear(&l, [Some("BB"), None]));
        assert!(!s.wear(&l, [None, None]));
        assert!(s.device("AA").main && !s.device("BB").main);
    }

    #[test]
    fn missing_device_keeps_its_role() {
        let mut s = two();
        let l = s.look([Some("AA"), Some("BB")], false, None);
        s.profile = s.add_profile("a", l.clone()).unwrap();
        assert!(s.look([Some("AA"), None], false, None).same(&l));
        assert!(s.look([None, None], false, None).same(&l));
        // 手元だけがつながったときも、主画面の端末は忘れない
        let r = s.look([Some("BB"), None], false, None);
        assert_eq!(r.roles[0].as_ref().unwrap().id, "BB");
        s.lend("CC", Some("AA"));
        assert_eq!(s.device("CC").volume, 0.25);
    }

    #[test]
    fn picks_by_the_set_of_devices() {
        let mut s = two();
        let both = s.look([Some("AA"), Some("BB")], false, None);
        let a = s.add_profile("x", both.clone()).unwrap();
        let b = s.add_profile("x", both).unwrap();
        assert_eq!(s.profile(b).unwrap().name, "x 2");
        let one = s.look([Some("AA"), None], false, None);
        let c = s.add_profile("one", one).unwrap();
        assert_eq!(s.suits([Some("BB"), Some("AA")]), Some(b));
        s.profiles.iter_mut().find(|p| p.id == a).unwrap().used = 99;
        assert_eq!(s.suits([Some("AA"), Some("BB")]), Some(a));
        assert_eq!(s.suits([Some("AA"), None]), Some(c));
        assert_eq!(s.suits([Some("BB"), None]), None);
        assert_eq!(s.suits([None, None]), None);
    }

    #[test]
    fn broken_profiles_do_not_stop_the_start() {
        let s = Settings::from_store(&Store::parse(
            "profiles=3,x,3,9,1\nprofile=77\nprofile.1.name=\nprofile.1.wipe=nan,,9\nprofile.1.main.id=A\nprofile.1.sub.id=A\nprofile.1.size=-5,9\nprofile.3.name=ok\nprofile.3.arrange=zzz\nprofile.zz.name=q\nprofile.5.name=lost\n",
        ));
        assert_eq!(s.profiles.iter().map(|p| p.id).collect::<Vec<_>>(), [3, 1, 5]);
        assert_eq!(s.profile, 0);
        let p = s.profile(1).unwrap();
        assert!(p.look.roles[1].is_none() && p.look.size.is_none() && p.name == "1");
    }
}
