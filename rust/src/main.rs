use daw::{Error, FrameLength, FramePosition, Result, SampleRate};
use std::io::{self, Write};
use std::process::ExitCode;
use std::str::FromStr;

mod help;
#[cfg(all(windows, feature = "basic-release"))]
mod user_path;

fn number<T: FromStr>(slot: &mut Option<T>, flag: &str, value: Option<&String>) -> Result<()> {
    if slot.is_some() {
        return Err(Error::invalid(format!("duplicate {flag}")));
    }
    *slot = Some(
        value
            .and_then(|s| s.parse().ok())
            .ok_or_else(|| Error::invalid(format!("expected unsigned integer for {flag}")))?,
    );
    Ok(())
}

fn frames(args: &[String]) -> Result<()> {
    let (mut rate, mut start, mut length) = (None, None, None);
    for pair in args.chunks(2) {
        let flag = pair[0].as_str();
        match flag {
            "--sample-rate" => number(&mut rate, flag, pair.get(1))?,
            "--start" => number(&mut start, flag, pair.get(1))?,
            "--length" => number(&mut length, flag, pair.get(1))?,
            _ => return Err(Error::invalid(format!("unknown option {flag}"))),
        }
    }
    let rate = SampleRate::new(rate.ok_or_else(|| Error::invalid("missing --sample-rate"))?)?;
    let start = FramePosition::new(start.ok_or_else(|| Error::invalid("missing --start"))?)?;
    let length = FrameLength::new(length.ok_or_else(|| Error::invalid("missing --length"))?)?;
    let end = start.checked_end(length)?;
    writeln!(
        io::stdout().lock(),
        "sample_rate={} start={} length={} end_exclusive={}",
        rate.get(),
        start.get(),
        length.get(),
        end.get()
    )?;
    Ok(())
}

