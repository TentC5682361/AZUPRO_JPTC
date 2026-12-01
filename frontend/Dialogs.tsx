import {useLayoutEffect, useId, useRef, useState, type ReactNode} from "react";
import {CircleAlert, Info, X} from "lucide-react";
import {FilePicker, type PickOptions} from "./FilePicker";
import "./dialogs.css";

export function Modal({title, cancel, children, wide=false}: {title:string; cancel:()=>void; children:ReactNode; wide?:boolean}) {
  const ref = useRef<HTMLDialogElement>(null);
  const id = useId();
  useLayoutEffect(() => {
    const node = ref.current!;
    node.showModal();
    return () => node.close();
  }, []);
  return <dialog ref={ref} aria-labelledby={id} className={"bridge-dialog"+(wide?" picker":"")}
    onCancel={e=>{e.preventDefault(); cancel()}}>
    <div className="dialog-head"><h2 id={id}>{title}</h2>
      <button aria-label="關閉" title="關閉" className="dialog-icon" onClick={cancel}><X size={17}/></button></div>
    {children}
  </dialog>;
}

type Notice = {title?:string; kind?:"warning"|"error"|"info"; confirmText?:string; danger?:boolean};
type Dialog = {type:"notice"; body:string; options:Notice; question:boolean; done:(ok:boolean)=>void}
  | {type:"picker"; options:PickOptions; done:(path:string|null)=>void};

export function useDialogs() {
  const [queue,setQueue] = useState<Dialog[]>([]);
  const current = queue[0];
  function askOrTell(body:string, options:Notice, question:boolean) {
    return new Promise<boolean>(done=>setQueue(q=>[...q,{type:"notice",body,options,question,done}]));
  }
  function pick(options:PickOptions) {
    return new Promise<string|null>(done=>setQueue(q=>[...q,{type:"picker",options,done}]));
  }
  const next = () => setQueue(q=>q.slice(1));
  let dialog:ReactNode = null;
  if(current?.type === "notice") {
    const {options,question} = current;
    const finish = (ok:boolean) => {current.done(ok); next()};
    const Icon = options.kind==="warning"||options.kind==="error"?CircleAlert:Info;
    dialog=<Modal title={options.title??"工具提示"} cancel={()=>finish(false)}>
      <div className={"notice-body "+(options.kind??"info")}><Icon size={20}/><p>{current.body}</p></div>
      <div className="dialog-actions">{question&&<button autoFocus className="mini" onClick={()=>finish(false)}>取消</button>}
        <button autoFocus={!question} className={"mini accept"+(options.danger?" danger":"")} onClick={()=>finish(true)}>{options.confirmText??"確定"}</button></div>
    </Modal>;
  } else if(current?.type === "picker") {
    dialog=<FilePicker {...current.options} done={path=>{current.done(path); next()}}/>;
  }
  return {dialog,pick,ask:(body:string,options:Notice)=>askOrTell(body,options,true),
    message:(body:string,options:Notice)=>askOrTell(body,options,false)};
}
