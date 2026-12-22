import {Component,EventEmitter,Input,Output,OnInit,signal} from '@angular/core'
import {MatButtonModule} from '@angular/material/button'
import {MatProgressBarModule} from '@angular/material/progress-bar'
import {DialogIcon,PanelDialog} from './dialogs'

type Page={entries:{name:string;dir:boolean}[];truncated:boolean}
@Component({
 selector:'ag-directory-picker',standalone:true,
 imports:[PanelDialog,DialogIcon,MatButtonModule,MatProgressBarModule],
 template:`
 <ng-template agDialog="选择目录" (dismissed)="cancel.emit()">
 <section>
  <h2><ag-dialog-icon kind="file"/>选择目录</h2>
  <div class="inline">
   <button matButton="outlined" [disabled]="path()===base||busy()" (click)="load(parent())">上一级</button>
   <strong dir="ltr">/{{path()}}</strong>
  </div>
  @if(busy()){<mat-progress-bar mode="indeterminate"/>}
  @if(error()){<p role="alert" class="alert">{{error()}}</p>}
  <div class="folders">
   @for(name of items();track name){
    <button matButton="text" [disabled]="busy()" (click)="load(path()?path()+'/'+name:name)"><ag-dialog-icon kind="file"/>{{name}}</button>
   }@empty{@if(!busy()&&!error()){<small>当前页没有子目录</small>}}
  </div>
  @if(offset||more()){
   <button matButton="text" [disabled]="busy()||!offset" (click)="load(path(),offset-500)">上一页</button>
   <button matButton="text" [disabled]="busy()||!more()" (click)="load(path(),offset+500)">下一页</button>
  }
  <div class="controls">
    <button matButton="text" (click)="cancel.emit()">取消</button>
    <button matButton="filled" [disabled]="busy()||!loaded()||path()===base&&!!base" (click)="selected.emit('/'+path())">选择此目录</button>
  </div>
 </section>
 </ng-template>`,
 styles:[`section{padding:22px;overflow-wrap:anywhere}.folders{display:grid;gap:4px;max-height:43dvh;overflow:auto;margin:14px 0;padding:8px;background:var(--bg);border-radius:16px}.folders button{justify-content:start;text-align:left;white-space:normal;height:auto;min-height:40px}.folders ag-dialog-icon{margin-right:8px;color:#bc7708}.inline strong{min-width:0;flex:1}`]
})
export class DirectoryPicker implements OnInit{
 @Input({required:true}) api!:<T>(path:string,method?:string,body?:unknown)=>Promise<T>
 @Input() base=''
 @Input() start=''
 @Output() selected=new EventEmitter<string>()
 @Output() cancel=new EventEmitter<void>()
 path=signal('');items=signal<string[]>([]);more=signal(false);busy=signal(false);error=signal('');loaded=signal(false);offset=0
 ngOnInit(){this.path.set(this.start||this.base);this.load(this.path())}
 parent(){return this.path()===this.base?this.base:this.path().split('/').slice(0,-1).join('/')}
 async load(path:string,offset=0){
  this.busy.set(true);this.error.set('')
  try{
   const p=await this.api<Page>('/admin','POST',{op:'list',scope:'system',path,target:String(offset)})
   this.path.set(path);this.loaded.set(true);this.offset=offset;this.more.set(p.truncated)
   this.items.set(p.entries.filter(e=>e.dir&&(path||!['sys','proc','dev'].includes(e.name))&&(!this.base||/^[a-zA-Z0-9][a-zA-Z0-9._-]*$/.test(e.name))).map(e=>e.name).sort((a,b)=>a.localeCompare(b,'zh-CN')))
  }catch(e){this.error.set(e instanceof Error?e.message:'无法读取目录')}finally{this.busy.set(false)}
 }
}
