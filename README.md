# MicMute v3 (Rust Native)

極致輕量的 Windows 原生麥克風控制工具——使用純 Rust + Win32 + Direct2D + WASAPI + Raw Input 重寫。

單一可攜執行檔僅 **~650 KB**（相較 v2 Python/PyQt6 版的 84.75 MB 縮小 **130 倍以上**），常駐設定關閉時無 WebView2 背景進程佔用，靜音或隱藏浮窗時背景 **0% 輪詢開銷**。

---

## 核心特性

* **零鉤子延遲全局輸入（Windows Raw Input）**
  * 使用 `RegisterRawInputDevices (RIDEV_INPUTSINK)` 異步監聽全局鍵鼠，不掛載阻塞式的 `WH_MOUSE_LL` / `WH_KEYBOARD_LL` 低階鉤子——8000Hz 電競滑鼠零卡頓、大幅降低反作弊誤判。
  * 同時支援 **切換靜音（Toggle）** 與 **按住說話（Push-to-Talk）**，支援所有鍵盤組合鍵、功能鍵（F1–F24 / 小鍵盤 / CapsLock）、獨立修飾鍵（如 Right Alt / Right Ctrl）與滑鼠側鍵（X1 / X2 / 中鍵）。
  * 單鍵綁定在遊戲中按住 Shift/Ctrl（衝刺/蹲下）時仍可正常觸發，並具備 UAC/鎖屏防卡鍵自動釋放保護。
* **事件驅動 Windows Core Audio（WASAPI）**
  * 啟動自動讀取系統真實靜音狀態，並透過 `IAudioEndpointVolumeCallback` 與 `IMMNotificationClient` 即時雙向同步（耳機線控、Teams/Discord、`Win + Alt + K` 或中途插拔 USB/藍牙耳機皆自動跟隨）。
  * 支援選擇 **預設麥克風（同時同步預設裝置與預設通訊裝置）**、**所有錄音設備** 或 **指定單一麥克風**。
  * 緩存 `IAudioMeterInformation` 零額外 COM 開銷讀取即時音量峰值；內建記憶體合成的柔和雙音提示音（可關閉）。
* **2026 Liquid Glass 無邊框介面、多語言與彈性形變指示器**
  * Per-Monitor DPI v2 感知，提供 **靈動島（7 段即時諧波頻譜 + 寬度彈性收縮形變）**、**液態琉璃（360° 光學環 + 動態聲紋弧）** 與 **控制方徽（G² 連續超橢圓 + 對稱燈條）** 三種透亮液態玻璃樣式與小/中/大尺寸。
  * 內建按需背景 WASAPI 共享捕獲電平計與人耳感知對數曲線——即使沒有開啟語音軟體也能即時顯示麥克風音量波形；靜音或隱藏浮窗時立即釋放音訊流（0% CPU、不影響藍牙耳機音質）。
  * 鎖定指示器支援真正的 **滑鼠穿透（`WS_EX_TRANSPARENT` + `WS_EX_NOACTIVATE`）**，絕不搶焦點、不阻擋遊戲點擊，且完整支援多螢幕座標記憶。
  * 無邊框 Win11 Acrylic 液態玻璃設定視窗（按需惰性建立 WebView2，關閉視窗即銷毀歸零佔用；含 Apple 臨界阻尼彈簧分頁與 iOS 26 拉伸開關、指標追光高光與大氣極光預覽台，完整遵循系統「減少動態效果」與「減少透明效果」輔助設定）。
  * 內建 4 種介面語言（**简体中文 / 繁體中文 / English / 日本語**）一鍵即時切換，自動偵測系統語言。
* **智慧開機自啟與單實例喚醒**
  * 一般權限使用 `HKCU\Run`；管理員權限自啟自動改用 Windows 工作排程器（`/RL HIGHEST /SC ONLOGON`），避免開機彈出 UAC 視窗。
  * 重複開啟 `MicMute.exe` 時自動喚醒已執行實例的設定視窗。

---

## 下載與使用

1. 前往 [Releases](https://github.com/maolbsMd/MicMute/releases) 下載最新 `MicMute.exe`（無需安裝）。
2. 直接雙擊執行即可在系統匣使用：
   * **左鍵單擊托盤圖示**：切換靜音 / 開麥
   * **左鍵雙擊或中鍵點擊**：開啟設定視窗
   * **右鍵點擊**：快速切換模式、設備、指示器顯示/鎖定或退出
3. 可選命令列參數：
   * `MicMute.exe --settings`：啟動並直接開啟設定視窗
   * `MicMute.exe --multi`：允許啟動額外實例（開發測試用）

設定檔 `micmute_settings.json` 優先儲存在執行檔同目錄（便攜模式，並相容舊版 v2 設定自動遷移）；若目錄無寫入權限（例如 `Program Files`）則自動回退至 `%APPDATA%\MicMute\`。

---

## 從原始碼建置

需要 Rust 工具鏈（`x86_64-pc-windows-msvc`）與 Visual Studio C++ Build Tools / Windows SDK：

```powershell
git clone -b v3-rust https://github.com/maolbsMd/MicMute.git
cd MicMute
cargo test
cargo build --release
```

產出檔案位於 `target\release\MicMute.exe`。

---

## 專案結構

```text
src/
├── main.rs            # 主視窗訊息迴圈與應用協調器
├── audio.rs           # WASAPI 設備控制、事件回調與柔和提示音合成
├── input.rs           # Windows Raw Input 鍵鼠狀態機與快捷鍵錄製
├── overlay.rs         # Direct2D 60fps 彈性形變透明浮動指示器（靈動島 / 液態琉璃 / 控制方徽）
├── settings_ui.rs     # 無邊框 DWM Acrylic 宿主 + 惰性 WebView2 Liquid Glass 設定介面
├── ui/settings.html   # 2026 Liquid Glass 設定頁前端與物理彈簧引擎
├── tray.rs            # 鈦金曜石系統匣圖示、深淺色右鍵選單與 TaskbarCreated 恢復
├── d2d.rs             # Direct2D G² 超橢圓、幾何鏤空遮罩與彈簧物理求解器
├── theme.rs           # 系統深淺主題偵測、DWM Acrylic 無邊框與選單深色支援
├── config.rs          # JSON 設定讀寫、BOM 容錯與 v2 設定相容遷移
├── autostart.rs       # HKCU\Run 與工作排程器（管理員免 UAC）開機自啟
└── single_instance.rs # 跨權限 Mutex 單實例鎖與已執行實例喚醒
```

## License

[MIT](LICENSE)
