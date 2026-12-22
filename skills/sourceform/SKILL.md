---
name: sourceform
description: Sourceform CLI（daw）で Score TOML の曲を作る、指定箇所の音符・音色・ミックスを直す、変更範囲を確かめて WAV や MIDI に書き出す依頼に使う。
---

# Sourceform で曲を作る

利用者が指定した曲フォルダーで作業する。PowerShell の `$daw` に確認済みの `daw.exe` のフルパスを入れ、`& $daw --help` で利用できる操作を確認する。実行できない場合は編集案と手元での確認手順を渡し、未実行と明示する。

## 新曲と再開

- 新曲には未使用のファイル名を選ぶ。`& $daw score generate generator.keys .\song.toml` で 2 小節の鍵盤曲を作り、依頼に合わせて編集する。
- 再開時は採用版の TOML と参照素材を確認し、`& $daw score inspect .\song.toml --summary` で構成を読む。曲を再生成しない。元の版を残し、相対参照を保った作業用コピーを編集する。
- `project.order` が演奏順、`sections` の `parts` がトラックとパターンの対応。`& $daw score refs .\song.toml --pattern answer` などで使われる場所を調べる。繰り返しの一部だけなら共有定義を複製し、対象の割り当てを分ける。

## 音を決める

`step = 0.5` なら 4 拍の 1 小節に 8 マス。`keys` と `bass` は `notes = "C3 E3 G3 - . B3 G3 -"` のように音名、延長、休符を書く。`kick` と `hat` は打点 `x` と休符 `.` を使う。奏法の強弱はパターンの `velocity`、トラック全体の音量は `db`、楽器は `voice` で調整する。

## 確認して渡す

次は 1 回目の B で Keys だけを直す例。ファイル名、範囲、形式は依頼に合わせる。

```powershell
& $daw score check .\take2.toml
& $daw score preview .\take2.toml --section B
& $daw score compare .\take2.toml --baseline .\song.toml --allow-section B --occurrence 1 --allow-track Keys
& $daw score build .\take2.toml --format both
```

エラーは原因を直してから次へ進む。範囲指定時は `scope.passed` を確認し、`audio.changed` と譜面差分を照合する。全曲の変更には範囲オプションを外す。依頼に応じて `--format wav` または `--format midi` を選べる。表示された出力先の実在するファイル、続きに使う譜面、変更点と確認できた範囲を伝える。未試聴なら聴感を断定しない。

このスキルは本体と同じ AGPL-3.0-or-later で利用できる。
