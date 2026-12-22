# 自作のゲイン FX で音量を半分にする

[Windows x64 版 0.1.3 RC.2](installation.md) とこのリポジトリの [ゲイン例](../examples/fx-gain/src/main.rs) を使い、[最初の曲](../examples/first-song/song.toml) のコピーに FX をかけます。曲を作るだけなら Rust や外部 FX は不要です。

## 1. 公開 SDK でビルドする

Rust 1.70 以上の Windows x64 ビルド環境と PowerShell 7 を用意し、リポジトリ直下で実行します。Cargo が [sourceform-fx-sdk 0.1.0](https://crates.io/crates/sourceform-fx-sdk/0.1.0) を取得し、[ロックファイル](../examples/fx-gain/Cargo.lock) の照合値を確認します。

```powershell
$example = "examples/fx-gain/Cargo.toml"
cargo test --locked --manifest-path $example --features registered
if ($LASTEXITCODE) { throw "FX tests failed" }
cargo build --locked --manifest-path $example --features registered --bins
if ($LASTEXITCODE) { throw "FX build failed" }
```

6 件の試験が通ったら次へ進みます。`registered` は保存した設定を受け取り、44.1 kHz ステレオの音声を連続して処理する方式です。単発処理用の既定ビルドは RC.2 の登録用には使えません。

## 2. 自分で作った FX と曲のコピーを用意する

同じ画面で続けます。以下は標準の Cargo 出力先を使います。実行ファイルを含む ZIP と試聴用の曲は新しいフォルダーに置きます。

```powershell
$daw = Join-Path $env:LOCALAPPDATA 'Programs\Headless DAW\daw.exe'
$work = Join-Path $PWD ("try-fx-" + [guid]::NewGuid())
New-Item -ItemType Directory -Path $work | Out-Null
Copy-Item ./examples/first-song/song.toml $work
Copy-Item ./examples/fx-gain/target/debug/gain_fx.exe "$work/plugin.bin"
Set-Location $work
$sha = (Get-FileHash ./plugin.bin).Hash.ToLowerInvariant()
@"
schema = 1
kind = "fx"
id = "fx/demo-gain"
version = "0.1.0"
publisher = "local"
origin = "local/demo-gain"
license = "MIT"
os = "windows"
arch = "x86_64"
sdk = "0.1.0"
host = "0.1.0"
dependencies = []
payload_sha256 = "$sha"

[parameters.ratio]
type = "float"
unit = "ratio"
min = 0.5
max = 0.5
default = 0.5
automatable = false
"@ | Set-Content ./manifest.toml -Encoding utf8
Compress-Archive -LiteralPath ./manifest.toml, ./plugin.bin -DestinationPath ./fx.demo-gain-0.1.0.zip
```

`host` は CLI 本体の版です。MSI の版とは別に `daw --version` で確認できます。FX を配布する場合は、出所・作者・版を実際の内容に合わせ、[利用例の MIT 表示](../examples/fx-gain/LICENSE-MIT) と [SDK の MIT 表示](../fx-sdk/LICENSE-MIT) を添えてください。

## 3. 導入して試聴する

`pkg add` は選んだ FX を現在の Windows ユーザーの隔離実行対象にします。同じ ID の別の FX を使っている場合は、先に例の `demo-gain` を未使用の名前に揃えてください。信頼できる自作の ZIP だけを指定します。

```powershell
& $daw pkg add fx/demo-gain@0.1.0 --from . --project ./song.toml
if ($LASTEXITCODE) { throw "FX install failed" }
@"

[[tracks.Keys.workers]]
plugin = "fx/demo-gain@0.1.0"
"@ | Add-Content ./song.toml
& $daw score worker ./song.toml --track Keys --stream 256 --beats 0:1 --registered
& $daw score worker ./song.toml --track Keys --stream 256 --registered
```

順に、表示された出力先の `preview.wav`（最初の 1 拍）と `mix.wav`（全曲）を開きます。左右の振幅が半分になります。フィルターを試す場合は新しい画面で最初からやり直し、`gain_fx.exe` を `filter_fx.exe`、すべての `demo-gain` を `demo-filter` に置き換えます。[フィルター](../examples/fx-gain/src/bin/filter_fx.rs) は各チャンネルで入力と直前の出力を半分ずつ混ぜます。

## 4. 実行を止めて登録を外す

同じ ID を使うほかの曲にも撤回が反映されます。対象を確認してから実行します。

```powershell
$status = & $daw pkg permission status fx/demo-gain@0.1.0 --project ./song.toml
$status
$target = ($status | Where-Object { $_ -like 'target=*' }) -replace '^target=', ''
& $daw pkg permission revoke fx/demo-gain@0.1.0 --project ./song.toml --target $target
& $daw pkg permission status fx/demo-gain@0.1.0 --project ./song.toml
```

`permission=denied launch=disabled` を確認し、曲のコピーに追記した末尾の 2 行を外してから次を実行します。

```powershell
& $daw pkg remove fx/demo-gain@0.1.0 --project ./song.toml
```

共有ストアのファイルは残ります。再開するときは元の ZIP を使って手順 3 を実行します。`unsupported FX sdk` が出たら `manifest.toml` の SDK 版と利用例のロックを確認し、対応版で ZIP を作り直してください。
