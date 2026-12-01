import {Fragment,useEffect,useRef,useState,type ReactNode} from "react";
import {createRoot} from "react-dom/client";
import {Channel,invoke} from "@tauri-apps/api/core";
import {listen} from "@tauri-apps/api/event";
import {useDialogs} from "./Dialogs";
import {Download,Upload,History,Info,FolderOpen,X,ScrollText,Files,Folder,Package,Check,ArchiveRestore,Moon,Sun} from "lucide-react";
import "./style.css";
import "./layout.css";
import {About} from "./About";
import {UpdateButtons, type Kind, type Update} from "./UpdateButtons";
import {BackupList, type Backup} from "./BackupList";
import {Sky, Tag} from "./Decor";
import config from "../src-tauri/tauri.conf.json";

const tabs=["日服安裝","台服提取","備份與還原","關於"] as const;
const titles=["日服繁體中文化安裝工具","台服文本資產提取工具","日服備份與還原","關於本工具"];
const icons=[Download,Upload,History,Info];
type InfoState={jp:string;tw:string;home:string;installed:boolean;camera:boolean;updated:boolean;jpVersion:string|number;twVersion:string|number;backup:string;backupRoot:string;backupVersion:string|number;installedTwVersion:string|null;history:Backup[];historyError:string|null;running:string[]};
const initial:InfoState={jp:"",tw:"",home:"",installed:false,camera:false,updated:false,jpVersion:"",twVersion:"",backup:"",backupRoot:"",backupVersion:"",installedTwVersion:null,history:[],historyError:null,running:[]};
type Result={summary:string;rows:[string,string|number][];output:string;warnings?:string[]};
type Log={text:string;time:string};
type DownloadProgress={stage:"downloading";percent:number}|{stage:"verifying"|"restarting"};
const core=<T,>(request:Record<string,unknown>)=>invoke<T>("run_core",{request});
const label="《藍色星原：旅謠》";
type Theme="dark"|"light";
function savedTheme():Theme{try{return localStorage.getItem("theme")==="light"?"light":"dark"}catch{return "dark"}}
// Rust 回傳的固定結果字串對應標籤顏色
const tones:Record<string,string>={"已寫入":"ok","已還原":"ok","已匯出":"ok","已符合設定":"ok","尚待修復":"warn"};
const isPath=(k:string)=>k.includes("\\")||/\.\w+$/.test(k);
function App(){
 const {dialog,pick,ask,message}=useDialogs();
 const [page,setPage]=useState(0),[info,setInfo]=useState(initial),[share,setShare]=useState(""),[camera,setCamera]=useState(false);
 const [busy,setBusy]=useState(true),[logs,setLogs]=useState<Log[][]>([[],[],[]]),[results,setResults]=useState<(Result|null)[]>([null,null,null]);
 const owner=useRef(0),locked=useRef(true),list=useRef<HTMLDivElement>(null);
 const [selection,setSelection]=useState<number|null>(null);
 const [includeChanged,setIncludeChanged]=useState(false);
 const selected=info.history.find(b=>b.generation===selection);
 const [updates,setUpdates]=useState<Record<Kind,Update|null>>({pack:null,program:null});
 const [downloadStatus,setDownloadStatus]=useState<{kind:Kind;text:string}|null>(null);
 const packComparison=useRef(0),[checkingPack,setCheckingPack]=useState(false);
 const [frequency,setFrequency]=useState<string|null>(null),[checkingProgram,setCheckingProgram]=useState(true);
 const [programOffer,setProgramOffer]=useState<Update|null>(null);
 const [aboutStatus,setAboutStatus]=useState("");
 const [theme,setTheme]=useState<Theme>(savedTheme);
 useEffect(()=>{document.documentElement.dataset.theme=theme;try{localStorage.setItem("theme",theme)}catch{}},[theme]);
 async function checkStartupProgram(){
  try{
   const schedule=await core<{frequency:string;due:boolean}>({action:"program_update_schedule"});
   setFrequency(schedule.frequency);
   if(!schedule.due)return;
   const r=await core<Update>({action:"check_update",kind:"program"});
   setUpdates(old=>({...old,program:r}));
   if(r.scheduleWarning)log(r.scheduleWarning,3);
   if(r.available)setProgramOffer(r);
  }catch(e){log("未能自動檢查程式更新，可在「關於」手動重試。 "+String(e),0);setFrequency(old=>old??"startup")}
  finally{setCheckingProgram(false)}
 }
 async function changeFrequency(value:string){
  if(!lock())return;
  try{
   await core({action:"set_program_update_frequency",frequency:value});
   setFrequency(value);
  }catch(e){await notifyError(e)}finally{unlock()}
 }
 function confirmProgramDownload(r:Update){
  return ask(r.detail+"\n"+r.name+"\n\n是否下載更新並重新啟動工具？",{title:"偵測到程式更新",confirmText:"下載更新"});
 }
 async function downloadUpdate(kind:Kind,r:Update){
  const channel=new Channel<DownloadProgress>();
  let active=true;
  channel.onmessage=event=>{
   if(!active)return;
   const text=event.stage==="downloading"?`下載中 ${event.percent}%`:event.stage==="verifying"?"下載 100% · 驗證中":"正在重新啟動…";
   setDownloadStatus({kind,text});
  };
  setDownloadStatus({kind,text:"正在準備下載…"});
  try{return await invoke<Update>("run_core",{request:{action:"download_update",kind,jp:info.jp,share,id:r.id,hash:r.hash},onDownload:channel})}
  finally{active=false;setDownloadStatus(null)}
 }
 useEffect(()=>{
  if(!programOffer||busy)return;
  setProgramOffer(null);
  if(frequency==="never"||!lock())return;
  (async()=>{if(await confirmProgramDownload(programOffer))await downloadUpdate("program",programOffer)})()
   .catch(notifyError).finally(unlock);
 },[programOffer,busy,frequency]);
 function resetPack(){packComparison.current++;setCheckingPack(false);setUpdates(old=>({...old,pack:null}))}
 function changeShare(path:string){setShare(path);resetPack()}
 async function checkStartupPack(jp:string){
  const comparison=++packComparison.current;
  setCheckingPack(true);
  try{
   const r=await core<Update>({action:"check_update",kind:"pack",jp,share:""});
   if(comparison!==packComparison.current)return;
   setUpdates(old=>({...old,pack:r}));
   if(r.available)log("台服資源包可下載更新："+r.detail,0);
  }catch(e){
   if(comparison===packComparison.current)log("未能檢查台服資源包更新，可按「檢查資源包更新」重試。 "+String(e),0);
  }finally{if(comparison===packComparison.current)setCheckingPack(false)}
 }
 async function update(kind:Kind,download:boolean){
  if(!lock())return;
  const expected=updates[kind];
  try{
   if(download&&!expected)return;
   const r=download&&expected?await downloadUpdate(kind,expected):await core<Update>({action:"check_update",kind,jp:info.jp,share});
   if(r.path){setShare(r.path);r.available=false;r.detail=`已下載並選取（版本 ${r.version??"未知"}）`;log(r.detail)}
   setUpdates(old=>({...old,[kind]:r}));
   if(r.scheduleWarning)log(r.scheduleWarning,3);
   if(kind==="program"&&!download&&r.available&&await confirmProgramDownload(r))await downloadUpdate(kind,r);
  }catch(e){setUpdates(old=>({...old,[kind]:null}));await notifyError(e)}finally{unlock()}
 }
 function updateButtons(kind:Kind){return <UpdateButtons kind={kind} busy={busy} checking={kind==="pack"?checkingPack:checkingProgram} result={updates[kind]} progress={downloadStatus?.kind===kind?downloadStatus.text:undefined} run={download=>void update(kind,download)}/>}
 const crossVersion=includeChanged || selected?.compatible===false;
 function selectBackup(generation:number|null){setSelection(generation);setIncludeChanged(false)}
 function log(text:string,p=owner.current){
  if(p===3){setAboutStatus(text);return}
  setLogs(old=>old.map((v,i)=>i===p?[...v,{text,time:new Date().toLocaleTimeString("zh-TW",{hour12:false})}]:v))
 }
 function unlock(){locked.current=false;setBusy(false)}
 function lock(){if(locked.current)return false;locked.current=true;setBusy(true);owner.current=page;if(page===3)setAboutStatus("");return true}
 async function notifyError(e:unknown){log(String(e));await message(String(e),{title:"作業未完成",kind:"error"})}
 async function status(){const i=await core<InfoState>({action:"status",jp:info.jp,tw:info.tw});setInfo(i);return i}
 useEffect(()=>{let stop:undefined|(()=>void);
  void checkStartupProgram();
  (async()=>{stop=await listen<string>("core-progress",e=>log(e.payload));log("正在偵測遊戲位置…");
   const i=await core<InfoState>({action:"detect",tw:localStorage.getItem("tw_game")||""});setInfo(i);setCamera(i.camera);log(i.jpVersion?"日服資源版本 "+i.jpVersion:"就緒");
   void checkStartupPack(i.jp);
  })().catch(notifyError).finally(unlock);return ()=>stop?.()
 },[]);
 useEffect(()=>{if(info.tw)localStorage.setItem("tw_game",info.tw)},[info.tw]);
 useEffect(()=>{if(list.current)list.current.scrollTop=list.current.scrollHeight},[logs,page]);
 async function browse(region:"jp"|"tw"|"share"){
  if(!lock())return;
  try{const p=region==="share"
    ?await pick({title:"選擇台服資源包",mode:"open",start:share?share.slice(0,share.lastIndexOf("\\")+1):info.home,name:share.split("\\").pop()})
    :await pick({title:region==="jp"?"選擇日服遊戲資料夾":"選擇台服遊戲資料夾",mode:"folder",start:info[region]||info.home});
   if(typeof p!=="string")return;if(region==="share"){changeShare(p);return}
   const i=await core<InfoState>({action:"status",jp:info.jp,tw:info.tw,[region]:p});
   if(!i[region])throw new Error("找不到該地區的遊戲資料夾");
   setInfo(i);
   if(region==="jp"){selectBackup(null);resetPack();setCamera(i.camera)}
  }catch(e){await notifyError(e)}finally{unlock()}
 }
 async function folder(path:string){if(!path||!lock())return;try{await core({action:"open",path})}catch(e){await notifyError(e)}finally{unlock()}}
 async function perform(action:string){
  if(!lock())return;
  try{
   const source=selected?`備份 ${selected.slot}`:"目前安裝的備份";
   const backupVersion=(selected?selected.jpVersion:info.backupVersion)||"未知";
   const restorePrompt=crossVersion?
    `目前日服版本：${info.jpVersion||"未知"}\n${source}的日服版本：${backupVersion}\n\n是否將備份內的日服原檔寫回？已更新的同名檔案會被覆寫，已移除的檔案會補回。還原後請從官方啟動器檢查更新。`:
    `是否使用${source}還原日服原檔？`;
   const repairPrompt=share?`使用所選的台服資源包修復？\n${share}\n\n完成後，備份會沿用這份資源包。`:"使用目前備份內的台服資源包驗證及修復？";
   const prompt=action==="restore"?restorePrompt:action==="repair"?repairPrompt:action==="graphics"&&!camera?"是否還原反虛化設定？":"";
   if(prompt&&!await ask(prompt,{title:tabs[page],kind:"warning"}))return;
   let output=null;
   if(action==="export"){output=await pick({title:"儲存台服資源包",mode:"save",start:info.home,name:"APText-TW"+(info.twVersion?"-v"+info.twVersion:"")+".bin"});if(!output)return}
   if(["install","repair","restore"].includes(action))resetPack();
   log(({install:"開始安裝繁體中文化補丁",repair:"正在驗證中文包完整性",restore:"正在還原日文版",export:"正在提取台服資產",graphics:"正在套用畫面設定"} as Record<string,string>)[action]);
   const result=await core<Result>({action,jp:info.jp,tw:info.tw,share,camera,output,...(action==="restore"?{crossVersion,...(selected?{slot:selected.slot,generation:selected.generation}:{})}:{})});
   setResults(prev=>prev.map((v,i)=>i===page?result:v));log(result.summary);result.warnings?.forEach(warning=>log(warning,page));
   const i=await status();if(action==="graphics")setCamera(i.camera);
   await message([result.summary,...(result.warnings||[])].join("\n"),{title:action==="install"?"補丁完成":"作業完成",kind:result.warnings?.length?"warning":"info"})
  }catch(e){await notifyError(e);await status().catch(()=>{})}finally{unlock()}
 }
 async function removeBackup(b:Backup){
  if(!lock())return;
  try{
   const confirmed=await ask(`日服版本　${b.jpVersion||"未知"}\n補丁版本　${b.twVersion??"未知"}\n\n確定永久刪除這份歷史備份？`,{title:`刪除歷史備份 ${b.slot}`,kind:"warning",confirmText:"刪除",danger:true});
   if(!confirmed)return;
   await core({action:"delete_backup",jp:info.jp,slot:b.slot,generation:b.generation});
   if(selection===b.generation)selectBackup(null);
   log(`已刪除歷史備份 ${b.slot}`);await status();
  }catch(e){await status().catch(()=>{});await notifyError(e)}finally{unlock()}
 }
 const result=results[page];
 const tip=downloadStatus?(downloadStatus.kind==="pack"?"資源包":"程式")+downloadStatus.text:busy?"處理中，請稍候…":page===0&&updates.pack?.available?"有新的台服資源包！":page===0&&info.updated?"遊戲更新了，記得修復":["安裝前先關閉遊戲喔","從台服帶點譯文回來","最多保留三份備份","星臨者，旅途愉快"][page];
 const verTag=(name:string,v:string|number)=>v?<Tag tone="ok"><Check/>{name} {v}</Tag>:<Tag>{name} 尚無資料</Tag>;
 function field(title:string,value:string,onBrowse:()=>void,tags:ReactNode,{share=false,extra=null}:{share?:boolean;extra?:ReactNode}={}){
  const Icon=share?Package:Folder;
  return <div className="field"><div className="field-head"><label>{title}</label><span className="tags">{tags}</span></div>
   <div className="field-row"><div className="input-wrap"><Icon/><input aria-label={title} readOnly value={value} title={value} placeholder={share?"選擇 .bin 資源包":"尚未選擇"}/></div>
    <button className="mini" disabled={busy} onClick={onBrowse}><FolderOpen/>瀏覽…</button>
    {share&&<button title="清除資源包" aria-label="清除資源包" className="mini icon quiet" disabled={busy||!value} onClick={()=>changeShare("")}><X/></button>}{extra}</div>
   {share&&updateButtons("pack")}</div>
 }
 const installedTag=info.installed?<Tag tone="lav">{page===2?"當前中文包":"已安裝中文包"} {info.installedTwVersion??"版本未知"}</Tag>:<Tag>{page===2?"未安裝中文包":"尚未安裝中文包"}</Tag>;
 const primary=<button className={"primary"+(page===2?" gold":"")} disabled={busy||(page===0?(!info.jp||(!info.installed&&!share)):page===1?!info.tw:(!info.installed&&!selected))} onClick={()=>perform(page===0?(info.installed?"repair":"install"):page===1?"export":"restore")}><img src="/start-emblem.svg" alt=""/>{page===0?(info.installed?"修復":"安裝"):page===1?"提取資產":(crossVersion?"跨版本還原":selected?`還原備份 ${selected.slot}`:"還原日文")}<img src="/sparkle-tr.svg" alt=""/></button>;
 return <div className="app"><aside><img className="brand" src="/azur_promilia_zh_tw_serif_white_glow.png" alt={label}/>
  <nav>{tabs.map((t,i)=>{const Icon=icons[i];return <Fragment key={t}>{i===3&&<div className="sep"/>}<button aria-current={page===i?"page":undefined} onClick={()=>setPage(i)}><Icon/>{t}{page===i&&<b>✦</b>}</button></Fragment>})}</nav>
  <div className="side-foot"><span className="bubble" role="status">{tip}</span><img className="kibo" src="/kibo.png" alt="奇波助手"/>
   <div className="side-meta"><small>v{config.version}</small><button className="theme-toggle" title={theme==="dark"?"切換為雪原（淺色）":"切換為星夜（深色）"} aria-label="切換主題" onClick={()=>setTheme(theme==="dark"?"light":"dark")}>{theme==="dark"?<Sun/>:<Moon/>}</button></div></div></aside>
 <main><Sky/><header><div><h1>{titles[page]}</h1><span className="game">藍色星原：旅謠<em>Azur Promilia</em></span></div><span className={"badge"+(busy?" working":"")} role="status"><i/>{busy?"處理中":"就緒"}</span></header>
 {page===3?<About updates={<>{updateButtons("program")}{aboutStatus&&!downloadStatus&&<small role="status">{aboutStatus}</small>}</>} frequency={frequency} changeFrequency={changeFrequency} busy={busy||!info.home} folder={()=>folder(info.home)} project={()=>void invoke("open_project_page").catch(e=>message(String(e),{kind:"error"}))}/>:
 <><section className="form card ornate">{page===0?<>
   {field("日服遊戲資料夾",info.jp,()=>browse("jp"),<>{verTag("日服資源版本",info.jpVersion)}{info.updated&&<Tag tone="warn">遊戲已更新，可進行修復</Tag>}</>)}
   {field("台服資源包",share,()=>browse("share"),installedTag,{share:true})}</>
  :page===1?<>{field("台服遊戲資料夾",info.tw,()=>browse("tw"),verTag("台服資源版本",info.twVersion))}<p className="note">按「提取資產」後選擇 .bin 儲存位置。資源版本會寫入檔案，改檔名也能辨識。</p></>
  :field("日服遊戲資料夾",info.jp,()=>browse("jp"),<>{verTag("日服資源版本",info.jpVersion)}{installedTag}</>,
    {extra:(info.backup||info.history.length>0)&&<button className="mini quiet" title="開啟備份位置" disabled={busy} onClick={()=>folder(info.backupRoot)}><ArchiveRestore/>備份位置</button>})}</section>
 {page===2?<BackupList backups={info.history} selected={selected} onSelect={selectBackup} busy={busy} installed={info.installed}
   error={info.historyError} crossVersion={crossVersion} onChangeMode={setIncludeChanged} onDelete={removeBackup} action={primary}/>:
 <div className="actions card ornate">{page===0&&<><label className="toggle"><input type="checkbox" checked={camera} disabled={busy||!info.jp} onChange={e=>setCamera(e.target.checked)}/><span/>反虛化</label><button className="graphics" disabled={busy||!info.jp||(!camera&&!info.camera)} onClick={()=>perform("graphics")}>套用畫面設定</button></>}
  <span className="hint">{page===0?(info.installed?"遊戲更新後按「修復」核對檔案":"安裝前請關閉日服遊戲與啟動器"):"提取前請確認台服資料夾正確"}</span>{primary}</div>}
 <div className="logs"><section className="card"><h2><Files/>檔案處理結果{result&&<span className="count">{result.rows.length}</span>}<button className="mini sm icon" title="開啟輸出資料夾" aria-label="開啟輸出資料夾" disabled={busy||!result?.output} onClick={()=>folder(result!.output)}><FolderOpen/></button></h2>
  <div className="scroll">{!result?.rows.length?<div className="empty">尚無處理結果<br/>執行作業後會列出每個檔案的狀態</div>:<table><thead><tr><th>項目</th><th>結果</th></tr></thead><tbody>{result.rows.map(([k,v],n)=><tr key={n}><td className={isPath(k)?"path":""}>{k}</td>{typeof v==="number"?<td className="num">{v}</td>:<td>{tones[v]?<Tag tone={tones[v]}>{v}</Tag>:v}</td>}</tr>)}</tbody></table>}</div></section>
  <section className="card"><h2><ScrollText/>操作日誌</h2><div className="scroll entries" ref={list}>{logs[page].length?logs[page].map((v,i)=><p key={i}><time>{v.time}</time><span>{v.text}</span></p>):<div className="empty">尚無操作紀錄</div>}</div></section></div></>}
 </main>{dialog}</div>
}
document.documentElement.dataset.theme=savedTheme();
createRoot(document.getElementById("root")!).render(<App/>);
