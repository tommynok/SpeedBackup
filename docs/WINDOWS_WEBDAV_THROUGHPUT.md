# Windows WsgiDAV 大檔下載

適用於以 Python WsgiDAV 和 Cheroot 提供 WebDAV 服務的 Windows 主機。SpeedBackup Server 的 Go 執行檔、NAS 和 Android APK 都不會載入此工具。

在原本啟動 WsgiDAV 的 Python 環境及工作目錄中，將命令開頭的 `wsgidav` 改為 `python C:\path\to\ci\wsgidav_fast.py`。保留原有的設定檔、帳號、TLS、綁定位址與分享路徑。範例使用已設定好認證的服務設定檔。

```powershell
python C:\path\to\ci\wsgidav_fast.py --config .\wsgidav.yaml
```

這個啟動方式只對該程序的 Cheroot TCP 監聽器生效。它會嘗試將低於 4 MiB 的 SO_SNDBUF 調至 4 MiB。系統若拒絕，會輸出警告並繼續使用可用設定。連線數多時請留意記憶體用量。切回原本啟動命令即可取消。未修改全域 TCP 或防火牆設定。

測量時應分開記錄 PUT、MOVE、結果不明後的完整讀回、恢復 GET 及解包。上傳和下載由不同端傳送。可以用同一個大檔比較一般下載和備份還原的速度。一般下載也很慢時，先核對伺服器的傳送緩衝區、往返延遲、磁碟和網路。一般下載很快時，再檢查客戶端的驗證與解包。

實測環境為 Windows、WsgiDAV 4.4.1、Cheroot 及小米 13。啟動器使用 Cheroot 的 prepare 掛鉤。升級這些套件後請在實際網路上複測。
