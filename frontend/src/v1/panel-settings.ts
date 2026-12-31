import {JobFeed} from './job-feed'
import {Feedback} from './feedback'
import {Component,EventEmitter,Input,Output,inject,signal} from '@angular/core'
import {FormsModule} from '@angular/forms'
import {MatButtonModule} from '@angular/material/button'
import {MatInputModule} from '@angular/material/input'
import {MatFormFieldModule} from '@angular/material/form-field'
import {MatProgressBarModule} from '@angular/material/progress-bar'
import {Security} from './security'
import {Toolbox} from './toolbox'
import {Dialogs} from './dialogs'

const sections=['系统工具','账户','登录安全','访问设置','版本更新'] as const
export type SettingsSection=typeof sections[number]

interface Entry{domain:string;port:number;revision:string}
interface Access{entry:Entry|null;port:number|null;terminal:number|null;panel:string|null;nginx:boolean;version:string}
interface Release{version:string;newer:boolean;url?:string;hash?:string}

@Component({
  selector:'ag-panel-settings',standalone:true,
  imports:[Feedback,FormsModule,MatButtonModule,MatInputModule,MatFormFieldModule,MatProgressBarModule,Security,Toolbox],
  templateUrl:'./panel-settings.html',
  styles:[`
    .switch{flex-wrap:wrap}
    [hidden]{display:none!important}
    .layout{display:grid;grid-template-columns:repeat(2,minmax(0,1fr));gap:20px}
    article,form{overflow-wrap:anywhere}
    .layout form{max-width:none;width:100%;box-sizing:border-box}
    .target{display:block;margin:8px 0 18px;color:var(--accent);font-size:18px;font-weight:600}
    .address{display:grid;grid-template-columns:minmax(0,1fr) 130px;gap:12px}
    mat-form-field{min-width:0}
    pre{background:var(--bg);color:var(--fg);padding:14px;border-radius:14px;white-space:pre-wrap;word-break:break-all;user-select:all}
    @media(max-width:920px){.layout{grid-template-columns:1fr}}
    @media(max-width:500px){.address{grid-template-columns:1fr}}
    @media(max-width:400px){.switch button[matButton]{flex:1 0 29%}}
  `]
})
export class PanelSettings{
  @Input({required:true}) feed!:JobFeed
  @Input({required:true}) api!:<T>(url:string,method?:string,body?:unknown)=>Promise<T>
  readonly current=location.origin
  readonly tabs=sections
  @Input({required:true}) admin!:boolean
  @Input() pending=false
  @Output() sectionChange=new EventEmitter<SettingsSection>()
  tab:SettingsSection='系统工具'
  readonly info=signal<Access|null>(null)
  readonly release=signal<Release|null>(null)
  readonly busy=signal(false)
  readonly error=signal('')
  readonly note=signal('')
  private dialogs=inject(Dialogs)
  domain=''
  port=8443
  url(e:Entry){return 'https://'+e.domain+':'+e.port}
  readonly progress=signal<{state:string;version:string}|null>(null)
  private watchController?:AbortController
  private disposed=false
  ngOnDestroy(){this.disposed=true;this.watchController?.abort()}
  private async watch(id?:number){
    this.watchController?.abort()
    const controller=this.watchController=new AbortController()
    try{
      if(!id&&!this.feed.loaded())await this.feed.refresh()
      if(controller.signal.aborted)return
      const pending=this.feed.rows().find(j=>j.kind==='panel_update'&&j.stage==='running')
      const task=id??pending?.task_id
      if(task){
        const version=pending?.detail??this.progress()?.version??''
        this.progress.set({state:'running',version})
        const result=await this.feed.wait(task,controller.signal)
        if(controller.signal.aborted)return
        this.progress.set({state:result.stage==='done'?'success':'failed',version})
        if(result.stage!=='done')this.error.set(result.detail)
        return
      }
      const status=await this.api<{state:string;version:string}>('/admin','POST',{op:'update_status'})
      if(!controller.signal.aborted)this.progress.set(status)
    }catch(e){
      if(!controller.signal.aborted){this.progress.set(null);this.error.set((e as Error).message)}
    }
  }
  async upgrade(r:Release){
    if(!await this.dialogs.confirm('升级至 '+r.version+' 将创建快照并短暂重启面板。请先保存编辑中的文件，等待其他任务完成。','立即升级？'))return
    this.act(async()=>{
      const task=await this.api<{task_id:number;state:string;version:string}>('/admin','POST',{op:'panel_update',scope:'background',name:r.version,target:r.hash})
      this.progress.set(task)
      this.release.set(null)
      if(!this.disposed&&this.tab==='版本更新')void this.watch(task.task_id)
    })
  }
  @Input({required:true}) set section(name:SettingsSection){
    this.watchController?.abort()
    this.tab=name;this.error.set('');this.note.set('')
    if(name==='版本更新')void this.watch()
    if((name==='访问设置'||name==='版本更新')&&!this.info())this.load()
  }
  private async act(fn:()=>Promise<void>){
    if(this.busy())return
    this.busy.set(true);this.note.set('');this.error.set('')
    try{await fn()}catch(e){this.error.set(e instanceof Error?e.message:'读取设置失败')}
    finally{this.busy.set(false)}
  }
  private async read(){
    const info=await this.api<Access>('/admin','POST',{op:'panel_access',scope:'read'})
    this.info.set(info)
    this.domain=info.entry?.domain||info.panel||''
    this.port=info.entry?.port||8443
  }
  load(){return this.act(()=>this.read())}
  async apply(remove=false){
    const entry=this.info()?.entry
    const name=this.domain.trim().toLowerCase(),port=this.port
    if(entry&&this.url(entry)===this.current){
      this.error.set('当前正通过附加入口访问，请从原地址登录后修改。');return
    }
    if(!remove&&(!name||!Number.isInteger(port)||port<1024||port>65535)){
      this.error.set('请填写域名和 1024 至 65535 之间的整数端口。');return
    }
    const hint=remove?'只撤销附加地址，原入口和证书会保留。':'Nginx 将在所有网卡上提供 https://'+name+':'+port+'，保留原入口。请确认允许此端口提供面板访问。'
    if(!await this.dialogs.confirm(hint,remove?'移除附加入口？':'保存 HTTPS 入口？',remove))return
    await this.act(async()=>{
      await this.api('/admin','POST',{op:'panel_access',scope:remove?'remove':'save',revision:entry?.revision,name:remove?'':name,target:remove?'':String(port)})
      await this.read()
      this.note.set(remove?'附加入口已移除':'本机 HTTPS 检查通过，请在新标签中验证外部访问。')
    })
  }
  check(){
    this.release.set(null)
    this.act(async()=>this.release.set(await this.api<Release>('/admin','POST',{op:'panel_release'})))
  }
}
