import {useState} from "react";
import { ArrowUpRight, FolderOpen, Github, Info, Scale, ScrollText } from "lucide-react";
import config from "../src-tauri/tauri.conf.json";
import {Changelog} from "./Changelog";
import {Tag} from "./Decor";

export function About({project, folder, busy, updates, frequency, changeFrequency}: {project: () => void; folder: () => void; busy: boolean; updates: import("react").ReactNode; frequency:string|null; changeFrequency:(value:string)=>void}) {
  const [showChangelog, setShowChangelog] = useState(false);
  return <>
    <section className="about-brand card ornate"><div className="crest"><img src="/hero-crest.svg" alt=""/></div>
      <div className="about-info"><h2>APTextBridge</h2><p>《藍色星原：旅謠》日服繁體中文化工具</p>
        <div className="ver-tags"><Tag tone="gold">v{config.version}</Tag><Tag tone="lav">Rust / Tauri</Tag></div>
        <div className="about-version-actions">
          {updates}
          <button className="mini" aria-haspopup="dialog" onClick={()=>setShowChangelog(true)}><ScrollText/>更新日誌</button>
          <label className="update-frequency">程式更新檢查頻率
            <select disabled={frequency===null||busy} value={frequency??"startup"} onChange={e=>changeFrequency(e.target.value)}>
              <option value="startup">每次啟動時</option><option value="daily">一天</option>
              <option value="three_days">三天</option><option value="weekly">一週</option><option value="never">永不</option>
            </select>
          </label>
        </div>
      </div></section>
    <div className="steps">
      <section><small>I · EXTRACT</small><h3>取得台服資源包</h3><p>從台服提取文本與字型，或選用玩家分享的 .bin 資源包。</p></section>
      <section><small>II · INSTALL</small><h3>套用繁體中文</h3><p>關閉日服遊戲與啟動器後安裝。遊戲更新後可用「修復」核對檔案。</p></section>
      <section><small>III · RESTORE</small><h3>回復日服原檔</h3><p>在「備份與還原」選取日服原檔備份。更新後修復失敗時，可選舊備份跨版本還原。</p></section>
    </div>
    <div className="about-bottom">
      <section className="card ornate"><h2><Scale/>官方公平營運聲明</h2>
        <p>禁止在遊戲中使用外掛、第三方工具，或透過非正規管道儲值，不得以任何不正當方式破壞遊戲公平性或違反遊戲使用者協議。根據後台監控及玩家檢舉，如發現上述行為，將依據具體違規情節，採取扣除違規收益、凍結或封停遊戲帳號等一項或多項處置措施。</p>
        <p className="risk">您應充分了解並自願承擔使用本工具可能帶來的所有風險。若不接受請勿使用。</p>
      </section>
      <section className="card ornate"><h2><Info/>開發資訊</h2><p>遊戲中的所有資產皆歸開發商與營運商所有。隨著遊戲改版與演出方式變動，部分內容可能無法及時修改。</p>
        <button className="link-tile" onClick={project}><Github/>GitHub 專案主頁<ArrowUpRight/></button>
        <button className="link-tile" disabled={busy} onClick={folder}><FolderOpen/>工具資料夾<ArrowUpRight/></button>
      </section>
    </div>
    {showChangelog && <Changelog close={()=>setShowChangelog(false)}/>}
  </>;
}
