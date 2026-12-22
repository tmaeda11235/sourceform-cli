//! Rule matching is based on the compiled order; activity is collected while mixing stems.
use super::{
    compiler::{array, fields, flag, int, number, text},
    master,
    render::Activity,
    Project,
};
use crate::{audio::StereoBuffer, Error, Result, SampleRate};
use serde_json::{json, Value as Json};
use toml::Value;

#[derive(Default)]
pub(super) struct Rules {
    bars: Option<u64>,
    required: Vec<usize>,
    peak: Option<f64>,
    lufs: Option<[f64; 2]>,
    sections: Vec<Rule>,
    warnings: Vec<String>,
}
struct Rule {
    name: String,
    derived: Option<bool>,
    targets: Vec<(usize, usize)>,
    required: Vec<usize>,
    forbidden: Vec<usize>,
    minimum: Option<usize>,
    limits: Option<Limits>,
}

const METRICS: [&str; 6] = [
    "min_midi",
    "max_midi",
    "min_notes_per_beat",
    "max_notes_per_beat",
    "min_peak_dbfs",
    "min_active_beats",
];

struct Limits {
    track: usize,
    bounds: Vec<(&'static str, f64)>,
}

impl Limits {
    fn parse(project: &Project, rule: &Value) -> Result<Option<Self>> {
        let mut bounds = vec![];
        for key in METRICS {
            let Some(value)=rule.get(key) else{continue};
            let bound = match key {
                "min_midi" | "max_midi" => int(rule, key, 0, 0, 127)? as f64,
                _ => number(value)?,
            };
            if bound < 0. && key != "min_peak_dbfs" {
                return Err(Error::invalid(format!("negative {key}")));
            }
            bounds.push((key, bound));
        }
        if bounds.is_empty() && rule.get("track").is_none() {
            return Ok(None);
        }
        if bounds.is_empty() {
            return Err(Error::invalid("track requires at least one limit"));
        }
        for [lo, hi] in [
            ["min_midi", "max_midi"],
            ["min_notes_per_beat", "max_notes_per_beat"],
        ] {
            if let (Some(a), Some(b)) = (rule.get(lo), rule.get(hi)) {
                if number(a)? > number(b)? {
                    return Err(Error::invalid(format!("{lo} exceeds {hi}")));
                }
            }
        }
        let name = text(
            rule.get("track")
                .ok_or_else(|| Error::invalid("limits require track"))?,
        )?;
        let track = project
            .score
            .tracks
            .iter()
            .position(|t| t.name == name)
            .ok_or_else(|| Error::invalid(format!("unknown quality track {name}")))?;
        Ok(Some(Self { track, bounds }))
    }
}

#[derive(Default, Clone, Copy)]
struct Stats {
    audio: Activity,
    count: usize,
    low: Option<u8>,
    high: Option<u8>,
}

impl Stats {
    fn peak_dbfs(&self) -> Option<f64> {
        (self.audio.fader_peak > 0.).then(|| 20. * self.audio.fader_peak.log10())
    }
    fn active_beats(&self, bpm: f64) -> f64 {
        self.audio.active_frames as f64 * bpm / (60. * 44100.)
    }
}

fn tracks(project: &Project, rule: &Value, key: &str) -> Result<Vec<usize>> {
    let Some(v)=rule.get(key) else{return Ok(vec![])};
    array(v)?
        .iter()
        .map(|s| {
            let id = text(s)?;
            project
                .score
                .tracks
                .iter()
                .position(|t| t.name == id)
                .ok_or_else(|| Error::invalid(format!("unknown quality track {id}")))
        })
        .collect()
}

fn count(rule: &Value, key: &str, min: i64) -> Result<Option<usize>> {
    rule.get(key)
        .map(|_| int(rule, key, 0, min, i32::MAX.into()).map(|v| v as usize))
        .transpose()
}

pub(super) fn rules(project: &Project) -> Result<Rules> {
    let mut rules = Rules::default();
    let Some(q)=project.doc.get("quality") else{return Ok(rules)};
    fields(
        q,
        &[
            "expected_bars",
            "required_tracks",
            "max_true_peak_dbtp",
            "lufs",
            "sections",
        ],
    )?;
    rules.bars = count(q, "expected_bars", 1)?.map(|n| n as u64);
    rules.required = tracks(project, q, "required_tracks")?;
    rules.peak = q.get("max_true_peak_dbtp").map(number).transpose()?;
    if let Some(v) = q.get("lufs") {
        let [lo,hi]=array(v)? else{return Err(Error::invalid("expected [min, max] LUFS"))};
        let range = [number(lo)?, number(hi)?];
        if range[0] > range[1] {
            return Err(Error::invalid("reversed LUFS interval"));
        }
        rules.lufs = Some(range);
    }
    let Some(sections)=q.get("sections") else{return Ok(rules)};
    for (i, r) in array(sections)?.iter().enumerate() {
        fields(
            r,
            &[
                "name",
                "occurrence",
                "include_derived",
                "required_tracks",
                "forbidden_tracks",
                "min_active_tracks",
                "track",
                "min_midi",
                "max_midi",
                "min_notes_per_beat",
                "max_notes_per_beat",
                "min_peak_dbfs",
                "min_active_beats",
            ],
        )?;
        let name = text(
            r.get("name")
                .ok_or_else(|| Error::invalid("missing quality section name"))?,
        )?
        .to_owned();
        let occurrence = count(r, "occurrence", 1)?;
        let derived = r
            .get("include_derived")
            .map(|_| flag(r, "include_derived"))
            .transpose()?;
        let required = tracks(project, r, "required_tracks")?;
        let forbidden = tracks(project, r, "forbidden_tracks")?;
        if required.iter().any(|t| forbidden.contains(t)) {
            return Err(Error::invalid("track both required and forbidden"));
        }
        let mut matches = 0;
        let mut targets = vec![];
        for (index, s) in project.score.sections.iter().enumerate() {
            let child = s.parents.contains(&name);
            if child && derived.is_none() {
                rules.warnings.push(format!("quality.sections[{i}] {name} excludes derived section {} at order {} (set include_derived explicitly)",s.name,index+1));
            }
            if s.name == name || (child && derived == Some(true)) {
                matches += 1;
                if occurrence.is_none() || occurrence == Some(matches) {
                    targets.push((index, matches));
                }
            }
        }
        if targets.is_empty() {
            return Err(Error::invalid(format!(
                "quality.sections[{i}] no matching occurrence of {name}; check include_derived"
            )));
        }
        rules.sections.push(Rule {
            name,
            derived,
            targets,
            required,
            forbidden,
            minimum: count(r, "min_active_tracks", 0)?,
            limits: Limits::parse(project, r)?,
        });
    }
    Ok(rules)
}

impl Project {
    /// Produce a machine-readable report even when one or more assertions fail.
    pub fn test(&self) -> Result<Json> {
        let rules = rules(self)?;
        let score = &self.score;
        let mut mix = vec![[0.; 2]; score.render_frames()];
        let mut activity = vec![];
        let mut active = vec![vec![]; score.sections.len()];
        let mut stats = vec![vec![Stats::default(); score.tracks.len()]; score.sections.len()];
        for event in &score.events {
            let data = &mut stats[event.section][event.track];
            data.count += 1;
            if event.instrument || !matches!(event.voice.as_str(), "kick" | "hat" | "snare") {
                data.low = Some(data.low.map_or(event.midi, |x| x.min(event.midi)));
                data.high = Some(data.high.map_or(event.midi, |x| x.max(event.midi)));
            }
        }
        let mut checks = vec![];
        let mut physical = vec![false; score.tracks.len()];
        for event in &score.events {
            if event.instrument
                && std::iter::once(&event.voice)
                    .chain(&event.target)
                    .any(|id| self.exciter(id).is_some())
            {
                physical[event.track] = true;
            }
        }
        let check = |name: &str, actual: Json, expected: Json, passed: bool| json!({"name":name,"actual":actual,"expected":expected,"passed":passed});
        if let Some(bars) = rules.bars {
            checks.push(check(
                "bars",
                json!(score.bars),
                json!(bars),
                score.bars == bars,
            ));
        }
        for (i, track) in score.tracks.iter().enumerate() {
            physical[i] &= score.audible(track);
            let mut triggered = vec![Activity::default(); score.sections.len()];
            let stem = self.render_stem(i, Some(&mut triggered))?;
            for (dst, src) in mix.iter_mut().zip(stem.frames()) {
                dst[0] += src[0];
                dst[1] += src[1];
            }
            if physical[i] {
                let peak = stem.peak();
                checks.push(check(
                    &format!("physical_track_peak:{}", track.name),
                    json!(peak),
                    json!("0 < peak < 1"),
                    peak > 0. && peak < 1.,
                ));
            }
            if rules.required.contains(&i) {
                checks.push(check(
                    &format!("track:{}", track.name),
                    json!(stem.peak()),
                    json!("peak > 0"),
                    stem.peak() > 0.,
                ));
            }
            for (j, section) in score.sections.iter().enumerate() {
                let peak = stem.frames()[section.start as usize..section.end as usize]
                    .iter()
                    .flatten()
                    .fold(0.0_f64, |p, x| p.max(x.abs()));
                let data = &mut stats[j][i];
                data.audio = triggered[j];
                let audible = data.audio.dry_peak > 0. && peak > 0.;
                if audible {
                    active[j].push(i);
                }
                activity.push(json!({"order":j+1,"section":section.name,"track":track.name,
                    "local_peak":data.audio.dry_peak,"output_peak":peak,"active":audible,
                    "local_peak_dbfs":data.peak_dbfs(),"active_beats":data.active_beats(score.bpm)}));
            }
        }
        let mix = StereoBuffer::new(SampleRate::new(44100)?, mix)?;
        if physical.iter().any(|p| *p) {
            let peak = mix.peak();
            checks.push(check(
                "pre_master_peak",
                json!(peak),
                json!("0 < peak < 1"),
                peak > 0. && peak < 1.,
            ));
        }
        let mix = master::process(mix, self.master.as_ref())?;
        let peak = mix.peak();
        checks.push(check(
            "sample_peak",
            json!(peak),
            json!("0 < peak <= 1"),
            peak > 0. && peak <= 1.,
        ));
        if let Some(limit) = rules.peak {
            let db = 20. * master::interpolated_peak(mix.frames()).log10();
            checks.push(check(
                "true_peak_dbtp",
                json!(db),
                json!(limit),
                db.is_finite() && db <= limit,
            ));
        }
        if let Some([min, max]) = rules.lufs {
            let value = master::integrated(mix.frames()).ok();
            checks.push(check(
                "integrated_lufs",
                json!(value),
                json!([min, max]),
                value.is_some_and(|v| (min..=max).contains(&v)),
            ));
        }
        let mut applied = vec![];
        let source = self.definitions.get(&("quality".to_owned(), String::new()));
        for (i, r) in rules.sections.iter().enumerate() {
            for &(j, occurrence) in &r.targets {
                let section = &score.sections[j];
                let target = json!({"name":section.name,"order":j+1,"matched_occurrence":occurrence,
                    "file":self.definitions.get(&("sections".to_owned(),section.name.clone()))});
                let rule = json!({"file":source,"path":format!("quality.sections[{i}]"),"name":r.name,"include_derived":r.derived});
                applied.push(json!({"rule":rule,"target":target}));
                let mut record = |mut item: Json| {
                    item["rule"] = rule.clone();
                    item["target"] = target.clone();
                    checks.push(item);
                };
                for (list, kind, expect) in [
                    (&r.required, "required", true),
                    (&r.forbidden, "forbidden", false),
                ] {
                    for id in list {
                        let present = active[j].contains(id);
                        record(check(
                            &format!("{kind}:{}", score.tracks[*id].name),
                            json!(present),
                            json!(expect),
                            present == expect,
                        ));
                    }
                }
                if let Some(min) = r.minimum {
                    record(check(
                        "min_active_tracks",
                        json!(active[j].len()),
                        json!(min),
                        active[j].len() >= min,
                    ));
                }
                if let Some(limits) = &r.limits {
                    let data = stats[j][limits.track];
                    // Whole-beat section boundaries may have been rounded to frames.
                    let beats =
                        ((section.end - section.start) as f64 * score.bpm / (60. * 44100.)).round();
                    for &(metric, bound) in &limits.bounds {
                        let actual = match metric {
                            "min_midi" => data.low.map(f64::from),
                            "max_midi" => data.high.map(f64::from),
                            "min_peak_dbfs" => data.peak_dbfs(),
                            "min_active_beats" => Some(data.active_beats(score.bpm)),
                            "min_notes_per_beat" | "max_notes_per_beat" => {
                                Some(data.count as f64 / beats)
                            }
                            _ => unreachable!(),
                        };
                        let passed = actual.is_some_and(|v| {
                            if metric.starts_with("min_") {
                                v >= bound
                            } else {
                                v <= bound
                            }
                        });
                        let mut item = check(metric, json!(actual), json!(bound), passed);
                        item["track"] = json!(score.tracks[limits.track].name);
                        record(item);
                    }
                }
            }
        }
        Ok(
            json!({"passed":checks.iter().all(|c|c["passed"]==true),"checks":checks,
            "activity":activity,"applied":applied,"warnings":rules.warnings}),
        )
    }
}
