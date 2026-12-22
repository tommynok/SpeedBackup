# 常見問題與診斷

[返回首頁](../README.md) · [使用指南](USER_GUIDE.md) · [設定參考](CONFIGURATION.md) · [常見問題](FAQ.md) · [架構說明](ARCHITECTURE.md)

## 日誌與 debug

日常請在 App 的「執行日誌」查看工作狀態及回看歷史，不需要開啟終端追蹤輸出。本地備份／恢復入口旁不再建立 `log/` 或相容鏡像；既有舊日誌保留供使用者自行處理。

完整診斷資料集中打包到：

```text
/data/.speedbackup/debug/speed_debug_session_<工作階段識別碼>.tar
```

排查問題時，請優先提供 speed_debug tar。裡面通常包含：

- `session_index.json` 的 `operations` 依作業列出時間、作業類型、結果與首個已記錄錯誤。舊診斷包可能沒有此欄位。
- `main.log`：主流程日誌
- `stderr.log`：Shell 錯誤輸出
- `root_daemon_stderr.log`：Root daemon 錯誤輸出
- `webdav_daemon_stderr.log`：WebDAV daemon 錯誤輸出
- `app_state_output.log`：AppState restore 輸出
- `verify_app_state_output.log`：AppState verify 輸出
- `stream_upload.log` / `stream_download.log`：流式上傳 / 下載日誌
- `extract.log`：恢復解壓日誌
- `restore_app_phase_timing.tsv`：恢復階段耗時統計
- `restore_apk_timing.tsv`：APK 安裝階段耗時統計
- `install_session.log` / `install_method.log`：安裝 session 與路徑判定診斷

stderr 為 0KB 只代表該輸出檔沒有記錄，不代表所有檢查通過。請一併看 `main.log` 的結果摘要、失敗原因、備份預估／實際差異，以及 AppState／SSAID 驗證結果。沒有有效計畫時，單看 `mismatch=0` 也不能判定核對通過。

一般模式會精簡成功恢復的詳細清單，speed_debug 仍會保留。舊 `diagnostic_mode=1` 已不適用；深入排查請依維護者指示使用對應診斷環境變數。實際檔名與輸出位置以當輪提示為準。分享前請檢查包名、路徑及其他個人資訊。

## 常見問題

### 為什麼首頁顯示 SMB 2.0.2，而不是 3.1.1？

首頁顯示最近一次有效驗證連線的協商結果。版本取決於客戶端與伺服器共同支援及允許的協定，並非固定顯示最高設定值；SMB1 仍停用。若沒有明確協商回報，介面會標示未回報，離線或設定變更後也不沿用舊版本。

### 為什麼繁體的「腳本」變成「指令碼」？

`s2twp` 包含臺灣地區詞彙轉換，不只改字形。專案也保留少量指定用詞，例如儲存資訊標籤的繁體「硬碟」／簡體「存储」。原始路徑、識別碼與不應翻譯的資料保留原文。

<details>
<summary><b>Q1：批量備份 / 恢復大量提示失敗？</b></summary>

請先查看當輪 speed_debug 的第一個失敗原因及自檢摘要。若提示工具缺失或能力不符，請先正常結束進行中的工作，覆蓋安裝正式 APK，再開啟 App 重新部署內嵌工具。仍失敗時請提交 debug 包。
</details>

<details>
<summary><b>Q2：微信 / QQ 能完美備份恢復嗎？</b></summary>

無法保證。大型即時通訊 App 可能有服務常駐、資料庫鎖、伺服器校驗或加密狀態。建議同時使用你信任的官方或第三方方式額外備份重要資料。
</details>

<details>
<summary><b>Q3：為什麼部分應用備份很久？</b></summary>

可能是 user data、user_de、OBB 或外部 data 很大，也可能包含儲存、傳輸或守護收尾等待。確認不需要該應用的資料時，可在「備份應用」清單將該應用改勾選「僅 APK」，只備份安裝包。
</details>

<details>
<summary><b>Q4：SpeedBackup 每次都是全量備份嗎？</b></summary>

不是。SpeedBackup 會比對版本號、資料大小、SSAID、權限、AppOps、AppState 與遠端檔案狀態。無變化時會跳過；若全部選中 App 都無變化，本地與遠端都可整批 fast-skip。這是依記錄判斷是否需要重新打包，不是區塊增量或逐檔雜湊比對；內容改動但大小等條件相同時，不能保證一定辨識。
</details>

<details>
<summary><b>Q5：為什麼 APK 包含 classes.dex？</b></summary>

