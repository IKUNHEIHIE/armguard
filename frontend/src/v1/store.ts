import {DialogIcon} from './dialogs'
import {EmptyState} from './empty-state'
import {Component,Input,OnInit,OnDestroy,Output,EventEmitter,inject,signal} from '@angular/core'
import {MatCardModule} from '@angular/material/card'
import {MatInputModule} from '@angular/material/input'
import {MatFormFieldModule} from '@angular/material/form-field'
import {MatButtonModule} from '@angular/material/button'
import {MatProgressBarModule} from '@angular/material/progress-bar'
import {FormsModule} from '@angular/forms'
import {Dialogs,PanelDialog} from './dialogs'

interface Stack {image:string;previous?:string;name:string;kind:string;active:number;total:number;present:number;port:number}
interface Template {stack?:boolean;http?:number;title:string;image:string;slug:string;category:string;description:string;path:string}
interface Installed {id:string;app:string;name:string;image:string;ports:string;state:string;owner:string}
interface Catalog {approved:string[];templates:string[];stacks:Stack[];containers:Installed[];images:{image:string;size:string|null}[];ports:number[];volumes:string[]}
type Api=<T>(url:string,method?:string,body?:unknown)=>Promise<T>

type ModuleState='missing'|'setup'|'ready'|'stopped'|'dependency'|'repair'
interface ModuleInfo {
  task_id?:number
  version:string; package?:string; boot?:boolean|null
  versions?:{kind:'older'|'other'|'update'; version:string}[]
  revision?:string; memory?:number; minimum?:number; used?:number|null
}
export type ModuleName='web'|'docker'|'mysql'|'postgres'
type Status=Record<ModuleName,boolean>&{states?:Record<ModuleName,ModuleState>;running:boolean;last:string;panel:string|null}

