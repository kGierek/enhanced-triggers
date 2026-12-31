//! Volumes of the controllers' sound outputs in Windows, as they were before the haptics opened the channels of the
//! actuators. They are stored in a file next to the settings while the channels are open: Windows keeps a changed
//! volume, even if the game crashes or the controller is disconnected, and the next start then restores it. The same
//! applies to the volume of the launcher's own sound on that output.

use std::path::PathBuf;

use super::sound::{Opened, Volume};

const SAYS: &str = "\
; The volume that Windows had for the controller before Enhanced DualSense opened it for the haptics.
; It is put back as they end, and this file goes then. If it is still here, the next start does that.
";

/// Maximum number of stored volumes.
const MOST: usize = 24;

fn file() -> Option<PathBuf> {
    crate::settings::beside("EnhancedTriggers-volume.txt")
}

fn text(v: &Volume) -> String {
    let levels: String = v.levels[..v.channels.min(8)].iter().map(|l| format!(" {l}")).collect();
    format!("{} {}{levels}", u8::from(v.mute), v.master)
}

fn volume(text: &str) -> Option<Volume> {
    let numbers = text.split_whitespace().map(|n| n.parse::<f32>().ok().filter(|n| (0.0..=1.0).contains(n))).collect::<Option<Vec<_>>>()?;
    let [mute, master, rest @ ..] = &numbers[..] else { return None };
    let mut levels = [0.0; 8];
    levels.get_mut(..rest.len())?.copy_from_slice(rest);
    Some(Volume { mute: *mute != 0.0, master: *master, channels: rest.len(), levels })
}

/// Whether the controller's speaker is louder than before, as some outputs have one volume for all channels.
pub(super) fn louder(opened: &Opened) -> bool {
    let speaker = |v: &Volume| match v.levels[..v.channels.min(8)] {
        _ if v.mute => 0.0,
        [left, right, ..] => left.max(right),
        _ => v.master,
    };
    speaker(&opened.left) > speaker(&opened.was) + 0.02
}

/// The stored volumes, by the ID of the output or of the audio session.
#[derive(Default, PartialEq, Debug)]
pub(super) struct Kept(Vec<(String, Opened)>);

impl Kept {
    pub(super) fn read() -> Self {
        file().and_then(|f| std::fs::read_to_string(f).ok()).map_or_else(Self::default, |text| Self::parse(&text))
    }

    /// Whether the file exists. An older instance of the mod that is being unloaded can have deleted it.
    pub(super) fn filed() -> bool {
        file().is_some_and(|f| f.exists())
    }

    fn parse(text: &str) -> Self {
        // Format: `ID = volume before | volume that was set`
        let line = |line: &str| {
            let (id, (was, left)) = line.split_once(" = ").and_then(|(id, how)| Some((id, how.split_once('|')?)))?;
            Some((id.to_owned(), Opened { was: volume(was)?, left: volume(left)? }))
        };
        Self(text.lines().filter(|l| !l.starts_with(';')).filter_map(line).collect())
    }

    fn text(&self) -> String {
        let lines: String = self.0.iter().map(|(id, o)| format!("{id} = {} | {}\n", text(&o.was), text(&o.left))).collect();
        format!("{SAYS}{lines}")
    }

    pub(super) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub(super) fn get(&self, id: &str) -> Option<&Opened> {
        self.0.iter().find(|k| k.0 == id).map(|k| &k.1)
    }

    /// The audio sessions on this output (sound.rs, `Theirs`) whose actuator channels are muted.
    pub(super) fn on(&self, output: &str) -> Vec<String> {
        let on = |id: &str| id.split_once('|').is_some_and(|(on, _)| on.eq_ignore_ascii_case(output));
        self.0.iter().filter(|k| on(&k.0)).map(|k| k.0.clone()).collect()
    }

