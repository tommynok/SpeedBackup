# SpeedBackup 後端遷移紀錄

## v1559 原始碼狀態

已移除 `start.sh`、`webui.sh`、`tools/tools.sh` 與 `tools/cmd`。下方保留各階段歷史紀錄。舊版腳本名稱僅供追溯和辨識既有資料。

- `LauncherActivity.kt` 以檔案描述符固定執行檔。首次啟動由 `BackendBootstrap.java` 讀取 APK 內固定項目，交給 `deployment.rs` 驗證、取得部署鎖、發布和移交控制台。升級也使用 Rust 租約。
- `web_console.rs` 啟動 `--console-worker`。選單、工作生命週期與清理集中在 `controller.rs`。隔離工作透過原生子程序、管線與 Unix socket 通訊。
- 遠端操作與傳輸由 `remote_ops_session.rs`、`remote_transfer.rs` 處理。備份和還原交給 `tasks/`，凍結與守護交給 `guard_orchestrator.rs`。保留原有進度讀取、軟告警分類和持久化恢復狀態。
- 顯示文字以繁體編寫。簡體輸出由 OpenCC 在執行時轉換。已移除腳本原文轉換及發布功能。
- 移除 BusyBox、find、dex_check.sh 和對應打包、授權項目。自檢由 CI 執行。Root 授權仍透過 Android 的 su 或 libsu。
- 舊的 Web 編輯腳本隨入口一起移除。控制台保留清單編輯功能。舊的 `sync-entry-wrappers` 子命令已移除。

## 備用機驗收（2026-12-14）

Android 15 備用機上使用已安裝的 `bin.mt.termex` 3008。測試前確認 App 沒有執行，CE 與 DE 只有空白快取目錄。先保留原始目錄，再建立含中文內容、硬連結及指定權限的測試資料。資料測試直接啟動發布版 Rust 工作階段與 Dex。APK 啟動與部署另行驗收。

| 項目 | 觀察與差異 |
| --- | --- |
| 歸檔 | 取出機上 v1558 的本機打包及 zstd 函式，對相同資料另行封裝。APK、user、user_de 三包解壓後的 tar SHA-256 逐一相同。cache、code_cache 均排除。未比對舊版完整 UI 流程。 |
| 重複備份 | 無變更時快速跳過，三包 inode、大小和修改時間不變。結束前次續傳工作後，追加資料會重新打包，還原後雜湊相符。繞過控制台直接跑工作時須明確執行 `resume-scope finish`，否則會按未完成工作續傳。 |
| 還原 | 分別以新歸檔和舊函式產生的歸檔還原，兩者都使用新版索引。核對 CE、DE 的 SHA-256、硬連結、0600、UID/GID 和 SELinux 標籤。相同版本略過安裝，AppState 回報成功。空白快取目錄未隨歸檔恢復，驗收結束由測試程序復原。 |
| 安全與清理 | 套件資訊不可用時拒絕寫入。先用機上舊版 cgfreezer 做混合版本驗證，曾見 STOP 回傳 5 且 confirmed=false。掃尾後核對程序已退出、租約為空、目標 UID 無殘留 cgroup。再以工作專用 socket 啟動新版 cgfreezer，核對程序 SHA-256、PID 和停止回執。備份、還原均為 confirmed=true、activeChildren=0、cleanupVerified=true。App 原為閒置，未驗證活躍程序凍結。沒有以此推論所有中斷情境均正確。 |
| 遠端 | 備用機經迴路連線到隔離 WebDAV、SMB 伺服器，分別完成備份發布、下載、還原。三包雜湊與本機基準相同。關閉服務後下載回傳 1，原檔保留。SMB 還原有一次停止確認為 false，掃尾已確認無子程序及租約殘留。 |
| 驗收邊界 | 未對真實使用者資料執行 HOME／IME、WiFi、通訊資料、Keystore 寫回、變更安裝驗證或排程喚醒。未驗證傳輸中途斷線。 |

後續可加入傳輸中斷與重新連線，記錄守護停止確認失敗時缺少的回執欄位。

### Termux 與啟動驗收

- 備用機同時有 `bin.mt.termex` 與 `com.termux`，分開測試。還原控制器原先固定將非宿主判定設為 0。現在先驗證控制台 socket、對端 UID、執行檔與祖先程序，再檢查工作路徑。以 Termux 作為宿主時仍保護其資料。
- 以 `com.termux` 1001 的實際資料執行本機備份與還原。預先建立獨立快照並核對，再建立測試目錄確認還原確有清理。閒置測試一次、設定畫面開啟測試兩次。首次活躍案例使用 cgroup v2，PID 4809，UID 11783，凍結數 1，WCHAN 確認成功，停止回執 confirmed=true、activeChildren=0、cleanupVerified=true。最終版再測 PID 19592，凍結數 1、WCHAN 確認成功。停止指令回傳 0 但 confirmed=false，觸發保守掃尾。守護自身記錄 activeChildren=0、cleanupVerified=true，核對程序與控制 socket 已消失。舊日誌未保留失敗欄位，後續重現見下節。這些測試透過隔離的工作入口指定非宿主，控制台判定另以裝置測試驗證，沒有從 UI 點選整個還原流程。
- 逐位元比較 29,032 個一般檔案，並核對 4,164 個目錄、1,453 個符號連結及權限。沿用還原 `tar -m`，檔案時間會改變。驗收工具僅於內容和身分一致後按快照復原時間，再以 tar 比對原始快照，差異為零。正式還原保留原時間策略。
- 修復掛載命名空間切換造成的執行檔路徑差異。以受信任目錄、執行檔裝置號與 inode 確認身分，持有部署鎖重新開啟已發布檔。關閉時改用架構對應的 O_DIRECTORY，解決除錯目錄開啟失敗。v1558 升級後已確認 v1559 冷啟動、暖啟動與離開，設定雜湊和排程狀態相同。
- 預掃透過記憶體輸入及輸出直接呼叫 Rust。資料夾比較、設定編輯與安裝驗證不再經自身子程序。實測常駐 Dex 回傳 Termux 最低 SDK 24、套件名稱、系統主題與隔離 WebDAV 目錄。保留需強制中止的 SELinux 標記、WebDAV 測速串流、UID／程序群組隔離和 tar 進度程序。排程以 Bionic 本地日曆計算下一個午夜。

### Freezer 停止與設定複測（2026-12-14）

機型為 Xiaomi 15T Pro，Android 15。ADB 的 IP 與無線服務名指向同一台。小米 13 舊連線拒絕，Android 9 離線，兩台均未加入本次結果。

| 測項 | 結果與判定 |
|---|---|
| 停止競態 | 真實 cgfreezer 搭配隔離目錄與獨立回收執行緒。原判定 500 輪有 56 輪異常。觀測到 24 次讀取 procfs 時程序剛被回收的 ESRCH、31 次 DIAGNOSTICS 連線重設及 3 次 STOP 寫入斷管。單輪可有多種錯誤。 |
| 修復 | 讀取程序 stat 遇 ESRCH 視為已離開，保留權限錯誤、I/O 錯誤和格式錯誤的拒絕判定。控制命令與換行合併送出，過長或短寫直接失敗，不重送。停止記錄增加 PID、socket、回執和離開狀態。三批各 500 輪皆通過，含最終 APK 部署的 cgfreezer。 |
| 活躍 Termux | 開啟設定頁，PID 6397、UID 11783，凍結 1 個程序，Binder barrier 成功。WCHAN 由 do_freezer_trap 回到 do_epoll_wait，同 PID 仍可操作。守護 PID 22914，confirmed=true、activeChildren=0、cleanupVerified=true。socket 消失，4 個租約槽清空，cgroup.events 為 frozen 0。最終版複測 PID 20550、守護 PID 6629，直接讀到 frozen 1 → 0，confirmed=true。此輪驗證停止時釋放，沒有重新覆寫 Termux 的資料。 |
| 設定 | 49 個出廠設定鍵中 5 個為隱藏舊欄位。逐一修改 44 個公開欄位並測試選項檔列舉值，重新解析時核對未修改欄位。真機設定搜尋顯示壓縮 7、路徑 10、恢復 6、遠端 8 項，分類有重疊。這些檢查未逐一啟用每個選項的業務效果。 |
| Dex 與功能頁 | 已安裝套件選擇器的全部 370 項與系統 365 項皆與 Android 套件管理器一致。WebDAV 統計讀取 108 個 App、4 個自訂項目，總量 75.59 GB。核對設定雜湊與排程未變。 |

