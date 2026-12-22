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

@Component({
  selector:'ag-store',standalone:true,
  imports:[DialogIcon,EmptyState,MatCardModule,MatButtonModule,MatInputModule,MatFormFieldModule,MatProgressBarModule,FormsModule,PanelDialog],
  templateUrl:'./store.html',styleUrl:'./store.scss'
})
export class Store implements OnInit,OnDestroy{
  @Input({required:true}) api!:Api
  @Output() bindPort=new EventEmitter<number>()
  readonly templates:Template[]=[
    {title:'Nginx',image:'nginx:alpine',slug:'nginx',category:'Web 服务',path:'/usr/share/nginx/html',description:'托管静态页面，可通过网站管理配置反向代理。'},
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
  ngOnDestroy(){this.disposed=true}
  async act(fn:()=>Promise<void>){
    if(this.busy())return
    this.busy.set(true);this.error.set('');this.notice.set('')
    try{await fn()}catch(e){this.error.set(e instanceof Error?e.message:'操作失败')}
    finally{this.busy.set(false)}
  }
  async load(){this.data.set(await this.api<Catalog>('/operations','POST',{engine:'docker',action:'list'}))}
  refresh(){this.act(()=>this.load())}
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
