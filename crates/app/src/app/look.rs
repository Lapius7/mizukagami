//! プロファイルの保存と切り替え。

use super::*;
use receiver_core::layout::Wipe;
use receiver_core::profile::{Look, Profile as Saved, MAX_PROFILES};

impl App {
    /// いまつながっている端末の番号(主画面、副画面)。
    fn here(&self) -> [Option<String>; 2] {
        std::array::from_fn(|i| self.sources.get(i).map(|s| safe(&s.device.id)))
    }
    /// 窓の大きさ。小窓と全画面の間は、その前の大きさ。
    fn size(&self) -> Option<[i32; 2]> {
        self.home().map(|r| [r.right - r.left, r.bottom - r.top])
    }
    pub fn look(&self) -> Look {
        let h = self.here();
        self.set.look(h.each_ref().map(|h| h.as_deref()), self.m.wipe.hidden, self.size())
    }

    /// 使っているプロファイルから変わっているかと、一覧を画面に渡す。
    pub fn names(&mut self) {
        let changed = self.set.profile(self.set.profile).is_some_and(|p| !p.look.same(&self.look()));
        let list: Vec<(u32, String)> = self.set.profiles.iter().map(|p| (p.id, p.name.clone())).collect();
        if changed != self.m.changed || list != self.m.profiles || self.m.profile != self.set.profile {
            (self.m.changed, self.m.profiles, self.m.profile) = (changed, list, self.set.profile);
            self.stir();
        }
    }

    /// 見せ方を当てはめる。前の状態は 1 つだけ覚えておき、いつでも戻せる。
    fn wear(&mut self, l: Look, id: u32) {
        let (now, from, here) = (self.look(), self.set.profile, self.here());
        let mut s = self.set.clone();
        s.before = Some((from, now));
        s.profile = id;
        let swap = s.wear(&l, here.each_ref().map(|h| h.as_deref()));
        let used = s.newest() + 1;
        if let Some(p) = s.profiles.iter_mut().find(|p| p.id == id) {
            p.used = used;
        }
        self.apply(s);
        if swap {
            self.flip();
        }
        self.m.wipe.hidden = l.wipe.hidden;
        self.m.solo = None;
        self.undo.clear();
        self.voices();
        if let Some([w, h]) = l.size.filter(|_| !self.m.full && !self.m.maximized && !self.m.mini) {
            self.area = w as f32 * h as f32;
            match self.shape {
                // 映像の形に合わせる窓では、次に形を確かめるときに、この広さで合わせ直す
                Some(_) if self.set.shape != Shape::Free => self.shape = None,
                _ => self.fit((w as f32, h as f32)),
            }
        }
        self.check = true;
        self.stir();
    }

    fn worn(&mut self, name: &str, auto: bool) {
        let w = self.m.w;
        let t = if auto { format!("{}{name}{}", w.t("端末に合わせて「", "Picked “"), w.t("」を選びました", "” for this device")) } else { format!("{}{name}{}", w.t("「", "Switched to “"), w.t("」に切り替えました", "”")) };
        self.m.toasts.retain(|t| !matches!(t.action, Some((_, Cmd::Pro(Pro::Back)))));
        self.toast(t, Tone::Info, Some((w.t("元に戻す", "Undo").into(), Cmd::Pro(Pro::Back))));
    }

    /// 端末がつながった。組がちょうど合うものがあれば選び、なければ役割の見せ方を引き継ぐ。
    pub fn suit(&mut self, i: usize, fresh: bool) {
        let here = self.here();
        let id = self.set.suits(here.each_ref().map(|h| h.as_deref()));
        if self.set.profile_auto && !self.manual {
            match id {
                // 同じものを使っている間は、保存していない変更を残す
                Some(id) if id == self.set.profile => return,
                Some(id) => {
                    if let Some(p) = self.set.profile(id).cloned() {
                        log("profile picked by device");
                        self.wear(p.look, id);
                        self.worn(&p.name, true);
                    }
                    return;
                }
                None => {}
            }
        }
        let Some(me) = here[i].clone() else { return };
        let known = self.set.profile(self.set.profile).is_some_and(|p| p.look.roles.iter().flatten().any(|r| r.id == me));
        if fresh && !known && self.set.profile != 0 {
            let other = here[1 - i].clone();
            self.change(|s| s.lend(&me, other.as_deref()));
        }
    }

