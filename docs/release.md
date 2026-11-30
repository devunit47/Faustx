# Windows リリース手順

1. `Cargo.toml` の `[workspace.package]` で版を上げ、`Cargo.lock` のワークスペース版も更新します。変更をコミットします。
2. そのコミットに版と一致するタグ（例 `v0.1.0`）を付け、GitHub に push します。既存タグを処理する場合は、Actions の **Windows Release** を手動実行して同じタグを入力できます。
3. ワークフローで fmt・Clippy・テストと配布物検査が通ると、自動生成ノート付きの draft Release が作成されます。既存の draft または公開済み Release がある場合は作成を中止します。添付途中で処理が失敗した場合は、既存 draft の状態を確認してください。
4. リリースノート、3 つのアセット、SHA-256 を確認してから GitHub 上で公開します。

| アセット | 内容 |
| --- | --- |
| `Faustx-v{ver}-windows-x64.zip` | `faustx-app.exe`、`faustx-mcp.exe`、両ライセンス、第三者ライセンス通知、README |
| `Faustx-v{ver}-windows-x64-symbols.zip` | 両 exe の PDB、版とコミットを記録した `build.txt` |
| `SHA256SUMS.txt` | 2 つの ZIP の SHA-256 |

アイコンと初期辞書は exe のビルドに含まれます。フォントは Windows にインストールされたものを使い、同期した辞書はユーザーのデータディレクトリに保存します。配布版は MSVC の C ランタイムを静的リンクします。

## ローカルで同じ手順を実行

Windows x64、PowerShell 7.3 以降、Rust stable の `x86_64-pc-windows-msvc` ターゲット、MSVC ビルドツールが必要です。配布元と同じ既定値を再現する場合は `owner/repo` を実際の配布先に置き換えてください。

```powershell
$env:FAUSTX_UPDATE_REPOSITORY = 'owner/repo'
$commit = git rev-parse --short=12 HEAD
pwsh -File scripts/package-release.ps1 -OutputDirectory target/dist -Version 0.1.0 -Commit $commit
Get-FileHash -Algorithm SHA256 -Path target/dist/*.zip
```

`-Version` と `-Commit` を省略すると、それぞれワークスペース版と現在の HEAD を使います。配布物のコミット表示とソースを対応させるため、配布用のビルドはコミット済みの状態で実行してください。出力先を省略すると `target/dist` です。

有効な `FAUSTX_UPDATE_REPOSITORY` はビルド時に取り込まれ、設定に `updates.repository` がなければ使われます。設定ファイルに記載したリポジトリが優先され、`null` は配布先を無効にします。環境変数を指定せずにビルドすると配布先の既定値は空です。

## ビルドパスの検査

専用の一時 target で `cargo build --release --locked` を実行します。rustc のパス置換で Cargo・Rustup・Rust sysroot・プロジェクト・ユーザープロファイル・一時ビルド先を中立なパスに変え、MSVC の exe に記録する PDB 参照をファイル名だけにします。

ZIP に入れる各ファイルを UTF-8・UTF-16LE・UTF-16BE のバイト列で走査します。ビルドユーザー名、`runneradmin`、`C:\Users\`、リポジトリなどのビルド絶対パスを検出すると、パッケージングを失敗させます。パスはスラッシュとバックスラッシュの表記を検査し、大文字小文字は区別しません。PDB 内部はこの検査の対象外で、MSVC が記録するビルド環境の情報を含み得ます。シンボル ZIP は本体 ZIP と別に管理してください。

## クラッシュ記録を関数・行に解決

1. `crash-*.txt` の先頭にある版と `commit=` を確認します。そのビルドの本体 ZIP とシンボル ZIP を同じディレクトリへ展開します。調査にはそのビルドと対になる exe と PDB を使います。
2. Windows 版の [LLVM](https://github.com/llvm/llvm-project/releases) を入手し、`llvm-symbolizer.exe` を使えるようにします。[llvm-symbolizer のオプション](https://llvm.org/docs/CommandGuide/llvm-symbolizer.html)
3. `[Native frames]` で `faustx-app.exe+0x…` を探し、`+` の後ろにあるモジュール相対オフセットを渡します。括弧内の数値はクラッシュ時の仮想アドレスです。

```powershell
llvm-symbolizer --obj=faustx-app.exe --relative-address --inlines 0x12345
```

関数名とソースの行番号を、対応コミットのソースで確認します。最適化によって複数のインラインフレームが出たり、一部のフレームで行番号が得られなかったりします。
