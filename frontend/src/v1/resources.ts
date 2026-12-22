import {DirectoryPicker} from './directory-picker'
import {MatCheckboxModule} from '@angular/material/checkbox'
import {MatMenuModule} from '@angular/material/menu'
import {DialogIcon} from './dialogs'
import {EmptyState} from './empty-state'
import {inject,Output,EventEmitter} from '@angular/core'
import {MatInputModule} from '@angular/material/input'
import {MatFormFieldModule} from '@angular/material/form-field'
import {Dialogs,PanelDialog} from './dialogs'
import {MatButtonModule} from '@angular/material/button'
import {MatProgressBarModule} from '@angular/material/progress-bar'
import {Component,Input,OnDestroy,OnInit,signal} from '@angular/core'
import {DatePipe} from '@angular/common'
import {FormsModule} from '@angular/forms'

interface Container {networks:string;id:string;name:string;image:string;state:string;status:string;ports:string;owner:string}
interface Stats {Name:string;CPUPerc:string;MemUsage:string;MemPerc:string;NetIO:string;BlockIO:string;PIDs:string}
interface Inventory {networks:string[];volumes:string[];containers:Container[];images:{image:string;size:string|null}[];projects:string[];ports:number[]}
interface Backup {id:string;created_at:number;size:number}
interface Connection {login:string;database:string;password:string|null;exists:boolean;host:string;port:number;network:string;access?:string}
interface Database {name:string;size:number;backups:Backup[]}
interface Job {stage:string;detail:string}
type Api=<T>(path:string,method?:string,body?:unknown)=>Promise<T>
type Section='网络'|'数据卷'|'资源监控'|'容器'|'镜像'|'Compose'|'SQLite'|'MySQL'|'PostgreSQL'
@Component({
  selector:'ag-resources',standalone:true,imports:[DirectoryPicker,MatMenuModule,MatCheckboxModule,DialogIcon,EmptyState,MatFormFieldModule,MatInputModule,PanelDialog,DatePipe,FormsModule,MatButtonModule,MatProgressBarModule],
  templateUrl:'./resources.html',styleUrl:'./resources.scss'
})
export class Resources implements OnInit,OnDestroy{
  private dialogs=inject(Dialogs)
  @Output() configure=new EventEmitter<void>()
  @Input({required:true}) api!:Api
  @Input() request!:(data:Blob,path:string)=>Promise<Response>
  @Input() docker=false
  @Input() importPath=''
  readonly busy=signal(false)
  readonly notice=signal('')
  readonly error=signal('')
  readonly data=signal<Inventory|null>(null)
  readonly stores=signal<Database[]>([])
  readonly version=signal('')
  readonly logs=signal<{name:string;body:string}|null>(null)
  readonly restore=signal<Database|null>(null)
  readonly creating=signal(false)
  tab:Section='容器'
  tabs:Section[]=[]
  name=''
  image=''
  port:number|null=null
  containerPort=80
  env=''
  volume=''
  network=''
  memory=128
  cpu=0.5
  restart='unless-stopped'
  mount=''
  destination=''
  storage='none'
  readonly=true
  publicPort=false
  dbNetwork=false
  picking=false
  yaml=''
  projectRevision=''
  pullImage=''
  @Output() bindPort=new EventEmitter<number>()
  ports(c:Container){
    if(c.state!=='running')return []
    return [...new Set(Array.from(c.ports.matchAll(/(?:127\.0\.0\.1|0\.0\.0\.0):(\d+)->\d+\/tcp/g),m=>Number(m[1])))]
  }
  async loadYaml(input:HTMLInputElement){
    const f=input.files?.[0];input.value=''
    if(!f)return
    if(f.size>48000){this.error.set('文件上限 48 KB');return}
    this.yaml=await f.text();this.error.set('')
  }
  metrics=signal<Stats[]>([])
  sampled=signal('')
  private timer?:ReturnType<typeof setTimeout>
  private sampling=false
  copied=signal(false)
  async copyConnection(){
    const c=this.credentials()
    if(!c)return
    const config=['DB_HOST='+c.host,'DB_PORT='+c.port,'DB_DATABASE='+c.database,'DB_USERNAME='+c.login]
    if(c.password)config.push('DB_PASSWORD='+c.password)
    try{await navigator.clipboard.writeText(config.join('\n'));this.copied.set(true)}
    catch{this.error.set('无法写入剪贴板，请手动复制')}
  }
  async sample(){
    if(this.disposed||this.sampling||this.tab!=='资源监控')return
    if(document.hidden){this.timer=setTimeout(()=>this.sample(),5000);return}
    clearTimeout(this.timer)
    this.sampling=true
    try{
      const r=await this.call<{stats:Stats[]}>('docker','stats')
      this.metrics.set(r.stats);this.sampled.set(new Date().toLocaleTimeString())
      if(this.tab==='资源监控')this.error.set('')
    }catch{if(this.tab==='资源监控')this.error.set('采样失败，稍后自动重试')}
    finally{this.sampling=false;if(!this.disposed&&this.tab==='资源监控')this.timer=setTimeout(()=>this.sample(),5000)}
  }
  copyMode=false
  backupId=''
  target=''
  query=''
  private disposed=false
  get engine(){return this.tab==='MySQL'?'mysql':this.tab==='PostgreSQL'?'postgres':'sqlite'}
  get counts(){return {total:this.data()?.containers.length??0,running:this.data()?.containers.filter(c=>c.state==='running').length??0,backups:this.stores().reduce((sum,s)=>sum+s.backups.length,0)}}
  get available(){return this.data()?.images.filter(i=>i.size!==null)??[]}
  get filtered(){return this.data()?.containers.filter(c=>(c.name+' '+c.image).toLowerCase().includes(this.query.toLowerCase()))??[]}
  get databases(){return this.stores().filter(d=>d.name.toLowerCase().includes(this.query.toLowerCase()))}
  get valid(){return /^[a-z][a-z0-9_]{0,31}$/.test(this.name)}
  get dbValid(){return this.engine==='sqlite'?/^[a-zA-Z0-9_-]{1,48}$/.test(this.name):this.valid}
  ngOnInit(){
    this.tabs=this.docker?['容器','镜像','Compose','数据卷','网络','资源监控']:['SQLite','MySQL','PostgreSQL']
    this.switchTo(this.tabs[0])
    if(!this.docker&&this.importPath){
      this.openTransfer()
      this.filePath=this.importPath
      this.databaseName=(this.importPath.split('/').pop()||'').replace(/\.[^.]+$/,'').replace(/[^a-zA-Z0-9_-]/g,'_').slice(0,48)
    }
  }
  ngOnDestroy(){this.disposed=true;clearTimeout(this.timer)}
  bytes(n:number){
    const i=Math.min(4,Math.floor(Math.log2(n||1)/10))
    return (n/1024**i).toFixed(i?1:0)+' '+['B','KiB','MiB','GiB','TiB'][i]
  }
  project(name:string){return this.data()?.containers.filter(c=>c.owner==='compose-'+name)??[]}
  running(name:string){return this.project(name).some(c=>c.state==='running')}
  switchTo(tab:Section){
    if(this.busy())return
    clearTimeout(this.timer);this.tab=tab;this.query='';this.name='';this.stores.set([]);this.version.set('')
    this.refresh()
  }
  refresh(){if(this.tab==='资源监控'){this.sample();return}this.act(()=>this.load())}
  private async load(){
    if(this.disposed)return
    if(this.docker){
      this.data.set(await this.call<Inventory>('docker','list'))
    }else if(this.engine==='sqlite'){
      const r=await this.api<{list:{db_name:string;size_bytes:number;backups:Backup[]}[]}>('/databases')
      this.stores.set(r.list.map(d=>({name:d.db_name,size:d.size_bytes,backups:d.backups})))
    }else{
      const r=await this.call<{list:Database[];version:string}>(this.engine,'list')
      this.version.set(r.version);this.stores.set(r.list)
    }
  }
  private call<T>(engine:string,action:string,fields:object={}){
    return this.api<T>('/operations','POST',{engine,action,...fields})
  }
  private async act(fn:()=>Promise<void>){
    if(this.busy())return
    this.busy.set(true);this.notice.set('');this.error.set('')
    try{await fn()}catch(e){this.notice.set('');this.error.set(e instanceof Error?e.message:'服务操作失败')}
    finally{this.busy.set(false)}
  }
  private async wait(id:number){
    this.notice.set('任务 #'+id+' 执行中，可在「任务」查看进度')
    while(!this.disposed){
      await new Promise(r=>setTimeout(r,1500))
      if(this.disposed)return
      const job=await this.api<Job>('/tasks/'+id)
      if(job.stage==='done'){this.notice.set(job.detail);return}
      if(job.stage!=='running'&&job.stage!=='queued'){this.notice.set('');throw Error(job.detail)}
    }
  }
  openCreate(image=''){
    this.name='';this.image=image;this.port=null;this.env='';this.volume='';this.network='';this.memory=128
    this.containerPort=80;this.restart='unless-stopped';this.cpu=0.5;this.storage='none';this.mount='';this.destination=''
    this.publicPort=false;this.dbNetwork=false;this.readonly=true;this.projectRevision=''
    this.yaml='services:\n  web:\n    image: nginx:alpine\n    ports:\n      - "8080:80"\n    restart: unless-stopped\n'
    this.error.set('');this.creating.set(true)
  }
  editProject(name:string){
    this.act(async()=>{
      const data=await this.call<{compose:unknown;id:string}>('compose','read',{name})
      this.yaml=(await import('yaml')).stringify(data.compose)
      this.name=name;this.projectRevision=data.id;this.creating.set(true)
    })
  }
  create(){
    this.act(async()=>{
      if(!this.valid)throw Error('请输入小写字母开头的名称，可使用数字、下划线，最多 32 位')
      if(this.tab==='Compose'){
        if(new TextEncoder().encode(this.yaml).length>48000)throw Error('编排上限 48 KB')
        const {parse}=await import('yaml')
        let compose:unknown
        try{compose=parse(this.yaml,{maxAliasCount:0,strict:true})}catch(e){throw Error('YAML 格式错误 · '+(e instanceof Error?e.message.slice(0,230):'请检查缩进'))}
        if(!compose||typeof compose!=='object'||!('services' in compose))throw Error('编排需要 services 段')
        if(JSON.stringify(compose).includes('0.0.0.0:')&&!await this.dialogs.confirm('部分服务将监听全部 IPv4 地址，请确认允许外部访问。','公开端口？'))return
        const r=await this.call<{task_id:number}>('compose',this.projectRevision?'update':'create',{name:this.name,id:this.projectRevision||undefined,compose})
        await this.wait(r.task_id)
      }else{
        if(!this.image.trim())throw Error('请输入镜像名称')
        if(this.publicPort&&this.port&&!await this.dialogs.confirm('端口 '+this.port+' 将监听所有 IPv4 地址，请确认允许外部访问。','公开端口？'))return
        if(this.storage!=='none'&&(!this.destination||!(this.storage==='bind'?this.mount:this.volume)))throw Error('请选择来源并填写容器内路径')
        this.notice.set('正在创建，首次拉取镜像可能需要几分钟')
        await this.call('docker','create',{name:this.name,image:this.image.trim(),env:this.env,memory:this.memory,cpu:Math.round(this.cpu*100),restart:this.restart,
          port:this.port,container_port:this.port?this.containerPort:undefined,publish_all:this.publicPort,
          volume:this.storage==='volume'?this.volume:undefined,mount:this.storage==='bind'?this.mount:undefined,
          destination:this.storage==='none'?undefined:this.destination,readonly:this.storage==='bind'&&this.readonly,
          network:this.network||undefined,database_network:this.dbNetwork})
      }
      this.creating.set(false);this.env='';this.yaml='';this.query='';this.notice.set(this.tab==='Compose'?'项目已部署':'容器已创建')
      await this.load()
    })
  }
  async operate(engine:string,action:string,resource:string,id?:string){
    if(action==='remove'&&!await this.dialogs.confirm(engine==='network'?'移除内部网络 '+resource+'？仅空闲网络可移除。':engine==='volume'?'永久删除数据卷 '+resource+' 中的全部数据？':engine==='compose'?'移除项目 '+resource+' 及其容器？命名卷和宿主机目录会保留。':'确认移除 '+resource+'？移除独立容器会一并清除匿名卷。','移除资源'))return
    this.act(async()=>{
      const payload=engine==='image'?{image:resource}:engine==='compose'||engine==='volume'||engine==='network'?{name:resource}:{id}
      const r=await this.call<{logs:string;task_id:number}|null>(engine,action,payload)
      if(r?.logs!==undefined){this.logs.set({name:resource,body:r.logs});return}
      if(r?.task_id)await this.wait(r.task_id)
      else this.notice.set(resource+' 操作完成')
      await this.load()
    })
  }
  networkMembers(name:string){
    return this.data()?.containers.filter(c=>c.networks?.split(',').includes('agn-'+name)).map(c=>c.name)??[]
  }
  createNetwork(){
    this.act(async()=>{
      await this.call('network','create',{name:this.name})
      this.name='';this.notice.set('已创建内部网络')
      await this.load()
    })
  }
  transfer=signal<'import'|'export'|null>(null)
  filePath=''
  databaseName=''
  openTransfer(name=''){
    this.databaseName=name
    this.filePath=name?name+'.db':''
    this.error.set('');this.transfer.set(name?'export':'import')
  }
  moveDb(){
    this.act(async()=>{
      const path=this.filePath, action=this.transfer()
      const result=await this.api<{size:number}>('/databases/'+encodeURIComponent(this.databaseName)+'/transfer','POST',{action,path})
      this.transfer.set(null);this.query=''
      this.notice.set((action==='import'?'已导入新库 '+this.databaseName:'已导出到工作区 '+path)+' · '+this.bytes(result.size))
      await this.load()
    })
  }
  downloadRows(name:string){
    const link=document.createElement('a')
    link.href=URL.createObjectURL(new Blob([this.result()],{type:'text/plain;charset=utf-8'}))
    link.download=name+'-query.txt';link.click()
    setTimeout(()=>URL.revokeObjectURL(link.href),30000)
  }
  createVolume(){
    this.act(async()=>{
      await this.call('volume','create',{name:this.name})
      this.name='';this.notice.set('数据卷已创建')
      await this.load()
    })
  }
  withAccount=true
  rotate=false
  importing=signal(false)
  removing=signal('')
  confirmed=''
  upload?:File
  get extension(){return this.engine==='sqlite'?'.db':this.engine==='mysql'?'.sql':'.dump'}
  get format(){return this.engine==='sqlite'?'独立的 SQLite 快照（不依赖 WAL）':this.engine==='mysql'?'单库 SQL 文件（不含 CREATE DATABASE 或 USE）':'pg_dump -Fc 自定义格式备份'}
  beginImport(){
    this.target=this.name;this.upload=undefined;this.error.set('');this.importing.set(true)
  }
  chooseFile(input:HTMLInputElement){
    this.upload=input.files?.[0]
    this.error.set('')
    if(!this.upload)return
    if(!this.upload.size||this.upload.size>16*1024*1024){this.error.set('请选择非空且不超过 16 MiB 的文件');this.upload=undefined;return}
    if(!this.target)this.target=this.upload.name.replace(/\.[^.]*$/,'').toLowerCase().replace(/[^a-z0-9_]/g,'_').slice(0,32)
  }
  private async direct(name:string,action:string,file=new Blob()){
    const response=await this.request(file,'/data/'+this.engine+'/'+encodeURIComponent(name)+'/'+action)
    if(!response.ok){
      const error=await response.json().catch(()=>null)
      throw Error(error?.message||'传输失败 · HTTP '+response.status)
    }
    return response
  }
  importFile(){
    this.act(async()=>{
      if(!this.upload||!this.validTarget)throw Error('请选择文件并输入新的数据库名')
      const name=this.target
      const r=await this.direct(name,'upload',this.upload)
      const data=await r.json()
      this.importing.set(false);this.upload=undefined
      this.created(name,data.data,'已导入')
      await this.load()
    })
  }
  downloadDb(name:string){
    this.act(async()=>{
      const r=await this.direct(name,'download')
      const link=document.createElement('a')
      link.href=URL.createObjectURL(await r.blob())
      link.download=name+this.extension;link.click()
      setTimeout(()=>URL.revokeObjectURL(link.href),30000)
      this.notice.set('已生成快照并开始下载')
    })
  }
  deleteDb(){
    this.act(async()=>{
      const name=this.removing()
      if(!name||this.confirmed!==name)throw Error('库名不一致')
      if(this.engine==='sqlite')await this.direct(name,'delete',new Blob([name]))
      else await this.call(this.engine,'delete',{name,target:this.confirmed})
      this.removing.set('');this.notice.set('已备份并删除 '+name+'。可在「备份 → 本地版本」恢复到新库。')
      await this.load()
    })
  }
  private created(name:string,c:Connection|null,verb:string){
    this.name='';this.query='';this.notice.set(verb+'数据库 '+name)
    if(c){
      this.tool.set({name,kind:'account'});this.credentials.set(c)
      this.rotate=false;this.access='schema';this.copied.set(false)
    }
  }
  createDb(){
    this.act(async()=>{
      if(!this.dbValid)throw Error('请检查数据库名')
      let info:Connection|null=null
      if(this.engine==='sqlite')await this.api('/databases','POST',{db_name:this.name})
      else info=await this.call<Connection|null>(this.engine,'create',{name:this.name,access:this.withAccount?'schema':undefined})
      this.created(this.name,info,'已创建')
      await this.load()
    })
  }
  backup(d:Database){
    this.act(async()=>{
      if(this.engine==='sqlite'){
        await this.api('/databases/'+encodeURIComponent(d.name)+'/backup','POST')
        this.notice.set('已备份并通过完整性检查')
      }else{
        const r=await this.call<{task_id:number}>(this.engine,'backup',{name:d.name})
        await this.wait(r.task_id)
      }
      await this.load()
    })
  }
  tool=signal<{name:string;kind:'sql'|'account'}|null>(null)
  tables=signal<string[]>([])
  result=signal('')
  credentials=signal<Connection|null>(null)
  access='read'
  sql=''
  closeTool(){this.credentials.set(null);this.copied.set(false);this.result.set('');this.error.set('');this.tool.set(null)}
  openTool(name:string,kind:'sql'|'account'){
    this.error.set('');this.tables.set([]);this.sql='';this.access='';this.rotate=false;this.tool.set({name,kind})
    if(kind==='account')this.act(async()=>{
      const c=await this.call<Connection>(this.engine,'connection',{name})
      this.credentials.set(c);if(!c.exists)this.access='schema'
    })
    if(kind==='sql')this.act(async()=>{
      const r=await this.select(name)
      this.tables.set(r.tables)
      if(r.tables.length)this.pickTable(r.tables[0])
    })
  }
  pickTable(name:string){this.sql='SELECT * FROM '+name+' LIMIT 50';this.result.set('')}
  private select(name:string,sql?:string){
    type Rows={tables:string[];output:string}
    return this.engine==='sqlite'?this.api<Rows>('/databases/'+encodeURIComponent(name)+'/query','POST',{sql})
      :this.call<Rows>(this.engine,sql===undefined?'tables':'query',{name,sql})
  }
  runSql(name:string){this.act(async()=>{this.result.set('');this.result.set((await this.select(name,this.sql)).output)})}
  async applyAccount(name:string){
    const disable=this.access==='disable'
    if(!this.access)return
    if((disable||this.rotate)&&!await this.dialogs.confirm(disable?'停用此账号并撤销托管权限？':'重置密码后，应用需要更新连接配置。','变更应用账号'))return
    this.act(async()=>{
      this.copied.set(false)
      const c=await this.call<Connection>(this.engine,'account',{name,access:this.access,rotate:this.rotate})
      this.credentials.set(c);this.rotate=false
      this.notice.set(disable?'账号已停用':c.password?'请保存新密码':'权限已更新，原密码仍有效')
    })
  }
  openRestore(d:Database,copy=false){
    this.copyMode=copy;this.backupId=d.backups[0]?.id??'';this.target='';this.error.set('');this.restore.set(d)
  }
  async ship(d:Database){
    if(!await this.dialogs.confirm('将所选版本上传到管理员配置的加密存储，回读并核对完整性。','上传异地副本？',false))return
    this.act(async()=>{
      const r=await this.call<{task_id:number}>(this.engine,'ship',{name:d.name,id:this.backupId})
      this.restore.set(null);await this.wait(r.task_id)
    })
  }
  get validTarget(){
    return (this.engine==='sqlite'?/^[a-zA-Z0-9_-]{1,48}$/:/^[a-z][a-z0-9_]{0,31}$/).test(this.target)&&!this.stores().some(x=>x.name===this.target)
  }
  recover(d:Database){
    this.act(async()=>{
      if(!this.validTarget)throw Error('目标库名无效或已存在')
      const payload={id:this.copyMode?undefined:this.backupId,target:this.target}
      if(this.engine==='sqlite'){
        if(this.copyMode){
          const backup=await this.api<{file_name:string}>('/databases/'+encodeURIComponent(d.name)+'/backup','POST')
          payload.id=backup.file_name.slice(0,-3)
        }
        await this.api('/databases/'+encodeURIComponent(d.name)+'/restore','POST',payload)
        this.notice.set('已恢复到新库 '+this.target)
      }else{
        const r=await this.call<{task_id:number}>(this.engine,this.copyMode?'clone':'restore',{...payload,name:d.name})
        this.restore.set(null);await this.wait(r.task_id)
      }
      this.restore.set(null);this.query=''
      await this.load()
    })
  }
}