### 自動追蹤與測試範圍

- 在真機以隔離的 WebDAV 測試服務重現位址變更。呼叫端等候的 stderr 管線與背景搜尋服務 FD 2 有相同的 pipe inode。背景程序改用空的 stderr，保留獨立 READY 管線與啟動失敗回傳，代價是看不到背景程序自己寫入 stderr 的細節。相同測項首次解析從 45.094 秒縮至 2.177 秒，兩次解析合計測試由約 90 秒縮至 2.19 秒。單次對照未涵蓋上傳或下載吞吐量。
- Android 目標 Cargo 測試 907 項通過。另分批執行預設忽略的 17 項，涵蓋租約、停止競態、控制台身分、程序監測、tar/zstd、守護健康、套件清單、WebDAV 與診斷。其餘 4 項為獨立測試服務或子程序入口，包含需另裝 backprobe 的浮窗測試。Python 40 項、自檢、倉庫檢查通過。
- 最終 APK 在真機重新安裝後確認部署雜湊、冷啟動、備份與恢復選單、排程停用狀態和離開。沒有更動使用者的排程、備份位置或遠端檔案。尚未在三種裝置逐一做全部功能與原版的端對端對照。
- 本輪事件化前的簽名 APK SHA-256 為 `eb392b7dcbea7bcffdb082667602dadf836971aa4b2620e42cbf364952bdfd03`。原生程式 SHA-256 為 `805e7550f1da6bff2d1567c279096d55ae219d65ef5e320e23eb077757bbba88`。

### 事件等待與常駐 Dex（2026-12-14）

- 子程序由持有者回收，pidfd 就緒只觸發狀態重查。控制器同時監聽訊號管線，取消後保留 60 秒清理期限。訊號管線由程序持有，避免延遲的 handler 寫到重用的 fd。歸檔兩端共用期限，驗證器用 socket pair 通知解碼監控。無 pidfd 時採用有限間隔相容等待。
- RootDaemon 與 WebDAV 使用 inotify 喚醒，仍驗證 PING 或就緒紀錄和程序身分。啟動鎖可能在未關閉檔案時釋放，socket 也可能先 bind 才 listen，這兩種情況保留有界重查。測速等待同時監聽連線和上層程序退出。
- GuardLifecycle 由常駐 JVM 直接解析 socket 內的 Properties。只有連線尚未建立且通過死亡、鎖與監督者檢查時才可用獨立 JVM。斷線或不完整回覆視為結果不確定，交由原租約與日誌復原。只測空 token 請求時，25 次一組的中位數約 2–3.3 ms。不能推論帶實際放行工作的延遲。
- 排程查詢只使用持有有效啟動身分的工作目錄和 root 對端，以一筆 IPC 查亮屏、電話與音訊。查不到有效 daemon 或服務回覆時沿用系統探測。15T Pro 亮屏與待機皆與原判定相符，首次使用系統服務耗時約 120–184 ms，同 JVM 再查約 3–3.5 ms。未用真實來電測試。
- metadata 讀寫按可用核心數取 2–4 個 worker，目標目錄重合時依序發布。內容相同且符合擁有者、權限、檔案身分和連結數條件的小型 JSON 免重寫。異動的 JSON 維持資料同步、核對、原子 rename。manifest 保留完整同步並最後發布。備用機以 208 筆合成資料測得首次合併 59.5 ms、原樣重跑 11.9 ms，兩者工作量不同。保留原有兩棵除錯樹並行與主工作併發限制。
- 64 KiB 緩衝只套用在實際讀寫端，RPC 欄位上限與 SMB 回覆上限維持原值。以中文檔名與硬連結驗證 pidfd 和強制相容路徑，分別開關進度，四份輸出解壓後都與 GNU tar 原檔逐位元組相同。此測試未測實體磁碟或網路吞吐上限。

本輪 Android Rust 測試 911 項通過，預設略過 23 項。另行執行常駐 Dex 的排程與 GuardLifecycle 測試，並在強制相容模式重跑 14 項。Python 40 項、自檢、倉庫檢查均通過。Claude CLI 指出的訊號 fd 重用競態已修正並複核。未測 Android 9 與小米 13。

| 本輪產物 | SHA-256 |
|---|---|
| SpeedBackup-v1559.apk | `7951d83f755b5e382b4d7cf1b4c588817ee434ceaa1c665c26d8cc5ae61a13e0` |
| speednative | `ded4df1f2428d566d8094cdcc24230f8250325360164832d4d129ccd3b9f0832` |
| classes.dex | `096da2475d131314711c04c0e0ad55cb11cb313f12903c1e3178debe59e6620f` |

## 效能與並行驗收

還原目錄預掃以同一備用機、640 個索引目錄交錯跑五輪，v1558 耗時 217、206、207、222、206 ms，v1559 耗時 185、187、188、194、193 ms。中位數 207 → 188 ms，減少 9.2%。輸出逐位元組相同。此數據只涵蓋目錄掃描。啟動、圖示、索引、兩棵資料樹與清理的重疊沒有單獨計時。依選取來源重疊本機或遠端目錄與套件清單查詢，不主動連線到未選取的遠端。


在同一備用機採用新版 `archive-zstd`，從同一個 11,609,509 位元組 APK 製作六份獨立檔案，分別讀寫。每組交錯執行三輪，zstd 等級 6、每管線一個壓縮執行緒。以下為每輪六包全部結束的時間中位數，不含驗雜湊的時間。

| 同時歸檔數 | 進度 | 六包耗時 | 每包 tar 階段中位數 | 每包 zstd 階段中位數 |
| --- | --- | --- | --- | --- |
| 1 | 關 | 509 ms | 25 ms | 55 ms |
| 1 | 開 | 608 ms | 34.5 ms | 73.5 ms |
| 2 | 開 | 294 ms | 34 ms | 63.5 ms |
| 3 | 開 | 200 ms | 33 ms | 58 ms |

- 72 個結果還原出的 tar 雜湊均一致。tar 與 zstd 時間互相重疊。小檔案組的進度路徑多用 99 ms，包含包裝程序啟動、轉送和顯示。測試可能命中頁面快取，沒有測量實體儲存飽和度。不能外推多 App 實際加速比。
- 本地並行上限 3，維持預設 1。保留共享資源互斥與 HOME／IME 保護，不擴大凍結範圍。原有進度讀取不變。啟用並行時要一併考慮每個 zstd 的執行緒數和儲存裝置負載。
- 使用新版守護的單 App 樣本中，備份 freezer-session 準備耗時 22 ms，還原 CE 和 DE 分別 403 和 389 ms，最後 guard 放行階段 6 ms。這些是各階段時間，不能視為實際凍結時間。建議先拆分還原准入、子程序啟動與權限修復耗時，避免為縮短時間而略過安全檢查。
- 故障注入涵蓋讀取阻塞逾時（124，兩端均回收）、缺少來源（tar 2）、寫入空間不足（zstd 70）。另測取消禁止新工作、取消喚醒、租約重啟及 PID 重用。維持 token 回執不明時交由持久化紀錄復原的規則，避免重複釋放。
- 最終版 Android Rust 測試 904 項通過、20 項預設忽略，另跑含忽略案例的 terminal_host 測試組 7 項通過。Python 40 項通過。Claude CLI 對提供的程式片段未提出新 P1 或 P2。預掃實機日誌已確認 processStarts=0。
- Rust 的 Unix 專用測試以 Android arm64 目標在備用機執行。主機端執行 Python 測試與倉庫驗證。已重建簽署 APK，正式驗證包含內嵌執行檔、來源與簽署者比對。

## 最終審核處理

- 工作成功且有電源續接票據時，晚到訊號不會跳過 prepare-workers 或 coordinate。取消回傳 130，不執行續接。
- 無 pidfd 的裝置會在更新鎖交接前後檢查客戶端的程序啟動時間，避免重用的 PID 持續佔用鎖。
- 批次放行前設定 uncertain，只有成功或收到明確否定回執時解除。模糊錯誤禁止同一工作重送，保留磁碟復原紀錄。單元測試覆蓋錯誤碼與二次呼叫，未實際在部分釋放和更新紀錄間強殺 JVM。

## 歷史遷移規範

在現有 rust/ 逐批接管 tools/tools.sh 的編排。每批記錄原入口、Rust 接手點、行為對照與驗證結果。接通正式呼叫並驗證等價後，同批刪除廢棄的 Shell 實作，核對動態呼叫、產生的腳本與舊備份。保留精準進度、取消與錯誤語意。