fn run() -> Result<()> {
    let args = std::env::args_os()
        .skip(1)
        .map(|s| {
            s.into_string()
                .map_err(|_| Error::invalid("non-Unicode argument"))
        })
        .collect::<Result<Vec<_>>>()?;
    #[cfg(all(windows, feature = "basic-release"))]
    if let [cmd, mode] = args.as_slice() {
        if cmd == "__msi-path" {
            user_path::run(mode)?;
            return Ok(());
        }
    }
    if let [flag] = args.as_slice() {
        if flag == "--version" {
            writeln!(
                io::stdout().lock(),
                "{} {}",
                env!("CARGO_BIN_NAME"),
                env!("CARGO_PKG_VERSION")
            )?;
            return Ok(());
        }
    }
    if let Some(text) = help::lookup(&args) {
        writeln!(io::stdout().lock(), "{text}")?;
        return Ok(());
    }
    match args.split_first() {
        Some((cmd, rest)) if cmd == "cache" => {
            writeln!(
                io::stdout().lock(),
                "{}",
                daw::score::cache_report::run(rest)?
            )?;
            Ok(())
        }
        Some((cmd, rest)) if cmd == "voice" => {
            writeln!(io::stdout().lock(), "{}", daw::voice::run(rest)?)?;
            Ok(())
        }
        Some((cmd, [action])) if cmd == "plugin" && action == "list" => {
            writeln!(io::stdout().lock(), "{}", daw::score::fx::list())?;
            Ok(())
        }
        Some((cmd, [action, id])) if cmd == "plugin" && action == "schema" => {
            let schema = if id == daw::score::generator::ID {
                daw::score::generator::schema()
            } else {
                daw::score::fx::schema(id)?
            };
            writeln!(io::stdout().lock(), "{schema}")?;
            Ok(())
        }
        Some((cmd, [action, id])) if cmd == "plugin" => {
            writeln!(
                io::stdout().lock(),
                "{}",
                daw::score::presets::query(action, id)?
            )?;
            Ok(())
        }
        Some((cmd, _)) if cmd == "pkg" || cmd == "sync" => daw::packages::run(&args),
        Some((cmd, rest)) if cmd == "frames" => frames(rest),
        Some((cmd, [action, tail @ ..])) if cmd == "sound" && action == "regression" => {
            daw::regression::run(tail)
        }
        Some((cmd, [action, tail @ ..])) if cmd == "sound" && action == "diagnose" => {
            daw::diagnose::run(tail)
        }
        Some((cmd, args))
            if cmd == "score"
                && matches!(args.first().map(String::as_str), Some("notes" | "analyze")) =>
        {
            daw::score::notes::run(args)
        }
        Some((cmd, [action, tail @ ..])) if cmd == "score" && action == "compare" => {
            daw::score::compare::run(tail)
        }
        Some((cmd, [action, tail @ ..])) if cmd == "score" && action == "lint" => {
            daw::score::lint::run(tail)
        }
        Some((cmd, [action, tail @ ..])) if cmd == "score" && action == "measure" => {
            daw::score::measure::run(tail)
        }
        Some((cmd, [action, tail @ ..])) if cmd == "score" && action == "meters" => {
            daw::score::meters::run(tail)
        }
        Some((cmd, [action, tail @ ..])) if cmd == "score" && action == "inspect" => {
            daw::score::inspect::run(tail)
        }
        Some((cmd, [action, tail @ ..])) if cmd == "score" && action == "refs" => {
            daw::score::inspect::refs(tail)
        }
        Some((cmd, [action, path])) if cmd == "score" && action == "test" => {
            let report = daw::score::Project::open(path.as_ref())?.test()?;
            writeln!(io::stdout().lock(), "{report}")?;
            if report["passed"] != true {
                return Err(Error::invalid("score quality checks failed"));
            }
            Ok(())
        }
        Some((cmd, [action, rest @ ..])) if cmd == "score" && action == "preview" => {
            daw::score::preview::run(rest)
        }
        #[cfg(feature = "basic-release")]
        Some((cmd, [action, ..])) if cmd == "score" && action == "worker" => {
            Err(Error::invalid("external FX disabled in basic release"))
        }
        #[cfg(not(feature = "basic-release"))]
        Some((cmd, [action, rest @ ..])) if cmd == "score" && action == "worker" => {
            daw::score::worker::run(rest)
        }
        Some((cmd, [action, rest @ ..])) if cmd == "score" && action == "analyzer" => {
            daw::score::analyzer::run(rest)
        }
        Some((cmd, [action, rest @ ..])) if cmd == "score" && action == "generate" => {
            daw::score::generator::run(rest)
        }
        Some((cmd, [action])) if cmd == "score" && action == "serve" => daw::score::serve::run(),
        Some((cmd, [action, path])) if cmd == "score" && action == "check" => {
            writeln!(io::stdout().lock(), "{}", daw::score::serve::check(path)?)?;
            Ok(())
        }
        Some((cmd, [action, path, flag, format, rest @ ..]))
            if cmd == "score" && action == "build" && flag == "--format" =>
        {
            let cache = match rest {
                [] => false,
                [opt] if opt == "--cache" => true,
                _ => return Err(Error::invalid("expected optional --cache")),
            };
            let out = daw::score::Project::open(path.as_ref())?.build_with_cache(format, cache)?;
            writeln!(io::stdout().lock(), "{}", out.display())?;
            Ok(())
        }
        Some((cmd, [action, before, after, out])) if cmd == "sound" && action == "test" => {
            let report = daw::sound::compare(
                &std::fs::read_to_string(before)?,
                &std::fs::read_to_string(after)?,
                std::path::Path::new(out),
            )?;
            writeln!(io::stdout().lock(), "{report}")?;
            if !report.passed() {
                return Err(Error::invalid("tines comparison failed"));
            }
            Ok(())
        }
        _ => Err(Error::invalid("expected a command, see daw --help")),
    }
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("daw: {error}");
            ExitCode::FAILURE
        }
    }
}
