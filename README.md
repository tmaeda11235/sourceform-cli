# Sourceform CLI 0.1.0（Windows x64）

内蔵の鍵盤で曲を作り、WAV と MIDI に書き出すコマンドラインツールです。内蔵楽器を使うときは追加の音源やネット接続は不要です。

Windows x64 版では、`pkg add` で導入した外部 FX と楽器を追加の許可操作なしで隔離実行できます。`--register-only` を付けると登録だけを行います。実行ファイルを直接指定することはできません。以前の MSI 0.1.2 では外部 FX と楽器を実行できません。

## クイックスタート

### 1. インストールする

[Releases](https://github.com/tmaeda11235/sourceform-cli/releases) を開きます。MSI 0.1.3 と照合値が揃っていれば次の手順を使います。まだ公開されていない場合に限り、下の「以前の検査済みビルド」を参照してください。

1. 同じリリースの **Assets** から `Sourceform-CLI-x64.msi` と `SHA256SUMS.txt` を空のフォルダーに保存します。権利表示は MSI に含まれます。
2. そのフォルダーで PowerShell を開き、照合します。

```powershell
$hash = (Get-FileHash -Algorithm SHA256 .\Sourceform-CLI-x64.msi -ErrorAction Stop).Hash
$expected = (Get-Content .\SHA256SUMS.txt -Raw -ErrorAction Stop).TrimEnd()
if ($expected -ne "$hash  Sourceform-CLI-x64.msi") { throw '照合値が一致しません。' }
```

3. **不足、照合エラー、取り下げの場合は導入を止めてください。** MSI は未署名です。配布元と版を確認してから MSI を開き、現在のユーザーに CLI 0.1.0 を導入します。PATH への追加は任意です。更新前には元の MSI と照合値を別の場所に保管してください。
4. 導入先の `daw.exe` と同じフォルダーにある `LICENSES.txt` で権利表示を確認できます。

<details>
<summary>以前の検査済みビルド（MSI 0.1.2、GitHub Actions 実行 50927806648）</summary>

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

**値の欠落・不一致、期限切れ、取り下げの場合は導入を止めてください。** この実行の照合値はリリース版には使えません。

4. MSI 0.1.2 は未署名です。配布元を確認し、両方の値が一致したら MSI を開いて現在のユーザーに CLI 0.1.0 を導入します。以下では本体を絶対パスで指定するので、PATH への追加は任意です。更新する場合は、元の MSI と照合値を別に保管してください。

</details>

### 2. 初めての曲を書き出す

MSI 0.1.3 で PATH への追加を選ぶと、導入先をユーザー PATH の末尾に追加します。同じ場所は重複して追加しません。アンインストール時は、インストーラーが追加したと確認できる項目だけを削除し、元からある項目や後から追加した別の項目は残します。

先にある別の `daw` が優先されることがあります。新しい PowerShell で `Get-Command daw -All -ErrorAction SilentlyContinue` を実行して何も表示されない場合や、別のコマンドが先に表示された場合も、以下では導入先をフルパスで指定して起動できます。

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

## 歌声を試す（任意）

Canon v1 同梱版は初回からモデルを登録せずに試せます。歌声には Microsoft Visual C++ x64 ランタイム（14.44.35211 以上の v14）が必要です。本体の起動や内蔵楽器での制作には不要です。

同じ PowerShell で `& $daw voice runtime status` を実行し、`voice-runtime-1` を確認します。`& $daw voice model list` で Canon の `selected` と `bundled` が両方 `true` なら、同梱モデルが選択されています。すでに登録したモデルや変更済みの保存先があれば、その選択が優先されます。

一覧の `commercial: true` は、[Canon v1 固定版の利用条件](https://huggingface.co/Canon/nnsvs-wavehax-base/blob/664c78067f6a836439368680297708e13b04602c/THIRD_PARTY_LICENSES.md)でベースモデルの重みの商用利用が認められていることを示します。追加学習した成果の商用利用と派生モデルの再配布も認められ、クレジットは任意です。歌声データベースや録音にはそれぞれの条件があるため、追加学習したモデルを使う際は素材とモデルごとの権利も確認してください。`local_only: true` は手元のモデルを使うことを示します。

次の例では、同じ PowerShell で「あ」「い」の 2 音を歌う譜面を作り、歌声だけを書き出します。`singer = "yoko"` は譜面上の名前です。実際の歌声には選択中のモデルを使います。`short.toml` または `lead.wav` がすでにあれば、別の空フォルダーで試してください。

~~~powershell
if ((Test-Path -LiteralPath .\short.toml) -or (Test-Path -LiteralPath .\lead.wav)) { throw '別の空フォルダーで試してください。' }
$score = @'
[project]
bpm = 120
beats_per_bar = 4
order = ["A"]

[tracks.Lead]

[patterns.phrase]
voice = "vocal"
step = 1
notes = ". C4 D4 ."
vocal = { singer = "yoko", lyrics = "あ い" }

[sections.A]
bars = 1
clips = [{ track = "Lead", pattern = "phrase" }]
'@
New-Item -ItemType File -Path .\short.toml -Value $score -ErrorAction Stop | Out-Null
& $daw voice render .\short.toml --track Lead --out .\lead.wav
~~~

書き出しに成功したら、エクスプローラーで同じフォルダーの `lead.wav` を開いて再生します。

`& $daw voice model remove canon synthesis` で選択を解除できます。登録したコピーは削除され、MSI の同梱ファイルは残ります。再起動しても自動で選択し直すことはありません。再び使うには `& $daw voice model install canon synthesis 664c780` で同梱モデルを現在の保存先に登録します。

モデル非同梱版で利用を許可された変換済みモデルが手元にある場合は、登録コマンドに `--from DIR` を付け、`DIR` を `model` と `graphs` が入ったフォルダーに置き換えます。同梱ファイルの照合に失敗した場合は同じ MSI で再導入し、VC ランタイムが不足していれば Microsoft の x64 再頒布可能パッケージを導入または更新します。

## GNU 版をソースからビルドする

本体を使うだけならこの節は不要です。[Windows 用ワークフロー](.github/workflows/windows.yml)は公式リポジトリの `main` への反映時に整形、Clippy、SDK の試験と CLI の初曲書き出しを確認します。リリース公開時にそのタグのソースから MSI と照合値を生成し、同じリリースに添付します。依存パッケージは [Cargo.lock](rust/Cargo.lock) を使って取得します。ツールと依存パッケージの取得にはネット接続が必要です。

手元で同じ手順を実行する場合は、対象コミットのソースを用意し、Windows x64 で新しい PowerShell 7 を開きます。リンクマップの引数ではコンマが区切り文字になるため、ソース・ツール・出力先は別々の場所に置き、絶対パスにコンマを含めないでください。

- Rust 1.70.0 の `x86_64-pc-windows-gnu` 用 rustc、Cargo 1.70.0、対応する rust-std と rust-mingw を同じ場所に用意します。
- 本体の依存検査には PATH または vswhere から見つかる dumpbin.exe を使います。リンクには GNU ツールを使います。
- MSI には cargo-wix 0.3.8、WiX 3.14.1.8722 の candle.exe と light.exe、Windows Installer、expand.exe が必要です。

ソースのルートで次を実行します。4 つのパスを手元のツールと新しい出力先に置き換え、ソースに対応する 40 桁のコミット ID を入力してください。

```powershell
$revision = Read-Host 'Commit SHA'
pwsh -File ./tools/windows/ci/build.ps1 -GnuRoot 'D:\tools\rust-1.70.0-gnu' -CargoWix 'D:\tools\cargo-wix.exe' -WixBin 'D:\tools\wix314' -Output 'D:\build\gnu-new' -Revision $revision
```

成功すると出力先の `artifacts` に `Sourceform-CLI-x64.msi` と `SHA256SUMS.txt` ができます。ビルドごとにファイルのハッシュが変わることがあります。リンクマップとログにはローカルパスが含まれるので共有しないでください。導入後は上記の初曲で動作を確認できます。

## ライセンスと権利表示

Original portions of Sourceform CLI

Copyright (c) 2026 tmaeda11235

自作部分は [AGPL-3.0-or-later](LICENSE)、Rust FX SDK は [MIT](fx-sdk/LICENSE-MIT) です。[ライセンス一覧](LICENSES.md)、[Cargo 依存物の表示](THIRD-PARTY-NOTICES/README.txt)、[Rust](rust-1.70.0/)、[MinGW-w64](mingw-w64/)、[GCC ランタイムの例外条項](gcc-12.2.0/COPYING.RUNTIME) を参照してください。Windows のシステム DLL は OS が提供します。MSI 0.1.3 のバイナリ固有の表示は同梱の `LICENSES.txt` にあります。以前の MSI 0.1.2 では同じ実行の権利表示 ZIP 内の `BINARY-NOTICES.txt` を参照してください。
