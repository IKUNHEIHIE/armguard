import {JobFeed} from './job-feed'
import {Component,EventEmitter,Input,Output,signal} from '@angular/core'
import {MatButtonModule} from '@angular/material/button'
import {MatCardModule} from '@angular/material/card'
import {XrayManager} from './xray/manager'

@Component({
  selector:'ag-extensions',standalone:true,
  imports:[MatButtonModule,MatCardModule,XrayManager],
  template:`
    @if(available?.['xray']!==false){
    @defer (when requested()){
      <ag-xray [feed]="feed" [api]="api" (expanded)="expanded.emit($event)"/>
    }@placeholder{
      <h2>扩展插件</h2>
      <mat-card appearance="outlined" class="dashboard-card store-tile">
        <div class="row"><span class="mark" aria-hidden="true">X</span><h2>Xray 管理</h2></div>
        <p>管理本机内核、节点和证书，分享节点链接。</p>
        <button matButton="outlined" (click)="requested.set(true)">打开 Xray 管理</button>
      </mat-card>
    }@loading{
      <p role="status">正在加载 Xray 管理…</p>
    }@error{
      <p class="alert" role="alert">Xray 管理加载失败，请刷新页面后重试。</p>
    }
    }
  `,
  styles:`
    :host{display:block}
    h2{font-size:17px;margin:0}
    .store-tile,.row{display:flex;align-items:center;gap:12px;flex-wrap:wrap}
    .store-tile{flex-direction:row;margin:12px 0;padding:20px}
    .mark{display:grid;place-items:center;width:44px;height:44px;border-radius:15px;background:linear-gradient(135deg,#1769dd,#6354cc);color:white;font-weight:750;font-size:23px}
    p{flex:1 1 210px;color:var(--muted);font-size:13px}
  `
})
export class Extensions{
  @Input({required:true}) feed!:JobFeed
  @Input() available?:Record<string,boolean>
  @Input({required:true}) api!:<T>(url:string,method?:string,body?:unknown)=>Promise<T>
  @Output() expanded=new EventEmitter<boolean>()
  readonly requested=signal(false)
}
