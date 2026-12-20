# ADR 0217: macOS インストーラーの AppleDouble 除外、diskutil DMG 移行、および既定アイコン組み込み

Status: accepted-pending {"depends":["docs/adr/0189-macos-app-bundle-driver-packaging-and-gui-uninstall.md","docs/adr/0202-cross-platform-installer-and-uninstaller.md"]}

## 文脈

[ADR 0189](0189-macos-app-bundle-driver-packaging-and-gui-uninstall.md) と [ADR 0202](0202-cross-platform-installer-and-uninstaller.md) は、macOS 向けアプリバンドル `Voxid.app`、統合インストーラーパッケージ `Voxid-macos-<arch>.pkg`、および補助ディスクイメージ `Voxid-macos-<arch>.dmg` の生成手順を定めている。
しかし、macOS 27.0（Build 26A428）実機で生成スクリプトを実行し、かつ生成されたインストーラーから導入した `/Applications/Voxid.app` を検証したところ、配布品質を損なう 3 件の不具合が判明した。

第一の問題は、`scripts/macos/build-macos-pkg.sh` が生成する `.pkg` ペイロードへ多数の AppleDouble サイドカーファイル（`._*`、拡張属性やリソースフォークを別ファイルとして表現する macOS 形式）が混入する点である。
第二の問題は、`scripts/macos/build-macos-dmg.sh` が利用する `hdiutil create` に対し、macOS 27.0 が非推奨警告を出力し、`diskutil image create` への移行を求めている点である。
第三の問題は、`scripts/macos/build-app-bundle.sh` が `--icon` 未指定時にアイコンファイルを組み込まないため、インストーラー経由で配置した `/Applications/Voxid.app` のアプリアイコンが未設定になり、加えて `build-macos-pkg.sh` による事後コピーがバンドル署名を壊していた点である。

そのため本 ADR では、`build-app-bundle.sh` への既定アイコン（`assets/Voxid.icns`）および `uninstall-voxid.sh` の署名内同梱、`build-macos-pkg.sh` における AppleDouble 完全除外とペイロード検証、ならびに `build-macos-dmg.sh` における `diskutil image create from` 優先移行と後方互換フォールバックを定める。

## 調査した事項

`.worktrees/adr-proposals`（ベース `f4c20a3`）および `main`（コミット `09dc0d3`）のビルドスクリプト、CI ワークフロー、既存テスト、関連 ADR、ならびに macOS 27.0（Build 26A428）実機上のコマンド実行結果を調査し、以下の事実を確認した。
なお、`.worktrees/adr-proposals` には `main`（`09dc0d3`）で追加された `scripts/macos/build-macos-pkg.sh`、`scripts/macos/build-macos-dmg.sh`、`scripts/macos/uninstall-voxid.sh`、および `crates/voxid/tests/adr0202_installer_lifecycle.rs` がまだ含まれていないため、本 ADR におけるファイルと行番号参照（相対リンク先の `#L...` を含む）はすべて `main`（`09dc0d3`）を基準とする。

### 1. `pkgbuild` における AppleDouble（`._*`）混入のメカニズムと検証結果

macOS 27.0（Build 26A428）上で `main`（`09dc0d3`）の `scripts/macos/build-macos-pkg.sh --app /Applications/Voxid.app --out-dir ... --arch arm64` を実行し、`pkgutil --payload-files` で中身を検査した。
その結果、`Voxid-macos-arm64.pkg` のペイロードに `./._Applications`、`./Applications/Voxid.app/Contents/_CodeSignature/._CodeResources`、`./Applications/Voxid.app/Contents/MacOS/._voxid-gui`、`./Applications/Voxid.app/Contents/Resources/._uninstall-voxid.sh` など 18 件の `._*` エントリが混入していた。
さらに `pkgbuild` が生成したコンポーネントパッケージを個別に確認したところ、`VoxidHalDriver.pkg` と `VoxidDaemon.pkg` の双方にも `./._Library`、`./Library/._Application Support`、および `./Library/Application Support/voxid/pkg-markers/._driver.enabled` などの `._*` エントリが各 5 件混入していた。

一方で、ビルド中のステージングディレクトリ `stage/app-root` 配下を `find ... -name '._*'` で検索した結果は 0 件であった。
ステージング上の各ファイルと新規作成したディレクトリには、OS が付与する拡張属性（xattr）である `com.apple.provenance` が存在しており、`xattr -cr` や `xattr -d com.apple.provenance` を実行してもこの属性は削除されず 19 件すべてが残存した。
すなわち、`._*` は `cp -R` が物理ファイルとして生成したのではなく、`pkgbuild` がステージング上のファイルとディレクトリの拡張属性から内部アーカイブ生成時に自動合成していた。

