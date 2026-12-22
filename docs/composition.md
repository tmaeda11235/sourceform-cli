# 2 小節の鍵盤曲を作り、後半だけ弱く弾く

[本体を導入](installation.md)したら PowerShell を開きます。ここでは内蔵音色で 4 秒の曲を作ります。追加の素材や AI は不要です。

## 最初の演奏を残す

保存先に未使用の名前を選んでください。導入先を変更した場合は `$daw` に実際のパスを指定します。各行でエラーが出たら、そこで止めてください。

```powershell
$daw = Join-Path $env:LOCALAPPDATA 'Programs\Headless DAW\daw.exe'
$work = New-Item -ItemType Directory -Path (Join-Path $HOME 'Keys-01') -ErrorAction Stop
Set-Location -LiteralPath $work.FullName
& $daw score generate generator.keys .\song.toml
& $daw score check .\song.toml
& $daw score build .\song.toml --format both
```

`generate` は成功しても何も表示しません。[生成される譜面](../examples/first-song/song.toml)と同じ曲なら、`check` で `events=10 tracks=1 sections=2` と出ます。`build` が表示したフォルダーの `mix.wav` を再生してください。`song.mid` は別の音楽ソフトで音符を編集するときに使います。音色は再生側の音源によって変わります。

## 譜面を読む

- `[project]` の `bpm = 120` は 1 拍が 0.5 秒。`order = ["A", "B"]` の順に各 1 小節を演奏します。
- `[sections.B]` の `parts` は、トラック `Keys` にパターン `answer` を割り当てます。`[tracks.Keys]` の `db` を下げると A も B も小さくなります。
- `[patterns.answer]` の `step = 0.5` は 1 マスが半拍。`C3 E3 G3 - . B3 G3 -` は 8 マスで、`-` は前の音を延ばし、`.` は休みます。別の旋律にするには、例えば最初の `C3` を `E3` にします。
- `voice = "keys"` は鍵盤です。ベースにするなら `"bass"` に替えます。打楽器の `"kick"` と `"hat"` には音名の代わりに `x` を使います。例えば `notes = "x . . . x . . ."` なら 1 拍目と 3 拍目に鳴ります。

## 後半だけ直す

```powershell
[IO.File]::Copy("$PWD\song.toml", "$PWD\take2.toml")
& $daw score refs .\take2.toml --pattern answer
```

コピー先が既にある場合は、以降の `take2.toml` をすべて未使用の名前に替えます。`uses` で `answer` を使うのが B の Keys だけだと確認したら、テキストエディターで `take2.toml` を開き、`[patterns.answer]` の `velocity = 80` を `velocity = 56` に変えて UTF-8 で保存します。最初の小節の強さは保たれます。

```powershell
& $daw score check .\take2.toml
& $daw score preview .\take2.toml --section B
& $daw score compare .\take2.toml --baseline .\song.toml --allow-section B --occurrence 1 --allow-track Keys
```

`preview.wav` で後半を聴きます。比較結果の `audio.changed` と `scope.passed` が両方 `true` なら、音に差があり、指定範囲の検査も通っています。違う場合は保存先と変更行を確認します。検査エラーは表示された箇所を直して `check` からやり直せます。元に戻すには `song.toml` を使います。

## 続きから作る

別の日には PowerShell で次を実行します。作り直す必要はありません。

```powershell
$daw = Join-Path $env:LOCALAPPDATA 'Programs\Headless DAW\daw.exe'
Set-Location -LiteralPath (Join-Path $HOME 'Keys-01')
& $daw score inspect .\take2.toml --summary
& $daw score build .\take2.toml --format both
```

新しい出力先の `mix.wav` を最初の演奏と聴き比べてください。次は [薄暮の水路](../examples/twilight/song.toml) を別のフォルダーに保存して、`[tracks.Lead]` の `db` を `-7` から `-10` に下げると、伴奏に対する旋律の音量を調整できます。[エージェントに編集を頼む](agents.md)こともできます。
