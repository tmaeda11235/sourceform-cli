//! Event reuse is section-granular. The compiler still validates all inputs
//! and rebuilds the clip and recording tables in their original order.
use super::{ClipSource, Event, Score, Value};

pub(super) struct Slot {
    start: u64,
    end: u64,
    events: Option<Vec<Event>>,
}

impl Slot {
    pub(super) fn take(&mut self, start: f64, end: f64) -> Option<Vec<Event>> {
        if start != self.start as f64 || end != self.end as f64 {
            return None;
        }
        self.events.take()
    }
}

pub(super) fn plan(doc: &Value, before: &Value, old: Score) -> Option<Vec<Slot>> {
    let next = doc.as_table()?;
    let prev = before.as_table()?;
    // Tempo, meter, track numbering, song order and instrument definitions
    // must all be unchanged. Reapplying note FX to old events would double them.
    if next
        .keys()
        .chain(prev.keys())
        .any(|k| !matches!(k.as_str(), "sections" | "patterns") && next.get(k) != prev.get(k))
        || next
            .get("tracks")?
            .as_table()?
            .values()
            .any(|t| t.get("note_fx").is_some())
    {
        return None;
    }
    let unchanged = |group: &str, name: &str| {
        before.get(group).and_then(|t| t.get(name)) == doc.get(group).and_then(|t| t.get(name))
    };
    let mut slots: Vec<_> = old
        .sections
        .iter()
        .map(|s| {
            let same = unchanged("sections", &s.name)
                && s.parents.iter().all(|p| unchanged("sections", p))
                && s.clips.iter().all(|clip| match &clip.source {
                    ClipSource::Pattern { name, .. } => unchanged("patterns", name),
                    ClipSource::Recording(_) => true,
                });
            Slot {
                start: s.start_beat,
                end: s.end_beat,
                events: same.then(Vec::new),
            }
        })
        .collect();
    for event in old.events {
        if let Some(events) = &mut slots.get_mut(event.section)?.events {
            events.push(event);
        }
    }
    Some(slots)
}

#[cfg(test)]
mod tests {
    use super::super::{compile, compile_incremental};
    use super::*;
    use crate::Result;

    const SONG: &str = r#"
[project]
bpm=137
order=["verse", "child", "verse"]
[tracks.A]
[patterns.x]
voice="keys"
notes="C4 D4"
step=1
[patterns.y]
voice="bass"
notes="G2 -"
step=1
[sections.verse]
bars=1
parts={A=["x"]}
[sections.parent]
bars=1
parts={A=["y"]}
[sections.child]
extends="parent"
"#;

    #[test]
    fn unaffected_events_move_but_shifted_sections_are_expanded_again() -> Result<()> {
        let doc: Value = SONG.parse().unwrap();
        for (edit, expected) in [
            (SONG.replace("G2", "F2"), vec![0, 2]),
            (SONG.replace("C4", "C4+E4"), vec![1]),
            (SONG.replace("[\"y\"]", "[\"x\"]"), vec![0, 2]),
            (SONG.replace("parent]\nbars=1", "parent]\nbars=2"), vec![0]),
            (SONG.replace("137", "141"), vec![]),
        ] {
            let next: Value = edit.parse().unwrap();
            let old = compile(&doc)?;
            let plan = plan(&next, &doc, compile(&doc)?);
            let eligible: Vec<_> = plan
                .unwrap_or_default()
                .iter()
                .enumerate()
                .filter_map(|(i, s)| s.events.as_ref().map(|_| i))
                .collect();
            for i in &expected {
                assert!(eligible.contains(i));
            }
            let anchors: Vec<_> = expected
                .iter()
                .map(|&i| {
                    let e = old.events.iter().find(|e| e.section == i).unwrap();
                    (i, e.pattern.as_ptr())
                })
                .collect();
            let actual = compile_incremental(&next, &doc, old)?;
            let full = compile(&next)?;
            assert_eq!(actual.events, full.events);
            assert_eq!(actual.sections, full.sections);
            assert_eq!(actual.recordings, full.recordings);
            for (i, ptr) in anchors {
                let event = actual.events.iter().find(|e| e.section == i).unwrap();
                assert_eq!(event.pattern.as_ptr(), ptr);
            }
        }
        Ok(())
    }

    #[test]
    fn diagnostics_match_full_compilation() -> Result<()> {
        let doc = SONG.parse().unwrap();
        for text in [
            SONG.replace("G2", "invalid"),
            SONG.replace("extends=\"parent\"", "extends=\"child\""),
            SONG.replace("G2 -", "G2 G2 G2 G2 G2"),
        ] {
            let next = text.parse().unwrap();
            let err = compile_incremental(&next, &doc, compile(&doc)?).unwrap_err();
            assert_eq!(err.to_string(), compile(&next).unwrap_err().to_string());
        }
        Ok(())
    }
}
