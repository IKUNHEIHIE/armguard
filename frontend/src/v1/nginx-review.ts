import {Component, inject} from '@angular/core'
import {MatButtonModule} from '@angular/material/button'
import {MAT_DIALOG_DATA,MatDialogModule} from '@angular/material/dialog'

export interface ConfigReview { before:string;after:string;external:boolean;confirm:string }
export interface NginxOptions {
  connect?:number;read?:number;send?:number;buffering?:boolean;request_buffering?:boolean
  ipv4_only?:boolean;ipv6_only?:boolean;http2?:boolean;http3?:boolean;include?:boolean
  request_headers?:string;response_headers?:string
}

// Compare directives in order; cap memory when the on-disk configuration is unusually large.
function compare({before,after}:ConfigReview){
  const lines=(s:string)=>s.split('\n').filter(l=>l.trim())
  const a=lines(before),b=lines(after)
  if(a.length*b.length>250000)return [...a.map(s=>'- '+s),...b.map(s=>'+ '+s)]
  const lcs=Array.from({length:a.length+1},()=>new Uint32Array(b.length+1))
  for(let i=a.length-1;i>=0;--i)for(let j=b.length-1;j>=0;--j)
    lcs[i][j]=a[i]===b[j]?1+lcs[i+1][j+1]:Math.max(lcs[i+1][j],lcs[i][j+1])
  const changes:string[]=[]
  for(let i=0,j=0;i<a.length||j<b.length;){
    if(i<a.length&&a[i]===b[j]){i++;j++}
    else if(i<a.length&&(j===b.length||lcs[i+1][j]>=lcs[i][j+1]))changes.push('- '+a[i++])
    else changes.push('+ '+b[j++])
  }
  return changes
}

@Component({
  standalone:true,imports:[MatDialogModule,MatButtonModule],
  template:`
    <h2 mat-dialog-title>核对 Nginx 配置</h2>
    <mat-dialog-content>
      <b>{{data.domain}}</b>
      @if(data.external){<p role="alert">磁盘配置与面板模板不同。确认后将替换下列配置，当前版本会保留在历史中。需要长期保留的指令请放入独立配置文件。</p>}
      @if(data.rollback){<p>只回退网站配置，保留当前证书、静态文件和独立配置文件。</p>}
      <pre>@for(line of changes;track $index){<span [class.removed]="line.startsWith('-')">{{line}}</span>}@empty{配置指令未变化。}</pre>
      <details><summary>完整配置</summary><pre>{{data.after || '移除本站配置'}}</pre></details>
    </mat-dialog-content>
    <mat-dialog-actions align="end">
      <button matButton="outlined" [mat-dialog-close]="false">返回</button>
      <button matButton="filled" [mat-dialog-close]="true">{{data.rollback?'确认回退':data.external?'确认替换':'确认应用'}}</button>
    </mat-dialog-actions>`,
  styles:`pre{white-space:pre-wrap;overflow-wrap:anywhere;font:13px/1.6 monospace}span{display:block;color:var(--fg);background:#269c631c}.removed{background:#db434721}p[role=alert]{border-left:3px solid #d28a24;padding-left:12px}summary{cursor:pointer}`
})
export class NginxReview{
  readonly data=inject<ConfigReview&{domain:string;rollback:boolean}>(MAT_DIALOG_DATA)
  readonly changes=compare(this.data)
}
