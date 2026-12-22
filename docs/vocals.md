# 「藍の色」を歌わせる

[Windows x64 版 RC2](installation.md) に同梱された Canon v1 で「あ い の い ろ」の 5 音を歌わせます。初回は歌声モデルを別途登録する必要はありません。歌声合成には Microsoft Visual C++ v14 x64 ランタイム（14.44.35211 以上）が必要です。

## 譜面と歌声を準備する

[歌唱譜 song.toml](../examples/vocal/song.toml) を開き、**Download raw file** で書き込み可能な空のフォルダーに保存します。リポジトリを取得済みなら `examples/vocal/song.toml` を空のフォルダーにコピーしても構いません。

そのフォルダーで PowerShell を開き、次を実行します。エラーが出たらそこで止めてください。

```powershell
$daw = Join-Path $env:LOCALAPPDATA 'Programs\Headless DAW\daw.exe'
& $daw voice runtime status
& $daw voice model list
```

`voice-runtime-1` と、Canon の `selected: true` を確認してください。`bundled: true` なら同梱版が選択されています。登録済みのモデルや変更した保存先があれば、その設定が優先されます。

## 歌声を WAV に書き出す

```powershell
& $daw voice render .\song.toml --track Lead --out .\lead.wav
```

成功したら、同じフォルダーの `lead.wav` を開きます。`Lead` は譜面の歌声トラック名です。音符を編集して聴き比べるときは、`--out .\lead-2.wav` のように毎回新しい名前を指定します。

## うまくいかないとき

- **VC ランタイムが不足している**　Microsoft の [Visual C++ 再頒布可能パッケージ x64](https://aka.ms/vs/17/release/vc_redist.x64.exe) を導入または更新してから、もう一度状態を確認します。内蔵楽器での作曲だけなら不要です。
- **モデルの選択を解除した**　次のコードで同梱モデルを現在の保存先に登録し、`selected` が `true` になったことを確認します。

  ```powershell
  $canon = (& $daw voice model list | ConvertFrom-Json).models | Where-Object id -eq 'canon'
  & $daw voice model install canon synthesis $canon.revision
  & $daw voice model list
  ```

- **同梱ファイルの照合に失敗した**　曲と書き出しを保管し、[同じ版の MSI](installation.md) を照合して再導入します。

## モデルの利用条件

`voice model list` の Canon の `terms` に、使用中の版の利用条件へのリンクがあります。ソースからビルドする場合は [Canon の固定リビジョン](../src/voice/canon_revision.txt) の先頭 7 桁が `revision` です。

`commercial: true` は Canon v1 のベースモデルの重みの商用利用を示します。追加学習した成果の商用利用と派生モデルの再配布も認められ、クレジットは任意です。歌声データベースや録音、追加学習したモデルにはそれぞれの条件があります。使用する素材とモデルごとに確認してください。`local_only: true` は手元のモデルを使うことを示します。

自分の録音を使って歌声を作る場合は、[録音の準備と追加学習の手順](https://github.com/tmaeda11235/sourceform-training)を参照してください。