## 邊界與順序

1. 先收斂設定、路徑、cache 與 code_cache 過濾。行程內 App 清單、設定、過濾結果和統計使用記憶體中的強型別資料，不以暫存檔傳遞。
2. 本地備份與還原沿用 backup_pool、archive_pipeline、archive_receipts、tar_source、publish_file、restore_safety、pm_session。保留 apk、user、user_de、data、obb、media 和特殊項目的獨立分包、目錄、索引與舊格式讀取。僅並行身分及路徑均可確認獨立的工作。
3. SMB 與 WebDAV 串流及非串流沿用 webdav_plan、smb_groups、upload_ledger、upload_manifest、publish_file。先傳暫存、校驗、原子換檔，失敗保留舊正式檔。資料完整提交後才發布索引。
4. WiFi、簡訊、通話紀錄、聯絡人、Keystore、設定、排程、空間清理與診斷打包共用錯誤回報與取消清理。
5. 最後由 speednative 接管 CLI 和調度，啟動腳本只保留必要引導。沿用 classes.dex、AF_UNIX 長連線、unixsock、console_live、web_console、applist，禁止重寫 IPC 或另建凍結守護。

## 不得退化的合約

- 延伸 cgfreezer、cgroup_lease 的 v2 四槽租約、task_rename_events、backup_uid_scope。保留 .leaf-slot、續傳帳本、staging 清理標記與 fsync。正常及錯誤退出用 RAII，強殺、OOM、斷電靠守護與持久化復原。
- 清理前先驗證准入與寫入租約。預設 HOME／IME 短期持續凍結全 UID，清理和寫入後由 cgfreezer 終止舊程序，確認退出再解凍。其餘依既有 stable-gone 與風險策略保護。核對 UID/GID、SELinux xattr 與安裝 session。
- 保留外部 GNU tar、zstd、smbclient，維持硬連結、稀疏檔及 xattr。zstd 僅接受 0。tar 0 正常，1 必須核對 stderr 與當次完整回執，僅容許已核准的無害告警與既有 socket 規則。凍結異常或未核准變更禁止軟化。其他退出碼致命。超時或任一端異常，立即終止仍執行的子程序並等待雙端回收，禁止發布半成品。
- Rust 用 Command 分參數執行工具，禁用 sh -c 及外部 find、stat、grep、awk、sed。使用原生 FS、MetadataExt、xattr 與迭代器。業務程式以 Result 傳遞結構化錯誤，禁止 unwrap、expect、panic。優先 std 與現有依賴，必要新增時記錄理由並同步 lock、vendor、third_party/licenses/ 與授權檢查。新增 Rust 檔同步登記 source-package.json。

## 每批驗收

在 rust/ 執行 cargo check --target aarch64-linux-android（零錯誤、零新增警告）和 cargo test。對 Android 專用程式使用對應 target 與測試 runner 實際執行，僅編譯不算通過。新邏輯須有單元測試。

在專案根目錄執行 python ci/check_repository.py check 和 python -m unittest discover -s tests -p "*_test.py" -v。確認清單、能力合約、OpenCC、授權與空白檢查。記錄跳過項目並在支援環境補測。涉及凍結、還原或遠端時，補跑真機或 fixture 對照，核對內容、權限、失敗與退出碼。

所有必要檢查皆退出 0 且行為等價才能進下一批。失敗先修復再重跑，禁止修改雜湊掩蓋過期產物。全案遷移完成後做全面真機回歸，通過後才送 Claude 複審與正式打包。

## 2026-12-13 階段一（1559.0.0）

- Backup_Stats 接入 backup_helpers 的 backup-stats。一次不跟隨符號連結的走訪分別依深度 2、3、無上限計入索引、檔案數、邏輯位元組。本地 Media 納入 JSON 分母，遠端沿用排除 Media 及必要欄位的規則。
- Remote_Backup_Stats 接入 remote_helpers 的 remote-stats-list 和 remote-stats-report，保留舊 bundle 名稱與異常清單。remote_cleanup 接入 remote-cleanup-summary，保留 SMB 深掃、WebDAV 快速統計、上傳前回執及逐項嚴格驗證。Shell 仍負責連線、遠端傳輸、進度和互動。
- _orphan_backup_cleanup_dir 使用 orphan-backup-preview 和 orphan-backup-delete。兩次確認後重讀安裝清單，重驗目錄與套件身分，再透過 selection_flow 原子更新應用清單。舊掃描介面不再接受指向根目錄外或無相符 metadata 的提示。
- Android cargo check 及測試編譯通過。隔離測試機執行 cargo test 共 586 項通過，另 20 項標記 ignored。Python 34 項含 Windows 跳過 1 項，POSIX 補跑租約測試 2 項通過。OpenCC 749 條，selftest 71 項、能力 72 項、複製路徑 123 項。
- WebView Kotlin 與 Java 原始碼離線編譯通過。未建置 APK，repository check 仍因內嵌來源過期退出 1。正式發行前必須先同步 speednative、重建簽署內嵌 WebView，再跑完整檢查。不可部署目前的舊二進位搭配新腳本。

## 2026-12-13 階段二（1559.0.0）

每批切換入口後，同步刪除失去用途的 Shell 實作與暫存狀態，檢查動態呼叫及隔離測試。下列已搬遷項目毋須重做。tools.sh 由階段一的 41,153 行減至 41,093 行。

- archive_pipeline 與 tar_source 監督 tar → zstd 子程序和還原解碼器。環境變數 SPEEDBACKUP_ARCHIVE_TIMEOUT_SEC 接受 1 至 604800 秒，預設 24 小時，超時回傳 124。此期限不涵蓋獨立未壓縮 tar 或整段外部網路傳輸。
- archive_receipts 統一判斷警告、凍結異常與重試回執。已刪除 _tar_changed_retry_enabled、_tar_raw_last_op_changed_as_read_only，首次與重試共用 _backup_stream_dir_run。保留 tar_progress、eventwait 及原有進度來源。
- restore_helpers 接手解包結果、重試判定與 APK 私有工作目錄清理，移除中斷標記暫存目錄。受保護寫入與傳輸仍由 Shell 銜接。
- webdav_plan 接手分批清單、回執檢查與彙總。orphan_plan 接手遠端清單與候選篩選。刪除 Shell 重複清單組裝、二次列舉與去重暫存。保留網路呼叫、操作確認、刪除前重驗及索引發布。
- Android check 與測試編譯通過。Rust 592 通過、20 ignored。Python 共 35 項，Windows 跳過 1 項，另以 POSIX 執行 2 項租約測試通過。15T 隔離測試驗證進度、歸檔摘要、連結、權限和解包失敗處理，WebDAV 使用模擬 Dex 回覆驗證分批、重試與拒絕無效回執。
- repository check 仍因 NativeChrome.kt 與內嵌 APK 不同步退出 1。未建置 APK，未替換正式 speednative。下一階段為 backup() 與 Restore() 的主迴圈，仍有呼叫者的橋接函式須待切換後再刪除。

## 2026-12-13 五塊遷移順序更新，塊 1 進行中（1559.0.0）

以 source-v1499/tools/tools.sh 為準。新的接續順序為遠端管理與統計 → 傳輸 → 凍結協調 → 預掃 → 備份與還原主流程。確認靜態、動態引用和抽取測試後，同步刪除接手部分。以實際函式為準，勿按估計行數刪除。

- rust/src/remote/remote_ops.rs 已在 source-package.json 和 speedscan 註冊，集中統計掃描、清理摘要、來源目錄選擇、遠端目錄提示與管理清單。原 remote_helpers.rs 中統計實作與測試已移入，沿用 backup_helpers 的本地掃描及 remote_maps 的 HOME 排序。
- remote_list_backups 呼叫 Rust 依同一批輸入生成目錄，selection_plan 檢查媒體檔和 metadata 對應，移除三份中間清單。remote_cleanup 不再產生 .changed_apps_plan_*。已移除 _changed_apps_summary_set、_remote_manage_has_root、_remote_manage_view_key、_remote_manage_view_store 和重複的孤兒根目錄副本。
- Rust 統一處理 WebDAV、SMB 快照和管理項目。快取只供顯示，命中後仍須以最新資料比對。預覽與實際操作共用同一份已驗證項目，保留兩次確認、連線重驗、索引重驗及失敗取消。通訊目錄列舉失敗不可發出刪除請求。
- 尚在 Shell 的工作包含遠端連線、互動確認、上傳收尾、逐項健康檢查、刪除執行及重新發布。尚未達到只保留 1 至 3 行入口的條件，不要當作塊 1 已完成。
- 本批 tools.sh 41,093 → 40,910 行。Android Rust 598 通過、20 ignored。Python 37 項含 Windows 跳過 1 項，另以 POSIX 執行 2 項通過。OpenCC 744 條、selftest 71 項、能力 72 項、複製路徑 121 項。15T 隔離測試使用模擬遠端資料，覆蓋兩次取消及確認中變更選擇檔，刪除動作只記錄至測試目錄。未建置 APK。repository check 仍因內嵌 NativeChrome.kt 過期退出 1。

