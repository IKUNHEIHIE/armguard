import {Feedback} from './feedback'
import {DialogIcon,Dialogs,PanelDialog} from './dialogs'
import {Component,Input,OnInit,inject,signal} from '@angular/core'
import {DatePipe} from '@angular/common'
import {FormsModule} from '@angular/forms'
import {MatSlideToggleModule,MatSlideToggleChange} from '@angular/material/slide-toggle'
import {MatButtonModule} from '@angular/material/button'
import {MatInputModule} from '@angular/material/input'
import {MatFormFieldModule} from '@angular/material/form-field'

interface Policy{ttl_minutes:number;max_failures:number;lock_minutes:number;single_session:boolean}
interface Viewer{username:string;enabled:boolean;sessions:number;locked_until:number}
interface Device{key:string;client:string;since:number;until:number;current:boolean}
interface Info extends Policy{totp:boolean;entry_path:string|null;devices:Device[];sessions:number;expires:number;viewers:Viewer[];login_guard:{blocked:{ip:string;until:number}[];trusted:string[]}}

@Component({
  selector:'ag-security',standalone:true,
  imports:[Feedback,DialogIcon,DatePipe,FormsModule,MatSlideToggleModule,MatButtonModule,MatInputModule,MatFormFieldModule,PanelDialog],
  templateUrl:'./security.html',styleUrls:['./settings-groups.scss','./security.scss']
})
export class Security implements OnInit{
  @Input({required:true}) api!:<T>(url:string,method?:string,body?:unknown)=>Promise<T>
  private dialogs=inject(Dialogs)
  readonly origin=location.origin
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

  draft!:Policy
  editing=signal<'entry'|'policy'|''>('')
  edit(mode:'entry'|'policy'|''){
    const s=this.info()
    if(!s)return
    this.draft={ttl_minutes:s.ttl_minutes,max_failures:s.max_failures,lock_minutes:s.lock_minutes,single_session:s.single_session}
    this.entryDraft=s.entry_path||''
    this.error.set('')
    this.editing.set(mode)
  }
  duration(minutes:number){
    return minutes%1440===0?minutes/1440+' 天':minutes%60===0?minutes/60+' 小时':minutes+' 分钟'
  }
  async toggleSingle(event:MatSlideToggleChange){
    event.source.checked=this.info()!.single_session
    this.draft.single_session=event.checked
    try{await this.save()}finally{this.draft.single_session=this.info()!.single_session}
  }
  entryDraft=''
  trustedIp=''
  username=''
  password=''

  get bytes(){return new TextEncoder().encode(this.password).length}
  get valid(){return /^[a-zA-Z0-9_]{1,48}$/.test(this.username)&&this.bytes>=12&&this.bytes<=256}
  get changed(){
    const i=this.info()
    return !!i&&(i.ttl_minutes!==this.draft.ttl_minutes||i.lock_minutes!==this.draft.lock_minutes||i.max_failures!==this.draft.max_failures||i.single_session!==this.draft.single_session)
  }
  get entryChanged(){
    const i=this.info()
    if(!i)return false
    return this.entryDraft.trim().replace(/^\/+|\/+$/g,'')!==(i.entry_path||'')
  }
  get entryUrl(){
    const slug=this.info()?.entry_path
    return slug?`${this.origin}/${slug}`:this.origin
  }
  locked(v:Viewer){return v.locked_until*1000>Date.now()}

  ngOnInit(){void this.request()}

  async trust(ip:string,enabled:boolean){
    if(!ip.trim()||this.busy())return
    if(enabled&&!await this.dialogs.confirm('来自 '+ip+' 的所有用户都将免于临时封禁，仍需拼图、密码和已启用的二次验证。请只添加自己控制的固定 IP。','信任此 IP？',false))return
    await this.request({action:'trust',ip,enabled},enabled?'已添加可信 IP':'已取消信任')
    if(enabled&&!this.error())this.trustedIp=''
  }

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

