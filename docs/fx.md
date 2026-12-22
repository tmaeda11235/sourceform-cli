# 曲に外部 FX をかける

[Windows 版 RC2](installation.md) では、選んだ FX を `pkg add` で導入し、曲の一部分を試聴してから全曲に適用できます。内蔵楽器だけで作曲する場合、追加のインストールは不要です。

初めてなら、[鍵盤曲にゲインをかける手順](https://github.com/tmaeda11235/sourceform-fx-sdk/blob/main/docs/fx.md)で音量を半分にしてみましょう。[SDK のリポジトリ](https://github.com/tmaeda11235/sourceform-fx-sdk)にある作例を使います。Windows x64、Rust 1.70 以上と PowerShell 7 が必要です。コマンドは SDK のフォルダーで実行してください。

- FX には実行ファイルが含まれます。入手元と内容を確認したものだけを使ってください。
- `pkg add` で導入した FX は、曲の書き出し時に隔離して実行されます。登録だけ行う場合は `--register-only` を付けます。
- 実行の撤回は、同じ FX を使うほかの曲にも反映されます。作例の手順に沿って対象を確認してください。

自作の FX や楽器に組み込むには、[Rust クレート sourceform-fx-sdk 0.1.0](https://crates.io/crates/sourceform-fx-sdk/0.1.0) を使えます。
