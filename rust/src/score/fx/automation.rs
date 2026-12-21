//! Absolute-beat automation, compiled once to the same frame grid as notes.
use super::{array, frame_at, number, Error, Json, Result, SampleRate, Value};

#[derive(Clone, Debug)]
pub(super) struct Lane(Vec<(usize, f32)>);

impl Lane {
    pub(super) fn parse(stage: &Value, params: &Json, bpm: f64) -> Result<Option<Self>> {
        let Some(value) = stage.get("automation") else {return Ok(None)};
        let lanes = value
            .as_table()
            .ok_or_else(|| Error::invalid("expected automation table"))?;
        if lanes.len() != 1 {
            return Err(Error::invalid("expected one automation lane"));
        }
        let (name, points) = lanes.iter().next().unwrap();
        let param = &params[name.as_str()];
        if param["automatable"] != true {
            return Err(Error::invalid(format!("automation.{name} not supported")));
        }
        let min = param["min"].as_f64().unwrap();
        let max = param["max"].as_f64().unwrap();
        let values = array(points)
            .map_err(|_| Error::invalid(format!("automation.{name}: expected array")))?;
        if !(1..=512).contains(&values.len()) {
            return Err(Error::invalid(format!(
                "automation.{name}: expected 1..512 points"
            )));
        }
        let mut lane = Vec::with_capacity(values.len());
        for (i, point) in values.iter().enumerate() {
            let bad = || {
                Error::invalid(format!(
                    "automation.{name}[{i}]: expected increasing [beat, value in {min}..={max}]"
                ))
            };
            let [beat, value] = array(point).map_err(|_|bad())? else {return Err(bad())};
            let beat = number(beat).map_err(|_| bad())?;
            let value = number(value).map_err(|_| bad())?;
            if !(0.0..=bpm * 10.).contains(&beat) || !(min..=max).contains(&value) {
                return Err(bad());
            }
            let frame = frame_at(SampleRate::new(44100)?, beat * 60. / bpm)?.get() as usize;
            if lane.last().is_some_and(|&(prev, _)| frame <= prev) {
                return Err(bad());
            }
            lane.push((frame, value as f32));
        }
        Ok(Some(Self(lane)))
    }

    pub(super) fn at(&self, frame: usize) -> f32 {
        match self.0.partition_point(|&(pos, _)| pos <= frame) {
            0 => self.0[0].1,
            i if i == self.0.len() => self.0[i - 1].1,
            i => {
                let (a, x) = self.0[i - 1];
                let (b, y) = self.0[i];
                x + (y - x) * ((frame - a) as f32 / (b - a) as f32)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::{parse_chain, process_chain};
    use super::*;

    #[test]
    fn drive_interpolates_db_at_absolute_beats() -> Result<()> {
        let v: Value = "fx=[{plugin='fx.drive',automation={drive_db=[[1,0],[3,12]]}}]"
            .parse()
            .unwrap();
        let stages = parse_chain("fx", &v["fx"], 120.)?;
        let mut frames = vec![[0.25, -0.25]; 88200];
        process_chain("fx", &stages, &mut frames)?;
        let expected = |db: f32| f64::from((0.25 * 10_f32.powf(db / 20.)).tanh());
        assert_eq!(frames[0][0], expected(0.));
        assert_eq!(frames[22050][0], expected(0.));
        assert_eq!(frames[44100], [expected(6.), -expected(6.)]);
        assert_eq!(frames[88199][0], expected(12.));
        Ok(())
    }

    #[test]
    fn mix_follows_echo_arrival_including_tail() -> Result<()> {
        let v: Value = "fx=[{plugin='fx.delay',params={repeats=2,feedback=0.5},automation={mix=[[0,0],[1,1]]}}]".parse().unwrap();
        let stages = parse_chain("fx", &v["fx"], 60.)?;
        let mut frames = vec![[1.; 2]];
        process_chain("fx", &stages, &mut frames)?;
        assert_eq!(frames[0], [1.; 2]);
        assert_eq!(frames[22050], [0.5; 2]);
        assert_eq!(frames[44100], [0.5; 2]);
        Ok(())
    }

    #[test]
    fn bypass_still_validates_lanes() {
        for lane in [
            "feedback=[[0,1]]",
            "mix=[]",
            "mix=[[0,2]]",
            "mix=[[1,0],[1,1]]",
            "mix=[[-1,0]]",
            "mix=[[0,nan]]",
        ] {
            let v: Value = format!("fx=[{{plugin='fx.delay',bypass=true,automation={{{lane}}}}}]")
                .parse()
                .unwrap();
            assert!(parse_chain("fx", &v["fx"], 120.)
                .unwrap_err()
                .to_string()
                .contains("automation."));
        }
    }
}