  async request(data?:object,message='',create=false){
    if(this.busy())return
    this.busy.set(true);this.notice.set('');this.error.set('')
    try{
      if(data)await this.api(create?'/users/readonly':'/security','POST',data)
      if(create)this.close()
      const info=await this.api<Info>('/security')
      if(!this.draft||!this.changed||!data||('action' in data&&data.action==='policy')){
        this.draft={
          ttl_minutes:info.ttl_minutes,max_failures:info.max_failures,
          lock_minutes:info.lock_minutes,single_session:info.single_session
        }
      }
      if(!data||('action' in data&&data.action==='entry')){
        this.entryDraft=info.entry_path||''
      }
      this.info.set(info);this.notice.set(message)
      if(data&&'action' in data&&(data.action==='entry'||data.action==='policy'))this.editing.set('')
    }catch(e){this.error.set(e instanceof Error?e.message:'读取设置失败')}
    finally{this.busy.set(false)}
  }

  randomEntry(){
    const buf=new Uint8Array(4)
    crypto.getRandomValues(buf)
    this.entryDraft=Array.from(buf,b=>b.toString(16).padStart(2,'0')).join('')
  }

  async saveEntry(){
    const slug=this.entryDraft.trim().replace(/^\/+|\/+$/g,'')
    if(!slug){
      await this.disableEntry();return
    }
    if(!/^[a-zA-Z0-9_-]{4,32}$/.test(slug)){
      this.error.set('安全入口需为 4 至 32 位字母、数字、下划线或短横线');return
    }
    const ok=await this.dialogs.confirm(
      `确认将面板安全入口修改为 /${slug}？新地址为 ${this.origin}/${slug}。当前浏览器会自动更新入口凭据，其他设备需使用新地址访问。请妥善保存新地址。`,
      '修改面板安全入口',
      false
    )
    if(!ok)return
    await this.request({action:'entry',path:slug},`面板安全入口已更新为 /${slug}，请及时保存新地址`)
  }

  async disableEntry(){
    if(!this.info()?.entry_path)return
    const ok=await this.dialogs.confirm(
      '关闭安全入口后，访问面板根路径即可看到登录界面，会增加被扫描和爆破的风险。确认关闭？',
      '关闭面板安全入口'
    )
    if(!ok)return
    await this.request({action:'entry',path:''},'面板安全入口已关闭')
  }

  copyEntryUrl(){
    this.error.set('');this.notice.set('')
    if(!navigator.clipboard){this.error.set('浏览器不支持复制，请手动选择地址');return}
    void navigator.clipboard.writeText(this.entryUrl).then(()=>this.notice.set('已复制面板访问地址')).catch(()=>this.error.set('无法复制，请手动选择地址'))
  }

  async save(){
    if(!this.changed)return
    if(!Object.values(this.draft).every(v=>typeof v==='boolean'||Number.isInteger(v))){
      this.error.set('会话有效期需为整数');return
    }
    if(this.draft.ttl_minutes<5||this.draft.ttl_minutes>4320){
      this.error.set('会话有效期需为 5 至 4320 分钟');return
    }
    const hint=this.info()?.single_session===this.draft.single_session
      ?'将会话有效期设为 '+this.duration(this.draft.ttl_minutes)+'。延长从下次登录生效，缩短会限制现有会话。'
      :this.draft.single_session?'启用后将注销本账号的其他登录，并为每位只读用户保留最近一次登录。':'关闭后账号可同时在多个设备上登录。'
    if(await this.dialogs.confirm(hint,'应用登录策略？',false))
      await this.request({action:'policy',...this.draft},'登录策略已更新')
  }

  async drop(device:Device){
    if(await this.dialogs.confirm('结束 '+device.client+' 的这个会话。','注销设备？'))
      await this.request({action:'device',key:device.key},'设备已注销')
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
  create(){if(this.valid)void this.request({username:this.username,password:this.password},'已创建只读账号',true)}
}