    /// Stores the volume of an output that has just been opened, or of a session whose actuator channels have just been
    /// muted.
    pub(super) fn add(&mut self, id: String, opened: Opened) {
        self.0.retain(|k| k.0 != id);
        // Some launchers use another number for each of their sessions, for which Windows does not keep a volume: the
        // oldest one is removed.
        if self.0.len() >= MOST
            && let Some(old) = self.0.iter().position(|k| k.0.contains('|'))
        {
            self.0.remove(old);
        }
        self.0.push((id, opened));
        self.save();
    }

    /// Removes and returns the stored volume, which is to be restored now.
    pub(super) fn take(&mut self, id: &str) -> Option<Opened> {
        let at = self.0.iter().position(|k| k.0 == id)?;
        let opened = self.0.remove(at).1;
        self.save();
        Some(opened)
    }

    fn save(&self) {
        let Some(file) = file() else { return };
        let done = if self.is_empty() { std::fs::remove_file(file) } else { std::fs::write(file, self.text()) };
        if let Err(e) = done {
            tracing::warn!("haptics: the previous volume of the controller cannot be written to a file: {e}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_volumes_are_read_as_they_were_written() {
        let muted = Volume { mute: true, master: 0.0, channels: 4, levels: [0.0, 0.0, 0.37, 0.0, 0.0, 0.0, 0.0, 0.0] };
        let open = Volume { mute: false, master: 1.0, channels: 4, levels: [0.0, 0.0, 1.0, 1.0, 0.0, 0.0, 0.0, 0.0] };
        let [one, all] = [Opened { was: muted, left: open }, Opened { was: Volume { channels: 0, levels: [0.0; 8], ..muted }, left: Volume { channels: 0, levels: [0.0; 8], ..open } }];
        let mut kept = Kept::default();
        kept.add("{0.0.0}.{a}".into(), all);
        kept.add("{0.0.0}.{b}".into(), all);
        kept.add("{0.0.0}.{a}".into(), one);
        assert_eq!(Kept::parse(&kept.text()), kept);
        assert_eq!((kept.get("{0.0.0}.{a}"), kept.get("{0.0.0}.{b}"), kept.get("{0.0.0}.{c}")), (Some(&one), Some(&all), None));
        // The speaker of the first output is as quiet as before. The second output has one volume for all channels, so
        // its speaker is louder.
        assert_eq!([one, all].map(|o| louder(&o)), [false, true]);
        assert_eq!([open, muted].map(|v| louder(&Opened { was: v, left: v })), [false; 2]);
        assert_eq!((kept.take("{0.0.0}.{a}"), kept.take("{0.0.0}.{a}"), kept.is_empty()), (Some(one), None, false));
        assert_eq!((kept.take("{0.0.0}.{b}"), kept.is_empty()), (Some(all), true));
        // The ID of a session contains the characters that separate the parts of a line.
        let session = "{0.0.0}.{b}|\\Device\\a\\game.exe%b{0}";
        for id in ["{0.0.0}.{b}", session, "{0.0.0}.{bb}|x"] {
            kept.add(id.into(), one);
        }
        assert_eq!((Kept::parse(&kept.text()) == kept, kept.on("{0.0.0}.{B}")), (true, vec![session.to_owned()]));
        // Of too many sessions the oldest ones are removed, but never an output.
        for n in 0..100 {
            kept.add(format!("{{0.0.0}}.{{b}}|x%b{{{n}}}"), one);
        }
        assert_eq!((kept.0.len(), kept.get("{0.0.0}.{b}"), kept.on("{0.0.0}.{b}").len()), (MOST, Some(&one), MOST - 1));
        for wrong in ["", SAYS, "a = 1 0 0 0 1 1\n", "a = 1 0 | 0 x\n", "a = 1 0 | 0 2\n", "a = 1 | 1 1\n", "a = 1 0 0 0 0 0 0 0 0 0 0 | 0 1\n", "a 1 0 | 0 1\n"] {
            assert!(Kept::parse(wrong).is_empty(), "{wrong:?}");
        }
    }
}
