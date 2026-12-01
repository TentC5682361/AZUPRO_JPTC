import type {ReactNode} from "react";

// 主區右上角的星脈（星座連線），對應遊戲地圖的星脈節點
export function Sky() {
  return <svg className="sky" viewBox="0 0 440 260" fill="none" aria-hidden="true">
    <path d="M440 0A260 260 0 0 0 180 0M440 60A200 200 0 0 0 240 0M440 120A140 140 0 0 0 300 0" stroke="currentColor" strokeWidth=".8" strokeDasharray="2 5"/>
    <path d="M206 46L262 88L330 64L372 118L418 96M262 88L286 150L372 118M286 150L248 206" stroke="currentColor" strokeWidth="1"/>
    <g className="st"><circle cx="206" cy="46" r="2"/><circle cx="262" cy="88" r="2.6"/><circle cx="330" cy="64" r="2"/><circle cx="372" cy="118" r="3"/>
      <circle cx="418" cy="96" r="1.8"/><circle cx="286" cy="150" r="2.2"/><circle cx="248" cy="206" r="1.8"/>
      <circle cx="150" cy="30" r="1"/><circle cx="395" cy="30" r="1.2"/><circle cx="320" cy="200" r="1"/><circle cx="180" cy="120" r="1"/><circle cx="420" cy="180" r="1.2"/></g>
    <path className="st" d="M372 104L374.5 115.5L386 118L374.5 120.5L372 132L369.5 120.5L358 118L369.5 115.5Z"/>
  </svg>;
}

export function Tag({tone="", children}: {tone?: string; children: ReactNode}) {
  return <span className={"tag "+tone}>{children}</span>;
}