## 2026-12-13 塊 1 主流程已切換（1559.0.0）

以本批開始的 tools/tools.sh 為基準，刪除 1,307 行，加入 232 行，40,910 → 39,835，淨減 1,075 行。未另存執行用的 Shell 實作。新增 rust/src/remote/remote_ops_session.rs 是 remote_ops.rs 的子模組，已登記於 source-package.json。

- Backup_Stats、Remote_Backup_Stats、remote_list_backups、remote_cleanup 及 _remote_orphan_cleanup_stream 使用 remote-ops session。Rust 處理統計、清單與媒體交集、串流與非串流收尾、健康檢查排程、孤兒及手選候選、確認後重驗、逐項結果和索引發布。remote_list_files 和 remote_dir_size 共用 remote-ops scan，整合 SMB 深掃與 WebDAV 分類資料、任意精度加總及快照。
- 已移除舊的遠端孤兒刪除、選取附加項目、清單比對與大小加總的 Shell 實作。_remote_service 是固定事件白名單，保留現有 Android 互動、傳輸、連線與取消服務。_remote_session 管理父子行程管線。重複收尾防護、主選單導覽和傳輸工具仍有 Shell 呼叫，後續塊只接管尚未轉移的部分。不要把未更新的正式 tools/speednative 與新腳本一起部署。
- 依審核修正快取選取比對和失敗處理。刪除前先驗證所有 App 的暫存 metadata 與套件身分，暫移至同次操作的私有目錄。失敗及未執行項目回復到原 staging，確認成功的項目由 Scope 離開時清理。回復或索引重驗失敗會中止發布，需重新從遠端核對。遠端刪除與發布並非跨網路原子交易。
- cargo check 與測試編譯通過。Android 隔離測試 602 通過、20 ignored。Python 39 項含 Windows 跳過 1 項，另以 POSIX 補測 2 項通過。OpenCC 708、selftest 71、能力 72、複製路徑 115、授權清單 172。Bash 與 Android mksh 語法通過。15T 執行實際控制器與入口，模擬 WebDAV、SMB、互動以及發布，檢查兩次取消、快照變動中止、刪除失敗保留、部分清單拒收和 SMB 刪除次序。沒有操作真實遠端備份。
- 未建置 APK。ci/check_repository.py check 退出 1，第一個差異為 NativeChrome.kt。另核對 webview/embedded/metadata.json 所列來源，NativeDocument.kt、NativeHomeInfo.kt、TaskOverlayService.kt、WorkNotificationProvider.java 及 ../tools/tools.sh 也不同。tools.sh 本身屬內嵌 APK 來源，因此每次遷移都會影響該檢查。未重寫雜湊或放寬檢查。

## 2026-12-13 塊 2 遠端傳輸與預檢（1559.0.0）

本批 tools/tools.sh 刪除 2,501 行，新增 268 行，39,835 → 37,602，淨減 2,233 行。rust/src/remote/remote_transfer.rs 已登記於 source-package.json，從 remote_ops_session.rs 的 transfer 模式進入。

- remote_setup、upload_current_backup、upload_remote、remote_download_backup、單檔及目錄預建入口已切換。Rust 控制 OPTIONS 和能力判定、上傳範圍、SMB 分組、WebDAV 批次回執與重試、Media 索引順序、下載預取、通訊指標驗證、合併與 .sb_download_txn 回復。重用 webdav_plan、smb_groups、upload_ledger 和原有進度讀取。舊計畫、下載迴圈、交易及設定解析的 Shell 實作已移除。
- _transfer_service 保留 Android 互動、連線、認證及傳輸工具呼叫。_remote_pump 分離 mksh coprocess 描述符，允許遠端管理工作階段再啟動傳輸。串流資料管線、daemon、網路監控與部分 UI 仍使用 Shell。請勿將正式舊版 speednative 與新腳本混用。
- Claude CLI 審核後補強交易清單及 rollback 目錄檢查，區分提交後清理警告和回復失敗。move_entry 已同步重新命名的父目錄。15T 隔離 fixture 發現單檔下載與控制器共用 TMPDIR 時暫存目錄撞名，改為目的地旁的獨立目錄，重測通過。
- Android cargo check、測試編譯與 cargo test 通過，607 通過、20 ignored，含 5 項新增測試。Python 39 項中 38 通過、1 跳過，另跑 POSIX 租約測試 2 項通過。OpenCC 659、selftest 71、能力 72、複製路徑 115 與授權清單 172 通過。Bash 與 Android mksh 語法通過。
- 15T 使用實際控制器與入口，模擬遠端服務，驗證 15 檔批次、指定重試、拒收不完整回執、SMB 分組、巢狀上傳、單項取消、預取、Media 與通訊、兩協議失敗保留原檔、目錄進度、大小核驗以及塊 1 回歸。沒有連線實際遠端或發布正式工具。
- 未建置 APK。原始 ci/check_repository.py check 仍因內嵌 APK 的 NativeChrome.kt 來源過期退出 1，依指示僅此項不阻擋遷移。下一塊為 Freezer、ProcessObserver、Netblock 協調層。

### Guard coordination (v1559)

Moved batch selection, observer lifecycle, network fallback and release reconciliation into guard_orchestrator.rs. Shell retains the device adapters and directly extracted capability/token contracts. tools.sh 37,602 → 36,258. Android checks and tests (612 passed, 20 ignored), Python (39 including one skip), separate POSIX lease tests, selftest and copy routes verified. Isolated device fixture used simulated device services for partial release, retry, pinned capabilities and sweep. No live application freeze or APK build. Repository check still reports stale embedded WebView sources.

### Prescan, fast-skip and selection (v1559)

tools.sh 36,258 → 34,868. prescan_ops.rs coordinates local/remote planner reuse, first-full isolation, size manifests, joins, AppState direct/relay decisions, collapse, catalogs and selection receipts. Existing speedscan CLI workers retain their file contracts, with raw lists fed through stdin. APK catalog probing uses archive_pipeline::Stage, independently of compression progress. The launcher still owns Dex and UI calls, settings and shell-visible state.

Android check including tests clean, 616 passed / 20 ignored. Python 39 including one skipped, separate POSIX lease cases passed. Isolated 15T fixture exercised real size maps, local/stream planning and collapse, tar and zstd catalog regeneration and conversion. Stubbed Dex/HTTP/UI tested malformed direct counts, relay failure, cache hits, model list preservation, approved selections, cancellation and settings changes. No live transfers or live restores. 71 source predicates, 72 capabilities, 71 copy routes, 10 runtime checksums verified. CI exception remains the embedded NativeChrome.kt freshness gate. No APK built.

### Backup task dispatcher (v1559)

tools.sh 34,868 → 33,536. tasks/backup.rs runs prescan sequencing, per-app selection, guards, payload dispatch, archive destination staging, fingerprint decisions, media loops and result aggregation. Platform, publication, UI and pool callbacks remain in the launcher. The entry transaction still confirms a local publication only after its metadata succeeds. The host archive test now extracts that transaction. The isolated Android fixture also ran the full entry including the dirty/unsafe/clean Keystore cases, failed APK stage, storage skip, failed metadata flush, ordered payloads, blacklist, mock media sync and nested prescan/backup with both manifest results. The media editor lock needs a root-owned deployment, so its save callback was simulated in the non-root fixture. Tests did not change installed apps or upload real backups.

620 Android tests passed (20 ignored), 39 Python including one skip, separate POSIX lease tests passed. Shell roundtrip, 71 selftest source checks, 72 capabilities, 69 copy routes, runtime SHA, Bash and Android syntax passed. CI still reports stale embedded NativeChrome.kt. Claude review covered the publication and guard paths. The final metadata flush also drains pending publications, and blocked accounting covers only unstarted entries.

## Stage 5b — restore orchestration

