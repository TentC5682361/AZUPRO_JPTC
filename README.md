<div align="center">
<img width="400" height="134" alt="azur_promilia_zh_tw_serif_white_glow" src="https://github.com/user-attachments/assets/06f82be7-47c0-474e-b9c7-fc4d14de0b62" />
</div>

<div align="center">

# 《藍色星原：旅謠》日服工具

[![Platform](https://img.shields.io/badge/Platform-Windows%20%7C%20JP%20Client-blue.svg)](#安裝與使用方式)
[![Language](https://img.shields.io/badge/Version-0.2.11%20-brightgreen.svg)](https://github.com/TentC5682361/AZUPRO_JPTC/releases/tag/APTextBridge)
[![Built](https://img.shields.io/badge/Built-Rust-orange)](#關於本專案)

> *可將中文文本安裝至日服客戶端，涵蓋介面文字與遊戲主要文本，不含任何圖片。*

</div>

---
<div align="center">
<img width="676" height="444" alt="image" src="https://github.com/user-attachments/assets/62f6e348-4833-4dcb-8d8f-e6d33f401e96" />
</div>

> [!CAUTION]
> **官方公平營運聲明**
> 
> 禁止在遊戲中使用外掛、第三方工具，或透過非正規管道儲值，不得以任何不正當方式破壞遊戲公平性或違反遊戲使用者協議。根據後台監控及玩家檢舉，如發現上述行為，將依據具體違規情節，採取扣除違規收益、凍結或封停遊戲帳號等一項或多項處置措施。
> 
> 修改資源包亦可能觸發反作弊或違反遊戲使用者協議。您應充分了解並自願承擔使用本工具可能帶來的所有風險。
>
> **若不接受請勿使用。**

---
## 關於本專案
本專案是基於 **Tauri（Rust 核心 + React 介面）** 打造的《藍色星原：旅謠》日服繁中化工具。工具內的所有作業皆由 Rust 核心執行。目的是讓玩家可在日服環境下以繁體中文遊玩。同時支援玩家間的資源互助，針對少數日服特規文本，亦會由工具內部字典機制進行處理。

> [!NOTE]
> **版本相容性**：尚未確定後續遊戲更新對本工具的影響程度。隨著遊戲未來改版與演出方式的變動，部分內容可能會有無法及時跟進修改的情況。

### 功能特點

- **玩家資源互助**

  跨服玩家互助機制，遊玩台服的玩家可一鍵提取在地化資源並分享給日服玩家使用。亦可使用者自行提取。
- **日服反虛化**  

  可選的反虛化選項，勾選後套用即可停用遊戲內的鏡頭虛化效果。
  
> [!NOTE]
> **改版維護**：遊戲更新後，維持勾選狀態再按 **「修復」**，工具會一併驗證鏡頭資源。
> 
> **還原**：取消勾選後點擊 **「套用畫面設定」**，即可還原原始鏡頭設定。

- **更新快速對應（測試中）**

  遊戲更新後，只需開啟本工具並點擊 **「修復」**，即可檢測中文包是否遭覆蓋並進行單檔修正；即使遇到大改版，仍可先以既有內容進行遊玩。
  
- **日配文本修訂（測試中）**

  因日配經過在地化，導致中文字幕與日配經常對不上，本功能僅針對主線的語音文本進行修訂，以更符合使用日配時的閱讀體驗。但不保證持續更新，預計包含1.0主線內容。

---
## 安裝與使用方式

1. 將遊戲更新至最新版本。
2. 下載[工具](https://github.com/TentC5682361/AZUPRO_JPTC/releases/tag/APTextBridge)。
3. 下載玩家或本專案提供的 `.bin`。
4. 開啟本工具，選擇剛才下載的 `.bin` 檔案。
5. 選擇遊戲安裝目錄並執行安裝，目錄結構如下：
   ```text
   AZUPRO_JP\ 
   ├── AzurPromiliaJP_Data <── 指向此遊戲安裝目錄即可
   ├── AntiCheatExpert
   ├── ...(略)
   └── AzurPromiliaJP.exe
   ```

- 未來更新請使用本工具的檢查功能，若有更新將會從本庫下載新版資源。

## Credits
* 遊戲中的所有資產傷或營運商所有，本人不擁有任何權利。
* 本工具之連網功能僅用於連線Github獲取更新，無上傳任何日誌。
* 因涉及資產解密問題，已經有人被警告，恕不提供本專案對封包處理的完整原始碼。同時工具本身亦不包含任何遊戲資產。
