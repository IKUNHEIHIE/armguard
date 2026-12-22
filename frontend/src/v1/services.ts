import {Component,Input,OnInit,signal,inject} from '@angular/core'
import {MatButtonModule} from '@angular/material/button'
import {MatProgressBarModule} from '@angular/material/progress-bar'
import {Dialogs} from './dialogs'
interface Unit {unit:string;load:string;active:string;state:string;result:string;startup:string;pid:number|null;memory:number|null;controls:string[]}
@Component({
 selector:'ag-services',standalone:true,imports:[MatButtonModule,MatProgressBarModule],
 template:`
 <article>
   <div class="title"><h2>系统服务</h2><button matButton="outlined" (click)="reload()" [disabled]="busy()">刷新服务</button></div>
   <p>管理员可直接操作已安装的服务，无需再次输入系统密码。操作不改变开机设置。</p>
   @if(busy()){<mat-progress-bar mode="indeterminate" aria-label="读取服务"/>}
   @if(error()){<p role="alert" class="alert">{{error()}}</p>}
   @if(notice()){<p role="status" class="notice">{{notice()}}</p>}
   @for(s of units();track s.unit){
     <div class="entry">
       <div><b>{{names[s.unit]}}</b><small>{{s.unit}} · {{startup[s.startup]||s.startup||'未知'}}</small></div>
       <div><span class="status" [class.warn]="s.active!=='active'">{{status(s)}}</span>
         <small>@if(s.pid){PID {{s.pid}} · }@if(s.memory!=null){ {{(s.memory/1048576).toFixed(1)}} MiB}@else{ {{s.state}}}</small></div>
       <div class="controls">
         @for(action of s.controls;track action){
           @if((action!=='stop'&&action!=='reload')||s.active==='active'){
             @if(action!=='start'||s.active!=='active'){
               <button matButton="outlined" [disabled]="busy()" (click)="manage(s,action)">{{s.unit==='armguard-inventory.service'?'立即采集':actions[action]}}</button>
             }
           }
         }@empty{<small>{{s.load==='loaded'?'只读':'—'}}</small>}
       </div>
     </div>
   }
 </article>`,
 styles:['article{margin-top:16px}.entry{padding:14px 0}']
})
export class Services implements OnInit{
 @Input({required:true}) api!:<T>(url:string,method?:string,body?:unknown)=>Promise<T>
 private dialogs=inject(Dialogs)
 names:Record<string,string>={'nginx.service':'Nginx','ssh.service':'SSH','docker.service':'Docker','armguard-v1.service':'ArmGuard 面板','certbot.timer':'证书自动续期','armguard-inventory.timer':'容器定时采集','armguard-inventory.service':'容器清单采集'}
 actions:Record<string,string>={reload:'校验并重载',start:'启动',stop:'停止',restart:'重启'}
 startup:Record<string,string>={enabled:'开机启用',disabled:'开机停用',static:'按需运行',masked:'已屏蔽'}
 units=signal<Unit[]>([])
 busy=signal(false)
 error=signal('')
 notice=signal('')
 ngOnInit(){this.reload()}
 status(s:Unit){
   if(s.load==='not-found')return '未安装'
   if(s.load!=='loaded')return '不可用'
   if(s.active==='active')return s.state==='waiting'?'等待触发':'运行中'
   if(s.active==='failed')return '失败'
   if(s.unit==='armguard-inventory.service'&&s.result==='success')return '待命'
   return s.active==='inactive'?'已停止':s.active
 }
 async manage(s:Unit,action:string){
   if(s.unit!=='armguard-inventory.service'&&!await this.dialogs.confirm(this.names[s.unit]+' · '+s.unit,this.actions[action]+'服务？',action==='stop'))return
   await this.reload(s.unit,action)
 }
 async reload(unit='',operation='list'){
   if(this.busy())return
   this.busy.set(true);this.error.set('');this.notice.set('')
   try{
     const data=await this.api<{list:Unit[]}>('/services','POST',{unit,operation})
     this.units.set(data.list)
     if(unit)this.notice.set(this.names[unit]+' 操作完成')
   }catch(e){this.error.set(e instanceof Error?e.message:'服务不可用')}
   finally{this.busy.set(false)}
 }
}
