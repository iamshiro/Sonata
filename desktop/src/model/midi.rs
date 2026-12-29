use super::{json, Cmd, Page, Ui};

// Keep the same canonical spelling as controls::decode, including the 1-based
// MIDI channel. A second spelling of an occupied address must not bypass checks.
fn is_cc(key: &str) -> bool {
    let Some((channel, number)) = key.strip_prefix("CC ").and_then(|s| s.split_once('/')) else {
        return false;
    };
    let (Ok(channel), Ok(number)) = (channel.parse::<u8>(), number.parse::<u8>()) else {
        return false;
    };
    (1..=16).contains(&channel) && number <= 127 && key == format!("CC {channel}/{number}")
}

impl Ui {
    pub(super) fn move_midi_cc(&mut self, from: &str, to: &str) {
        if self.page != Page::Midi || from == to || !is_cc(from) || !is_cc(to) {
            return;
        }
        let Some(map) = self.cfg["bindings"].as_object_mut() else {
            return;
        };
        if map.contains_key(to) {
            return;
        }
        let Some(binding) = map.remove(from) else {
            return;
        };
        // Keep relative and momentary modes, as well as future per-control options.
        // Publish only the final map so the engine never sees an unbound interval.
        map.insert(to.to_owned(), binding);
        self.prev.remove(from);
        self.prev.remove(to);
        self.send(Cmd::Patch(json!({"bindings": self.cfg["bindings"]})));
        self.full_dirty = true;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cc_editor_preserves_options_and_refuses_collisions() {
        let (tx, rx) = std::sync::mpsc::channel();
        let mut ui = Ui::new(tx, Default::default(), Default::default());
        ui.page = Page::Midi;
        let old = json!({"slot":"mic:1","relative":true});
        let initial = json!({"CC 1/30":old,"CC 2/20":{"slot":"mic:2","momentary":true}});
        ui.cfg = json!({"bindings":initial});
        ui.prev.insert("CC 1/30".into(), 0.4);
        ui.prev.insert("CC 16/127".into(), 1.);
        for to in [
            "CC 2/20", "CC 1/030", "CC 0/0", "CC 17/1", "CC 1/128", "Note 1/3", "Pitch 3",
        ] {
            ui.input(json!({"cmd":"midi_move", "s":"CC 1/30", "k":to}));
        }
        ui.input(json!({"cmd":"midi_move", "s":"CC 1/99", "k":"CC 1/0"}));
        assert_eq!(ui.cfg["bindings"], initial);
        assert!(rx.try_recv().is_err());
        ui.input(json!({"cmd":"midi_move", "s":"CC 1/30", "k":"CC 16/127"}));
        assert_eq!(ui.cfg["bindings"]["CC 16/127"], old);
        assert!(ui.cfg["bindings"].get("CC 1/30").is_none());
        assert!(ui.prev.is_empty());
        assert!(matches!(rx.try_recv(), Ok(Cmd::Patch(p)) if p["bindings"] == ui.cfg["bindings"]));
        assert!(rx.try_recv().is_err());
    }
}