続いて、`pkgbuild` 単体の環境変数やオプションで混入を抑止できるかを検証した。
しかし、`cp -R -X`、環境変数 `COPYFILE_DISABLE=1`、環境変数 `COPY_EXTENDED_ATTRIBUTES_DISABLE=1`、`pkgbuild --filter '(^|/)\._'`、および `pkgbuild --compression legacy` のいずれを指定しても、`pkgbuild` が生成する `Payload`（gzip 圧縮された `cpio` アーカイブ）と `Bom`（Bill of Materials、インストール対象ファイルの目録）には同一の `._*` エントリが残り、`VoxidApp.pkg` 内の `._*` は 18 件のままであった。
加えて、`pkgutil --expand` で展開した各コンポーネントの `Scripts` ディレクトリにも `._postinstall` が含まれていた。

これに対し、`pkgbuild` 出力後の各コンポーネントパッケージ（`VoxidApp.pkg`、`VoxidHalDriver.pkg`、`VoxidDaemon.pkg`）を `pkgutil --expand` で展開し、次の処理を行うことで `._*` を完全に除去できることを確認した。

1. `Payload` を `gzip -dc` と `cpio -idmu` で一時ディレクトリへ展開し、`find . -name '._*' -delete` で `._*` エントリのみを削除する。
2. 展開ディレクトリから `find . -print | COPYFILE_DISABLE=1 cpio -o --format odc | gzip -c` で `Payload` を再構築する。
3. 同じ展開ディレクトリから `mkbom` で `Bom` を再生成する（実機確認により、`mkbom` は `com.apple.provenance` が付与されたファイルやディレクトリに対しても `._*` エントリを生成しない）。
4. `Scripts` ディレクトリが存在する場合は `find Scripts -name '._*' -delete` を実行し、`COPYFILE_DISABLE=1 pkgutil --flatten` でコンポーネントパッケージを再構成する。

この手順で 3 つのコンポーネントパッケージを再構成した後に `productbuild` を実行したところ、最終的な `Voxid-clean.pkg` に対する `pkgutil --payload-files` および展開後 3 コンポーネントの `Bom` と `Payload` と `Scripts` のいずれにおいても `._*` が 0 件になった。
さらに、正常にアドホック署名した `Voxid.app` に対してこの再構成手順を通し、`pkgutil --expand-full` で取り出した `Voxid.app` へ `codesign --verify --deep --strict` を実行したところ、検証が成功することを確認した。

### 2. `uninstall-voxid.sh` 事後コピーによるバンドル署名破損

