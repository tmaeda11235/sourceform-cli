//! Japanese full-context labels for one unaccompanied phrase in C major.
use crate::{score::notes, Error, Result};
use std::path::Path;

struct Note {
    midi: Option<u8>,
    pitch: &'static str,
    key: &'static str,
    phones: &'static [&'static str],
    beat: usize,
    length: usize,
}

impl Note {
    fn rest(beat: usize) -> Self {
        Self {
            midi: None,
            pitch: "xx",
            key: "xx",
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
        let (pitch, key) = match midi {
            60 => ("C4", "0"),
            62 => ("D4", "2"),
            64 => ("E4", "4"),
            67 => ("G4", "7"),
            _ => return Err(Error::invalid(format!("unsupported yoko MIDI {midi}"))),
        };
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

    fn context(&self, all: &[Note], i: usize, total: usize) -> String {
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
                    "{}!{}#0$4/4%120|1&{};{}-xx",
                    n.pitch,
                    n.key,
                    n.length * 50,
                    n.length * 24
                )
            },
        );
        let f = next.filter(|n| n.midi.is_some()).map_or_else(
            || "xx#xx#xx-xx$xx$xx+xx%xx;xx".into(),
            |n| {
                format!(
                    "{}#{}#0-4/4$120$1+{}%{};xx",
                    n.pitch,
                    n.key,
                    n.length * 50,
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
            at * 5,
            (4 - at) * 5,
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
                done * 5,
                left * 5,
                done * 24,
                left * 24,
                percent,
                100 - percent
            )
        } else {
            "xx#xx_xx;xx$xx&xx%xx[xx".into()
        };
        let e = format!(
            "{}]{}^0=4/4~120!1@{}#{}+xx]{bar}~{position}|0]0-n^xx+xx~xx=xx@xx$xx!xx%xx#xx|xx|xx-xx&xx&xx+xx[xx;xx]xx;xx~xx~xx^xx^xx@xx[xx#xx=xx!xx~{}+{}!xx^xx",
            self.pitch,self.key,self.length*50,self.length*24,self.interval(prev),self.interval(next));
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
    let mut all = vec![Note::rest(0)];
    let mut beat = 1;
    for (pitch, lyric, length) in notes::vocal_phrase(song, track)? {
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
        let context = note.context(&all, i, beat + 1);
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
                note.beat as u64 * 5_000_000,
                (note.beat + note.length) as u64 * 5_000_000,
            ));
        }
    }
    Ok(result)
}
