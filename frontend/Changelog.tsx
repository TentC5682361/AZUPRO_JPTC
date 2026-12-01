import {Modal} from "./Dialogs";

const releases = [
  {version: "早期 Python 版", changes: [
    "可從台服提取繁體中文文本與字型，匯出成 .bin 分享給日服玩家。",
    "提供中文化安裝、原檔備份與還原、更新後修復，以及可獨立套用的鏡頭反虛化設定。",
  ]},
  {version: "v0.1.0", changes: [
    "改用 Rust 處理文本、字型與 Unity 資產，搭配 Tauri 桌面介面。舊版資源包和日服備份可繼續使用。",
    "台服資源版號寫入 .bin。修復時若日服原文已改、台服仍是舊譯文，會保留新版日文並列出待更新的文字。",
    "備份清單顯示日服與中文包版號，最多保留三份歷史備份。支援跨版本還原，並可在修復或還原後清理舊版留下的還原資料夾。",
  ]},
  {version: "v0.2.0", changes: [
    "可分別檢查 GitHub 上的台服資源包與工具更新。下載時核對 SHA-256，程式更新後可原地替換並重新啟動。",
    "修復時可選新版 .bin，成功後會將新包存入目前備份，供下次修復使用。",
  ]},
  {version: "v0.2.1", changes: [
    "改善遊戲更新後的修復。已翻譯的文字區段移到新封包時，可核對日服清單並重建原檔備份。再次修復會略過內容相同的檔案。",
  ]},
  {version: "v0.2.2", changes: [
    "可逐份刪除歷史備份。選擇檔案、還原確認和作業結果都改用工具內的視窗。",
    "開啟工具時只尋找遊戲位置，開始安裝、修復或還原時才檢查遊戲與啟動器是否正在執行。",
  ]},
  {version: "v0.2.3", changes: [
    "每次開啟工具時會在背景檢查一次台服資源包。有更新時，日服安裝頁會顯示下載按鈕並在操作日誌提醒。",
  ]},
  {version: "v0.2.4", changes: [
    "「關於」新增更新日誌，可離線查看工具的歷次更新。",
  ]},
  {version: "v0.2.5", changes: [
    "線上發布的台服資源包版號低於已安裝或所選的資源包時，會跳過更新。自行提取並套用新版後，也能保留較新的版本。",
    "可在「關於」設定程式更新檢查頻率。啟動時若偵測到程式更新，會先詢問是否下載並重新啟動。",
    "重新整理安裝、提取、備份與關於頁面。側欄可切換深淺主題並記住選擇，各頁會顯示相關版本、作業狀態與更新提示。",
    "下載台服資源包或程式更新時會顯示下載百分比，切換頁面後也可從側欄查看進度。",
  ]},
];

export function Changelog({close}: {close: () => void}) {
  return <Modal title="更新日誌" cancel={close} wide>
    <div className="changelog" role="region" aria-label="工具版本紀錄" tabIndex={0}>
      {releases.map(({version, changes}) => <section key={version}>
        <h3>{version}</h3>
        <ul>{changes.map(change => <li key={change}>{change}</li>)}</ul>
      </section>)}
    </div>
  </Modal>;
}
