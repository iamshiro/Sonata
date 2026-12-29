use std::collections::{HashMap, HashSet};

pub fn pitch(channel_index: u8, fraction: f64) -> [u8; 3] {
    let value = (fraction * 16383.0).round().clamp(0.0, 16383.0) as u16;
    [0xe0 + channel_index, (value & 0x7f) as u8, (value >> 7) as u8]
}

pub fn decode(msg: &[u8]) -> Option<(String, f64)> {
    if msg.len() != 3 {
        return None;
    }
    let (status, number, value) = (msg[0], msg[1], msg[2]);
    let kind = status >> 4;
    let ch = (status % 16) + 1;
    match kind {
        14 => {
            let raw = (number as u16) + (value as u16) * 128;
            Some((format!("Pitch {}", ch), (raw as f64) / 16383.0))
        }
        11 => Some((format!("CC {}/{}", ch, number), (value as f64) / 127.0)),
        8 => Some((format!("Note {}/{}", ch, number), 0.0)),
        9 => Some((format!("Note {}/{}", ch, number), (value as f64) / 127.0)),
        _ => None,
    }
}

pub trait VolumeControl {
    fn get_mute(&self) -> Result<bool, String>;
    fn set_mute(&self, muted: bool) -> Result<(), String>;
}

pub struct SessionRow<V> {
    pub app: String,
    pub state: i32,
    pub volume: V,
}

#[derive(Default)]
pub struct Guard<V> {
    pub owned: HashMap<(String, String), V>,
}

impl<V: VolumeControl + Clone> Guard<V> {
    pub fn new() -> Self {
        Self {
            owned: HashMap::new(),
        }
    }

    pub fn update(
        &mut self,
        rows: &HashMap<(String, String), SessionRow<V>>,
        target: &str,
        apps: &HashSet<String>,
        virtual_devs: &HashSet<String>,
        strict: bool,
    ) {
        let active: HashSet<&str> = rows
            .iter()
            .filter_map(|((dev, _), row)| {
                if virtual_devs.contains(dev)
                    && row.state == 1
                    && !row.volume.get_mute().unwrap_or(true)
                {
                    Some(row.app.as_str())
                } else {
                    None
                }
            })
            .collect();

        let wanted: HashSet<(String, String)> = rows
            .iter()
            .filter_map(|(k, row)| {
                if k.0 == target
                    && apps.contains(&row.app)
                    && (!strict || active.contains(row.app.as_str()))
                {
                    Some(k.clone())
                } else {
                    None
                }
            })
            .collect();

        let to_release: Vec<(String, String)> = self
            .owned
            .keys()
            .filter(|k| !wanted.contains(*k))
            .cloned()
            .collect();
        for k in to_release {
            if let Some(row) = rows.get(&k) {
                let _ = row.volume.set_mute(false);
            }
            self.owned.remove(&k);
        }

        for k in wanted {
            if let Some(row) = rows.get(&k) {
                if !row.volume.get_mute().unwrap_or(true) && row.volume.set_mute(true).is_ok() {
                    self.owned.insert(k, row.volume.clone());
                }
            }
        }
    }

    pub fn stop(&mut self) {
        let keys: Vec<(String, String)> = self.owned.keys().cloned().collect();
        for k in keys {
            if let Some(vol) = self.owned.get(&k) {
                if vol.set_mute(false).is_ok() {
                    self.owned.remove(&k);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    use std::rc::Rc;

    #[derive(Clone)]
    struct MockVol(Rc<Cell<bool>>);
    impl VolumeControl for MockVol {
        fn get_mute(&self) -> Result<bool, String> {
            Ok(self.0.get())
        }
        fn set_mute(&self, muted: bool) -> Result<(), String> {
            self.0.set(muted);
            Ok(())
        }
    }

    #[test]
    fn test_pitch() {
        assert_eq!(pitch(0, 0.0), [224, 0, 0]);
        assert_eq!(pitch(3, 0.5), [227, 0, 64]);
        assert_eq!(pitch(7, 1.0), [231, 127, 127]);
    }

    #[test]
    fn test_decode() {
        assert_eq!(decode(&[0xb0, 40, 127]), Some(("CC 1/40".into(), 1.0)));
        assert_eq!(decode(&[0x90, 4, 127]), Some(("Note 1/4".into(), 1.0)));
        assert_eq!(decode(&[0x80, 4, 64]), Some(("Note 1/4".into(), 0.0)));
        assert_eq!(decode(&[0xe0, 0, 64]), Some(("Pitch 1".into(), 8192.0 / 16383.0)));
        assert_eq!(decode(&[0xb0, 1]), None);
    }

    #[test]
    fn test_guard_mute_and_restore() {
        let mut guard = Guard::new();
        let phys_vol = MockVol(Rc::new(Cell::new(false)));
        let virt_vol = MockVol(Rc::new(Cell::new(false)));
        let mut rows = HashMap::new();
        rows.insert(
            ("phys".into(), "s1".into()),
            SessionRow {
                app: "discord.exe".into(),
                state: 1,
                volume: phys_vol.clone(),
            },
        );
        rows.insert(
            ("virt".into(), "s2".into()),
            SessionRow {
                app: "discord.exe".into(),
                state: 1,
                volume: virt_vol.clone(),
            },
        );
        let apps = HashSet::from(["discord.exe".into()]);
        let virtuals = HashSet::from(["virt".into()]);

        guard.update(&rows, "phys", &apps, &virtuals, true);
        assert!(phys_vol.get_mute().unwrap());
        assert_eq!(guard.owned.len(), 1);

        guard.stop();
        assert!(!phys_vol.get_mute().unwrap());
        assert!(guard.owned.is_empty());
    }
}