`classes.dex` 用於處理 Shell 難以穩定完成的 Android 系統能力，例如 AppState snapshot / restore / verify、SSAID、AppOps、WebDAV daemon、SMB 掃描、安裝條件查詢與通知更新。APK session 協調由 Rust 執行，不是改用 Java 安裝。

感謝 [XayahSuSuSu](https://github.com/XayahSuSuSu) 的 [Android-DataBackup](https://github.com/XayahSuSuSu/Android-DataBackup) 提供 App 支持。
</details>

<details>
<summary><b>Q6：息屏後備份速度變慢？</b></summary>

備份與恢復期間會自動偽裝息屏，避免真正鎖屏後系統限制 I/O。預設短按電源鍵切換亮屏與息屏。不支援電源鍵切換時，請用音量上鍵亮屏、音量下鍵息屏。也可以在「息屏控制方式」選擇音量鍵。若無法監聽喚醒按鍵，本次會取消偽裝息屏。

亮屏偽裝期間會監看支援音量鍵的輸入裝置，包括外接鍵盤。舊核心若不支援事件過濾，程式會丟棄其他按鍵事件，不記錄按鍵內容。

<details>
<summary>简体中文</summary>

亮屏伪装期间会监看支持音量键的输入设备，包括外接键盘。旧内核若不支持事件过滤，程序会丢弃其他按键事件，不记录按键内容。

</details>

<details>
<summary>English</summary>

While simulating screen-off, SpeedBackup monitors input devices with volume keys, including external keyboards. On older kernels without event filtering, it discards other key events without logging keystrokes.

</details>
</details>

<details>
<summary><b>Q7：如何只備份或恢復一個應用？如何上傳已有備份？</b></summary>

單一應用備份／恢復可在 App 清單只勾選該應用後繼續。若要上傳既有備份，請選「單獨上傳當前備份」，確認目前的本地備份與遠端目的地。此操作會同步該份備份及其索引。
</details>

<details>
<summary><b>Q8：WebDAV 上傳顯示 HTTP 423 Locked？</b></summary>

先查看服務端日誌中的檔案鎖定原因，確認是否有其他用戶端正在寫入同一目標，再在 App 使用「測試遠端連線」檢查寫入。請保留失敗請求與 debug；不能只憑 HTTP 423 判定手機壓縮或備份內容有錯。
</details>

<details>
<summary><b>Q9：WebDAV 上傳或列表顯示 HTTP 404？</b></summary>

請檢查 `webdav_url` 是否指向正確 WebDAV 端點，例如 `/dav/`、`/remote.php/webdav/` 或 rclone serve 的根路徑。若是 `app_details_bundle.tar.zst` 不存在，遠端下載會中止；備份或上傳流程請先生成並同步 metadata bundle。
</details>

<details>
<summary><b>Q10：SMB 提示找不到 share 或寫入失敗？</b></summary>

請確認：

- Windows / Samba / NAS 已開啟 SMB2 / SMB3
- 共享名稱與路徑正確
- 帳號具備寫入權限
- 防火牆允許 445 port
- 主選單 SMB 掃描結果與 `smb_url` 一致
</details>

<details>
<summary><b>Q11：沒網路會影響本地備份嗎？</b></summary>

未啟用遠端時，本地備份可離線執行。非流式模式在遠端連線預檢失敗時，會停用上傳並保留本地備份；`remote_stream=1` 則會中止，不會自動改成佔用本機整包空間的備份。
</details>

<details>
<summary><b>Q12：流式備份和一般備份有什麼差別？</b></summary>

| | 一般備份 | 流式備份 |
|---|---|---|
| 本機空間佔用 | 保存資料包，遠端模式再上傳 | 不先存完整資料包，仍有 metadata／日誌等 |
| 增量 / fast-skip | 支援 | 支援 |
| 本機完整性校驗 | 支援 | 不支援完整本地校驗 |
| 適合場景 | 本機空間充足 | 本機空間有限、區網穩定 |
</details>

<details>
<summary><b>Q13：遠端恢復提示缺少 app_details_bundle.tar.zst？</b></summary>

新版遠端下載需要根層 `app_details_bundle.tar.zst`。請先使用新版完整備份，或在本地備份資料夾使用「單獨上傳當前備份」，由 SpeedBackup 彙總本地各 App 的 `app_details.json` 並上傳 metadata bundle。
</details>

<details>
<summary><b>Q14：為什麼 log 裡有些 stderr 是 0KB？</b></summary>

`stderr.log`、`root_daemon_stderr.log`、`webdav_daemon_stderr.log` 為 0KB 通常是正常現象，代表沒有錯誤輸出。主流程請看診斷包內的 `main.log` 或 App「執行日誌」。
</details>

<a id="retained-files"></a>

## 保留檔案與手動清理

遇到同名檔案時，請先檢查 `.speedbackup-conflict-*` 的內容。系統刻意保留這些檔案，不會自動刪除。等所有備份、還原與交接結束，確認新檔完整且舊檔已另存後，才可手動移除不再需要的副本。

下載後若診斷出現 `STAGE_RETAINED`，請核對日誌中的路徑。舊版 `.sb_download_retired-*` 可能因權限、擁有者或目錄深度而保留。確認沒有工作使用該目錄且不再需要內容後，才可手動清除該目錄。不要修改整個備份目錄的權限。`STAGE_DEFERRED` 表示已到本次清理上限，下次再繼續。

<details>
<summary>简体中文</summary>

遇到同名文件时，请先检查 `.speedbackup-conflict-*` 的内容。系统刻意保留这些文件，不会自动删除。等所有备份、还原与交接结束，确认新文件完整且旧文件已另存后，才可手动移除不再需要的副本。

下载后若诊断出现 `STAGE_RETAINED`，请核对日志中的路径。旧版 `.sb_download_retired-*` 可能因权限、拥有者或目录深度而保留。确认没有工作使用该目录且不再需要内容后，才可手动清除该目录。不要修改整个备份目录的权限。`STAGE_DEFERRED` 表示已到本次清理上限，下次再继续。

</details>

<details>
<summary>English</summary>

When filenames conflict, inspect `.speedbackup-conflict-*` first. SpeedBackup deliberately retains these files and never removes them automatically. Wait for all backups, restores and handoffs to finish. Verify the new file and save the original elsewhere before removing an unneeded copy.

If diagnostics show `STAGE_RETAINED` after a download, check the logged path. Permissions, ownership or directory depth can leave older `.sb_download_retired-*` directories in place. Remove a directory only when no job uses it and you no longer need its contents. Avoid changing permissions across the entire backup tree. `STAGE_DEFERRED` means cleanup reached its limit for this pass and will continue next time.

</details>

<a id="restore-faq"></a>

## 還原後何時重啟？輸入法還原中止怎麼辦？

- 成功還原 SSAID 後，請儘快重啟裝置，讓系統重新載入設定。守護只追蹤本次開機期間成功還原且身分符合的應用。守護寫回前會重新檢查檔案，仍無法與系統的寫入完全互斥。
- 舊核心還原使用中的輸入法時，若無法確認程序已停止，會停止該應用的還原。可先切換其他輸入法再重試。

<details>
<summary>简体中文</summary>

- 成功还原 SSAID 后，请尽快重启设备，让系统重新加载设置。守护只追踪本次开机期间成功还原且身份符合的应用。守护写回前会重新检查文件，仍无法与系统的写入完全互斥。
- 旧内核还原使用中的输入法时，若无法确认进程已停止，会停止该应用的还原。可先切换其他输入法再重试。

</details>

<details>
<summary>English</summary>

- After restoring SSAIDs, reboot the device as soon as practical so Android reloads the settings. The guard tracks only apps whose identities match and whose SSAIDs were restored successfully during the current boot. It rechecks the file before writing, but Android can still write concurrently.
- On older kernels, restoration of the active keyboard stops if SpeedBackup cannot confirm that its process has stopped. Switch to another keyboard and retry.

</details>

[套件身分與未凍結模式的限制](ARCHITECTURE.md#restore-guards)

## 目前核驗範圍

- 備份預估大小與實際打包大小分開核對，跳過、未知與失敗項目分開處理；沒有有效預掃計畫的項目不能只靠數值相同判定通過。
- 恢復清單檢查可發現缺檔、類型、大小與連結等差異，不包含逐檔內容雜湊及完整 SELinux／ACL 驗證。
- AppState／SSAID 核對通過後，仍需實際開啟 App 確認資料與登入；系統、廠商及伺服器限制不一定能由 SpeedBackup 還原。
- WebDAV 的串流耗時可能包含打包、壓縮、網路、讀取與守護收尾等待，小檔顯示的低速不能直接當成網路測速結果。
- 程序觀察器與穩定等待不是原子性的「禁止所有新程序啟動」保證。自訂程序名稱、ROM 政策及核心能力仍有限制。
- 備份封裝未因這些安全檢查而加密；HTTP 或 HTTPS 由遠端設定決定。重要資料請另存獨立備份。
- 效能數據及未採用方案見 [更新日誌](../CHANGELOG.md)，單機微基準不代表所有 ROM 或完整備份／恢復的加速比例。
