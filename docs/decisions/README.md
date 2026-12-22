# Sourceform CLI の設計判断

ここでは現在の製品に影響する判断と理由をまとめます。[プロジェクト憲章](../project/charter.md)は提案版です。

## 譜面と演奏を分ける

人とエージェントが同じ曲の差分を読めるよう、編集対象を Score TOML に統一します。Rust の CLI が譜面を検査し、演奏を別に書き出します。変更前後を比べるには[作曲ガイド](../composition.md)を参照してください。

## 曲を開くだけで外部コードを動かさない

外部 FX は利用者が明示的に導入したものを隔離して実行します。登録や同期だけでは実行できません。導入した対象の版や実体が一致しない場合、撤回した場合、隔離できない場合は実行を止めます。[FX の使い方](../fx.md)では導入と登録を区別しています。

## 歌声の学習と再生を分ける

曲を歌わせる人が学習環境を構築せずに済むよう、学習とモデル変換は Python、本体での推論は Rust から呼び出す構成にしています。変換と再生の食い違いを防ぐため、[Canon の版](../../src/voice/canon_revision.txt)と [Canon](../../src/voice/canon_profile.json)・[WORLD](../../src/voice/world_profile.json) の定義は本体側で管理します。モデルの利用条件は[歌声ガイド](../vocals.md)で確認できます。

## 用途に応じてソースを分ける

本体、[FX SDK](https://github.com/tmaeda11235/sourceform-fx-sdk)、[学習ツール](https://github.com/tmaeda11235/sourceform-training)、[制作スキル](https://github.com/tmaeda11235/sourceform-skills)は個別に取得・更新できます。SDK は [Cargo.toml](../../Cargo.toml) で版を、モデル変換は[配布ワークフロー](../../.github/workflows/windows.yml)で学習ツールのコミットを固定します。依存先の変更を取り込むときは、利用側で固定版を更新して動作を確認します。

## 配布物をソースから作る

Windows x64 版は対象コミットから MSI を作り、同梱物の権利表示を導入後も読めるようにします。利用者は同じ版の照合値で取得した MSI を確認できます。更新中断時には[手動の復旧手順](../installation.md)があります。[変更と出荷](../project/release-process.md)に実際の確認箇所をまとめています。