tools.sh 33,536 → 32,507. rust/src/tasks/restore.rs runs the application loop, version decisions, payload and installation dispatch, stream steps, capacity checks, remote Media plan, local Media list and final outcome. The launcher still owns Android calls, admission, live leases, extraction pipes, pool draining, AppState and UI. Media selection no longer sorts the original file in place. Existing target user, strict label, marker, UID verification and uncertain-install gates remain mandatory.

The 15T isolated fixture used a debug binary with mock PM, remote storage and payload writes. It exercised worker descriptors 4/9, unsafe guard and drain failures, unavailable sources, incomplete archives, split installs, failed APK verification, stream ordering, remote Media intersection, failure summaries and interrupt cleanup. The retry fixture confirmed that unconfirmed writers keep the guard and successful reaping precedes release and resume. No installed app was restored. The CLI review covered selected restore and launcher sections in two passes. Pool progress is reported in _restore_pool_flush after draining, never on submission. Each row resets pool eligibility. Trace 125 denotes the guard rejection, and a failed drain separately stops the loop with an error.

Android check and tests passed (626 passed, 20 ignored). Python discovery ran 39 with one skip and separate POSIX lease tests passed. ci/test_restore_inventory.py now runs the portable Rust helpers and checks callback uniqueness. It passed 27 inventory and 10 preflight cases plus pool, lookup and confirmation tests. The confirmation test simulates native receipts. Native deletion and changed-inventory rejection are covered separately by orphan_delete_is_bound_to_confirmed_children. Roundtrip, 71 predicates, 72 capabilities, 68 copy routes, 172 licenses and runtime SHA passed. Repository check still exits 1 for stale embedded NativeChrome.kt. No APK build or runtime replacement.


## 2026-12-13 — Metadata index and AppState

tools.sh 32,507 → 31,358 → 30,317. The index controller in rust/src/storage/metadata_index.rs manages archive staging, coverage and dirty markers, publication receipts, local and remote health, and refresh. Transfer events still use the existing Shell transport. Acknowledged JSON must exist in the saved snapshot. Replaced local data is retained. Extraction validates paths, entry kinds and metadata before replacing a private stage. Only explicit shrink with empty approval admits a zero-row bundle. Cache invalidation is independent of metadata publication.

rust/src/android/appstate_run.rs owns AppState chunks, single-package fallback, run receipts, SSAID selection, localization, capability checks and default-role lookup. Dex reconciles the queue and attempts. The numeric Dex code precedes the expected package count. A missing completion marker fails the run. Empty state maps are rejected as required by the Dex map publisher. ProcessObserver still runs first for foreground checks. Compression progress and install verification are unchanged.

Claude CLI reviewed selected paths twice per batch. Android check and tests passed (631 and 637 passed respectively, 20 ignored each). Python discovery ran 39 with one skip. Separate lease checks, 27 inventory cases, 10 preflight cases, roundtrip, 71 predicates, 72 capabilities, 37 copy routes and 172 licenses passed. Isolated 15T fixtures used real tar/zstd and simulated transport and Dex responses. They did not restore live apps or contact remote storage. The repository check stops at stale embedded NativeChrome.kt. No APK was built.

## 2026-12-13 — Shell baseline

The pre-migration v1559 build contains 43,264 lines in assets/backend/tools/tools.sh. SHA-256 19ca4bf650173f69ad715df96cf559a11b588c443516664149fe4fb83ccbf719 matches the tools/tools.sh entry in eye1559/build/verified-hashes.json. The corresponding repository-build.log and components-build.log both verify 43,264 lines. The earlier repository snapshot at 4a3c6af (v1498) has 43,715 lines and matches the sibling source/tools/tools.sh. Use the v1559 artifact as the release baseline. Count LF bytes consistently with the roundtrip verifier.

## 2026-12-13 — Payload reports and native output

tools.sh 30,317 → 29,290 LF. The new payload_report controller handles prescan totals, restore estimates, storage, archive integrity and final count verification. It retains the manifest on failure and accepts either original archive suffix during a strict remote presence probe. Local verification checks the filesystem. Diagnostic collection validates final source and destination directories, rejects symlink leaves and syncs merged output before retiring source logs. Claude CLI reviewed both passes. The isolated 15T fixture covered both archive formats, simulated remote receipts, missing entries, failed size validation, changing restore selection and diagnostic merging. The payload batch passed 641 Rust tests with 20 ignored. Python discovery ran 39 with one platform skip.

### Native message contract

* Write new UI messages in Traditional Chinese. Use ui or fail in the foreground controller and terminal_text for native terminal notices. Both render Simplified Chinese with the same OpenCC product dictionary. Traditional output is unchanged. The web launch preference precedes SCRIPT_LANG and then stored language. The controller caches its choice for one foreground operation.
* For mixed output, translate the fixed wording with tr before interpolating a file, label, remote address or identifier. Keep data, log records and machine replies intact. A new callback carrying human text must declare its display field in event_field and add a display_fields_only case. The must callback also carries literal names, so translate its prompt at the producer.
* tests/native_language_test.py runs before the embedded APK check. It flags direct Han literals in terminal writes, simple stdout/stderr aliases and raw UI messages without an explicit translation. Two exact pre-existing install verification messages are frozen. Static checks cannot prove that indirect strings, arbitrary buffers or every new callback are localized. Add a bilingual fixture for each new output path.
* filewatch, netwatch and procwait now use terminal_text. The redundant Windows character table was retired. The 15T fixture compares each complete Simplified help screen to OpenCC t2s of the corresponding Traditional screen and checks a Traditional backup pathname byte-for-byte.

## 2026-12-13 — Application lists, Maps Timeline and system items

tools.sh 29,290 → 28,239 LF. list_session uses the existing MergeReport directly. It checks inventory counts even for a quiet refresh and guards publication against concurrent list edits. Version comparison aborts on uncertain identity. The changed-package marker is published only after success. Existing selection parsers handle legacy list promotion. Restore reads one installed package set and keeps Play markers. The four Xposed selftest predicates now check the fresh inventory request, controller route, owner alignment and classification count. The runtime hash update covers dex_check.sh only.

timeline_session handles source selection, preflight, deferred work, receipts and retirement. A retry contains only the remaining accounts. system_session handles local and streamed Wi-Fi and communications jobs. TelephonyUtil.restoreSession consumes two frames by design. It validates the first and imports the second. Remote payload publication must succeed before the current pointer is submitted. A failed or ambiguous pointer update leaves the generation for subsequent verified retention cleanup.

Claude CLI reviewed the list, Timeline and system paths and the follow-up changes. Isolated 15T fixtures in ../eye1559/list-v1559-isolated.py, timeline-v1559-isolated.py and communications-v1559-isolated.py covered concurrent edits, localized labels, invalid inventory, failed preflight, deferred account replay, shared-provider skip, timeout, two-frame input and remote pointer failure. They used synthetic data and mocked Android providers and transport. Rust Android checks passed, 651 tests passed with 20 ignored. Python discovery ran 41 with one Windows skip, both POSIX lease cases passed, and restore inventory passed 27 inventory and 10 preflight cases. Roundtrip, 71 selftest predicates, 72 capabilities, 30 copy routes and 172 licenses passed. Repository CI stops at the stale embedded NativeChrome.kt check. No APK or packaged speednative was rebuilt.

## 2026-12-13 — Native display, Dex and recovery

The source for this migration is tools/tools.sh under source-v1499. The successive LF counts were 28,239 → 27,709 → 27,104 → 26,599 → 26,550. The original packaged v1559 script had 43,264 LF. A line count includes cleanup of dead code and does not measure functional coverage.

* native_ui owns ANSI rendering, controlled failure reasons, the two-choice prompt and notification payloads. Non-TTY foreground controllers write to an inherited copy of the launcher output on fd 3. The controller keeps stdout for the event protocol. The TTY owner still controls the relay, pause/resume and progress line. Keep new display text in Traditional Chinese and translate the fixed parts through OpenCC before interpolation. Keep labels and paths literal.
* dex_client streams raw payloads, routes diagnostics separately and interprets structured messages. tool_diagnostics probes executable versions with argv. The existing RootDaemon lifecycle still owns startup and retry. Notification and foreground replies use bounded AF_UNIX frames without temporary result files.
* A foreground check must explicitly report inactivity to allow an operation when ignore-active is enabled. install_facts validates the plan and context from one daemon snapshot, including identity, table width and Android user. APK inventory generation stays native. The Shell reparse and unused glob sum are retired.
* android_settings pins the display user, persists timeout records before writing and verifies restoration. An unacknowledged write retains its marker. Stale recovery waits for the old daemon to exit and preserves external settings changes. A verified record lets interrupted cleanup resume without replaying the write. Keep the run directory while the original or uncertainty marker exists.
* appdetails-paths publishes a complete index through publish_file. Remote upload notes use a locked check and append. Media keys and known missing downloads use the same file-first native exact-line lookup.

