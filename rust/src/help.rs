// Exact command paths only. A flag in an option value is ordinary input.
const SELECTION: &str = "SONG.toml [--track NAME]... [--section NAME [--occurrence N] | --bars A:B | --beats A:B] [--limit 1..500] [--offset N]";

// Command, syntax, example arguments. Keep alternative forms on separate lines.
const COMMANDS: &[(&str, &str, &str)] = &[
    ("frames", "--sample-rate HZ --start N --length N", "--sample-rate 44100 --start 0 --length 44100"),
    ("sound test", "BEFORE.toml AFTER.toml NEW_DIRECTORY", "before.toml after.toml trial"),
    ("sound regression", "BEFORE.toml AFTER.toml NAME NEW_DIRECTORY", "before.toml after.toml bell trial"),
    ("sound diagnose", "BANK REFERENCE.wav NAME --midi N --velocity N --gate S --seconds S --cutoff HZ --out NEW_DIRECTORY", "bell.toml reference.wav bell --midi 60 --velocity 96 --gate 1 --seconds 1.2 --cutoff 9000 --out trial"),
    ("plugin list", "", ""),
    ("plugin schema", "ID", "fx.delay"),
    ("plugin info", "ID", "fx.delay"),
    ("plugin presets", "ID", "fx.delay"),
    ("plugin examples", "ID", "fx.delay"),
    ("plugin test", "ID", "fx.delay"),
    ("cache stats", "SONG.toml", "song.toml"),
    ("cache prune", "SONG.toml --dry-run", "song.toml --dry-run"),
    #[cfg(all(windows, target_arch = "x86_64"))]
    ("voice model list", "", ""),
    #[cfg(all(windows, target_arch = "x86_64"))]
    ("voice model location", "[--set DIR | --reset]", ""),
    #[cfg(all(windows, target_arch = "x86_64"))]
    ("voice model install", "ID PURPOSE REVISION [--from DIR]", "ID synthesis REVISION"),
    #[cfg(all(windows, target_arch = "x86_64"))]
    ("voice model remove", "ID PURPOSE", "ID synthesis"),
    #[cfg(all(windows, target_arch = "x86_64"))]
    ("voice runtime location", "[--set DIR | --reset]", ""),
    #[cfg(all(windows, target_arch = "x86_64"))]
    ("voice runtime status", "", ""),
    #[cfg(all(windows, target_arch = "x86_64"))]
    ("voice runtime install", "VERSION [--from DIR]", "VERSION"),
    ("voice inspect", "DIR [--sha256 HEX]", "reference"),
    #[cfg(all(feature = "voice-runtime-trial", windows, target_arch = "x86_64"))]
    #[cfg(not(feature = "basic-release"))]
    ("voice render", "SONG --track NAME [--candidate DIR | --reference DIR --sha256 HASH --graphs DIR] --out WAV [--trace-pitch]", r"song.toml --track Lead --out lead.wav"),
    #[cfg(all(windows, target_arch="x86_64", any(not(feature="voice-runtime-trial"),feature="basic-release")))]
    ("voice render", "SONG --track NAME --out WAV [--candidate DIR] [--trace-pitch]", r"song.toml --track Lead --out lead.wav"),
    #[cfg(not(feature = "basic-release"))]
    ("voice render", "SONG --track NAME --reference DIR --sha256 HASH --graphs DIR --ort DLL --world DLL --out WAV --trust-local-code [--trace-pitch]", r"song.toml --track Lead --reference reference --sha256 $hash --graphs graphs --ort C:\voice\daw_probe.dll --world C:\voice\daw_world.dll --out lead.wav --trust-local-code"),
    ("pkg add", "ID@VERSION [--register-only] --from DIR --project SONG.toml", "sample/studio@1.0.0 --from packs --project song.toml"),
    #[cfg(all(windows, target_arch = "x86_64"))]
    ("pkg permission", "status fx/NAME@VERSION --project SONG.toml | revoke fx/NAME@VERSION --project SONG.toml --target HEX", "status fx/gain@0.1.0 --project song.toml"),
    ("pkg remove", "fx/NAME@VERSION --project SONG.toml", "fx/gain@0.1.0 --project song.toml"),
    ("sync", "--locked --from DIR --project SONG.toml", "--locked --from packs --project song.toml"),
    ("score compare", "SONG.toml --baseline PATH [--allow-section NAME --occurrence N --allow-track NAME]", "song.toml --baseline before.toml"),
    ("score inspect", "SONG.toml [--section NAME [--occurrence N]] [--summary | --definitions]", "song.toml --summary"),
    ("score meters", SELECTION, "song.toml --section B"),
    ("score measure", "SONG.toml", "song.toml"),
    ("score lint", "SONG.toml", "song.toml"),
    ("score refs", "SONG.toml (--section|--track|--pattern|--instrument) NAME", "song.toml --track Keys"),
    ("score test", "SONG.toml", "song.toml"),
    ("score notes", SELECTION, "song.toml --bars 1:1"),
    ("score analyze", SELECTION, "song.toml --track Keys"),
    ("score check", "SONG.toml", "song.toml"),
    ("score serve", "", ""),
    ("score preview", "SONG (--section NAME [--occurrence N] | --bars A:B | --beats A:B)", "song.toml --section B"),
    #[cfg(not(feature = "basic-release"))]
    ("score worker", "SONG --settings | SONG --track NAME [--stream FRAMES [--beats START:END] [--saved]] --exe ABSOLUTE_PATH --sha256 HEX [--bypass] ... --allow-worker | SONG --track NAME --stream FRAMES [--beats START:END] --registered", r"song.toml --track Keys --exe C:\fx\gain.exe --sha256 $hash --allow-worker"),
    #[cfg(all(windows, target_arch = "x86_64", feature = "basic-release"))]
    ("score worker", "SONG --settings | SONG --track NAME --stream FRAMES [--beats START:END] --registered", "song.toml --track Keys --stream 256 --registered"),
    ("score analyzer", "BEFORE AFTER --section NAME [--occurrence N] [--track NAME]", "before.toml after.toml --section B"),
    ("score generate", "generator.keys NEW.toml [--seed N] [--bpm N]", "generator.keys song.toml --seed 42"),
    ("score build", "SONG.toml --format wav|both [--cache]", "song.toml --format wav --cache"),
    ("score build", "SONG.toml --format midi", "song.toml --format midi"),
];

