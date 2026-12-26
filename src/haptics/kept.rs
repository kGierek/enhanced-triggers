//! The volumes that Windows had for the pads' sound outputs before their actuators were opened: in a
//! file beside the settings for as long as they are. Windows keeps what was set, also when the game
//! ends without a word, or the pad is unplugged.

use std::path::PathBuf;

use super::sound::{Opened, Volume};

const SAYS: &str = "\
; The volume that Windows had for the controller before Enhanced Triggers opened it for the haptics.
; It is put back as they end, and this file goes then. If it is still here, the next start does that.
";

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

/// Whether what plays on the speaker is louder now than it was: the pad has one volume for all.
pub(super) fn louder(opened: &Opened) -> bool {
    let speaker = |v: &Volume| match v.levels[..v.channels.min(8)] {
        _ if v.mute => 0.0,
        [left, right, ..] => left.max(right),
        _ => v.master,
    };
    speaker(&opened.left) > speaker(&opened.was) + 0.02
}

/// By the output's ID.
#[derive(Default, PartialEq, Debug)]
pub(super) struct Kept(Vec<(String, Opened)>);

impl Kept {
    pub(super) fn read() -> Self {
        file().and_then(|f| std::fs::read_to_string(f).ok()).map_or_else(Self::default, |text| Self::parse(&text))
    }

    fn parse(text: &str) -> Self {
        // `ID = as it was | as it was left`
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

    /// The volume of this output was opened now.
    pub(super) fn add(&mut self, id: String, opened: Opened) {
        self.0.retain(|k| k.0 != id);
        self.0.push((id, opened));
        self.save();
    }

    /// How it was, to be put back now.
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
            tracing::warn!("haptics: how the pad's volume was is not kept in a file: {e}");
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
        // Its speaker is as quiet as it was; that of the other, with one volume for all, is not.
        assert_eq!([one, all].map(|o| louder(&o)), [false, true]);
        assert_eq!([open, muted].map(|v| louder(&Opened { was: v, left: v })), [false; 2]);
        assert_eq!((kept.take("{0.0.0}.{a}"), kept.take("{0.0.0}.{a}"), kept.is_empty()), (Some(one), None, false));
        assert_eq!((kept.take("{0.0.0}.{b}"), kept.is_empty()), (Some(all), true));
        for wrong in ["", SAYS, "a = 1 0 0 0 1 1\n", "a = 1 0 | 0 x\n", "a = 1 0 | 0 2\n", "a = 1 | 1 1\n", "a = 1 0 0 0 0 0 0 0 0 0 0 | 0 1\n", "a 1 0 | 0 1\n"] {
            assert!(Kept::parse(wrong).is_empty(), "{wrong:?}");
        }
    }
}
