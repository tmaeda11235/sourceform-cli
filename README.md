# Sourceform CLI 0.1.0（Windows x64）

内蔵の鍵盤で曲を作り、WAV と MIDI に書き出すコマンドラインツールです。この基本版に歌声合成と外部 FX の実行機能は含まれません。曲を作るときに追加の音源やネット接続は不要です。

## クイックスタート

### 1. インストールする

1. GitHub にサインインし、[検査済みの Windows ビルド（実行 50927806648）](https://github.com/tmaeda11235/sourceform-cli/actions/runs/50927806648) を開きます。取得には閲覧権限が必要です。
2. **Artifacts** から `Sourceform-CLI-Windows-x64-56849450a4af84af272b7c2fe25490e584f8b951` をダウンロードし、空のフォルダーに展開します。同名でも別の実行で作ったものは使わないでください。
3. 展開先で PowerShell を開き、次を実行します。

```powershell
Get-Content .\SHA256SUMS.txt
Get-FileHash -Algorithm SHA256 .\Sourceform-CLI-x64.msi, .\Sourceform-CLI-0.1.0-notices.zip | Format-List Path,Hash
```

`SHA256SUMS.txt` の 2 行と実ファイルの値を、実行 50927806648 の概要と次の表に照らし合わせます。英字の大文字と小文字は区別しません。

| 展開後のファイル | SHA-256 |
|---|---|
| Sourceform-CLI-x64.msi | `1b274f78e1cdec7ab2aea62a634b02764cc39d4d4b7f9c525dee1b531aac63f3` |
| Sourceform-CLI-0.1.0-notices.zip | `285384d2b5af44405b3beeb9164963096636ebcb172cde2058e87c2491d5de14` |

**値の欠落・不一致、期限切れ、取り下げの場合は導入を止めてください。** 初版には案内できる前版がありません。別の実行を選ばず、管理者から検査済みの実行が案内されるまでお待ちください。

4. MSI 0.1.2 は未署名です。配布元を確認し、両方の値が一致したら MSI を開いて現在のユーザーに CLI 0.1.0 を導入します。以下では本体を絶対パスで指定するので、PATH への追加は任意です。更新する場合は、元の MSI と照合値を別に保管してください。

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

最後に表示されたフォルダーに `mix.wav` と `song.mid` ができます。`mix.wav` を開くと曲を聴けます。`song.toml` が既にある場合は元の曲を残して別の空フォルダーから始めます。

### 3. 後半を直して再開する

最初に作った `song.toml` を別名で控えてから編集します。自分で直す場合も、次の依頼例と同じ 1 行だけを変更して保存します。

> 曲の後半だけ、鍵盤を少し弱く弾いてください。`song.toml` の `[patterns.answer]` にある `velocity = 80` を `velocity = 64` に変え、前半や音符はそのままにしてください。

再開するときは、`song.toml` がある同じフォルダーで新しい PowerShell を開きます。`generate` は不要です。本体の場所を設定し直し、検査に成功してから書き出します。

```powershell
$daw = Join-Path $env:LOCALAPPDATA 'Programs\Headless DAW\daw.exe'
& $daw score check .\song.toml
& $daw score build .\song.toml --format both
```

新しく表示されたフォルダーの `mix.wav` と前回の `mix.wav` を聴き比べてください。

### 更新に失敗したとき

更新が中断すると元の版に自動で戻らない場合があります。曲と書き出しを残したまま、Windows の「設定」→「アプリ」→「インストールされているアプリ」で Sourceform CLI（旧版は Headless DAW）を確認します。どちらも残っていなければ、保管していた元の MSI が取り下げられていない検査済みの版で、照合値も確認できた場合だけ再導入します。登録が残っていて起動できない場合は、ほかの版を重ねて入れずに、表示された版とエラーを管理者に伝えてください。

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
