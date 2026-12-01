import {useEffect, useRef, useState} from "react";
import {invoke} from "@tauri-apps/api/core";
import {ArrowRight, ArrowUp, File, Folder, FolderPlus} from "lucide-react";
import {Modal} from "./Dialogs";

export type PickOptions = {title:string; mode:"open"|"save"|"folder"; start:string; name?:string};
type Listing = {path:string; parent:string|null; drives:string[]; entries:[boolean,string][]};

export function FilePicker({title,mode,start,name="",done}:PickOptions & {done:(path:string|null)=>void}) {
  const [listing,setListing]=useState<Listing|null>(null), [address,setAddress]=useState(start);
  const [filename,setFilename]=useState(name), [filter,setFilter]=useState("");
  const [creating,setCreating]=useState(false), [newName,setNewName]=useState("");
  const [overwrite,setOverwrite]=useState(""), [error,setError]=useState(""), [busy,setBusy]=useState(false);
  const serial=useRef(0), addressField=useRef<HTMLInputElement>(null);
  const call=<T,>(action:string,input:string)=>invoke<T>("browse_path",{action,mode,base:listing?.path??start,input});
  async function navigate(input:string, action="list") {
    const token=++serial.current;
    setBusy(true);setError("");
    try {
      const dir=await call<Listing>(action,input);
      if(token!==serial.current)return;
      setListing(dir);setAddress(dir.path);setFilter("");setCreating(false);setNewName("");
      if(mode==="open"&&listing)setFilename("");
    } catch(e) {if(token===serial.current)setError(String(e))}
    finally {if(token===serial.current)setBusy(false)}
  }
  useEffect(()=>{void navigate(start);return ()=>{serial.current++}},[]);
  async function choose(input:string) {
    if(!input.trim())return;
    const token=++serial.current;
    setBusy(true);setError("");
    try {
      const file=await call<{path:string;exists:boolean}>("choose",input);
      if(token!==serial.current)return;
      if(mode==="save"&&file.exists)setOverwrite(file.path);
      else done(file.path);
    } catch(e){if(token===serial.current)setError(String(e))}
    finally{if(token===serial.current)setBusy(false)}
  }
  function cancel(){if(overwrite)setOverwrite("");else if(creating)setCreating(false);else done(null)}
  const locationChanged=address!==listing?.path;
  const input=mode==="folder"?(locationChanged?address:listing?.path??""):filename;
  const visible=listing?.entries.filter(([,n])=>n.toLocaleLowerCase().includes(filter.toLocaleLowerCase()))??[];
  return <Modal title={overwrite?"覆寫資源包":title} wide cancel={cancel}>
    {overwrite?<><div className="notice-body warning"><p>同名檔案已存在。是否覆寫？{"\n"}{overwrite}</p></div>
      <div className="dialog-actions"><button autoFocus className="mini" onClick={()=>setOverwrite("")}>取消</button>
        <button className="mini accept" onClick={()=>done(overwrite)}>覆寫</button></div></>:<>
      <form className="picker-bar" onSubmit={e=>{e.preventDefault();void navigate(address)}}>
        <button type="button" className="dialog-icon" aria-label="上一層" title="上一層" disabled={busy||!listing?.parent} onClick={()=>void navigate(listing!.parent!)}><ArrowUp size={16}/></button>
        <input ref={addressField} aria-label="資料夾路徑" value={address} onChange={e=>setAddress(e.target.value)}/>
        <button className="dialog-icon" title="前往資料夾" aria-label="前往資料夾" disabled={busy}><ArrowRight size={16}/></button>
        {mode!=="open"&&<button type="button" className="dialog-icon" title="新增資料夾" aria-label="新增資料夾" disabled={busy||!listing} onClick={()=>setCreating(!creating)}><FolderPlus size={17}/></button>}
      </form>
      {creating&&<form className="picker-bar" onSubmit={e=>{e.preventDefault();void navigate(newName,"mkdir")}}>
        <input autoFocus aria-label="新資料夾名稱" placeholder="新資料夾名稱" value={newName} onChange={e=>setNewName(e.target.value)}/>
        <button className="mini" disabled={busy||!newName.trim()}>建立</button></form>}
      <div className="picker-tools"><select aria-label="磁碟機" value={listing?.drives.find(d=>listing.path.toLowerCase().startsWith(d.toLowerCase()))??""}
        onChange={e=>void navigate(e.target.value)} disabled={busy}><option value="" disabled>磁碟機</option>{listing?.drives.map(d=><option key={d}>{d}</option>)}</select>
        <input type="search" aria-label="篩選名稱" placeholder="篩選名稱" value={filter} onChange={e=>setFilter(e.target.value)}/></div>
      <div className="picker-entries" aria-label="資料夾內容" aria-busy={busy}>{visible.map(([dir,n])=>
        <button key={n} disabled={busy} className={(dir?"dir":"")+(!dir&&filename===n?" chosen":"")} onClick={()=>dir?void navigate(n):setFilename(n)}
          onDoubleClick={()=>{if(!dir)void choose(n)}}>{dir?<Folder size={16}/>:<File size={16}/>}<span>{n}</span></button>)}
        {!visible.length&&<p>{busy?"讀取中…":listing?"沒有符合的項目":"請輸入資料夾路徑"}</p>}</div>
      {mode!=="folder"&&<label className="picker-name">檔案名稱<input value={filename} onChange={e=>setFilename(e.target.value)}
        onKeyDown={e=>{if(e.key==="Enter"&&!busy)void choose(filename)}} placeholder="*.bin"/></label>}
      {error&&<p className="picker-error" role="alert">{error}</p>}
      <div className="dialog-actions"><button className="mini" onClick={()=>done(null)}>取消</button>
        <button className="mini accept" disabled={busy||!input.trim()} onClick={()=>void choose(input)}>{mode==="save"?"儲存":mode==="folder"?"選擇此資料夾":"開啟"}</button></div>
    </>}
  </Modal>;
}
