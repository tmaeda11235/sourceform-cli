//! Invalidation analysis for two fully compiled editions. This is not a
//! partial compiler. Always validate and diagnose the new project normally.
use super::{cache_key, Event, Project, Recording, Score, Section};
use crate::Result;
use std::collections::{BTreeMap, BTreeSet};

/// Capture before editing: streamed recordings must be fingerprinted while
/// their original contents are still available.
pub struct Snapshot<'a> {
    project: &'a Project,
    stems: BTreeMap<String, String>,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Changes {
    /// Added, removed, moved or edited (group, name) pairs. An empty name
    /// identifies a singleton table such as project or quality.
    pub definitions: Vec<(String, String)>,
    /// Zero-based order slots to replace. Beyond the new order, drop the slot.
    pub placements: Vec<usize>,
    /// New or changed stems by name. This does not cover mastering.
    pub tracks: Vec<String>,
    pub removed_tracks: Vec<String>,
}

fn definition<'a>(p: &'a Project, key: &(String, String)) -> Option<&'a toml::Value> {
    let table = p.doc.get(key.0.as_str())?;
    if key.1.is_empty() {
        Some(table)
    } else {
        table.get(key.1.as_str())
    }
}

fn definitions(before: &Project, after: &Project) -> Vec<(String, String)> {
    let mut keys: BTreeSet<_> = before
        .definitions
        .keys()
        .chain(after.definitions.keys())
        .cloned()
        .collect();
    // The master table has no entry in the source map.
    keys.insert(("master".into(), String::new()));
    keys.into_iter()
        .filter(|k| {
            before.definitions.get(k) != after.definitions.get(k)
                || definition(before, k) != definition(after, k)
        })
        .collect()
}

#[derive(PartialEq)]
struct Placement<'a> {
    section: &'a Section,
    events: Vec<&'a Event>,
    recordings: Vec<&'a Recording>,
    track_names: Vec<&'a str>,
}

// Use the resolved clip owners and events, including inherited parts and
// overrides. This keeps unaffected children out of a parent edit.
fn placements(score: &Score) -> Vec<Placement<'_>> {
    let mut slots: Vec<_> = score
        .sections
        .iter()
        .map(|section| Placement {
            section,
            events: Vec::new(),
            recordings: Vec::new(),
            track_names: section
                .clips
                .iter()
                .map(|c| score.tracks[c.track].name.as_str())
                .collect(),
        })
        .collect();
    for event in &score.events {
        slots[event.section].events.push(event);
    }
    for recording in &score.recordings {
        slots[recording.section].recordings.push(recording);
    }
    slots
}

impl<'a> Snapshot<'a> {
    pub fn capture(project: &'a Project) -> Result<Self> {
        let mut stems = BTreeMap::new();
        for (i, track) in project.score.tracks.iter().enumerate() {
            stems.insert(track.name.clone(), cache_key::track(project, i)?);
        }
        Ok(Self { project, stems })
    }

    pub fn compare(&self, after: &Project) -> Result<Changes> {
        let old = placements(&self.project.score);
        let new = placements(&after.score);
        let mut unused: BTreeSet<_> = self.stems.keys().cloned().collect();
        let mut tracks = Vec::new();
        for (i, track) in after.score.tracks.iter().enumerate() {
            unused.remove(&track.name);
            if self.stems.get(&track.name) != Some(&cache_key::track(after, i)?) {
                tracks.push(track.name.clone());
            }
        }
        Ok(Changes {
            definitions: definitions(self.project, after),
            placements: (0..old.len().max(new.len()))
                .filter(|&i| old.get(i) != new.get(i))
                .collect(),
            tracks,
            removed_tracks: unused.into_iter().collect(),
        })
    }
}
