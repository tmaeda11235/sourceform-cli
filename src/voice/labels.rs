//! Japanese full-context labels for one unaccompanied phrase in C major.
use crate::{score::notes, Error, Result};
use std::path::Path;

struct Note {
    midi: Option<u8>,
    pitch: String,
    key: String,
    phones: &'static [&'static str],
    beat: usize,
    length: usize,
}

impl Note {
    fn rest(beat: usize) -> Self {
        Self {
            midi: None,
            pitch: "xx".into(),
            key: "xx".into(),
            phones: &["pau"],
            beat,
            length: 1,
        }
    }

    fn sung(midi: u8, lyric: &str, beat: usize, length: usize) -> Result<Self> {
        let phones: &'static [&str] = match lyric {
            "あ" => &["a"],
            "い" => &["i"],
            "そ" => &["s", "o"],
            "ら" => &["r", "a"],
            "の" => &["n", "o"],
            "ろ" => &["r", "o"],
            _ => return Err(Error::invalid(format!("unsupported yoko syllable {lyric}"))),
        };
        let (pitch, key) = super::questions::note_fields(midi)?;
        Ok(Self {
            midi: Some(midi),
            pitch,
            key,
            phones,
            beat,
            length,
        })
    }

    fn interval(&self, neighbor: Option<&Note>) -> String {
        match (self.midi, neighbor.and_then(|n| n.midi)) {
            (Some(a), Some(b)) if b >= a => format!("p{}", b - a),
            (Some(a), Some(b)) => format!("m{}", a - b),
            _ => "xx".into(),
        }
    }

    fn context(&self, all: &[Note], i: usize, total: usize, bpm: usize) -> String {
        // HTS note lengths use 10 ms units, bar and phrase positions 100 ms.
        // Quantize the entire span, never accumulate a rounded beat.
        let length = |beats: usize| beats * 6000 / bpm;
        let position = |beats: usize| beats * 600 / bpm;
        let prev = i.checked_sub(1).and_then(|j| all.get(j));
        let next = all.get(i + 1);
        let a = prev.filter(|n| n.midi.is_some()).map_or_else(
            || "xx-xx-xx@xx~xx".into(),
            |n| format!("{}-1-1@JPN~0", n.phones.len()),
        );
        let b = if self.midi.is_some() {
            "JPN|0"
        } else {
            "xx|xx"
        };
        let c = next.filter(|n| n.midi.is_some()).map_or_else(
            || "xx+xx+xx@xx&xx".into(),
            |n| format!("{}+1+1@JPN&0", n.phones.len()),
        );
        let d = prev.filter(|n| n.midi.is_some()).map_or_else(
            || "xx!xx#xx$xx%xx|xx&xx;xx-xx".into(),
            |n| {
                format!(
                    "{}!{}#0$4/4%{bpm}|1&{};{}-xx",
                    n.pitch,
                    n.key,
                    length(n.length),
                    n.length * 24
                )
            },
        );
        let f = next.filter(|n| n.midi.is_some()).map_or_else(
            || "xx#xx#xx-xx$xx$xx+xx%xx;xx".into(),
            |n| {
                format!(
                    "{}#{}#0-4/4${bpm}$1+{}%{};xx",
                    n.pitch,
                    n.key,
                    length(n.length),
                    n.length * 24
                )
            },
        );

        // E describes the current note and its position in bar and phrase.
        let at = self.beat % 4;
        let before = all[..i]
            .iter()
            .rev()
            .take_while(|n| n.beat / 4 == self.beat / 4)
            .count();
        let remaining = all[i..]
            .iter()
            .take_while(|n| n.beat / 4 == self.beat / 4)
            .count();
        let bar = format!(
            "{}${}|{}[{}&{}]{}={}^{}",
            before + 1,
            remaining,
            position(at),
            position(4 - at),
            at * 24,
            (4 - at) * 24,
            at * 25,
            (4 - at) * 25
        );
        let count = all.len() - 2;
        let position = if self.midi.is_some() {
            let done = self.beat - 1;
            let left = total - 2 - done;
            let percent = done * 100 / (total - 2);
            format!(
                "{}#{}_{};{}${}&{}%{}[{}",
                i,
                count + 1 - i,
                position(done),
                position(left),
                done * 24,
                left * 24,
                percent,
                100 - percent
            )
        } else {
            "xx#xx_xx;xx$xx&xx%xx[xx".into()
        };
        let e = format!(
            "{}]{}^0=4/4~{bpm}!1@{}#{}+xx]{bar}~{position}|0]0-n^xx+xx~xx=xx@xx$xx!xx%xx#xx|xx|xx-xx&xx&xx+xx[xx;xx]xx;xx~xx~xx^xx^xx@xx[xx#xx=xx!xx~{}+{}!xx^xx",
            self.pitch,self.key,length(self.length),self.length*24,self.interval(prev),self.interval(next));
        let phrase = format!("{count}_{count}");
        let (g, h, k) = if i == 0 {
            ("xx_xx", "xx_xx", phrase.as_str())
        } else if i == count + 1 {
            (phrase.as_str(), "xx_xx", "xx_xx")
        } else {
            ("xx_xx", phrase.as_str(), "xx_xx")
        };
        let density = all.len() / (total / 4);
        format!(
            "/A:{a}/B:{}_1_1@{b}/C:{c}/D:{d}/E:{e}/F:{f}/G:{g}/H:{h}/I:{k}/J:{density}~{density}@1",
            self.phones.len()
        )
    }
}