実機上の `/Applications/Voxid.app` に対して `codesign -vvv --deep --strict /Applications/Voxid.app` を実行したところ、`a sealed resource is missing or invalid` および `file added: /Applications/Voxid.app/Contents/Resources/uninstall-voxid.sh` のエラーで検証に失敗した。
原因を調査したところ、`main`（`09dc0d3`）の [scripts/macos/build-app-bundle.sh](../../scripts/macos/build-app-bundle.sh#L252-L282) が `Voxid.app` を内側から外側へ署名した後に、`scripts/macos/build-macos-pkg.sh:99-101` が署名済みバンドル内の `Contents/Resources/uninstall-voxid.sh` へ `cp "$SCRIPT_DIR/uninstall-voxid.sh"` でファイルを追加および上書きしていた。
この処理順では署名済みの `_CodeSignature/CodeResources` に含まれないファイルがバンドル内へ注入されるため、AppleDouble の有無にかかわらず `codesign` 検証が常に失敗する。

### 3. `build-macos-dmg.sh` における `hdiutil create` 非推奨警告と `diskutil` の互換性

macOS 27.0（Build 26A428）上で `scripts/macos/build-macos-dmg.sh --app /Applications/Voxid.app --out-dir ... --arch arm64` を実行したところ、`scripts/macos/build-macos-dmg.sh:88` の `hdiutil create` 実行時に次の警告が標準エラーへ出力された。

```text
hdiutil: WARNING: 'hdiutil create -volname -format ...' is deprecated. Please use 'diskutil image create from/blank --volumeName --format ...' instead.
```

同じ環境で `diskutil help image create from` を実行すると終了コード 0 でヘルプが表示され、`USAGE: diskutil image create from ... [--format <format>] [--volumeName <volumeName>] ... <source> <destination>`（`-f, --format` は zlib 圧縮形式の `UDZO` を含む 7 形式に対応）が確認できた。
実際に `diskutil image create from --format UDZO --volumeName "Voxid" "$STAGE_DIR" "$FINAL_DMG"` を実行したところ、警告を一切出さずに 13 MB の `.dmg` が生成され、`hdiutil verify` が `VALID` を返した。
また、生成した `.dmg` をマウントして確認した結果、`Applications -> /Applications` のシンボリックリンクと `Voxid.app` が保持され、`._*` ファイルが 0 件であることを確かめた。

一方で、GitHub Actions の `macos-latest` など旧バージョンの macOS 環境では、`diskutil image create from` サブコマンドが存在しない場合がある。
なお、現在の `scripts/macos/build-macos-dmg.sh:74` は `cp -R` のみを行い、`COPYFILE_DISABLE=1` の設定や `._*` 削除を持たないため、入力バンドル側に `._*` が含まれていた場合に `.dmg` へそのまま持ち込む余地がある。

### 4. `build-app-bundle.sh` におけるアイコン組み込み状況と正本 SVG

リポジトリの [assets/icon.svg](../../assets/icon.svg#L1-L11) には、64x64 viewBox で `#090D16` の角丸背景上に `#F472B6` から `#818CF8` を経て `#38BDF8` へ至るグラデーションロゴを描いたベクターアイコンが既に存在する。
また、macOS 環境には `/usr/bin/qlmanage`、`/usr/bin/sips`、および `/usr/bin/iconutil` が標準搭載されている。
実際に `qlmanage -t -s 1024`、`sips -z`（`16, 32, 128, 256, 512` ポイントおよび各 `@2x` の 10 種サイズ：`16x16`、`32x32`、`64x64`、`128x128`、`256x256`、`512x512`、`1024x1024` px）、および `iconutil -c icns` を順に実行したところ、`assets/icon.svg` から 404,152 バイトの `Voxid.icns` を生成できた。

しかし、`main`（`09dc0d3`）の [scripts/macos/build-app-bundle.sh](../../scripts/macos/build-app-bundle.sh#L15-L250) では、`--icon`（または環境変数 `VOXID_MACOS_ICON`）も出力先の既存 `Voxid.icns`（`build-app-bundle.sh:192-196`）も存在しない場合、`HAS_ICON=0` のまま `Contents/Info.plist` に `CFBundleIconFile` を書き込まない。
この挙動は [ADR 0189](0189-macos-app-bundle-driver-packaging-and-gui-uninstall.md)（`66` 行目）の「`--icon` 未指定時は `CFBundleIconFile` を付けずにランタイムの Dock アイコン描画を継続利用する」という決定に基づくものであったが、Finder や `/Applications/` 上ではバンドルアイコンが未設定に見える原因になっている。

### 5. CI ワークフローと既存テストとの整合

[.github/workflows/release-and-nightly.yml](../../.github/workflows/release-and-nightly.yml#L78-L100) は `aarch64-apple-darwin`（`macos-latest`）ジョブ上で `build-app-bundle.sh`、`ditto` による `.zip` 圧縮、`build-macos-pkg.sh`、`build-macos-dmg.sh`、および `uninstall-voxid.sh --dry-run` を順に実行している。
一方、[.github/workflows/ci.yml](../../.github/workflows/ci.yml#L117-L120) の Linux ジョブは `sh -n scripts/macos/*.sh` の構文検査のみを行い、macOS 実ランナー上での `.pkg` ペイロード検査や `.dmg` 検証は含まれていない。
また、`crates/voxid/tests/adr0202_installer_lifecycle.rs:1-514` は設定パス解決や削除計画など Rust ライブラリの単体と結合ロジックを検証しており、macOS シェルスクリプトの生成物は対象としていない。

## 実装すること

### 1. `build-app-bundle.sh` への既定アイコン組み込みと `uninstall-voxid.sh` の署名内同梱

`assets/icon.svg` をデザインの正本とし、そこから生成した `assets/Voxid.icns` をリポジトリへ配置する。
同時に、再生成手順を固定するための補助スクリプト `scripts/macos/generate-icns.sh` を追加し、ソースアイコン（`assets/icon.svg`）が更新された際に `qlmanage -t -s 1024` と `sips -z` で `16, 32, 128, 256, 512` ポイントおよび各 `@2x` の 10 種サイズ（`icon_16x16.png`、`icon_16x16@2x.png`、`icon_32x32.png`、`icon_32x32@2x.png`、`icon_128x128.png`、`icon_128x128@2x.png`、`icon_256x256.png`、`icon_256x256@2x.png`、`icon_512x512.png`、`icon_512x512@2x.png`）を `.iconset` に生成して `iconutil -c icns` で `assets/Voxid.icns` を再生成できるようにする。

続いて、[scripts/macos/build-app-bundle.sh](../../scripts/macos/build-app-bundle.sh#L15-L250) を次のとおり改める。

1. アイコンパスの解決優先順を `--icon` > `VOXID_MACOS_ICON` > `$REPO_ROOT/assets/Voxid.icns` とし、参照先のアイコンファイルが存在しない場合はエラー終了（終了コード `1`）する。
   あわせて、`build-app-bundle.sh:192-196` に存在した出力先バンドル内（`$FINAL_DIR/Contents/Resources/Voxid.icns`）の既存 `.icns` 流用分岐は廃止する。
2. ステージング時に `Contents/Resources/Voxid.icns`（権限 `0644`）を必ず配置し、`Contents/Info.plist` に `<key>CFBundleIconFile</key>` と `<string>Voxid.icns</string>` を出力する。
3. `$SCRIPT_DIR/uninstall-voxid.sh` が存在する場合は、署名（`sign_target`）の前に `$STAGING_DIR/Contents/Resources/uninstall-voxid.sh`（権限 `0755`）へコピーし、`codesign` のシール対象へ含める。
4. `COPYFILE_DISABLE=1` と `COPY_EXTENDED_ATTRIBUTES_DISABLE=1` を export し、ステージング完了時および署名前に `find "$STAGING_DIR" -name '._*' -delete` を実行して不要な AppleDouble ファイルを排除する。

この変更により、`--icon` 省略時も `CFBundleIconFile` と `Voxid.icns` を含む署名済み `Voxid.app` が生成され、[ADR 0189](0189-macos-app-bundle-driver-packaging-and-gui-uninstall.md)（`66` 行目）の「`--icon` 未指定時は `CFBundleIconFile` を付けない」とする決定を本 ADR で置換する。

### 2. `build-macos-pkg.sh` における AppleDouble 完全除外、署名保持、および自己検証

`scripts/macos/build-macos-pkg.sh` の先頭で `export COPYFILE_DISABLE=1` および `export COPY_EXTENDED_ATTRIBUTES_DISABLE=1` を設定する。
ステージング時には `uname -s` が `Darwin` のときのみ `-X` を付与して（`cp -R -X`、非 `Darwin` 環境では `cp -R`）`$APP_BUNDLE` を `$APP_ROOT/Applications/Voxid.app` へコピーし、`APP_ROOT`、`DRIVER_ROOT`、および `DAEMON_ROOT` に対して `find ... -name '._*' -delete` を実行する。

また、署名済み `Voxid.app` の破壊を防ぐため、`build-macos-pkg.sh` における `uninstall-voxid.sh` の無条件上書きコピーを廃止する。
`$APP_ROOT/Applications/Voxid.app/Contents/Resources/uninstall-voxid.sh` が既に存在する場合は上書きせずそのまま保持し（`build-app-bundle.sh` が署名内に同梱したファイルを壊さない）、未同梱のカスタムバンドルが `--app` に渡された場合のみコピーしてフォールバックする。

さらに、`pkgbuild` が `com.apple.provenance` 等から `._*` を自動生成する問題を根本解消するため、コンポーネントパッケージ（`VoxidApp.pkg`、`VoxidHalDriver.pkg`、`VoxidDaemon.pkg`）を生成する 3 箇所の `pkgbuild` 呼び出しすべてに `--compression legacy` を必須化した上で、生成直後に共通ヘルパ関数で以下の清浄化と再構成を実行する。
なお、macOS 標準の `mkbom` には所有者指定オプション（`-u` / `-g`）が存在せず、`bsdcpio` の `-o --format odc` にも所有者固定オプションが存在しないため、実機 `installer` の展開権限互換性を保つ `0/0`（`root:wheel`）正規化を併せて行う。

1. `pkgutil --expand` でコンポーネントパッケージを一時ディレクトリへ展開する。
2. 展開した `Payload`（`--compression legacy` により常に `gzip` 圧縮 `odc` 形式）を `gzip -dc` と `cpio -idmu` で一時ペイロードディレクトリへ展開し、`find . -name '._*' -delete` を実行した上で、`find . -print | COPYFILE_DISABLE=1 cpio -o --format odc` の出力を `python3` 標準ライブラリのインラインフィルタに通して 76 バイト ASCII `odc` ヘッダの `c_uid`（24..30）と `c_gid`（30..36）を `000000000000` へ正規化し、`gzip -c` で `Payload` を再生成する。
3. 同じ一時ペイロードディレクトリから `mkbom "$pay_dir" "$tmp_bom"` で一時 `Bom` を作成し、`lsbom "$tmp_bom" | awk -F'\t' 'BEGIN{OFS="\t"} {$3="0/0"; print}'` を `mkbom -i` へ渡して全エントリ所有者を `0/0` に揃えた最終 `Bom` を再生成する。その上で `PackageInfo` の `numberOfFiles` 属性を再生成後のエントリ数（`lsbom -p f` の行数）に合わせる。
4. 展開ディレクトリに `Scripts` が存在する場合は `find "$exp_dir/Scripts" -name '._*' -delete` を実行する。
5. `COPYFILE_DISABLE=1 pkgutil --flatten` でコンポーネントパッケージを再構成し、一時ディレクトリを `trap` で確実に削除する。

最後に、`productbuild`（および指定時の `productsign`）完了後の `$FINAL_PKG` に対して自己検証を実行する。
具体的には、`pkgutil --payload-files "$FINAL_PKG"` に `Voxid.icns`（`Contents/Resources/Voxid.icns`）が含まれ、かつ `pkgutil --payload-files "$FINAL_PKG"` および展開した全コンポーネントの `Bom` と `Payload` と `Scripts` に `._*`（正規表現 `(^|/)\._`）が 0 件であることを検査し、1 件でも検出された場合は非ゼロ（終了コード `1`）で失敗させる。

### 3. `build-macos-dmg.sh` の `diskutil` 優先移行と AppleDouble 除外

`scripts/macos/build-macos-dmg.sh` の先頭で `export COPYFILE_DISABLE=1` および `export COPY_EXTENDED_ATTRIBUTES_DISABLE=1` を設定し、`uname -s` が `Darwin` のときのみ `-X` を付与して（`cp -R -X`、非 `Darwin` 環境では `cp -R`）`$APP_BUNDLE` を `$STAGE_DIR/Voxid.app` へコピーした後に `find "$STAGE_DIR" -name '._*' -delete` を行ってステージング領域から `._*` を除去する。

ディスクイメージ生成コマンドは `POSIX sh` 互換の能力判定で切り替え、次の優先順で実行する。

1. `command -v diskutil >/dev/null 2>&1 && diskutil help image create from >/dev/null 2>&1` が成功する macOS 環境（macOS 27.0 等）では、`diskutil image create from --format UDZO --volumeName "$VOLNAME" "$STAGE_DIR" "$FINAL_DMG"` を実行する。
2. 上記が利用できない旧バージョンの macOS 環境（GitHub Actions の `macos-latest` 旧ランナー等）では、`command -v hdiutil >/dev/null 2>&1` を確認した上で従来の `hdiutil create -volname "$VOLNAME" -srcfolder "$STAGE_DIR" -ov -format UDZO "$FINAL_DMG"` へフォールバックする。
3. どちらのコマンドも利用できない場合はエラーメッセージを標準エラー出力へ出して終了コード `1` で終了する。

### 4. CI 検証、仕様書更新、および既存 ADR のステータス遷移

[.github/workflows/release-and-nightly.yml](../../.github/workflows/release-and-nightly.yml#L78-L100) の `aarch64-apple-darwin` ジョブにおいて、`build-app-bundle.sh`、`build-macos-pkg.sh`、および `build-macos-dmg.sh` の実行後に次の検証ステップを追加する。

1. `build-app-bundle.sh` が出力した `Voxid.app` について、`Contents/Resources/Voxid.icns` と `CFBundleIconFile` の存在、および `codesign --verify --deep --strict` の通過を検証する。
2. `build-macos-pkg.sh` が出力した `Voxid-macos-aarch64.pkg` について、`pkgutil --payload-files` に `Voxid.icns` が含まれ、`._*` が 0 件であること、さらに `pkgutil --expand-full` で取り出した `Voxid.app` の `codesign --verify --deep --strict` が通ることを検証する。
3. `build-macos-dmg.sh` が出力した `Voxid-macos-aarch64.dmg` について、生成コマンドが `diskutil image create from` 対応環境で非推奨警告を出さないこと、およびマウントしたボリューム内に `Voxid.app` と `/Applications` シンボリックリンクがあり `._*` が 0 件であることを検証する。

あわせて、[docs/specifications.md](../../docs/specifications.md)（`main` `09dc0d3` 基準）の次の 2 箇所を更新し、本 ADR へのリンクを添える。

1. `docs/specifications.md:29`（`build-app-bundle.sh` の行）に `assets/Voxid.icns` 既定同梱および `uninstall-voxid.sh` 署名内同梱と本 ADR へのリンクを追記し、あわせて `scripts/macos/generate-icns.sh` の項目を追加する。
2. `docs/specifications.md:588`（パッケージングスクリプトの段落）に `build-macos-pkg.sh` の `--compression legacy`・AppleDouble 除外・署名保持・自己検証と `build-macos-dmg.sh` の `diskutil image create from` 優先移行（`hdiutil` フォールバック維持）および本 ADR へのリンクを追記する。

さらに、本 ADR が採択された際は既存 ADR のステータスを次の表に従って更新する（現ステータスはいずれも `main` `09dc0d3` の実ファイル確認値であり、`0202` の既存 `depends` 配列は保持する）。

#### 既存 ADR の `superseded` 予定一覧

| 対象 ADR | 現ステータス（`main` `09dc0d3`） | 遷移先ステータス | `part` | `kind` | 修正先（`by`） |
| --- | --- | --- | --- | --- | --- |
| [ADR 0189](0189-macos-app-bundle-driver-packaging-and-gui-uninstall.md) | `accepted-pending` | `superseded-pending` | `"build-app-bundle.sh の既定アイコン"` | `"replace"` | `docs/adr/0217-macos-installer-appledouble-exclusion-and-diskutil-dmg.md` |
| [ADR 0202](0202-cross-platform-installer-and-uninstaller.md) | `accepted-pending` | `superseded-pending` | `"macOS パッケージング（.pkg AppleDouble 除外、署名保持、diskutil DMG 移行）"` | `"supplement"` | `docs/adr/0217-macos-installer-appledouble-exclusion-and-diskutil-dmg.md` |

## 実装しないこと

- Windows（`VoxidSetup.msi`）および Linux（`.deb` / `.rpm` / `.tar.gz`）のパッケージングスクリプトとアイコン配置の変更。
- [ADR 0202](0202-cross-platform-installer-and-uninstaller.md) が定めた `.pkg` 製品 ID（`com.github.tett23.voxid.pkg`）、コンポーネント構成（`app`、`driver`、`daemon`）、および `postinstall` と `uninstall-voxid.sh` のランタイム動作仕様の変更。
- Rust クレート（`voxid`、`voxid-cli`、`voxid-gui`、`voxid-hal-driver`）のランタイム Dock アイコン描画ロジックおよびインストーラーロジックの改修。
- `.github/workflows/ci.yml` への有償または長時間の `macos-latest` フルビルドジョブの新規追加（macOS 成果物の検証は既存の `release-and-nightly.yml` 上に集約し、`ci.yml` は既存の `sh -n scripts/macos/*.sh` 構文検査を拡張するにとどめる）。

## CLI の呼び出しとヘルプ

既存スクリプト 3 本（`build-app-bundle.sh`、`build-macos-pkg.sh`、`build-macos-dmg.sh`）のコマンドラインオプション体系および usage 出力は変更しない。
ただし、`build-app-bundle.sh` の `--icon`（および `VOXID_MACOS_ICON`）未指定時の既定値が「アイコンなし」から `assets/Voxid.icns` へ変更される点のみ振る舞いを改める。

新たに導入する `scripts/macos/generate-icns.sh` の呼び出し構文とヘルプは次のとおりとする。

```text
scripts/macos/generate-icns.sh [--input <SVG>] [--output <ICNS>]
```

`scripts/macos/generate-icns.sh --help` の出力文面は次のとおりとする。

```text
Usage: generate-icns.sh [--input <SVG>] [--output <ICNS>]
```

- 既定値: `--input` は `assets/icon.svg`、`--output` は `assets/Voxid.icns` とする。
- 終了コード: 成功および `-h` / `--help` は `0`、未知のオプションまたは引数不足は `2`、入力 SVG の欠落または必須ツール（`qlmanage`、`sips`、`iconutil`）の欠落または変換失敗は `1` とする。

## 不変条件

- `I1`: `build-app-bundle.sh` は、`--icon` 省略時および指定時のいずれにおいても `Voxid.app/Contents/Resources/Voxid.icns` と `Contents/Resources/uninstall-voxid.sh` を署名前に配置し、`Contents/Info.plist` に `CFBundleIconFile = Voxid.icns` を含めた上で `codesign --verify --deep --strict` を満たす。
- `I2`: `build-macos-pkg.sh` が生成する `Voxid-macos-<arch>.pkg` は、全コンポーネント（`VoxidApp.pkg`、`VoxidHalDriver.pkg`、`VoxidDaemon.pkg`）の `Bom`、`Payload`、`Scripts`、および `pkgutil --payload-files` のいずれにおいても `._*`（`(^|/)\._` に一致する AppleDouble エントリ）を 0 件に保つ。
- `I3`: `build-macos-pkg.sh` は、入力 `Voxid.app` に既に `Contents/Resources/uninstall-voxid.sh` が含まれている場合にバンドル内容を改変せず、`.pkg` を `pkgutil --expand-full` で展開した `Voxid.app` に対しても `codesign --verify --deep --strict` の成功を保持する。
- `I4`: `build-macos-pkg.sh` が生成する `Voxid-macos-<arch>.pkg` のペイロードは、`./Applications/Voxid.app/Contents/Resources/Voxid.icns` を必ず含む。
- `I5`: `build-macos-dmg.sh` は、`diskutil help image create from` が成功する環境では `diskutil image create from` を用いて `hdiutil` 非推奨警告を 0 件に抑えつつ `Voxid.app` と `/Applications` シンボリックリンクを含む検証可能な `.dmg`（`._*` は 0 件）を生成し、利用不可の環境では `hdiutil create` へフォールバックする。

境界となる入力に対する期待と不変条件の対応は次のとおりとする。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| `--icon` 未指定で `build-app-bundle.sh` を実行する | `assets/Voxid.icns` が同梱され、`Info.plist` に `CFBundleIconFile` が記載され、`codesign --verify --deep --strict` が通る | `I1` |
| 存在するカスタムアイコンを `--icon <PATH>` で指定して `build-app-bundle.sh` を実行する | 指定した `.icns` が既定アイコンおよび `VOXID_MACOS_ICON` に優先して `Contents/Resources/Voxid.icns` へ同梱され、`CFBundleIconFile` が記載され、`codesign --verify --deep --strict` が通る | `I1` |
| 存在しないパスを `--icon /missing.icns` で指定する | 終了コード `1` で失敗し、不完全な `Voxid.app` を配置しない | `I1` |
| `com.apple.provenance` 等の拡張属性が付いた `/Applications/Voxid.app` を入力に `build-macos-pkg.sh` を実行する | `.pkg` 内の全コンポーネント `Bom`、`Payload`、`Scripts` で `._*` が 0 件になり、`Voxid.icns` が含まれ、展開後 `codesign` 検証が通る | `I2, I3, I4` |
| ステージング内に人為的に `._dummy` ファイルを置いた入力で `build-macos-pkg.sh` および `build-macos-dmg.sh` を実行する | 両成果物から `._dummy` が除外され、実ファイルおよび署名属性は損なわれない | `I2, I5` |
| `diskutil help image create from` が成功する macOS 27.0 環境で `build-macos-dmg.sh` を実行する | 標準出力と標準エラーに `hdiutil: WARNING:` が出力されず、`hdiutil verify` が `VALID` を返し、内部の `._*` が 0 件である | `I5` |
| `diskutil help image create from` が失敗する旧 macOS 環境（またはモック環境）で `build-macos-dmg.sh` を実行する | `hdiutil create` へフォールバックし、終了コード `0` で有効な `.dmg` を生成する | `I5` |

## 受けいれ条件

- `A1`: `assets/Voxid.icns` と `scripts/macos/generate-icns.sh`（成功および `--help` で終了コード `0`、不正オプションや引数不足で `2`、入力または必須ツール欠落で `1`）が追加され、`scripts/macos/build-app-bundle.sh`、`scripts/macos/build-macos-pkg.sh`、および `scripts/macos/build-macos-dmg.sh` が `POSIX sh`（BSD `sh`/`sed`/`grep`）互換で実装され、`sh -n scripts/macos/*.sh` およびスクリプト契約テスト（`adr0217_*`）が CI で `0 skipped` で通過すること。
- `A2`: macOS 環境で `build-macos-pkg.sh` を実行して生成した `.pkg` に対し、`pkgutil --payload-files` および展開コンポーネント検査で `._*` が 0 件、`Voxid.icns` が存在、かつ `pkgutil --expand-full` 後の `Voxid.app` で `codesign --verify --deep --strict` が終了コード 0 で通過すること。
- `A3`: `diskutil image create from` 利用可能環境（macOS 27.0 実機を含む）で `build-macos-dmg.sh` を実行した際に非推奨警告が出ず、`hdiutil verify` が成功し、マウント時の `._*` が 0 件であること、ならびに旧 macOS 環境（`macos-latest` CI）でもフォールバック経路で `.dmg` 生成が成功すること。
- `A4`（手動実機確認ゲート）: macOS 27.0 実機上で生成した `.pkg` および `.dmg` から導入した `/Applications/Voxid.app` について、Finder、Dock、および `/Applications` 一覧で Voxid アイコンが表示され、`codesign --verify --deep --strict /Applications/Voxid.app` が成功することをメンテナーが確認すること。

## テスト設計

テスト関数名および検査項目名は `adr` スキルの規則に従い `adr0217_i<番号>_...` および `adr0217_a<番号>_...` とする。

- `crates/voxid/tests/adr0217_macos_installer_packaging.rs`（または既存 `adr0202_installer_lifecycle.rs` と並ぶ新規統合テスト、全 OS で実行可能なスクリプト静的およびモック検証、macOS 固有実コマンド検証は `#[cfg(target_os = "macos")]` で分離しつつスキップ 0 件で運用）:
  - `adr0217_a1_generate_icns_cli_contract`: `scripts/macos/generate-icns.sh` に対して、`PATH` 先頭へモック `qlmanage`/`sips`/`iconutil` を配置した環境で正常実行と `--help` が終了コード `0`、未知オプションや引数不足が `2`、入力 SVG 欠落または必須ツール欠落が `1` を返すこと、および 10 種サイズ（`16, 32, 128, 256, 512` ポイントと各 `@2x`）の変換が呼ばれることを検証する。
  - `adr0217_i1_a1_app_bundle_script_bundles_default_icon_and_uninstaller_before_signing`: `build-app-bundle.sh` が `--icon` > `VOXID_MACOS_ICON` > `$REPO_ROOT/assets/Voxid.icns` の優先順でアイコンを解決し、出力先既存 `.icns` 流用分岐を持たず、`CFBundleIconFile` と `uninstall-voxid.sh` を `codesign` 前に配置する構造、ならびに `assets/Voxid.icns` の実在（マジックバイト `icns`）を検証する。
  - `adr0217_i2_i3_i4_a1_pkg_script_strips_appledouble_and_preserves_signature`: `build-macos-pkg.sh` が `COPYFILE_DISABLE=1`、`uname -s` が `Darwin` のときのみ `-X` を付与する `cp -R` 分岐、`pkgbuild --compression legacy`、コンポーネント再パック（`Payload` の `odc` ヘッダ `uid`/`gid` `000000` 正規化、`mkbom -i` による `Bom` `0/0` 正規化、`Scripts` からの `._*` 除去）、`uninstall-voxid.sh` 既存保持、および `pkgutil --payload-files` 自己検証を備えること、さらにモック `pkgbuild`/`pkgutil`/`mkbom`/`lsbom`/`productbuild` を `PATH` 先頭へ置いて全 OS で実行し `._*` 残存時に非ゼロ終了することを検証する。
  - `adr0217_i5_a1_dmg_script_prefers_diskutil_and_falls_back_to_hdiutil`: `PATH` 先頭にモック `diskutil` とモック `hdiutil` を配置し、`diskutil help image create from` 成功時は `diskutil image create from --format UDZO --volumeName` が呼ばれて `hdiutil` が呼ばれないこと、同ヘルプ失敗時は `hdiutil create` へフォールバックすること、およびステージングの `._*` が削除されることを検証する。
  - `adr0217_i1_i2_i3_i4_i5_a2_a3_macos_live_pkg_and_dmg_verification`（`#[cfg(target_os = "macos")]`）: macOS ランナーおよび実機上でダミー署名済みバンドルまたはビルド済み `Voxid.app` に対して `build-app-bundle.sh --skip-build`、`build-macos-pkg.sh`、および `build-macos-dmg.sh` を実行し、`.pkg` 内の `._*` 0 件、`Voxid.icns` 含有、展開後 `codesign --verify --deep --strict` 成功、ならびに `.dmg` 作成時の警告ゼロ（`diskutil` 環境）とマウント内 `._*` 0 件を検証する（マウントと解除の検証も `diskutil image attach` / `diskutil eject` を優先し非推奨警告を避ける）。
- `.github/workflows/release-and-nightly.yml`（`aarch64-apple-darwin` ジョブ）:
  - 既存の `.pkg` / `.dmg` 生成ステップ直後に、`adr0217_a2_a3` 相当の `pkgutil --payload-files` 検査、展開後 `codesign` 検査、および `.dmg` 内容検査を追加する。
- 手動実機確認（`A4`）:
  1. macOS 27.0（Build 26A428）で `build-app-bundle.sh`、`build-macos-pkg.sh`、および `build-macos-dmg.sh` を実行し、`build-macos-dmg.sh` の出力に `hdiutil: WARNING:` が含まれないことを確認する。
  2. 生成した `Voxid-macos-<arch>.pkg` を導入（または `Voxid-macos-<arch>.dmg` からコピー）し、Finder の `/Applications` と Dock で Voxid アイコンが表示され、`codesign --verify --deep --strict /Applications/Voxid.app` が終了コード 0 で通ることを確認する。

## トレードオフ

- **`assets/Voxid.icns` をリポジトリへ同梱する方式とビルド時動的生成の比較**:
  `build-app-bundle.sh` の実行ごとに `qlmanage -t -s 1024` から `.icns` を動的生成すればバイナリファイルをリポジトリに持たずに済むが、`qlmanage` は QuickLook サブシステムに依存するためヘッドレス CI 環境で不安定になるリスクと、実行環境ごとの出力差異が生じる懸念がある。
  本 ADR では `assets/icon.svg` を正本としつつ、そこから `generate-icns.sh` で生成した `assets/Voxid.icns` をリポジトリへ配置して既定参照する方式を選び、ビルドの決定論性と CI 安定性を優先する。
- **`pkgbuild` のコンポーネント再パックと代替手段の比較**:
  `pkgbuild` 単体のフラグや `COPYFILE_DISABLE=1` で `._*` を抑止できれば最小の変更で済むが、macOS 27.0 実機検証では `com.apple.provenance` 等の拡張属性に対して `pkgbuild` が `._*` を必ず生成し、環境変数や `--filter` でも止められなかった。
  展開、除去、再圧縮、および `mkbom` 再生成を行う手順はスクリプトの行数を増やすものの、OS が強制付与する拡張属性に左右されず `._*` を確実に 0 件へ保証できるためこの方式を採用する。
- **`uninstall-voxid.sh` を `build-app-bundle.sh` へ寄せる判断**:
  `build-macos-pkg.sh` が後から `Voxid.app` 内にファイルを差し込む現行方式では、`build-app-bundle.sh` が付けた署名（Developer ID 署名を含む）を必ず壊す。
  `build-app-bundle.sh` 側で署名前に `uninstall-voxid.sh` を同梱する方式へ移すことで、署名と公証の一貫性を保ちつつ、`.dmg` 経由で配布する `Voxid.app` にも同じアンインストーラースクリプトを同梱できる利点を得る。

## 参考文献

- [ADR 0189: macOS .app バンドルパッケージング、GUI ドライバ更新および削除、および sudo 案内除去](0189-macos-app-bundle-driver-packaging-and-gui-uninstall.md)
- [ADR 0202: クロスプラットフォームの統合インストーラーおよびアンインストーラー設計](0202-cross-platform-installer-and-uninstaller.md)
- [assets/icon.svg](../../assets/icon.svg)
- [scripts/macos/build-app-bundle.sh](../../scripts/macos/build-app-bundle.sh)
- [.github/workflows/release-and-nightly.yml](../../.github/workflows/release-and-nightly.yml)
- [.github/workflows/ci.yml](../../.github/workflows/ci.yml)
- [docs/specifications.md](../../docs/specifications.md)
