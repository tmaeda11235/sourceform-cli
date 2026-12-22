# Windows x64 にインストールする

## RC2 を入手して照合する

[公式リリース v0.1.3-rc.2](https://github.com/tmaeda11235/sourceform-cli/releases/tag/v0.1.3-rc.2) の **Assets** から次の 2 件を同じ空フォルダーに保存します。

- [Sourceform-CLI-x64.msi](https://github.com/tmaeda11235/sourceform-cli/releases/download/v0.1.3-rc.2/Sourceform-CLI-x64.msi)
- [SHA256SUMS.txt](https://github.com/tmaeda11235/sourceform-cli/releases/download/v0.1.3-rc.2/SHA256SUMS.txt)

RC2 は未署名のプレリリースです。配布元と版を確認してください。ダウンロード先で PowerShell を開き、MSI の SHA-256 を同じリリースの照合ファイルと比較します。

```powershell
$hash = (Get-FileHash -Algorithm SHA256 .\Sourceform-CLI-x64.msi -ErrorAction Stop).Hash
$expected = (Get-Content .\SHA256SUMS.txt -Raw -ErrorAction Stop).TrimEnd()
if ($expected -ne "$hash  Sourceform-CLI-x64.msi") { throw '照合値が一致しません。' }
$hash
```

RC2 の SHA-256 は `b4f8e83fa02268aea99985207ac3efef5e7f7d4831a0aef343f06e981d479bb6` です。大文字と小文字は区別しません。**エラー、値の不一致、ファイルの不足、取り下げがあれば導入を止めてください。**

## 導入して起動する

更新する場合は元の MSI と照合値、曲の控えを別の場所に保管してください。照合できた MSI を開いて **Install** を押します。現在のユーザーだけにインストールされます。**Add the installation folder to my user PATH** は任意です。

新しい PowerShell で次を実行します。

```powershell
$daw = Join-Path $env:LOCALAPPDATA 'Programs\Headless DAW\daw.exe'
& $daw --version
```

`daw 0.1.0` と表示されたら、[最初の鍵盤曲](../README.md)へ進みます。MSI の版と CLI の版は異なります。導入先の `LICENSES.txt` に同梱物の権利表示があります。

## コマンドが見つからないとき

PATH への追加を選ぶと、導入先がユーザー PATH の末尾に追加されます。同じ場所は重複して追加されません。先にある別の `daw` が優先されることがあります。

`Get-Command daw -All -ErrorAction SilentlyContinue` で何も表示されない場合や、別のコマンドが先に表示された場合も、上のフルパスから起動できます。`Test-Path -LiteralPath $daw` が `False` ならインストール先を確認してください。

## 更新に失敗したとき・削除するとき

Windows の「設定」→「アプリ」→「インストールされているアプリ」で Sourceform CLI を確認します。更新の中断後に登録が消えていたら、取り下げられていない元の版を再度照合し、再インストールしてください。登録が残っていて起動できないときは別の版を重ねて入れず、表示された版とエラーを控えてください。

削除する場合もこの画面でアンインストールします。PATH はインストーラーが追加したと確認できる項目だけが削除され、元からある項目や後で追加した別の項目は残ります。
