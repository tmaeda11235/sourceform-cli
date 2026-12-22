# Windows x64 でビルドと試験を行う

曲を作るだけなら [README](../README.md) の MSI を利用できます。ソースを変更する場合は、まず鍵盤曲で動作を確認してください。手元でのビルドに GitHub への書き込み権限は不要です。

| 作るもの | 歌声用 DLL | Canon モデル |
|---|---|---|
| Cargo でビルドした `daw.exe` 単体 | なし | なし |
| `build.ps1` の MSI | あり | `-VoiceModel` を省略するとなし |
| リリース CI と同じ `-VoiceModel` 付きの MSI | あり | 変換済みの 23 ファイルを同梱 |

[本体のリンク](../tools/windows/ci/build_release.ps1)には Windows GNU 版 Rust に付属する `x86_64-w64-mingw32-gcc.exe` を使います。GCC の別途導入は不要で、配布 MSI に GCC コンパイラは入りません。実行ファイルには libgcc の例外処理コードが静的に取り込まれています。

[歌声用 DLL のビルド](../tools/windows/ci/build_voice.ps1)には MSVC を使い、ONNX Runtime の DLL は検証済みの NuGet パッケージから取り出します。歌声の利用時には Microsoft Visual C++ x64 ランタイム v14（14.44.35211 以上）が必要です。

## 1. 本体をビルドして初曲を試験する

Windows x64 に Git と rustup を用意し、対象コミットのソースのルートで新しい PowerShell 7.4 以降を開きます。ツールと依存物の取得にはネット接続が必要です。以下は [Windows CI](../.github/workflows/windows.yml) の検査に対応します。失敗したらその場で止め、原因を直してからやり直してください。

```powershell
$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $true
$env:RUSTUP_TOOLCHAIN = '1.70.0-x86_64-pc-windows-gnu'
rustup toolchain install $env:RUSTUP_TOOLCHAIN --profile minimal --component rustfmt,clippy --no-self-update
$gnu = rustc --print sysroot
$env:CARGO_TARGET_X86_64_PC_WINDOWS_GNU_LINKER = "$gnu/lib/rustlib/x86_64-pc-windows-gnu/bin/self-contained/x86_64-w64-mingw32-gcc.exe"
$env:RUSTFLAGS = '-Clink-self-contained=yes'
rustfmt --edition 2021 --check src/lib.rs src/main.rs build.rs tests/first_song.rs
cargo clippy --locked --features basic-release --lib --bins -- -D warnings
cargo test --locked
cargo test --locked --features basic-release --test first_song
cargo build --locked --features basic-release --bin daw
& ./tools/windows/ci/build.ps1 -SmokeOnly -Binary ./target/debug/daw.exe
```

[初曲の試験](../tests/first_song.rs)は、生成した譜面と[同梱例](../examples/first-song/song.toml)の一致、編集した曲の上書き防止と再検査を確認します。試験結果の `1 passed` と、続く書き出しの成功を確認してください。`-SmokeOnly` は WAV と MIDI のヘッダーまで検査します。`cargo test --locked` は単体試験とドキュメント内の例も確認します。追加のモデルや実行環境が必要な試験は既定でスキップされます。

### 登録 FX の音声受け渡しを試す場合

