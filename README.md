# rust_zoomit

Windows 即時放大工具：放大時畫面不會凍結，程式照常運作，也能照常操作。

## 兩種模式
| 模式 | 預設快速鍵 | 說明 |
|---|---|---|
| 放大鏡 | `Ctrl+Alt+1` | 跟著滑鼠的圓形（或方形）放大鏡，滑鼠可以穿透它點擊下方的程式 |
| 全螢幕放大 | `Ctrl+Alt+2` | 整個螢幕放大，視角跟著游標移動，點擊位置正確 |

放大中：
- 直接滾動滾輪，或按 `Ctrl+Alt+↑/↓`，可以調整倍率（放大期間滾輪不會捲動畫面；關閉後恢復）
- 按 `Esc` 或再按一次開關鍵，即可關閉
- 支援多螢幕，游標移到哪個螢幕就放大哪個螢幕

快速鍵、倍率、放大鏡大小、形狀等都可以在設定檔裡改：
`%APPDATA%\rust_zoomit\config.toml`（系統匣圖示 → 右鍵 →「開啟設定檔」，改完選「重新載入設定」）。

## 建置
```powershell
cargo build --release
```
執行檔：`target\release\rust_zoomit.exe`。想要開機自動啟動，可以把捷徑放進 `shell:startup`。

## 技術
- 全螢幕：Magnification API（`MagSetFullscreenTransform`），由 DWM 放大
- 放大鏡：Windows.Graphics.Capture 擷取 → D3D11 shader 縮放 → DirectComposition 透明視窗
  （`WDA_EXCLUDEFROMCAPTURE` 讓它不擷取到自己）

## 已知限制
- 受 DRM 保護的影片在放大鏡裡會顯示為黑色
- 一般權限執行時，無法操作系統管理員權限的視窗
