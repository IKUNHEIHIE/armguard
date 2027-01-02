import {Job,JobFeed} from './job-feed'
import {Extensions} from './extensions'
import {Feedback} from './feedback'
import {DialogIcon} from './dialogs'
import {Component,Input,OnInit,OnDestroy,inject,signal} from '@angular/core'
import {MatCardModule} from '@angular/material/card'
import {MatInputModule} from '@angular/material/input'
import {MatFormFieldModule} from '@angular/material/form-field'
import {MatButtonModule} from '@angular/material/button'
import {MatProgressBarModule} from '@angular/material/progress-bar'
import {FormsModule} from '@angular/forms'
import {Dialogs,PanelDialog} from './dialogs'

type Api=<T>(url:string,method?:string,body?:unknown)=>Promise<T>

type ModuleState='external'|'missing'|'setup'|'ready'|'stopped'|'repair'
interface DbField {key:string;label:string;suffix:string;min:number;max:number;value:number}
interface ModuleInfo {
  tuning?:{fields:DbField[];raw:string;path:string;cap:number|null;custom:boolean;previous:boolean}
  native?:boolean;port?:number;unit?:string
  task_id?:number
  version:string; package?:string; boot?:boolean|null
  versions?:{kind:'older'|'other'|'update'; version:string}[]
  revision?:string; memory?:number; used?:number|null
}
export type ModuleName='mariadb'|'pgsql'|'web'|'docker'
type Status=Record<ModuleName,boolean>&{plugins?:Record<string,boolean>;states?:Record<ModuleName,ModuleState>;running:boolean;last:string;hint?:string;panel:string|null}

