import {DialogIcon} from './dialogs'
import {EmptyState} from './empty-state'
import {Component,Input,OnInit,inject,signal} from '@angular/core'
import {DatePipe} from '@angular/common'
import {FormsModule} from '@angular/forms'
import {MatSlideToggleModule} from '@angular/material/slide-toggle'
import {MatButtonModule} from '@angular/material/button'
import {MatInputModule} from '@angular/material/input'
import {MatFormFieldModule} from '@angular/material/form-field'
import {MatProgressBarModule} from '@angular/material/progress-bar'
import {Dialogs,PanelDialog} from './dialogs'
interface Policy{ttl_minutes:number;max_failures:number;lock_minutes:number;single_session:boolean}
interface Viewer{username:string;enabled:boolean;sessions:number;locked_until:number}
interface Device {key:string;client:string;since:number;until:number;current:boolean}
interface Info extends Policy{totp:boolean;devices:Device[];sessions:number;expires:number;viewers:Viewer[]}
@Component({
 selector:'ag-security',standalone:true,
 imports:[DialogIcon,EmptyState,DatePipe,FormsModule,MatSlideToggleModule,MatButtonModule,MatInputModule,MatFormFieldModule,MatProgressBarModule,PanelDialog],
 templateUrl:'./security.html',styleUrl:'./security.scss'
})
export class Security implements OnInit{
 @Input({required:true}) api!:<T>(url:string,method?:string,body?:unknown)=>Promise<T>
 private dialogs=inject(Dialogs)
 info=signal<Info|null>(null)
 busy=signal(false)
 notice=signal('')
 error=signal('')
 creating=signal(false)
 factor=signal<'begin'|'confirm'|'disable'|'saved'|''>('')
 passphrase=''
 otp=''
 shared=''
 recovery=''
 closeFactor(){
   this.factor.set('');this.passphrase='';this.otp='';this.shared='';this.recovery=''
 }
 async submitFactor(){
   const action=this.factor()
   if(!action||this.busy())return
   this.busy.set(true);this.error.set('');this.notice.set('')
   try{
     const result=await this.api<{secret?:string;recovery?:string}>('/security/factor','POST',{action,password:this.passphrase,code:this.otp.trim()})
     this.passphrase='';this.otp=''
     if(result.secret){this.shared=result.secret;this.factor.set('confirm');return}
     this.closeFactor()
     if(result.recovery){this.recovery=result.recovery;this.factor.set('saved')}
     this.info.set(await this.api<Info>('/security'))
     this.notice.set(result.recovery?'已启用双因素认证':'已关闭双因素认证')
   }catch(e){this.error.set(e instanceof Error?e.message:'操作失败')}
   finally{this.busy.set(false)}
 }
 async drop(device:Device){
   if(await this.dialogs.confirm('结束 '+device.client+' 的这个会话。','注销设备？'))
     await this.request({action:'device',key:device.key},'设备已注销')
 }
 draft!:Policy
 username=''
 password=''
 get bytes(){return new TextEncoder().encode(this.password).length}
 get valid(){return /^[a-zA-Z0-9_]{1,48}$/.test(this.username)&&this.bytes>=12&&this.bytes<=256}
 get changed(){
   const i=this.info()
   return i&&(i.ttl_minutes!==this.draft.ttl_minutes||i.lock_minutes!==this.draft.lock_minutes||i.max_failures!==this.draft.max_failures||i.single_session!==this.draft.single_session)
 }
 locked(v:Viewer){return v.locked_until*1000>Date.now()}
 ngOnInit(){this.request()}
 async request(data?:object,message='',create=false){
   if(this.busy())return
   this.busy.set(true);this.notice.set('');this.error.set('')
   try{
     if(data)await this.api(create?'/users/readonly':'/security','POST',data)
     if(create)this.close()
     const info=await this.api<Info>('/security')
     if(!this.changed||!data||('action' in data&&data.action==='policy'))this.draft={
       ttl_minutes:info.ttl_minutes,max_failures:info.max_failures,lock_minutes:info.lock_minutes,single_session:info.single_session
     }
     this.info.set(info);this.notice.set(message)
   }catch(e){this.error.set(e instanceof Error?e.message:'读取设置失败')}
   finally{this.busy.set(false)}
 }
 async save(){
   if(!this.changed)return
   if(!Object.values(this.draft).every(v=>typeof v==='boolean'||Number.isInteger(v))){
     this.error.set('时间和失败次数需为整数');return
   }
   if(await this.dialogs.confirm('缩短期限会限制现有会话。启用单会话将注销该账号的其他登录，并为每位只读用户保留最近一次登录。','应用登录策略？',false))
     await this.request({action:'policy',...this.draft},'安全策略已更新')
 }
 async revoke(){
   if(await this.dialogs.confirm('本账号在其他浏览器和设备上的会话将失效，当前会话保留。','注销其他会话？'))
     await this.request({action:'revoke'},'其他会话已注销')
 }
 async toggle(v:Viewer){
   if(!v.enabled||await this.dialogs.confirm('停用后立即注销 '+v.username+' 的所有会话。','停用只读账号？'))
     await this.request({action:'viewer',username:v.username,enabled:!v.enabled},'只读账号已更新')
 }
 close(){this.password='';this.username='';this.creating.set(false);this.error.set('')}
 create(){if(this.valid)this.request({username:this.username,password:this.password},'已创建只读账号',true)}
}