Keep _restore_block_state and _speedbackup_cgfreezer_caps_file_ok until their isolated tests migrate. Preserve the current dex_check.sh assertions. Do not add compatibility branches to the controller for missing packaged binaries. Never deploy the modified launcher separately from its matching native binary.

Final verification used the isolated 15T runner. Android cargo checks and tests passed with 661 tests and 20 ignored. Python discovery ran 41 with one Windows skip. Both separate POSIX lease cases passed. The self-test checked 71 source predicates and 72 capabilities. The inventory suite passed 27 inventory and 10 preflight cases. Repository CI still reports the stale embedded NativeChrome.kt source. No release APK or packaged runtime was rebuilt.

Claude CLI reviews covered the changed paths. The screen marker deliberately blocks further writes if its removal fails. Recovery recognizes a verified marker before consulting the saved user. The upload note index is per-run scratch. The existing persistent upload ledger remains authoritative after a restart. Android fixtures used simulated daemon replies, app_process and settings. Live restore, actual WebUI choices and a live SMB or WebDAV endpoint were outside those fixtures.

## 2026-12-13 — RootDaemon, inventory, guard and stream clients

The working copy of tools/tools.sh went from 26,550 to 25,502 lines during the stream changes. The next changes reduced it to 24,199 lines. Counts use LF delimiters in source-v1499. This checkout still requires a matching native binary before deployment.

* stream_wait checks job identity and handles cancellation. stream_state publishes stream records. webdav_lifecycle and webdav_request handle socket discovery, owner checks and framed WebDAV requests. Binary data and HTTP receipts travel on separate descriptors. The compression progress reader is unchanged.
* root_daemon_client implements startup, readiness, retirement and the bounded Dex wire protocol. The kernel releases the startup lock on exit. A prewarm marker wakes a waiter, which verifies the socket before trusting it. Inventory calls preserve the empty Getlist target and validate batch schemas. Schema checks for the four framework sections use a real tab.
* guard_orchestrator reads observer results directly for WCHAN checks. A live PID list must agree with the count, package and Android user. The standalone foreground command emits active, top, alive and the PID list. Generic restore cleanup uses package-scoped scans and cgfreezer. Frozen HOME and IME writes keep a separate persisted identity marker. The fourth column of the frozen snapshot is the UID. The third contains CPU ticks. The marker is retained when reaping or identity verification fails.
* The Android fixtures use an isolated directory, the packaged classes.dex and the debug speednative. They cover daemon reuse, AppState, inventory, framework sections, observer output, empty writer cleanup and rejection of a mismatched user or package. No real application was restored. The WebDAV fixture exercises a rejected request without a live remote endpoint.

### Stage A guard transactions and admission

The working copy of tools/tools.sh now has 23,185 LF delimiters, down 1,014 from the previous checkpoint of 24,199. The device fixtures used a debug native build in an isolated directory. The packaged binary still needs to be rebuilt before deployment.

* freezer_transaction handles active, idle and recovery-only tokens. A failed handoff rolls back the exact token. Unconfirmed releases retain their journal. Backup retries stay token-scoped. Restore package recovery requires the original user and package.
* guard_lifecycle validates Java guard receipts. Only a matched negative release-all receipt allows independent recovery. An unverified reply leaves recovery state in place. guard_pause persists boot and process identity before suspension and retains only unresolved identities after partial resume.
* guard_policy classifies package risk, HOME and IME roles, scoped freezer admission and UID network policy. The original Baidu Netdisk exclusion, OnePlus launcher trim protection and option spellings are intentional compatibility decisions. Shell retains one in-memory decision keyed by the policy inputs. The native trim path requires a confirmed new installation and a fresh, complete inactive observer record after the batch coverage check.
* guard_orchestrator handles observer barriers, direct diagnostics and force-stop receipts. A batch acknowledgement does not prove the process is gone. The restore counter advances only for verified absence under the requested user and package.
* Device coverage includes a read-only test package probe with the packaged classes.dex and mock token, lifecycle and socket peers. Live HOME and IME mutation, live network publication and full application restore remain untested.

### Stage A audio, guard policy and session inputs

At the end of this stage tools/tools.sh had 23,074 LF delimiters. The 111-line reduction from 23,185 includes removal of obsolete event handlers. A matching native binary is required. The packaged runtime has not been updated.

* audio_playback validates the watcher's process identity, Android user and complete package lines. Each task owns its retry and warning state. After a stale snapshot, another attempt is allowed on a different failure reason or after a three-second cooldown. Unknown playback status retains the existing warning and continue behavior.
* Guard callbacks for package policy, selection identity and exclusion checks now run natively. Refused observer and UID network token handoffs trigger release. A failed release retains the journal.
* Backup, guard, payload reporting and prescan read the launcher's inherited descriptors directly. The previous g-next sender had no case in the Shell service. A regression test checks statically named session calls against the remaining handlers. Single-worker input carries the worker's original index. An explicitly empty worker row fails before any application callback.
* Icon preparation and metadata refresh share the profile update code. Dex still consumes a package request file. Icon and module results stay in memory. A changed module must be published even if the optional icon is missing. Streaming updates record a durable dirty marker and deduplicate the changed application list.

The isolated Android fixtures exercise the launcher descriptors, playback skip, empty prescan, excluded batch, repeated module attachment and freezer rollback. They do not change a live application's data or publish a backup. Stage A still has parent-owned guard token bindings and metadata callbacks. The transfer, prescan, backup and restore loops still have Shell services.

## 2026-12-13 — Remote stream transport and publication

The remote transport work started at 23,074 LF delimiters in tools/tools.sh. A matching speednative is required for these entry points. The packaged binary and APK are outside this source migration batch.

* webdav_runtime and dex_supervisor own the authenticated daemon lifetime, liveness checks and watchdog. A lost response after a write cannot trigger another upload. webdav_payload sends binary GET bodies directly to the caller, captures only PUT receipts and treats a zero-length tar response as a short read. The producer hands its ticket to webdav_publish. Recovery verifies the digest and size through Dex. Internal receipt names use the complete relative path digest, including the reader in metadata_index.
* smb_runtime builds the connection settings and private auth file. smb_stream owns the child lifetime and diagnostic capture, including binary stdin and stdout. Only a validated v4 part with a complete ready ticket and a successful producer may reach rename. Both persistent and one-shot clients require a matching listing first. The failed publication path can clean up the owned part and cannot issue a delete of the destination.
* remote_link tracks route changes and the original LAN peer. A loss starts a 15-second grace period. A monitor EOF does not clear a known loss. remote_inventory distinguishes an empty successful listing from an interrupted scan. SMB prescan contexts are compared in memory using a digest. The report no longer stages a second plaintext credential record.
* Device fixtures used a loopback HTTP server with the packaged Dex, a local smbclient test double, and synthetic network events. They checked binary payloads, rejected listings, aborted producers, deferred cleanup, HTTP 404, empty tar bodies and one parent-authorized MOVE. Production storage and installed application data were untouched.

The Shell services still coordinate transfer setup, higher-level scheduling, user decisions and cleanup. The archive compression progress reader is unchanged.

### Native restore, task state and diagnostic handoff

This batch began with 23,074 lines in tools/tools.sh and ended with 18,046, a net reduction of 5,028. The historical baseline is 42,649. The packaged speednative and APK still require the release step. Do not deploy the edited script alongside an older runtime.

* stream_restore validates the requested selection against the remote inventory. resume_scope binds a journal to the matching job. Publication consumes the SMB claim before rename to prevent replay when the outcome is unknown.
* local_session and menu_session own selection checks, menu mapping and local deletion approval. backup_storage handles mount resolution and rejects nonempty cleanup targets. device_startup and progress_steps share the existing native profile and progress readers.
* restore_inventory reads Android package facts, versions, APK paths and UID ownership through RootDaemon. json_ops emits framed metadata and payload summaries without the two temporary JSON summary files. The restore worker and direct CLI share pm_install and restore_report. The verification implementation is unchanged.
* debug_run and run_evidence own diagnostic lifecycle, sequence allocation, error tails and install evidence. Archive tails retain at most 200 lines from the last MiB. process_policy checks the process start time and preserves stronger inherited protection. tcp_trace configures per-run trace instances and rolls back failed setup.
* The remaining Shell services still coordinate application preparation, freeze tokens, remote transfers and backup and restore callbacks. Test fixtures cover isolated Android processes, loopback and mock transports. Full backup and restore on production storage remain unverified.