@Component({
  selector:'ag-store',standalone:true,
  imports:[DialogIcon,EmptyState,MatCardModule,MatButtonModule,MatInputModule,MatFormFieldModule,MatProgressBarModule,FormsModule,PanelDialog],
  templateUrl:'./store.html',styleUrl:'./store.scss'
})
export class Store implements OnInit,OnDestroy{
  @Input({required:true}) api!:Api
  @Output() bindPort=new EventEmitter<number>()
  readonly templates:Template[]=[
    {title:'Redis',image:'redis:7-alpine',slug:'redis',category:'缓存',path:'/data',description:'独立的键值存储，默认关闭网络，仅供容器内使用。'},
    {title:'PHP',image:'php:8.4-apache',slug:'php',category:'网站运行环境',path:'站点目录',description:'PHP 8.3 或 8.4 · Apache，站点文件存储在独立卷中。',stack:true,http:80},
    {title:'WordPress',image:'wordpress:php8.3-apache',slug:'wordpress',category:'内容管理',path:'站点文件和数据库',description:'配套 MariaDB 11.4，数据库仅在项目私有网络中可访问。',stack:true,http:80},
    {title:'Gitea',image:'gitea/gitea:1-rootless',slug:'gitea',category:'代码托管',path:'仓库和配置',description:'以非特权用户运行，首次设置可选 SQLite，通过 HTTP 管理仓库。',stack:true,http:3000},
    {title:'Uptime Kuma',image:'louislam/uptime-kuma:2',slug:'kuma',category:'监控',path:'监控数据',description:'通过 Web 管理可用性监控和状态页，首次访问需创建账号。',stack:true,http:3001},
    {title:'OpenList',image:'openlistteam/openlist:latest',slug:'openlist',category:'文件聚合',path:'配置数据',description:'独立的文件管理服务。首次登录需在服务器上查看容器初始化日志。',stack:true,http:5244}
  ]
  private dialogs=inject(Dialogs)
  private disposed=false
  data=signal<Catalog|null>(null)
  draft=signal<Template|null>(null)
  error=signal('')
  notice=signal('')
  busy=signal(false)
  name=''
  port:number|null=null
  memory=128
  version=''
  updating=signal<Stack|null>(null)
  versions(slug:string){return slug==='php'?['8.4','8.3']:slug==='gitea'?['stable','1.25']:[]}
  prepare(s:Stack){this.version=this.versions(s.kind)[0]??'';this.updating.set(s)}
  async switchImage(s:Stack,rollback=false){
    if(rollback&&!await this.dialogs.confirm('切回 '+s.previous+'。数据卷与数据库不会回退，请先确认兼容性。','回退 Web 镜像？'))return
    this.act(async()=>{
      this.updating.set(null)
      const result=await this.api<{task_id:number}>('/operations','POST',{engine:'stack',name:s.name,action:rollback?'rollback':'upgrade',version:rollback?undefined:this.version||undefined})
      this.notice.set('任务 #'+result.task_id+' 已提交，切换时服务会短暂中断')
      while(!this.disposed){
        await new Promise(resolve=>setTimeout(resolve,1500))
        if(this.disposed)return
        const job=await this.api<{stage:string;detail:string}>('/tasks/'+result.task_id)
        if(['running','queued'].includes(job.stage))continue
        this.notice.set('');await this.load()
        if(job.stage!=='done')throw Error(job.detail)
        this.notice.set(job.detail);break
      }
    })
  }
  get available(){return this.templates.filter(t=>t.stack?this.data()?.templates?.includes(t.slug):this.data()?.approved?.includes(t.image))}
  get installed(){return this.data()?.containers.filter(c=>c.owner==='standalone'&&c.app)??[]}
  title(kind:string){return this.templates.find(t=>t.slug===kind)?.title||kind}
  get ports(){return this.data()?.ports.filter(p=>!this.data()?.stacks?.some(s=>s.port===p)&&!this.data()?.containers.some(c=>c.ports.includes(':'+p+'->')))??[]}
  get disk(){return this.draft()?.slug+'_'+this.name}
  get reuse(){return !this.draft()?.stack&&this.data()?.volumes.includes(this.disk)}
  get valid(){return (!this.draft()?.stack||(!!this.port&&!this.data()?.stacks?.some(s=>s.name===this.name)))&&/^[a-z][a-z0-9_]{0,25}$/.test(this.name)&&!this.data()?.containers.some(c=>c.name==='agc-'+this.name)}
  local(t:Template){return this.data()?.images.find(i=>i.image===t.image)?.size!=null}
  ngOnInit(){this.refresh()}
  ngOnDestroy(){this.disposed=true;clearTimeout(this.timer)}
  async act(fn:()=>Promise<void>){
    if(this.busy())return
    this.busy.set(true);this.error.set('');this.notice.set('')
    try{await fn()}catch(e){this.error.set(e instanceof Error?e.message:'操作失败')}
    finally{this.busy.set(false)}
  }
  async load(){this.data.set(await this.api<Catalog>('/operations','POST',{engine:'docker',action:'list'}))}
  @Input() focusModule?:ModuleName
  readonly state=signal<Status|null>(null)
  readonly statusLabel={missing:'未安装',setup:'待接入',stopped:'已停止',ready:'已就绪',repair:'需检查',dependency:'依赖未就绪'}
  status(s:Status,k:ModuleName):ModuleState{return s.states?.[k]??(s[k]?'ready':'missing')}
  actionTitle(k:ModuleName){
    const state=this.state()?.states?.[k]
    return state==='setup'?'接入':state==='repair'?'修复':'安装'
  }
  description(s:Status,k:ModuleName){
    switch(this.status(s,k)){
      case 'dependency': return '请先恢复 Docker，再检查数据库。已有数据将保留。'
      case 'stopped': return '应用已安装，启动后即可继续使用。'
      case 'repair': return '检测到已有配置，请检查服务或托管容器。修复时将核对已有数据。'
      case 'setup': return '检测到系统已有安装，接入后可由面板管理。'
      case 'ready': return this.installedTips[k]
      default: return this.tips[k]
    }
  }
  private taskId?:number
  private track(name:ModuleName,id?:number){
    if(this.disposed)return
    this.taskId=id
    this.state.update(s=>s&&{...s,running:true,last:name+' running'})
    clearTimeout(this.timer)
    this.timer=setTimeout(()=>this.refresh(),1700)
  }
  async service(name:ModuleName,scope:'start'|'restart'){
    if(this.busy()||this.state()?.running)return
    if(scope==='restart'&&!await this.dialogs.confirm('当前连接会中断，请先确认没有正在写入的业务。','重启 '+this.names[name]+'？'))return
    if(this.disposed)return
    this.act(async()=>{
      const job=await this.api<{task_id:number}>('/admin','POST',{op:'module_service',scope,name})
      this.track(name,job.task_id)
    })
  }
  readonly installedTips={web:'管理软件版本、检查配置并重载 Nginx。',mysql:'查看容器内存用量，在线调整内存上限。',postgres:'查看容器内存用量，在线调整内存上限。',docker:'检查引擎更新，设置开机自启动。'}
  names={web:'Nginx',mysql:'MySQL',postgres:'PostgreSQL',docker:'Docker'}
  tips={web:'网站、反向代理与证书管理。安装系统 Nginx 和 Certbot，保留已有站点。',docker:'安装并启动 Docker、Compose 和管理服务。',mysql:'MySQL 8.4 · 自动安装 Docker · 内存上限 512 MiB',postgres:'PostgreSQL 17（PGSQL）· 自动安装 Docker · 内存上限 256 MiB'}
  keys=Object.keys(this.names) as ModuleName[]
  domain=location.hostname.includes('.')&&!/^[0-9.]+$/.test(location.hostname)?location.hostname:''
  private timer?:ReturnType<typeof setTimeout>
  successful(last:string){return / (done|checked|updated)$/.test(last)}
  describe(last:string){
   const [name,step]=last.split(' ')
   const result:Record<string,string>={done:'安装完成',checked:'软件源已刷新',updated:'版本更新完成',rolled_back:'更新失败，已恢复原版本',rollback_failed:'更新失败，自动恢复未完成，请通过 SSH 检查 Nginx'}
   const app=this.names[name as ModuleName]||name
   if(result[step])return app+' · '+result[step]
   const labels:Record<string,string>={version:'可用版本已变化，请重新检查更新',upgrade:'更新未完成，请检查软件源、依赖和服务状态',packages:'请检查软件源和可用空间',compose:'请安装与当前 Docker 配套的 Compose v2',engine:'请检查镜像下载、内存和已有容器',locked:'请等待其他维护任务结束',nginx:'请核对 80 端口与 Nginx 配置',domain:'请核对面板域名',docker:'请检查 Docker 服务',vault:'请检查加密存储配置'}
   return app+' · '+(labels[step]||'请查看服务器日志 journalctl -u armguard-init')
  }
  readonly configuring=signal<ModuleName|null>(null)
  readonly details=signal<ModuleInfo|null>(null)
  limit:number|null=null
  targetVersion=''
  private readDetails=async(name:ModuleName)=>{
    const info=await this.api<ModuleInfo>('/admin','POST',{op:'module_info',name})
    if(this.disposed||name!==this.configuring())return
    this.details.set(info)
    this.limit=info.memory??null
    this.targetVersion=info.versions?.find(v=>v.kind==='update')?.version||''
  }
  settings(name:ModuleName){
    if(this.busy()||this.state()?.running)return
    this.configuring.set(name)
    this.details.set(null)
    this.act(()=>this.readDetails(name))
  }
  closeSettings(){
    this.configuring.set(null);this.details.set(null);this.error.set('');this.notice.set('')
  }
  get selectedVersion(){return this.details()?.versions?.find(v=>v.version===this.targetVersion)}
  get limitError(){
    const info=this.details()
    const n=this.limit
    if(!info?.minimum)return ''
    if(!n||!Number.isInteger(n)||n<info.minimum||n>65536)return '请输入 '+info.minimum+' 至 65536 之间的整数'
    if((!info.memory||n<info.memory)&&(info.used==null||n<info.used+64))return '调低上限需在当前用量之上保留至少 64 MiB'
    return ''
  }
  async changeSetting(scope:'check'|'apply'|'memory'|'boot'|'reload'){
    const name=this.configuring(),info=this.details()
    if(!name||!info||this.busy()||this.state()?.running)return
    let target='',revision:string|undefined,warning=''
    if(scope==='memory'){
      if(this.limitError||!this.limit||info.memory===this.limit)return
      target=String(this.limit);revision=info.revision
      if(!info.memory||this.limit<info.memory)warning='将内存上限调低至 '+target+' MiB。负载增加时，空间不足可能导致数据库重启。'
    }else if(scope==='apply'){
      const option=this.selectedVersion
      if(!option)return
      target=option.version;revision=info.version
      warning=(option.kind==='older'?'降级可能失去安全修复。':'')+'将 '+this.names[name]+' 从 '+info.version+' 切换至 '+target+'。'+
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
      if(scope==='memory'){
        this.details.set(result);this.limit=result.memory??null
        this.notice.set('内存上限已调整为 '+result.memory+' MiB')
      }else if(scope==='boot'){
        this.details.set({...info,boot:result.boot})
        this.notice.set(result.boot?'已开启开机自启动':'已关闭开机自启动')
      }else{
        this.track(name,result.task_id)
      }
    })
  }
  async start(name:ModuleName){
   if(this.busy()||this.state()?.running||this.state()?.[name])return
   const target=this.domain.trim().toLowerCase()
   const detail=name==='web'?' 保护域名 '+target+'。':name==='docker'?'':' 将下载镜像，不公开数据库端口。'
   if(!await this.dialogs.confirm(this.tips[name]+detail,this.actionTitle(name)+' '+this.names[name]+'？',false))return
   if(this.disposed||this.busy()||this.state()?.running||this.state()?.[name])return
   this.busy.set(true);this.error.set('');this.notice.set('')
   try{
    const job=await this.api<{task_id?:number}>('/admin','POST',{op:'initialize',name,target:name==='web'?target:''})
    this.track(name,job.task_id)
   }catch(e){this.error.set(e instanceof Error?e.message:'安装未启动');return}
   finally{this.busy.set(false)}
  }
  get modules(){
    const k=this.focusModule
    return k?[k,...this.keys.filter(item=>item!==k)]:this.keys
  }
  refresh(){
    if(this.disposed)return
    this.act(async()=>{
      clearTimeout(this.timer)
      let job:{detail:string;stage:string}|undefined
      if(this.taskId){
        job=await this.api('/tasks/'+this.taskId)
        if(job?.stage==='running'||job?.stage==='queued')return
        this.taskId=undefined
      }
      let s:Status
      try{s=await this.api<Status>('/admin','POST',{op:'modules'})}
      catch(e){
        if(!this.state()?.running)this.state.set(null)
        // Older installations may expose the Docker broker without system management.
        if(!this.data()&&!this.disposed)await this.load().catch(()=>{})
        throw e
      }
      if(this.disposed)return
      const finished=this.state()?.running&&!s.running
      this.state.set(s)
      const name=this.configuring()
      if(job){
        if(job.stage==='done')this.notice.set(job.detail)
        else this.error.set(job.detail)
      }
      if(finished&&name){
        if(!job&&this.successful(s.last))this.notice.set(this.describe(s.last))
        else if(!job)this.error.set(this.describe(s.last))
        this.details.set(null)
        if(s[name])await this.readDetails(name)
      }
      if(s.panel)this.domain=s.panel
      if(!s.docker)this.data.set(null)
      else if(!s.running||!this.data())await this.load()
    }).finally(()=>{
      if(!this.disposed&&this.state()?.running){
        clearTimeout(this.timer)
        this.timer=setTimeout(()=>this.refresh(),this.taskId?2200:4500)
      }
    })
  }
  open(t:Template){
    this.version=this.versions(t.slug)[0]??''
    this.error.set('');this.notice.set('');this.name=t.slug;this.memory=128;this.port=t.stack?this.ports[0]??null:null;this.draft.set(t)
  }
  async install(t:Template){
    if(!this.valid)return
    if(this.reuse&&!await this.dialogs.confirm('将挂载旧卷 agv-'+this.disk+'，请确认其中内容可供该应用使用。','复用已有数据卷',false))return
    this.act(async()=>{
      const r=await this.api<{task_id:number}>('/operations','POST',t.stack?{engine:'stack',action:'install',target:t.slug,version:this.version||undefined,name:this.name,port:this.port}:{engine:'app',action:'install',image:t.image,name:this.name,memory:this.memory,port:this.port,volume:this.reuse?this.disk:null})
      this.draft.set(null)
      this.notice.set('安装任务 #'+r.task_id+' 已提交，可在任务页面查看')
      while(!this.disposed){
        await new Promise(resolve=>setTimeout(resolve,1200))
        if(this.disposed)return
        const job=await this.api<{stage:string;detail:string}>('/tasks/'+r.task_id)
        if(['running','queued'].includes(job.stage))continue
        this.notice.set('')
        await this.load()
        if(job.stage!=='done')throw Error(job.detail)
        this.notice.set(t.title+' 已安装')
        break
      }
    })
  }
  async manage(s:Stack,action:string){
    if(action==='remove'&&!await this.dialogs.confirm('移除 '+s.name+' 的容器与网络，保留配置和数据卷。已绑定的域名不会自动解绑。','卸载应用？'))return
    if(action==='purge'&&!await this.dialogs.confirm('永久删除 '+s.name+' 的全部应用数据、配置和关联数据库。此操作无法撤销。','彻底删除数据？'))return
    this.act(async()=>{
      await this.api('/operations','POST',{engine:'stack',action,name:s.name})
      await this.load()
      this.notice.set(action==='remove'?'已卸载，可从保留的数据恢复':'应用状态已更新')
    })
  }
  async change(c:Installed,action:string){
    if(action==='remove'&&!await this.dialogs.confirm('移除 '+c.name+' 的容器，保留数据卷 agv-'+c.app+'。','卸载应用'))return
    this.act(async()=>{
      await this.api('/operations','POST',{engine:'docker',action,id:c.id})
      this.notice.set(action==='remove'?'已卸载，数据卷已保留':'状态已更新')
      await this.load()
    })
  }
}
