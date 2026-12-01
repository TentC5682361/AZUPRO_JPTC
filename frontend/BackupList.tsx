import type {ReactNode} from "react";
import { ArchiveRestore, Trash2 } from "lucide-react";
import {Tag} from "./Decor";

export type Backup = {
  slot: number;
  generation: number;
  created: number;
  jpVersion: number | string;
  twVersion: number | null;
  compatible: boolean;
};

type Props = {
  backups: Backup[];
  selected: Backup | undefined;
  onSelect: (generation: number | null) => void;
  onDelete: (backup:Backup) => void;
  busy: boolean;
  installed: boolean;
  error: string | null;
  crossVersion: boolean;
  onChangeMode: (enabled: boolean) => void;
  action: ReactNode;
};

const date = new Intl.DateTimeFormat("zh-TW", {dateStyle: "short", timeStyle: "short", hour12: false});

export function BackupList({backups, selected, onSelect, onDelete, busy, installed, error, crossVersion, onChangeMode, action}: Props) {
  return <section className="history card ornate" aria-label="多備份管理清單">
    <div className="history-head"><h2><ArchiveRestore/>多備份管理清單</h2>
      <span className="slots" title="最多保留三份">{[0, 1, 2].map(i => <i key={i} className={i < backups.length ? "on" : ""}/>)}<span>{backups.length} / 3</span></span></div>
    {error ? <p className="history-error" role="alert">無法讀取備份清單。{error}</p> : backups.length ?
      <table><thead><tr><th>備份</th><th>日服版號</th><th>補丁版號</th><th>建立時間</th><th>還原狀態</th><th aria-label="刪除"/></tr></thead>
        <tbody>{backups.map(b => <tr key={b.generation} className={selected?.generation === b.generation ? "selected" : ""}
          onClick={e => {if(!busy && !(e.target as HTMLElement).closest("button, label")) onSelect(b.generation)}}>
          <td><label className="radio"><input type="radio" name="restore-source" checked={selected?.generation === b.generation}
            disabled={busy} onChange={() => onSelect(b.generation)}/><span>備份 {b.slot}</span></label></td>
          <td className="path">{b.jpVersion || "未知"}</td><td className="path">{b.twVersion ?? "未知"}</td>
          <td>{date.format(b.created * 1000)}</td><td>{b.compatible ? <Tag tone="ok">可還原</Tag> : <Tag tone="warn">可跨版本還原</Tag>}</td>
          <td><button className="mini sm icon quiet remove-backup" title={`刪除歷史備份 ${b.slot}`} aria-label={`刪除歷史備份 ${b.slot}`}
            disabled={busy} onClick={()=>onDelete(b)}><Trash2/></button></td>
        </tr>)}</tbody></table> : <div className="empty">尚無歷史備份<br/>安裝或修復後會自動保存最近三份原檔</div>}
    <div className="history-foot"><div className="options">
      {installed && <label className="radio"><input type="radio" name="restore-source" checked={!selected}
        disabled={busy} onChange={() => onSelect(null)}/><span>還原目前安裝的日服原檔</span></label>}
      {(selected || installed) && <label className="radio"><input type="checkbox" checked={crossVersion}
        disabled={busy || selected?.compatible===false} onChange={e=>onChangeMode(e.target.checked)}/><span>一併還原備份內已更新或移除的檔案</span></label>}
    </div>{action}</div>
  </section>;
}