Windows x64 で [SDK のソース](https://github.com/tmaeda11235/sourceform-fx-sdk) を本体の隣の `sourceform-fx-sdk` に置き、同じ画面で本体のルートから実行します。試験は自分でビルドした `gain_fx.exe` を直接起動します。信頼できるソースを使ってください。

```powershell
cargo build --locked --manifest-path ../sourceform-fx-sdk/examples/fx-gain/Cargo.toml --features registered --bin gain_fx --target-dir ./target
cargo test --locked --lib registered_audio_fixture --target-dir ./target -- --ignored
```

設定ヘッダーを照合し、固定ゲイン 0.5 の処理結果と全曲・区間の WAV を確認します。Windows の導入記録は変更しません。

## 2. Canon を同梱するときだけモデルを変換する

Ubuntu 22.04 x64 に Git、Python 3.10、pip、C/C++ ビルドツールを用意し、[モデルの利用条件](vocals.md#モデルの利用条件)を確認します。[本体のワークフロー](../.github/workflows/windows.yml)で `tmaeda11235/sourceform-training` の取得に指定された 40 桁のコミット ID を控えます。これが本体と組み合わせる[変換ツール](https://github.com/tmaeda11235/sourceform-training)の版です。本体と同じコミットの [歌声プロファイル](../src/voice/) を使うため、本体のソースのルートから Bash で次を実行します。`--fetch` はモデルの原本を取得します。

```bash
set -euo pipefail
read -r -p 'sourceform-training commit SHA: ' revision
[[ "$revision" =~ ^[0-9a-f]{40}$ ]]
work=$(mktemp -d)
git clone --no-checkout https://github.com/tmaeda11235/sourceform-training.git "$work/training"
git -C "$work/training" checkout --detach "$revision"
python3 -m pip install --target "$work/uv" --no-deps uv==0.9.20
export PATH="$work/uv/bin:$PATH"
bash "$work/training/setup_canon.sh" "$work/canon-env" "$PWD/src/voice"
"$work/canon-env/bin/python" -s -B "$work/training/src/pack_canon.py" "$work/canon-source" "$work/canon-output" --managed --fetch
test "$(find "$work/canon-output" -type f | wc -l)" -eq 23
echo "$work/canon-output"
```

表示された `canon-output` だけを Windows にコピーします。直下の `model` と `graphs` の構成を保ち、原本と変換環境は含めません。照合が失敗したら、両方のコミットとファイルの過不足を確認し、新しい作業先でやり直してください。

## 3. MSI を作る

Windows で Visual Studio 2022 の C++ デスクトップ開発ツール（x64、Windows SDK、dumpbin）、Windows Installer と expand.exe を用意します。リンクマップの区切りと衝突しないよう、ソースと作業先の絶対パスにはコンマを含めないでください。手順 1 の後、ソースのルートで新しい PowerShell 7.4 以降を開きます。MSVC 版 Rust は cargo-wix のビルドに使います。

```powershell
$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $true
$revision = git rev-parse HEAD
$gnu = rustc +1.70.0-x86_64-pc-windows-gnu --print sysroot
$work = New-Item -ItemType Directory -Path (Join-Path $env:TEMP ([guid]::NewGuid().ToString()))
rustup toolchain install 1.70.0-x86_64-pc-windows-msvc --profile minimal --no-self-update
cargo +1.70.0-x86_64-pc-windows-msvc install cargo-wix --version '=0.3.8' --locked --debug --root "$work/tools"
$zip = "$work/wix314-binaries.zip"
Invoke-WebRequest 'https://github.com/wixtoolset/wix3/releases/download/wix3141rtm/wix314-binaries.zip' -OutFile $zip
if ((Get-FileHash $zip).Hash -ne '6AC824E1642D6F7277D0ED7EA09411A508F6116BA6FAE0AA5F2C7DAA2FF43D31') {
    throw 'WiX 3.14.1 の照合に失敗しました。'
}
Expand-Archive $zip -DestinationPath "$work/wix314"
$model = Read-Host 'リリース同等なら canon-output の絶対パス、モデルなしなら空欄'
$options = @{}
if ($model) { $options.VoiceModel = (Resolve-Path -LiteralPath $model).Path }
& ./tools/windows/ci/build.ps1 -GnuRoot $gnu -CargoWix "$work/tools/bin/cargo-wix.exe" -WixBin "$work/wix314" -Output "$work/output" -Revision $revision @options
Get-ChildItem "$work/output/artifacts"
```

MSI の作成時に、`Cargo.lock` に従って取得した依存パッケージ、歌声用ライブラリ、ツールチェーンとその配布元からライセンスを集め、`LICENSES.txt` として同梱します。配布元から取得できない場合は、ネット接続を確認して新しい作業先で再実行してください。

成功すると `Sourceform-CLI-x64.msi` と `SHA256SUMS.txt` ができます。ビルド時に展開した本体で初曲を書き出します。自動でインストールや公開は行いません。照合値はビルドごとに変わることがあるため、[導入ガイド](installation.md)の PowerShell で同じ出力先の 2 ファイルを照合します。ガイド記載の固定値は配布済み RC2 専用です。ログとリンクマップにはローカルパスが含まれるため、共有しないでください。
