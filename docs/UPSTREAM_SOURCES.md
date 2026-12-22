# 內附上游來源

本專案直接附帶建置 APK、Dex、Rust 所需的上游來源與依賴。Clone 或解壓完整專案後，依 [建置指南](../BUILDING.md) 執行 `./build.ps1`，不需要另外下載上游包、還原或上傳 Release 附件。

## 包含內容

- `rust/vendor/`：Rust 固定依賴及授權。
- `webview/third_party/`、`dex/third_party/`：APK／Dex 的第三方建置依賴。
- `third_party/opencc-phrases/`、`third_party/ui/`：簡繁轉換詞組及介面相關來源。
- [Android Samba](../third_party/samba/README.md) 包含完整來源封存檔、Android 建置工具和補丁。
- `compat/`：原生相容性來源。
- 對應建置腳本、修補檔、授權與來源紀錄一併保留。

## 排除內容

建置時沿用 `tools/zstd`、`tools/smbclient` 和 `tools/tar`。根目錄建置不會重新編譯這三項工具。zstd 與 tar 的來源樹另行管理。版本與授權資訊見授權索引。

## 完整性與打包

`source-package.json` 列出全部隨附來源；`upstream-sources.json` 核對隨附上游的逐檔 SHA-256。歷史檔名 `restore_upstream.py` 現在只作本機完整性檢查，不下載、不解壓。

執行 `./package_source.ps1` 預設包含全部隨附上游來源。純源碼包不包含 `tools/` 執行檔；提交 GitHub 請使用完整專案包。SDK、NDK、JDK、Rust 工具鏈與 Gradle 平台依賴仍須按建置指南準備，首次建置可能連網。

## Android smbclient 對應源碼

v1683 直接在 [third_party/samba](../third_party/samba/README.md) 提供 Samba 4.26.0pre1 的原始碼與相依來源。基準提交為 `90457660b180e435e95dd0a1f46c6aa63b50af50`。請從完整的 Git 工作樹依重建說明執行，無須另找 Release 附件。

- [完整差異](../third_party/samba/speedbackup-samba.patch) 涵蓋 36 個變更檔，包含 Android 相容、發布服務、串流、診斷輸出與具名登入保護。[清單](../third_party/samba/tools/samba_android/patch-manifest.json) 另核對一個內容未變的標頭檔。
- [登入差異](../third_party/samba/auth.patch) 是完整差異的一部分。具名登入拒絕 Guest、Null 及匿名降級，只有兩欄皆空才要求匿名。
- [舊版輸出補丁](../ci/patch_smbclient_output.py) 只處理例行訊息，已整合進此版腳本。`source3/client/client.c` 套用後的 SHA-256 為 `1f3c600663bda073f210ca842e42fde739135a2807ea9b61f53c7e7744a705af`。使用 `-d 2` 可查看例行訊息。

建置腳本會自動套用修改。手動核對完整差異時請使用另一份乾淨的上游來源，避免重複套用。