@Component({
  selector:'ag-store',standalone:true,
  imports:[Extensions,Feedback,DialogIcon,MatCardModule,MatButtonModule,MatInputModule,MatFormFieldModule,MatProgressBarModule,FormsModule,PanelDialog],
  templateUrl:'./store.html',styleUrl:'./store.scss'
})
export class Store implements OnInit,OnDestroy{
  extension=signal(false)
  @Input({required:true}) feed!:JobFeed
  private readonly lifetime=new AbortController()
  @Input({required:true}) api!:Api
  private dialogs=inject(Dialogs)
  private disposed=false
  error=signal('')
  notice=signal('')
  busy=signal(false)
  ngOnInit(){this.refresh()}
  ngOnDestroy(){this.lifetime.abort();this.disposed=true;clearTimeout(this.timer)}
  async act(fn:()=>Promise<void>){
    if(this.busy())return
    this.busy.set(true);this.error.set('');this.notice.set('')
    try{await fn()}catch(e){this.error.set(e instanceof Error?e.message:'操作失败')}
    finally{this.busy.set(false)}
  }
  @Input() focusModule?:ModuleName
  readonly state=signal<Status|null>(null)
  readonly icons={
    web:'M3 5h18v14H3zM3 9h18M6 7h.2m2.8 0h.2M8 13l-2 2 2 2m8-4 2 2-2 2m-3-5-2 6',
    mariadb:'M4 6a8 3 0 1 0 16 0 8 3 0 1 0-16 0M4 6v12a8 3 0 0 0 16 0V6M4 12a8 3 0 0 0 16 0',
    pgsql:'M4 6a8 3 0 1 0 16 0 8 3 0 1 0-16 0M4 6v12c0 2 4 3 8 3M20 6v4M4 12c0 2 4 3 8 3m6-2 4 2v4l-4 2-4-2v-4z',
    docker:'M12 2 3 7v10l9 5 9-5V7zM3 7l9 5 9-5M12 12v10M7.5 4.5l9 5v4'
  }
  readyCount(s:Status){return this.keys.filter(k=>this.status(s,k)==='ready').length}
  readonly statusLabel={external:'已有实例',missing:'未安装',setup:'待接入',stopped:'已停止',ready:'已就绪',repair:'需检查'}
  status(s:Status,k:ModuleName):ModuleState{return s.states?.[k]??(s[k]?'ready':'missing')}
  actionTitle(k:ModuleName){
    const state=this.state()?.states?.[k]
    return state==='setup'?'接入':state==='repair'?'修复':'安装'
  }
  description(s:Status,k:ModuleName){
    switch(this.status(s,k)){
      case 'external': return '已检测到系统数据库。为保留已有数据和配置，面板不会自动接管。'
      case 'stopped': return '应用已安装，启动后即可继续使用。'
      case 'repair': return k==='mariadb'||k==='pgsql'?'原生数据库尚未就绪。排除故障后点「修复」继续初始化，服务可能重启。':'检测到已有配置，请检查服务或托管容器。修复时将核对已有数据。'
      case 'setup': return '检测到系统已有安装，接入后可由面板管理。'
      case 'ready': return this.installedTips[k]
      default: return this.tips[k]
    }
  }
  private taskId?:number
  private track(name:ModuleName,id?:number){
    if(this.disposed)return
    this.state.update(s=>s&&{...s,running:true,last:name+' running'})
    clearTimeout(this.timer)
    if(!id){this.timer=setTimeout(()=>this.refresh(),4500);return}
    this.follow(id)
  }
  private follow(id:number){
    this.taskId=id
    void this.feed.wait(id,this.lifetime.signal).then(job=>{
      this.taskId=undefined
      this.refresh(job)
    }).catch(e=>{
      if(this.disposed)return
      this.taskId=undefined
      this.refresh()
      this.error.set((e as Error).message)
    })
  }
  async service(name:ModuleName,scope:'start'|'stop'|'restart'){
    if(this.busy()||this.state()?.running)return
    if(scope!=='start'&&!await this.dialogs.confirm('当前连接会中断，请先确认没有正在写入的业务。',(scope==='stop'?'停止 ':'重启 ')+this.names[name]+'？'))return
    if(scope==='stop')this.closeSettings()
    if(this.disposed)return
    this.act(async()=>{
      const job=await this.api<{task_id:number}>('/admin','POST',{op:'module_service',scope,name})
      this.track(name,job.task_id)
    })
  }
  readonly installedTips={mariadb:'原生服务 · 仅本机连接 · 端口 3306',pgsql:'原生服务 · 仅本机连接 · 端口 5432',web:'管理软件版本、检查配置并重载 Nginx。',docker:'检查引擎更新，设置开机自启动。'}
  names={web:'Nginx',mariadb:'MariaDB',pgsql:'PostgreSQL',docker:'Docker'}
  tips={mariadb:'从系统 APT 源安装，仅本机连接。无需 Docker，推荐个人网站使用。',pgsql:'从系统 APT 源安装，使用系统默认主版本。仅本机连接，无需 Docker。',web:'网站、反向代理与证书管理。安装系统 Nginx 和 Certbot，保留已有站点。',docker:'安装并启动 Docker、Compose 和管理服务。'}
  keys=Object.keys(this.names) as ModuleName[]
  private get panelDomain(){
    const host=location.hostname.toLowerCase().replace(/\.$/,'')
    const labels=host.split('.')
    const valid=host.length<=200 && labels.length>1 && /[a-z]/.test(labels[labels.length-1])
      && labels.every(label=>/^[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?$/.test(label))
    return valid?host:''
  }
  private timer?:ReturnType<typeof setTimeout>
  successful(last:string){return / (done|checked|updated)$/.test(last)}
  describe(last:string){
   const [name,step]=last.split(' ')
   const result:Record<string,string>={done:'安装完成',checked:'软件源已刷新',updated:'版本更新完成',rolled_back:'更新失败，已恢复原版本',rollback_failed:'更新失败，自动恢复未完成，请通过 SSH 检查 Nginx'}
   const app=this.names[name as ModuleName]||name
   if(result[step])return app+' · '+result[step]
   const hint=this.state()?.hint
   if(hint)return app+' · '+hint
   const labels:Record<string,string>={existing:'已有数据库或端口占用，已取消安装',native:'原生服务初始化失败，请检查服务日志',version:'可用版本已变化，请重新检查更新',upgrade:'更新未完成，请检查软件源、依赖和服务状态',packages:'请检查软件源和可用空间',compose:'请安装与当前 Docker 配套的 Compose v2',engine:'请检查镜像下载、内存和已有容器',locked:'请等待其他维护任务结束',nginx:'请核对 80 端口与 Nginx 配置',domain:'请核对面板域名',docker:'请检查 Docker 服务',vault:'请检查加密存储配置'}
   return app+' · '+(labels[step]||'请查看服务器日志 journalctl -u armguard-init')
  }
  readonly configuring=signal<ModuleName|null>(null)
  readonly details=signal<ModuleInfo|null>(null)
  limit:number|null=null
  targetVersion=''
  nativeTab:'form'|'file'|'version'='form'
  nativeText=''
  values:Record<string,number|null>={}
  get dirty(){
    const d=this.details()
    return !!d?.tuning&&(this.nativeText!==d.tuning.raw||this.limit!==d.memory)
  }
  setText(text:string){
    this.nativeText=text
    for(const f of this.details()?.tuning?.fields??[]){
      const value=new RegExp('^\\s*'+f.key+'\\s*=\\s*([1-9]\\d*)'+f.suffix+'\\s*$','m').exec(text)
      this.values[f.key]=value?Number(value[1]):null
    }
  }
  setField(f:DbField,n:number|null){
    this.values[f.key]=n
    this.nativeText=this.nativeText.replace(new RegExp('^[ \\t]*'+f.key+'[ \\t]*=.*$','m'),f.key+' = '+(n??'')+f.suffix)
  }
  get configError(){
    const info=this.details(),t=info?.tuning
    if(!t)return ''
    const lines=this.nativeText.split('\n').map(s=>s.trim()).filter(s=>s&&!s.startsWith('#'))
    if(this.configuring()==='mariadb'&&lines.shift()!=='[mariadbd]')return '请保留 [mariadbd] 配置段'
    if(lines.length!==t.fields.length)return '请保留以下四个参数，每项只填写一次。注释请以 # 开头并单独成行。'
    for(const f of t.fields){
      const n=this.values[f.key]
      if(n==null||!Number.isInteger(n)||n<f.min||n>f.max)return f.key+' 应为 '+f.min+' 至 '+f.max+' 的整数'+(f.suffix?'，文件中需带 '+f.suffix+' 单位':'')
    }
    const cap=this.limit
    if(cap===0)return ''
    if(!cap||!Number.isInteger(cap)||cap<192||cap>65536)return '上限请填 192 至 65536 的整数，填 0 取消面板限制'
    if(cap<(this.values[t.fields[0].key]??0)+96)return '内存上限至少要比缓冲区多 96 MiB'
    if((!t.cap||cap<t.cap)&&(info.used==null||cap<info.used+64))return '降低上限需为当前用量保留至少 64 MiB 余量'
    return ''
  }
  async saveNative(revert=false){
    const name=this.configuring(),info=this.details()
    if(!name||!info?.tuning||this.busy()||this.state()?.running||(!revert&&(!this.dirty||this.configError)))return
    const scope=revert?'revert':'config'
    const payload={op:'module_change',name,scope,revision:info.revision,...(revert?{}:{target:String(this.limit),content:this.nativeText})}
    const message='服务会重启，现有连接将中断。'+(revert?'将恢复上次保存前的参数和内存上限。':'内存上限过低可能导致数据库进程被系统终止。生效检查失败时会尝试回退。')
    if(!await this.dialogs.confirm(message,(revert?'恢复上次':'保存')+this.names[name]+' 设置？'))return
    if(this.disposed||this.configuring()!==name||this.busy()||this.state()?.running||this.details()!==info)return
    this.act(async()=>{
      const job=await this.api<{task_id:number}>('/admin','POST',payload)
      this.track(name,job.task_id)
    })
  }
  private readDetails=async(name:ModuleName)=>{
    const info=await this.api<ModuleInfo>('/admin','POST',{op:'module_info',name})
    if(this.disposed||name!==this.configuring())return
    this.details.set(info)
    this.limit=info.memory??null
    if(info.tuning)this.setText(info.tuning.raw)
    this.targetVersion=info.versions?.find(v=>v.kind==='update')?.version||''
  }
  settings(name:ModuleName){
    if(this.busy()||this.state()?.running)return
    this.nativeTab='form'
    this.configuring.set(name)
    this.details.set(null)
    this.act(()=>this.readDetails(name))
  }
  closeSettings(){
    this.configuring.set(null);this.details.set(null);this.error.set('');this.notice.set('')
  }
  get selectedVersion(){return this.details()?.versions?.find(v=>v.version===this.targetVersion)}
  async changeSetting(scope:'check'|'apply'|'boot'|'reload'){
    const name=this.configuring(),info=this.details()
    if(!name||!info||this.busy()||this.state()?.running)return
    let target='',revision:string|undefined,warning=''
    if(scope==='apply'){
      const option=this.selectedVersion
      if(!option)return
      target=option.version;revision=info.version
      warning=info.native?'将通过 APT 把 '+this.names[name]+' 从 '+info.version+' 更新到 '+target+'。更新会中断连接，请先备份数据库。软件包不会自动降级。':(option.kind==='older'?'降级可能失去安全修复。':'')+'将 '+this.names[name]+' 从 '+info.version+' 切换至 '+target+'。'+
        (name==='web'?'Nginx 将重启，网站及面板连接可能短暂中断。':'更新 Docker 可能重启服务，中断容器和数据库。')+'请先确认已有备份。'
    }else if(scope==='boot'){
      target=info.boot?'off':'on'
      if(info.boot)warning='下次开机时 Docker 和套接字将不再自动启动，依赖它的数据库和应用也可能无法访问。当前容器继续运行。'
    }
    if(warning&&!await this.dialogs.confirm(warning,'确认修改 '+this.names[name]+' 设置？'))return
    if(this.disposed||this.configuring()!==name||this.details()!==info||this.busy())return
    this.act(async()=>{
      if(scope==='reload'){
        await this.api('/services','POST',{unit:'nginx.service',operation:'reload'})
        this.notice.set('Nginx 配置检查通过，已重新加载')
        return
      }
      const result=await this.api<ModuleInfo>('/admin','POST',{op:'module_change',scope,name,target,revision})
      if(scope==='boot'){
        this.details.set({...info,boot:result.boot})
        this.notice.set(result.boot?'已开启开机自启动':'已关闭开机自启动')
      }else{
        this.track(name,result.task_id)
      }
    })
  }
  async start(name:ModuleName){
   if(this.busy()||this.state()?.running||this.state()?.[name])return
   const target=name==='web'?(this.state()?.panel??this.panelDomain):''
   const detail=target?' 自动保护面板域名 '+target+'。':''
   const message=this.state()?.states?.[name]==='repair'&&(name==='mariadb'||name==='pgsql')?
     '将继续初始化本机数据库并重启服务。请先确认数据目录已挂载、已备份，且当前没有业务写入。':this.tips[name]+detail
   if(!await this.dialogs.confirm(message,this.actionTitle(name)+' '+this.names[name]+'？',false))return
   if(this.disposed||this.busy()||this.state()?.running||this.state()?.[name])return
   this.busy.set(true);this.error.set('');this.notice.set('')
   try{
    const job=await this.api<{task_id?:number}>('/admin','POST',{op:'initialize',name,target})
    this.track(name,job.task_id)
   }catch(e){this.error.set(e instanceof Error?e.message:'安装未启动');return}
   finally{this.busy.set(false)}
  }
  get modules(){
    const k=this.focusModule
    return k&&this.keys.includes(k)?[k,...this.keys.filter(item=>item!==k)]:this.keys
  }
  refresh(job?:Job){
    if(this.disposed||this.taskId)return
    this.act(async()=>{
      clearTimeout(this.timer)
      let s:Status
      try{s=await this.api<Status>('/admin','POST',{op:'modules'})}
      catch(e){
        if(!this.state()?.running)this.state.set(null)
        throw e
      }
      if(this.disposed)return
      const finished=this.state()?.running&&!s.running
      this.state.set(s)
      if(s.running&&!job){
        const pending=this.feed.rows().find(j=>j.kind==='module'&&j.stage==='running')
        if(pending)this.follow(pending.task_id)
      }
      const name=this.configuring()
      if(job){
        if(job.stage==='done')this.notice.set(job.detail)
        else this.error.set(job.detail)
      }
      if(finished&&name){
        if(!job&&this.successful(s.last))this.notice.set(this.describe(s.last))
        else if(!job)this.error.set(this.describe(s.last))
        if(!(job?.stage==='failed'&&this.dirty)){
          this.details.set(null)
          if(s[name])await this.readDetails(name)
        }
      }
    }).finally(()=>{
      if(!this.disposed&&!this.taskId&&this.state()?.running){
        clearTimeout(this.timer)
        this.timer=setTimeout(()=>this.refresh(),4500)
      }
    })
  }
}