    pub fn pro(&mut self, p: Pro) {
        let w = self.m.w;
        self.check = true;
        self.stir();
        match p {
            Pro::Use(id) => {
                if let Some(p) = self.set.profile(id).cloned() {
                    log("profile switched");
                    self.manual = true;
                    self.wear(p.look, id);
                    self.worn(&p.name, false);
                }
            }
            Pro::Back => {
                if let Some((id, l)) = self.set.before.clone() {
                    let id = self.set.profile(id).map_or(0, |p| p.id);
                    self.manual = true;
                    self.wear(l, id);
                    self.m.toasts.retain(|t| !matches!(t.action, Some((_, Cmd::Pro(Pro::Back)))));
                }
            }
            Pro::Reset => {
                self.manual = true;
                let d = Settings::from_store(&Store::parse(""));
                let mut l = d.look([None, None], false, None);
                l.wipe = Wipe::default();
                l.roles = self.here().map(|h| h.map(|id| receiver_core::profile::Role { id, device: Device::default() }));
                if let Some(r) = &mut l.roles[1] {
                    r.device.main = false;
                }
                self.wear(l, 0);
                self.toast(w.t("初めの状態に戻しました", "Restored the initial state").into(), Tone::Info, Some((w.t("元に戻す", "Undo").into(), Cmd::Pro(Pro::Back))));
            }
            Pro::New => {
                let mut names: Vec<String> = self.sources.iter().map(|s| s.device.name.clone()).collect();
                names.dedup();
                let name = if names.is_empty() { w.t("プロファイル", "Profile").to_string() } else { names.join(" + ") };
                let l = self.look();
                let mut s = self.set.clone();
                match s.add_profile(&name, l) {
                    Some(id) => {
                        s.profile = id;
                        s.tab = Tab::Profiles;
                        self.apply(s);
                        self.manual = true;
                        self.deck.rename(id);
                        self.deck_open(true, true);
                    }
                    None => self.toast(format!("{}{MAX_PROFILES}{}", w.t("プロファイルは ", "Up to "), w.t(" 個までです。使わないものを削除してください", " profiles. Delete one you don’t use")), Tone::Bad, None),
                }
            }
            Pro::Over(id) => {
                let l = self.look();
                self.change(|s| {
                    if let Some(p) = s.profiles.iter_mut().find(|p| p.id == id) {
                        p.look = l;
                        s.profile = id;
                    }
                });
                self.manual = true;
                self.toast(w.t("いまの状態で上書きしました", "Updated with the current state").into(), Tone::Good, None);
            }
            Pro::Rename(id, name) => self.change(|s| {
                let n = receiver_core::profile::clean(&name);
                if !n.is_empty() {
                    let n = s.unique(&n, id);
                    s.profiles.iter_mut().filter(|p| p.id == id).for_each(|p| p.name = n.clone());
                }
            }),
            Pro::Copy(id) => self.change(|s| {
                let Some(i) = s.profiles.iter().position(|p| p.id == id) else { return };
                let (name, look) = (s.profiles[i].name.clone(), s.profiles[i].look.clone());
                if s.add_profile(&name, look).is_some() {
                    let p = s.profiles.pop().unwrap();
                    s.profiles.insert(i + 1, p);
                }
            }),
            Pro::Delete(id) => {
                let Some(i) = self.set.profiles.iter().position(|p| p.id == id) else { return };
                let on = self.set.profile == id;
                let p: Saved = self.set.profiles[i].clone();
                self.change(|s| {
                    s.profiles.remove(i);
                    if on {
                        s.profile = 0;
                    }
                });
                let t = format!("{}{}{}", w.t("「", "Deleted “"), p.name, w.t("」を削除しました", "”"));
                self.trash = Some((i, on, p));
                self.toast(t, Tone::Info, Some((w.t("元に戻す", "Undo").into(), Cmd::Pro(Pro::Undelete))));
            }
            Pro::Undelete => {
                if let Some((i, on, p)) = self.trash.take() {
                    self.change(|s| {
                        if on && s.profile == 0 {
                            s.profile = p.id;
                        }
                        let i = i.min(s.profiles.len());
                        s.profiles.insert(i, p);
                    });
                    self.m.toasts.retain(|t| !matches!(t.action, Some((_, Cmd::Pro(Pro::Undelete)))));
                }
            }
            Pro::Move(id, d) => self.change(|s| {
                if let Some(i) = s.profiles.iter().position(|p| p.id == id) {
                    let j = (i as i32 + d).clamp(0, s.profiles.len() as i32 - 1) as usize;
                    let p = s.profiles.remove(i);
                    s.profiles.insert(j, p);
                }
            }),
        }
    }
    pub fn next_profile(&mut self) {
        let v = &self.set.profiles;
        let i = v.iter().position(|p| p.id == self.set.profile).map_or(0, |i| i + 1);
        if let Some(id) = v.get(i).or(v.first()).map(|p| p.id) {
            self.pro(Pro::Use(id));
        } else {
            let w = self.m.w;
            self.toast(w.t("保存したプロファイルはまだありません", "No saved profiles yet").into(), Tone::Info, Some((w.t("保存する", "Save one").into(), Cmd::Tab(Tab::Profiles))));
        }
    }
}