### Run ownership, worker leases and inventory

The next checkpoint reduces tools/tools.sh from 18,046 to 16,773 lines (1,273 net). The reduction from the historical 42,649-line baseline is 25,876 lines. The remaining Shell task services still own the top-level callbacks.

* run_scope and run_recovery handle stale run state. apk_workspace checks ownership before removing a staging tree. tty_session handles terminal relay lifetime.
* prescan_ops and list_session handle AppState retrieval, selection and ordering. schedule_run handles admission. The archive receipt and pipeline changes verify local outputs and consume stream receipts without changing the compression progress reader.
* local_worker validates the inherited lease descriptor. A shared admission lock synchronizes job creation with cancellation. Keep the nonblocking arm lock so a worker cannot start after a drain has gained exclusive access.
* smb_stream passes recursive inventory directly to the shared parser, with a 128 MiB limit per output stream. Oversize results fail without publishing a partial inventory. The Shell adapter still supplies snapshot context. smb_runtime checks the target generation before publishing a successful upload.
* Coverage includes Android root fixtures with mock SMB, real local archives and isolated worker processes. Production storage, full app restore and a live SMB server have not been exercised. The packaged binary and embedded APK have not been updated for this checkpoint.

## v1559 restore selection and daemon identity

The launcher now has 16,261 lines, down 512 from 16,773. The remaining task services still contain active orchestration.

* restore_selection reads the local or remote list, filters missing packages and builds SSAID rows in memory. It keeps the editable source intact. An approved SSAID selection is checked for changes before use. appstate_run validates the Android user for queue generation while allowing metadata-only scans.
* tasks/restore reads the batch on child FD 4, leaving launcher worker descriptors intact. It checks row counts before processing and uses the next parsed row for local APK preparation. Remote rows may carry a label alone. The package must come from staged metadata before applying data.
* guard_pin binds integrity checks to a daemon identity. A replacement daemon cannot confirm an earlier freeze. Remote deletion requires successful OPTIONS and a compatible provider. An unavailable probe blocks deletion.
* settings_startup and script_language handle startup configuration, rollback and OpenCC publication. remote_diagnostics handles redaction. Compression progress, install_verification.rs and packaged binaries are unchanged.
* Isolated Android checks exercise selection, mock installation and streams, worker descriptors, guard failure, configuration and script round trips. Full production restore and live remote services remain untested.

## v1559 top-down stream restore and prescan

The v1559 baseline was 42,649 lines. Use the working copy of tools/tools.sh to measure the current size. The staged launcher still requires the matching speednative build.

* stream_restore owns the two selection snapshots, metadata admission, missing-item result, execution order and cleanup. It calls Restore once for mixed app and media plans because Restore already runs media and the system tail. A failed media-only operation prevents the system tail from starting. Approved selections are required to remain regular files.
* prescan_ops owns the picker process, report inputs, blacklist checks, catalog generation, fast-skip records and approval receipts. The launcher retains its settings refresh, confirmation UI and the variables needed by the backup and restore callers. The dedicated prescan service is gone.
* remote_transfer calls upload_targets and upload_ledger directly. Each upload uses a private receipt directory. Nonstream cleanup passes the selected rows through FD 4, verifies the receipts, checks cancellation and calls metadata_index before returning. A failed receipt prevents payload retirement. WebDAV accounting declines ambiguous paths in unstructured logs.
* Download and restore share a checkpoint bound to the selection and archive identities. A missing checkpoint forces a new download. An invalid selection prevents reuse. The projected plan supplies the app, media, WiFi and communications choices to the restore entry points.
* smb_stream owns the external client for file retrieval, directory downloads, source checks, mkdir, directory verification and cleanup batches. It receives the private authentication file path and passes separate arguments to smbclient. Directory cache entries require confirmation from a new listing.
* Remaining Shell owners include WebDAV management, live network and settings state, backup and restore execution, initialization and cleanup. Keep the stage-only test entry until Stage F.

### v1559 remote controller and archive transactions

* The DAV controller owns managed jobs, their private control sockets and deadlines. Native inventory, restore staging, directory creation and orphan management call the transfer modules directly. Selection binds the cached view to the connection, roots and archive. It verifies the snapshot again before deletion and index replacement.
* Staged uploads require successful production, transfer and a receipt for the exact final name and size. Streaming tar and zstd still use the existing progress reader. The producer hands off a sealed ticket to the owner of the freeze lease. That owner requests finalization after checking the guard. A retry discards the previous ticket. The byte count is checked before SMB rename or WebDAV publication.
* Remote telephony restore downloads one private generation and unlinks it after opening. Validation and import rewind the same file descriptor. WebDAV and SMB restore source checks run before clearance.
* The two verification batches reached 15,574 and 15,045 lines in tools/tools.sh. The latter passed 17 library and 755 binary tests on Android, with 20 ignored, and 42 Python cases with one platform skip. Isolated device fixtures exercised localhost WebDAV, mock SMB, actual tar and zstd, cancellation and size mismatch. The packaged runtime and embedded APK remain unchanged during migration.

### Restore sources and remote link state

* The extraction controller owns local, streamed, staged and prefetched input. It validates the archive header before requesting clearance and registers the writer before releasing any payload bytes. The launcher still coordinates Android guard admission, clearance and release. Fixtures cover local and streamed tar and zstd, rejected roots, cancellation, and failed extraction. A real HOME or IME restore was outside this validation.
* The Rust remote client validates a bound endpoint on reconnect, pins SMB credentials per operation, and owns the connection precheck and transfer receipts. The local orphan cleanup verifies a fresh inventory after confirmation. The remaining launcher callbacks carry live state, lifecycle notifications and interactive decisions.
* The extraction and link batches reached 14,535 and 13,990 lines. The latter count includes removal of 198 empty lines left between retired functions. The link batch passed 17 library and 764 binary tests on Android, with 20 ignored. Python ran 40 cases including one platform skip. Repository validation still reported the deferred embedded NativeChrome.kt mismatch.

### Backup dispatch

* The workflow reads the selection and blacklist once. After fast skip, the serial controller directly dispatches APK and data operations. The parallel planner validates the full selection and UID and path exclusions before opening a pool. Once any job is submitted, the controller drains workers and merges evidence in order. It never replays a partially submitted batch serially.
* HMA and Thanox discovery uses a sorted directory scan with symlinks excluded. Reusing aggregate counts and fingerprints requires the complete ordered list of roots. Standalone and batch custom media use the same data controller. Worker process supervision, archive guard coordination, metadata commits and UI updates still involve the launcher.

### Resume and archive ownership

* The backup controller selects the installed rows, opens the resume scope after selection and runs prescan before dispatch. Each per-app upload uses its own private scope. A transfer receipt must match the current entry before the controller queues a resume record. A changed or missing payload invalidates a cached success. An inconclusive package manager query stops restore without retiring a valid receipt.
* The serial and parallel dispatch checkpoint had 13,806 lines in tools.sh. The resume checkpoint had 13,302. After review the Android suites passed 17 library and 773 binary cases with 20 ignored. The Python discovery suite ran 40 tests with one platform skip. The separate Git Bash launch tests passed.
* Directory and APK packaging now share tasks/pack.rs. An archive attempt owns its producer statuses and private staging file. It can retry an approved changed-read warning once, after quiescence. Publication requires a fresh guard check for any warning, successful compression and a matching transport receipt for remote destinations. The launcher supplies live guard tokens and progress settings.
* The restore application controller calls the installer and payload controller directly. Local workers rescan before their first write. tasks/restore_finish.rs orders worker receipts, treats a nonzero worker exit as failure even after a successful receipt, queues AppState only for complete payloads, and requires acknowledgement of writer cleanup before guard release. Extraction, Android guard lifetime, worker launch and notification state still cross the launcher boundary.

### Destination, inventory and remote recovery