pub fn lookup(args: &[String]) -> Option<String> {
    let (flag, path) = args.split_last()?;
    if !matches!(flag.as_str(), "--help" | "-h") {
        return None;
    }
    let mut lines = Vec::new();
    if path.is_empty() {
        lines.push(
            "Headless DAW\nUsage: daw --version\n       daw [COMMAND [ACTION]] --help | -h"
                .to_owned(),
        );
    }
    for &(name, syntax, example) in COMMANDS {
        let mut words = name.split_whitespace();
        if !path.iter().all(|part| words.next() == Some(part.as_str())) {
            continue;
        }
        let exact = words.next().is_none();
        let prefix = if exact || lines.is_empty() {
            "Usage:"
        } else {
            "      "
        };
        lines.push(
            format!("{prefix} daw {name} {syntax}")
                .trim_end()
                .to_owned(),
        );
        if exact {
            lines.push(
                format!("Example: daw {name} {example}")
                    .trim_end()
                    .to_owned(),
            );
        }
    }
    if lines.is_empty() {
        return None;
    }
    match path {
        [] => lines.push(
            r"初めての曲（Windows PowerShell、既定の導入先）
$daw = Join-Path $env:LOCALAPPDATA 'Programs\Headless DAW\daw.exe'
& $daw score generate --help"
                .into(),
        ),
        [cmd, action] if cmd == "score" && action == "generate" => lines.push(
            r"内蔵の鍵盤で約4秒の曲を作る（PowerShell）
$daw は導入した daw.exe の絶対パスです。書き込める空のフォルダを開き、順に実行します。
1. 譜面を作ります。何も表示されず song.toml ができれば成功です。
& $daw score generate generator.keys .\song.toml
2. 検査します。frames=176400 events=10 が目印です。
& $daw score check .\song.toml
3. 音声と演奏データを書き出します。
& $daw score build .\song.toml --format both
表示されたフォルダをエクスプローラーで開き、mix.wav をダブルクリックして聴きます。
song.mid は他の音楽ソフト用です。編集するのは song.toml です。編集後は 2 から再開します。
失敗したらそこで止め、同名ファイルや書き込み権限を確認します。既存の曲を残し、別の空フォルダでやり直してください。"
                .into(),
        ),
        [cmd] if cmd == "frames" => {
            lines.push("Validate an event and print its exclusive end frame.".into())
        }
        [cmd, action] if cmd == "sound" && action == "test" => {
            lines.push("Compare soft and hard tines attacks and save WAVs and a report.".into())
        }
        [cmd, action] if cmd == "score" && action == "build" => {
            lines.push("--cache is available only with wav or both.".into())
        }
        [cmd, action]
            if !cfg!(feature = "basic-release") && ((cmd == "score" && action == "worker") || (cmd == "voice" && action == "render")) =>
        {
            lines.push(
                "Only run trusted local code. Set $hash to the verified SHA-256 first.".into(),
            )
        }
        _ => {}
    }
    #[cfg(all(windows, target_arch = "x86_64"))]
    match path {
        [] => lines.push("歌声は任意です。利用できる機能を確認するには次を実行します。\n& $daw voice --help".into()),
        [cmd, action] if cmd == "score" && action == "generate" => {
            lines.push("鍵盤曲に歌声の追加は不要です。歌声について調べる場合のみ実行します。\n& $daw voice --help".into())
        }
        [cmd, rest @ ..]
            if cmd == "voice"
                && (rest.is_empty()
                    || matches!(rest.first().map(String::as_str), Some("model" | "runtime"))) =>
        {
            lines.push(
                r"歌声の準備（任意）
歌声モデルの一覧と選択状態を確認してください。
モデルは歌手のデータ、ランタイムは合成に使うプログラムです。保存先の変更だけでは追加されません。
PowerShell で $daw に本体の絶対パスを指定し、候補を確認します。
& $daw voice model list"
                .into(),
            );
            #[cfg(not(any(feature = "basic-release",feature = "voice-runtime-trial")))]
            lines.push("voice runtime status で no approved voice runtime と出たら、対応ランタイムは未提供です。本体の再導入は不要です。".into());
            #[cfg(feature = "basic-release")]
            lines.push("MSI 同梱の voice-runtime-1 を確認します。歌声には x64 VC ランタイムも必要です。Canon が選択済みなら追加操作は不要です。\n& $daw voice runtime status\n& $daw voice render song.toml --track Lead --out lead.wav".into());
            #[cfg(all(not(feature = "basic-release"), feature = "voice-runtime-trial"))]
            lines.push("開発用試験版では固定の試験用ランタイムを使えます。".into());
            #[cfg(all(not(feature = "basic-release"), not(feature = "voice-runtime-trial")))]
            lines.push("登録済みの歌声は voice render SONG --track NAME --out WAV で合成します。候補が空なら利用できません。".into());
            lines.push("内蔵の鍵盤で初曲を作る手順を確認できます。\n& $daw score generate --help".into());
        }
        _ => {}
    }
    Some(lines.join("\n"))
}
