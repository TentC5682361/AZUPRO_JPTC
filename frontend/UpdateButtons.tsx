import {Download, RefreshCw} from "lucide-react";

export type Kind = "pack" | "program";
export type Update = {id:number; name:string; hash:string; url:string; available:boolean; detail:string; path?:string; version?:number|null; scheduleWarning?:string};
export function UpdateButtons({kind, busy, checking, result, progress, run}:{kind:Kind;busy:boolean;checking:boolean;result:Update|null;progress?:string;run:(download:boolean)=>void}) {
  return <div className={"update-controls"+(result?.available?" available":"")}>
    <button className={"mini sm"+(result?.available?" quiet":"")} disabled={busy||checking} onClick={()=>run(false)}><RefreshCw/>{kind==="pack"?(checking?"正在檢查資源包…":"檢查資源包更新"):(checking?"正在檢查程式…":"檢查程式更新")}</button>
    {result?.available && <button className="mini sm lav" disabled={busy} onClick={()=>run(true)}><Download/>下載更新</button>}
    {result && <small role="status" title={result.name+" · SHA-256 "+result.hash}>{result.name} · {progress??result.detail}</small>}
  </div>;
}