* The backup controller prepares the destination, takes one package inventory snapshot and refreshes the installed set before dispatch. The package maps are staged in a private scope. A failed replacement restores the preceding generation. A missing authoritative response stops the job.
* Transfer sessions own route admission, discovery, live credential checks, deletion previews, and rollback of interrupted downloads. Recovery takes the operation lock on startup. A menu operation uses the lock it already owns. Symlinked backup directories are excluded from discovery. A changed connection or mismatched selection prevents deletion.
* The backup controller now invokes Wi-Fi and communications backup directly. Restore plans resolve archive codecs, sizes, tail overlap, and extraction failures in Rust. The launcher still supervises the Android workers and hosts live state shared by independent sessions.
* At the 11,982-line checkpoint the Android suites passed 17 library and 785 binary tests with 20 ignored. Python discovery ran 39 tests with one platform skip. The separate Git Bash launch tests passed. Isolated device fixtures covered rollback, local and remote payloads, selection, cancellation, and worker release. They did not modify a live HOME or IME.

### Restore selection and batch completion

* The Rust selection controller requests a fresh user-scoped snapshot before choosing any applications. It keeps HOME and IME ordering, checks the source user, and computes space requirements from the exact rows returned to the launcher. The obsolete shell row counter no longer overwrites the selection count.
* The batch controller now manages prefetch, metadata plans, package visibility, writer and pool drain, AppState flush, deferred Timeline recovery, Media, system items and the final report. An uncertain install or map update stops the loop. A malformed count still drains writers. Android guard operations, worker ownership and installer supervision remain with the launcher.
* Standalone Media and SSAID selection run through the same Rust controllers. Backup resume requires a terminal validated receipt in the current application's event window. An invalid event layout is logged and cannot create a receipt.
* At 11,481 lines the Android suites passed 17 library and 792 binary tests with 20 ignored. All nine isolated device fixture groups passed after the streaming fixture was updated to inspect the metadata cache files directly. The fixture for the batch tail exercises both normal and malformed row counts, simulated package status, a failed payload and the pre-thaw writer barrier. Live default HOME and IME were untouched.

### Archive publication and restore installation

* At 10,972 lines the native backup controller owns APK and data packing, retries, progress context, alternate codec retirement and metadata commit. The existing tar progress reader remains in use. Android tests passed 17 library and 798 binary cases, with 20 ignored. An isolated fixture exercised real tar output, local publication and a simulated SMB upload.
* At 10,461 lines a per-session cache reads restore metadata from a pinned regular file and checks its identity again before reuse. A speculative APK reader owns a private tree and joins before the next row. Local reads check the original descriptor and the selected archive again. A failed matching stream cannot be consumed as a hit.
* Installer policy, verification receipts and timing run in the restore controller. The launcher supplies the verification lease and SDK probe. The selected Android user must match USER_ID even on secondary profiles. PM code 78 means older SDK, while 79 denotes a parse failure and only a successful SDK probe can promote it to 78. APK verification ignores archived mode, owner and mtime for both speculative and ordinary extraction. Data verification still uses its payload policy.
* Android tests passed 17 library and 801 binary cases with 20 ignored. The Python suite ran 39 cases with one platform skip. The MSYS lease tests passed separately. Device testing uses temporary directories, synthetic metadata and a pre-install stop. It does not exercise a real package installation or change HOME or IME.

### Foreground workflow sessions and transfer state

* Beginning at 10,461 Shell lines, the foreground backup and restore launchers each open one workflow session. Rust owns selection, resume identity, remaining capacity, admission and application dispatch. A cancelled selection cannot start an installer or payload writer. The launcher still owns operation cleanup and the settings lease.
* The transfer controller now samples endpoint identity and authentication together on demand. Its exit receipt must agree with the process status. The dedicated transfer service was removed. The remote service still participates in network monitoring and changes to persistent launcher state.
* Local restoration uses the active Rust controller. A separate stream writer keeps a process group that the watchdog can terminate. The parent restricts forwarded messages and verifies the writer's exit receipt. Archive byte progress retains the existing readers.
* The admission check requires the packaged speedscan contract and checks Dex capabilities before worker dispatch. A missing contract fails closed. Scheduled runs requiring a decision return 65. Interactive prompts use the quiet native menu so its output cannot enter the controller protocol.

### Restore admission and backup accounting

* Internal clear uses the RootDaemon client with a single request per mutation. Only a complete pre-mutation guard receipt permits escalation. The ordinary quiet operation delegates to HiddenApiUtil, which resolves an Android package UID for internal_tree. The native helper waits for a stable empty process set before and after clearing. HOME and IME writes retain the separate frozen UID lease. Attempt abort is scoped to its nonce, including a lost BEGIN reply.
* External policy planning validates the user, package, UID, backing path and mount before choosing a writer destination. Derived storage can use a different mount and shared OBB backing. The Rust controller owns external prepare, repair and verification. It joins deferred external work before releasing the task.
* Inventory is decoded in memory. Completed rows are merged and ordered before guarded publication. Both App and Media list synchronization share the editor lock. The controller owns prescan estimates, manifest checks, run statistics and standalone Media completion. Persistent upload receipts and freeze recovery files remain on disk.
* Current validation uses temporary Android fixture trees, loopback WebDAV, simulated SMB and synthetic inventory. Real user data, launcher replacement, live IME restoration and installation on a personal profile are outside this fixture coverage.

### Archive publication, restore permissions and session diagnostics

* The archive journal records selection, attempt numbers and exactly one terminal outcome per completed attempt. A successful entry records validation even after a previous attempt failed. The publisher syncs manifest entries before removing incomplete markers. Standalone Wi-Fi backup leaves previous output in place on capture failure.
* Restore uses a UID-bound verification receipt and the existing RootDaemon client. The controller checks external storage mappings before each writer operation and waits for deferred repair. Post-state checks deduplicate package records and keep the HOME and IME release checks.
* Each foreground transfer owns its route reader and TCP diagnostic scope. The launcher supplies endpoint credentials and owns the health service lifetime and nested task handoff. The controller observes cancellation via the run marker and launcher liveness. Archive diagnostics, storage counters, progress notifications and terminal rendering run in Rust. The archive progress reader remains in use.
* A failed operation report leaves a separate marker in the verified result directory so final classification cannot authorize an automatic power action as a clean success. Failure to record either signal propagates to the caller.
* Isolated Android coverage includes loopback WebDAV, a simulated SMB client, archive publication and cancellation, stream progress with logging disabled, and OpenCC round trips including a deliberately invalid script. These tests do not establish compatibility with a live NAS or safe replacement of an active user's launcher or keyboard.

### Internal call paths checked during controller migration

| Entry | Current execution path | Remaining boundary |
| --- | --- | --- |
| Controller startup | session_startup prepares root_daemon_client and the existing supervisor for modes that need them | Launcher supplies runtime paths, user and daemon ownership |
| WebDAV | dav_job starts an isolated native worker via /proc/self/exe and unixsock webdav-managed | No shell in that worker launch. Discovery refresh and nested session handoff still use the launcher |
| Route shutdown | route_watch joins the reader, closes tracing, releases the binding and invokes staged_upload reconciliation | A failed handoff can still trigger launcher recovery. Health startup belongs to the parent |
| AppState | Metadata refresh passes a package set directly to prescan. Restore flush invokes the native queue processor. Capability validation and the secure default IME read use the existing Android clients | Role and foreground results still update launcher state. A failed capability contract blocks publication |
| Selection, navigation and timeline | selection_report owns diagnostic files, remote_navigation validates cancellation receipts and timeline_session owns deferred work | Selection state, settings refresh and some task actions still return through _remote_service |
| Web console | web_console::service still launches the entry script through /system/bin/sh | Replace the actual entry and preserve owner, progress, exit and cancellation semantics |
| Android framework helper | NativeFileClient directly starts the native file daemon. AppStateEngine and HiddenApiUtil call BoundedShell. AppWakeBlockUtil, HiddenApiRuntimeProbe and the TimelineUtil watchdog start shell commands | Audit command arguments, deadlines and watchdog ownership before replacing each call |
| Android host | LauncherActivity and RuntimeDeployment invoke shell setup. PartCleanupJobService pins tools.sh for recovery. ApkInstallActivity and UpdateRestartReceiver use privileged commands | Preserve deployment leases, cleanup ticket checks, package update and restart behavior |

A match in a comment, a backup manifest entry named start.sh, a process detector or a test fixture does not establish that a production path executes Shell. Check both ends of each request, including disconnect, timeout, cancellation, and recovery. An isolated native worker is a process boundary even when it bypasses Shell.

AppState evidence directories use exclusive creation. A retry allocates a new sequence without merging earlier receipts or following existing links. The result parser still requires the complete power record emitted by BatchResultFiles.java. The native isolated capability check runs in the same process with a distinct work directory. Its accepted feature set is scoped to that controller.
