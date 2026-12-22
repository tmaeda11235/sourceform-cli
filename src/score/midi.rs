//! SMF type 1. Match the legacy 960 PPQ clock and reserve channel 10 for drums.
use super::Score;
use crate::{Error, Result};
use std::collections::BTreeMap;

const PPQ: u16 = 960;

fn vlq(out: &mut Vec<u8>, n: u32) -> Result<()> {
    if n > 0x0fff_ffff {
        return Err(Error::invalid("MIDI value exceeds four bytes"));
    }
    for shift in [21, 14, 7] {
        if n >> shift != 0 {
            out.push((n >> shift) as u8 | 0x80);
        }
    }
    out.push((n & 0x7f) as u8);
    Ok(())
}

fn finish(out: &mut Vec<u8>, mut data: Vec<u8>, rest: u32) -> Result<()> {
    vlq(&mut data, rest)?;
    data.extend([0xff, 0x2f, 0]);
    let length = u32::try_from(data.len()).map_err(|_| Error::invalid("MIDI track too long"))?;
    out.extend(b"MTrk");
    out.extend(length.to_be_bytes());
    out.extend(data);
    Ok(())
}

pub(super) fn encode(score: &Score) -> Result<Vec<u8>> {
    if !(30.0..=300.).contains(&score.bpm) || score.frames > 600 * 44100 {
        return Err(Error::invalid("invalid MIDI duration or tempo"));
    }
    let tick =
        |frame: u64| (frame as f64 * score.bpm * f64::from(PPQ) / (44100. * 60.)).round() as u32;
    let end = tick(score.frames);
    let tempo = (60_000_000. / score.bpm).round() as u32;
    let mut out = b"MThd\x00\x00\x00\x06\x00\x01\x00\x00".to_vec();
    out.extend(PPQ.to_be_bytes());
    let mut timing = vec![0, 0xff, 0x51, 3];
    timing.extend(&tempo.to_be_bytes()[1..]);
    finish(&mut out, timing, end)?;

    let mut by_track = vec![vec![]; score.tracks.len()];
    for e in &score.events {
        by_track
            .get_mut(e.track)
            .ok_or_else(|| Error::invalid("invalid MIDI track"))?
            .push(e);
    }
    let mut channels = (0u8..16).filter(|&c| c != 9);
    let mut count = 1u16;
    for (track, events) in score.tracks.iter().zip(by_track) {
        if !score.audible(track) {
            continue;
        }
        let mut voices = BTreeMap::new();
        let mut messages = Vec::new();
        let mut data = vec![0, 0xff, 3];
        vlq(
            &mut data,
            u32::try_from(track.name.len()).map_err(|_| Error::invalid("MIDI name too long"))?,
        )?;
        data.extend(track.name.as_bytes());
        for e in events {
            if e.gain == 0. {
                continue;
            }
            if e.midi > 127
                || !(1..=127).contains(&e.velocity)
                || !(0.0..=2.).contains(&e.gain)
                || e.start >= score.frames
                || e.gate > score.frames - e.start
            {
                return Err(Error::invalid("invalid MIDI note"));
            }
            let key = (e.instrument, e.voice.as_str());
            let channel = if matches!(key, (false, "kick" | "snare" | "hat")) {
                9
            } else if let Some(&c) = voices.get(&key) {
                c
            } else {
                let c = channels
                    .next()
                    .ok_or_else(|| Error::invalid("more than 15 melodic MIDI parts"))?;
                let program = match key {
                    (false, "keys") => 4,
                    (false, "bass") => 33,
                    (false, "pluck") => 24,
                    _ => 80,
                };
                data.extend([0, 0xc0 | c, program]);
                voices.insert(key, c);
                c
            };
            let velocity = (f64::from(e.velocity) * e.gain).round().clamp(1., 127.) as u8;
            let start = tick(e.start);
            let stop = tick(e.start + e.gate);
            if stop <= start {
                return Err(Error::invalid("note too short for MIDI clock"));
            }
            messages.push((start, 0x90 | channel, e.midi, velocity));
            messages.push((stop, 0x80 | channel, e.midi, 0));
        }
        if messages.is_empty() {
            continue;
        }
        // At a repeated key's boundary note-off must precede note-on.
        messages.sort_by_key(|&(t, status, _, _)| (t, status));
        let mut prev = 0;
        for (t, status, key, velocity) in messages {
            vlq(&mut data, t - prev)?;
            data.extend([status, key, velocity]);
            prev = t;
        }
        finish(&mut out, data, end - prev)?;
        count = count
            .checked_add(1)
            .ok_or_else(|| Error::invalid("too many MIDI tracks"))?;
    }
    if count == 1 {
        return Err(Error::invalid("no sequenced notes for MIDI"));
    }
    out[10..12].copy_from_slice(&count.to_be_bytes());
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::super::compiler::compile;
    use super::*;
    #[test]
    fn tempo_drums_retrigger_and_trailing_rest() -> Result<()> {
        let doc = r#"
[project]
bpm=120
order=["A"]
[tracks.Beat]
[tracks.Lead]
[patterns.low]
voice="kick"
notes="x@75 . . ."
step=1
[patterns.hook]
voice="keys"
notes="C4 C4@80 . ."
gain=0.5
step=1
[sections.A]
bars=1
parts={Beat=["low"],Lead=["hook"]}
"#
        .parse()
        .unwrap();
        let bytes = encode(&compile(&doc)?)?;
        assert_eq!(
            &bytes[..14],
            b"MThd\x00\x00\x00\x06\x00\x01\x00\x03\x03\xc0"
        );
        let mut chunks = &bytes[14..];
        let mut tracks = vec![];
        while !chunks.is_empty() {
            assert_eq!(&chunks[..4], b"MTrk");
            let len = u32::from_be_bytes(chunks[4..8].try_into().unwrap()) as usize;
            tracks.push(&chunks[8..8 + len]);
            chunks = &chunks[8 + len..];
        }
        // 500000 us per beat; the conductor spans all 3840 ticks.
        assert_eq!(
            tracks[0],
            &[0, 0xff, 0x51, 3, 7, 0xa1, 0x20, 0x9e, 0, 0xff, 0x2f, 0]
        );
        assert!(tracks.iter().any(
            |t| t.ends_with(&[0, 0x99, 36, 75, 0x87, 0x40, 0x89, 36, 0, 0x96, 0x40, 0xff, 0x2f, 0])
        ));
        assert!(tracks.iter().any(|t| t.ends_with(&[
            0, 0xc0, 4, 0, 0x90, 60, 48, 0x87, 0x40, 0x80, 60, 0, 0, 0x90, 60, 40, 0x87, 0x40,
            0x80, 60, 0, 0x8f, 0, 0xff, 0x2f, 0
        ])));
        Ok(())
    }
}
