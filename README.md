# Sourceform CLI 0.1.0（Windows x64）

内蔵の鍵盤で曲を作り、WAV と MIDI に書き出すコマンドラインツールです。この基本版に歌声合成と外部 FX の実行機能は含まれません。曲を作るときに追加の音源やネット接続は不要です。

## クイックスタート

### 1. インストールする

1. [Windows 用のビルド一覧](https://github.com/tmaeda11235/sourceform-cli/actions/workflows/windows.yml)を開きます。コミット ID の指定があれば、その ID と一致する成功済みの実行を選びます。指定がなければ、公式リポジトリの `main` で **Artifacts** と SHA-256 の両方が表示される最新の成功済み実行を選びます。成果物を取得するには GitHub へのサインインと閲覧権限が必要です。対象の実行が見つからない、または成果物が期限切れの場合は管理者に再生成を依頼してください。
2. 実行画面の **Artifacts** から `Sourceform-CLI-Windows-x64-<コミットの40桁のID>` をダウンロードし、空のフォルダーに展開します。MSI の版は 0.1.2、CLI の版は 0.1.0 です。
3. 展開先で PowerShell を開いて次を実行します。`SHA256SUMS.txt` の 2 行を同じ実行のジョブ概要と照合し、さらに実ファイルの SHA-256 を確認します。値が欠けている場合や一致しない場合はインストールせず、実行画面と展開先を確認してください。

```powershell
Get-Content .\SHA256SUMS.txt
Get-FileHash -Algorithm SHA256 .\Sourceform-CLI-x64.msi, .\Sourceform-CLI-0.1.0-notices.zip | Format-List Path,Hash
```

4. MSI は未署名です。配布元と照合結果を確認してから MSI を開き、現在のユーザーに導入します。以下では本体を絶対パスで指定するので、PATH への追加は任意です。更新する場合は、元の MSI と照合値を別に保管してください。

### 2. 初めての曲を書き出す

書き込み可能な空のフォルダーで PowerShell を開き、次を順に実行します。エラーが出たらその時点で止めてください。版が `daw 0.1.0` と異なる場合や本体が見つからない場合は導入先を確認します。

```powershell
$daw = Join-Path $env:LOCALAPPDATA 'Programs\Headless DAW\daw.exe'
& $daw --version
& $daw score generate --help
& $daw score generate generator.keys .\song.toml
& $daw score check .\song.toml
& $daw score build .\song.toml --format both
```

最後に表示されたフォルダーに `mix.wav` と `song.mid` ができます。`mix.wav` を開くと曲を聴けます。`song.toml` が既にある場合は元の曲を残して別の空フォルダーから始めます。曲を変更した後は `check` と `build` の 2 行を再実行します。

### 更新に失敗したとき

更新が中断すると元の版に自動で戻らない場合があります。曲と書き出しを残したまま、Windows の「設定」→「アプリ」→「インストールされているアプリ」で Sourceform CLI（旧版は Headless DAW）を確認します。どちらも残っていなければ、保管していた元の MSI の照合値を確認して再導入します。登録が残っていて起動できない場合は、ほかの版を重ねて入れずに、表示された版とエラーを管理者に伝えてください。

## GNU 版をソースからビルドする

本体を使うだけならこの節は不要です。[Windows 用ワークフロー](.github/workflows/windows.yml)は公式リポジトリの `main` への反映時に実行されます。実行権限を持つ人は公式リポジトリの `main` を選んで手動でも開始できます。依存パッケージは [Cargo.lock](rust/Cargo.lock) を使って取得します。ツールと依存パッケージの取得にはネット接続が必要です。

手元で同じ手順を実行する場合は、対象コミットのソースを用意し、Windows x64 で新しい PowerShell 7 を開きます。リンクマップの引数ではコンマが区切り文字になるため、ソース・ツール・出力先は別々の場所に置き、絶対パスにコンマを含めないでください。

- Rust 1.70.0 の `x86_64-pc-windows-gnu` 用 rustc、Cargo 1.70.0、対応する rust-std と rust-mingw を同じ場所に用意します。
- 本体の依存検査には PATH または vswhere から見つかる dumpbin.exe を使います。リンクには GNU ツールを使います。
- MSI には cargo-wix 0.3.8、WiX 3.14.1.8722 の candle.exe と light.exe、Windows Installer、expand.exe が必要です。

ソースのルートで次を実行します。4 つのパスを手元のツールと新しい出力先に置き換え、ソースに対応する 40 桁のコミット ID を入力してください。

```powershell
$revision = Read-Host 'Commit SHA'
pwsh -File ./tools/windows/ci/build.ps1 -GnuRoot 'D:\tools\rust-1.70.0-gnu' -CargoWix 'D:\tools\cargo-wix.exe' -WixBin 'D:\tools\wix314' -Output 'D:\build\gnu-new' -Revision $revision
```

成功すると出力先の `artifacts` に MSI、権利表示 ZIP、照合値ができます。ビルドごとにファイルのハッシュが変わることがあります。リンクマップとログにはローカルパスが含まれるので共有しないでください。導入後は上記の初曲で動作を確認できます。

## ライセンスと権利表示

Original portions of Sourceform CLI

Copyright (c) 2026 tmaeda11235

自作部分は [AGPL-3.0-or-later](LICENSE)、Rust FX SDK は [MIT](fx-sdk/LICENSE-MIT) です。[ライセンス一覧](LICENSES.md)、[Cargo 依存物の表示](THIRD-PARTY-NOTICES/README.txt)、[Rust](rust-1.70.0/)、[MinGW-w64](mingw-w64/)、[GCC ランタイムの例外条項](gcc-12.2.0/COPYING.RUNTIME) を参照してください。Windows のシステム DLL は OS が提供します。バイナリ固有の表示は同じ実行の `Sourceform-CLI-0.1.0-notices.zip` 内の `BINARY-NOTICES.txt` にあります。
