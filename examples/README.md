# 3 曲の譜面を鳴らしてみよう

[Windows 版の導入手順](../README.md)を済ませたら、好きな曲のリンクを開き、GitHub の「Download raw file」で譜面を保存します。どれもファイル名は `song.toml` です。曲ごとに別の空フォルダーに入れ、そのフォルダーで PowerShell を開いてください。

| 曲 | 聴きどころ | 試してみる変更 |
| --- | --- | --- |
| [鍵盤の呼びかけ](first-song/song.toml) | 2 小節の短い問いと答え。`generator.keys` の初曲です。 | `[patterns.answer]` の `velocity = 80` を `56` にすると、後半だけやさしく返します。 |
| [薄暮の水路](twilight/song.toml) | 16 小節。鍵盤の旋律と和音にベースが絡み、5 小節目からドラムが入ります。 | `[tracks.Lead]` の `db = -7` を `-10` にすると、和音や低音が聴き取りやすくなります。 |
| [藍の色](vocal/song.toml) | 「あ い の い ろ」を歌う短い独唱です。 | `lyrics` を `"そ ら の い ろ"` にすると、同じ旋律で「空の色」を歌います。 |

## 鍵盤の呼びかけ・薄暮の水路

~~~powershell
$daw = Join-Path $env:LOCALAPPDATA 'Programs\Headless DAW\daw.exe'
& $daw score check .\song.toml
& $daw score build .\song.toml --format both
~~~

最後に表示された出力フォルダーを開き、`mix.wav` をダブルクリックして再生します。ブラウザの空のタブにドラッグしても聴けます。`song.mid` はほかの音楽ソフトで編集できる演奏データです。

譜面をコピーしてから元の `song.toml` を編集し、同じコマンドをもう一度実行してください。毎回別の出力フォルダーに保存されるので、変更前と聴き比べられます。

## 藍の色

Canon v1 同梱版と Microsoft Visual C++ x64 ランタイム（v14 の 14.44.35211 以上）が必要です。

~~~powershell
$daw = Join-Path $env:LOCALAPPDATA 'Programs\Headless DAW\daw.exe'
& $daw voice render .\song.toml --track Lead --out .\lead.wav
~~~

同じフォルダーの `lead.wav` を開きます。再び合成する場合は `lead2.wav` など未使用の出力名に変えてください。譜面の `yoko` は歌手名の欄で、実際には選択中のモデルを使います。歌詞に使える音は「あ・い・そ・ら・の・ろ」です。

## 利用条件

この 3 曲の楽曲・歌詞と譜面は [CC0 1.0](LICENSE.txt) です。自由に編曲して使えます。本体や歌声モデルにはそれぞれの利用条件があります。歌声の出力は手元での試聴用です。公開や配布の前に [Canon v1 の利用条件](https://huggingface.co/Canon/nnsvs-wavehax-base/blob/664c78067f6a836439368680297708e13b04602c/THIRD_PARTY_LICENSES.md) を確認してください。
