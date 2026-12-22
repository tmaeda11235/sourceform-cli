# Sourceform CLI

曲をテキストで書き、WAV で聴いて、気になる小節だけを直せる Windows 向けの作曲ツールです。音符や曲の構成、楽器の指定は `song.toml` に残ります。自分で編集するほか、AI エージェントに変更を頼み、差分を確認してから聴き比べられます。

**[Windows x64 版を入手する（RC2）](https://github.com/tmaeda11235/sourceform-cli/releases/tag/v0.1.3-rc.2)** · [「薄暮の水路」を試聴する](https://tmaeda11235.github.io/sourceform-cli/) · [エージェントと作曲する](docs/agents.md)

RC2 は未署名のプレリリースです。`Sourceform-CLI-x64.msi` と `SHA256SUMS.txt` を保存し、[照合してインストール](docs/installation.md)してください。内蔵楽器なら追加の音源やネット接続は不要です。

## 鍵盤のフレーズを作って聴く

書き込める空のフォルダーで PowerShell を開き、上から順に実行します。エラーが出たらそこで止めてください。

```powershell
$daw = Join-Path $env:LOCALAPPDATA 'Programs\Headless DAW\daw.exe'
& $daw score generate generator.keys .\song.toml
& $daw score check .\song.toml
& $daw score build .\song.toml --format both
```

最後に表示されたフォルダーの `mix.wav` を開いて聴いてみてください。`song.mid` は別の音楽制作ソフトに演奏を渡すときに使えます。

## 後半だけ弱く弾く

`song.toml` の控えを取り、次の変更を自分で試すか、[制作スキル](https://github.com/tmaeda11235/sourceform-skills)を使うエージェントに依頼します。

> `song.toml` の `[patterns.answer]` だけ、`velocity = 80` を `velocity = 64` に変えて。音符と前半はそのままにして、変更箇所を見せて。

保存したら、同じ PowerShell で最後の 2 行（`check` と `build`）をもう一度実行します。新しい `mix.wav` と最初の演奏を聴き比べてください。

次回は `song.toml` があるフォルダーで PowerShell を開き、最初の `$daw =` の行と最後の 2 行だけを実行します。曲を作り直す `generate` は省きます。[作曲ガイド](docs/composition.md)では別の演奏を残しながら編集する方法も紹介しています。

## 次に試すこと

[作例の使い方](examples/README.md)を開くと、[「鍵盤の呼びかけ」](examples/first-song/song.toml)を含む 3 曲を試せます。

- [薄暮の水路](examples/twilight/song.toml)で、旋律、裏拍の和音、ベース、ドラムが重なる 16 小節を読み解く。
- [「藍の色」を歌わせる](docs/vocals.md)手順で、歌詞と音符から歌声の WAV を作る。
- [曲に外部 FX をかける](docs/fx.md)か、[Rust SDK と作例](https://github.com/tmaeda11235/sourceform-fx-sdk)で自作する。
- [自分の録音で歌声モデルを追加学習する](https://github.com/tmaeda11235/sourceform-training)。

[ソースからビルド](docs/building.md)

## ライセンスと権利表示

- 本体の独自部分は GNU Affero General Public License 第 3 版以降（[AGPL-3.0-or-later](LICENSE)）です。Copyright (c) 2026 tmaeda11235
- 本体が使う [sourceform-fx-sdk 0.1.0](https://crates.io/crates/sourceform-fx-sdk/0.1.0) は [MIT](licenses/THIRD-PARTY-NOTICES/sourceform-fx-sdk-0.1.0/LICENSE-MIT) です。Copyright (c) 2026 tmaeda11235
- [作例 3 曲](examples/README.md)の楽曲・歌詞・譜面は [CC0 1.0](examples/LICENSE.txt) です。歌声モデルには[別の利用条件](docs/vocals.md#モデルの利用条件)があります。
- Windows x64 基本版が使う [Cargo の依存パッケージ](licenses/THIRD-PARTY-NOTICES/README.txt)には、それぞれのライセンスが適用されます。[Rust](licenses/rust-1.70.0/)、[MinGW-w64](licenses/mingw-w64/)、[GCC ランタイムの例外条項](licenses/gcc-12.2.0/COPYING.RUNTIME)も参照してください。