/// Return score-aligned (context, start, end) labels in 100 ns ticks.
/// All phones belonging to a single note share its notated interval.
pub fn yoko(song: &Path, track: &str) -> Result<Vec<(String, u64, u64)>> {
    phrase(song, track, false)
}

pub(super) fn static_world(song: &Path, track: &str) -> Result<Vec<(String, u64, u64)>> {
    phrase(song, track, true)
}

fn phrase(song: &Path, track: &str, static_world: bool) -> Result<Vec<(String, u64, u64)>> {
    let phrase = notes::vocal_phrase(song, track, static_world)?;
    let ticks = 600_000_000 / phrase.bpm as u64;
    let mut all = vec![Note::rest(0)];
    let mut beat = 1;
    for (pitch, lyric, length) in phrase.notes {
        all.push(Note::sung(pitch, &lyric, beat, length)?);
        beat += length;
    }
    all.push(Note::rest(beat));
    let mut phones = vec!["xx", "xx"];
    for note in &all {
        phones.extend_from_slice(note.phones);
    }
    phones.extend(["xx", "xx"]);
    let mut result = Vec::new();
    for (i, note) in all.iter().enumerate() {
        let context = note.context(&all, i, beat + 1, phrase.bpm);
        for (j, &phone) in note.phones.iter().enumerate() {
            let n = result.len();
            let [a,b,c,d,e] = phones[n..n+5] else {unreachable!()};
            let kind = match phone {
                "pau" => "p",
                "s" | "n" | "r" => "c",
                _ => "v",
            };
            let flag = |name: &str| if name == "xx" { "xx" } else { "00" };
            let consonant = if kind == "c" { "1" } else { "xx" };
            let label = format!(
                "{kind}@{a}^{b}-{c}+{d}={e}_{}%{}^{}_{}~{}-{}!{}[xx${consonant}]xx{context}",
                flag(a),
                flag(b),
                flag(c),
                flag(d),
                flag(e),
                j + 1,
                note.phones.len() - j
            );
            result.push((
                label,
                note.beat as u64 * ticks,
                (note.beat + note.length) as u64 * ticks,
            ));
        }
    }
    Ok(result)
}

#[cfg(all(test, not(feature = "basic-release")))]
mod tests {
    use super::*;

    #[test]
    fn static_score_uses_frame_grid_not_fixture_tempos() -> Result<()> {
        use std::fs;
        let dir = std::env::temp_dir().join(format!("static-tempo-{}", std::process::id()));
        fs::create_dir(&dir)?;
        let path = dir.join("song.toml");
        let src = fs::read_to_string("tests/fixtures/score/vocal/short.toml")?;
        for (bpm, frames) in [(60, 800), (96, 500), (240, 200)] {
            fs::write(&path, src.replace("bpm = 120", &format!("bpm = {bpm}")))?;
            let labels = static_world(&path, "Lead")?;
            assert_eq!(labels.last().unwrap().2, frames * 50_000);
        }
        fs::write(&path, src.replace("bpm = 120", "bpm = 121"))?;
        assert!(static_world(&path, "Lead")
            .unwrap_err()
            .to_string()
            .contains("5 ms"));
        fs::remove_dir_all(dir)?;
        Ok(())
    }

    #[test]
    fn static_score_tempo_and_bar_positions() -> Result<()> {
        let dir = Path::new("tests/fixtures/score/vocal");
        for name in ["short", "higher", "long", "range"] {
            let path = dir.join(format!("{name}.toml"));
            assert_eq!(static_world(&path, "Lead")?, yoko(&path, "Lead")?);
        }
        for (name, beats, step) in [("slow", 4, 6_000_000), ("triple", 12, 5_000_000)] {
            let path = dir.join(format!("{name}.toml"));
            let labels = static_world(&path, "Lead")?;
            assert_eq!(labels.len(), beats);
            for (i, (_, start, end)) in labels.iter().enumerate() {
                assert_eq!((*start, *end), (i as u64 * step, (i as u64 + 1) * step));
            }
            assert!(yoko(&path, "Lead")
                .unwrap_err()
                .to_string()
                .contains("120 BPM"));
            if name == "slow" {
                assert!(labels[1]
                    .0
                    .contains("/E:C4]0^0=4/4~100!1@60#24+xx]2$3|6[18"));
                assert!(labels[1].0.contains("/F:D4#2#0-4/4$100$1+60%24"));
                assert!(labels[2].0.contains("/D:C4!0#0$4/4%100|1&60;24"));
            } else {
                assert!(labels[8]
                    .0
                    .contains("/E:D4]2^0=4/4~120!1@50#24+xx]1$4|0[20"));
            }
        }
        Ok(())
    }
}
