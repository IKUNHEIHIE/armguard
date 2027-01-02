import {DockerStats,Stats} from './docker-stats'
import {JobFeed} from './job-feed'
import {Feedback,OperationState} from './feedback'
import {grid,Grid,Rows,Cell} from './query-grid'
import {TerminalSession} from './terminal-session'
import {DirectoryPicker} from './directory-picker'
import {MatCheckboxModule} from '@angular/material/checkbox'
import {MatMenuModule} from '@angular/material/menu'
import {DialogIcon} from './dialogs'
import {EmptyState} from './empty-state'
import {inject,Output,EventEmitter,ViewChild} from '@angular/core'
import {MatInputModule} from '@angular/material/input'
import {MatFormFieldModule} from '@angular/material/form-field'
import {Dialogs,PanelDialog} from './dialogs'
import {MatButtonModule} from '@angular/material/button'
import {MatProgressBarModule} from '@angular/material/progress-bar'
import {Component,Input,OnDestroy,OnInit,computed,signal} from '@angular/core'
import {DatePipe} from '@angular/common'
import {FormsModule} from '@angular/forms'

interface PortSpec {ip:string;host:number;container:number;proto:'tcp'|'udp'}
interface MountSpec {kind:'bind'|'volume';source:string;destination:string;readonly:boolean}
interface ContainerSettings {name:string;image:string;state:string;memory:number;cpu:number;restart:string;env:string;ports:PortSpec[];mounts:MountSpec[];network_mode:string}
interface Container {previous?:string;networks:string;id:string;name:string;image:string;state:string;status:string;ports:string;owner:string}
interface Inventory {networks:string[];volumes:string[];containers:Container[];images:{image:string;size:string|null}[];projects:string[]}
interface Backup {id:string;created_at:number;size:number}
interface Connection {login:string;database:string;password:string|null;exists:boolean;host:string;port:number;network:string;access?:string}
interface Database {name:string;size:number;backups:Backup[]}
type Api=<T>(path:string,method?:string,body?:unknown)=>Promise<T>
type Section='网络'|'数据卷'|'资源监控'|'容器'|'镜像'|'Compose'|'SQLite'|'MariaDB'|'PostgreSQL'
@Component({
  selector:'ag-resources',standalone:true,imports:[DockerStats,Feedback,TerminalSession,DirectoryPicker,MatMenuModule,MatCheckboxModule,DialogIcon,EmptyState,MatFormFieldModule,MatInputModule,PanelDialog,DatePipe,FormsModule,MatButtonModule,MatProgressBarModule],
  templateUrl:'./resources.html',styleUrl:'./resources.scss'
})
export class Resources implements OnInit,OnDestroy{
  private dialogs=inject(Dialogs)
  @Output() configure=new EventEmitter<'mariadb'|'pgsql'|'docker'>()
  get canCreateDb(){return !this.docker&&(this.tab==='SQLite'||!!this.version())}
  openStore(){this.configure.emit(this.docker?'docker':this.engine==='sqlite'?'mariadb':this.engine)}
  @Input({required:true}) feed!:JobFeed
  private readonly lifetime=new AbortController()
  @Input({required:true}) api!:Api
  @Input() request!:(data:Blob,path:string)=>Promise<Response>
  @Input() token=''
  @Input() docker=false
  detailTab:'概览'|'日志'|'终端'='概览'
  stateFilter=''
  readonly snapshot=signal(new Map<string,Stats>())
  readonly sampleTime=signal('')
  private async sampleContainers(inv:Inventory){
    this.snapshot.set(new Map())
    this.sampleTime.set('')
    if(document.hidden||!inv.containers.some(c=>c.state==='running'))return
    this.sampleTime.set('采样中…')
    try{
      const {stats}=await this.call<{stats:Stats[]}>('docker','stats')
      if(this.disposed||this.data()!==inv)return
      this.snapshot.set(new Map(stats.map(s=>[s.Name,s])))
      this.sampleTime.set('采样于 '+new Date().toLocaleTimeString())
    }catch{
      if(this.data()===inv)this.sampleTime.set('采样失败，请刷新重试')
    }
  }
  stateLabel(state:string){
    const labels:Record<string,string>={running:'运行中',exited:'已停止',created:'已创建',paused:'已暂停',dead:'异常',restarting:'重启中',removing:'移除中'}
    return labels[state]??state
  }
  health(c:Container){
    if(c.status?.includes('(unhealthy)'))return '不健康'
    if(c.status?.includes('(healthy)'))return '健康'
    if(c.status?.includes('(health: starting)'))return '检查中'
    return ''
  }
  openDetail(tab:'概览'|'日志'|'终端',c:Container){
    this.detailTab=tab
    if(tab==='日志'&&this.logText()===null)this.readLogs(c)
  }
  updateImage=false
  editStart=true
  editMountIndex=-1
  settings=signal<ContainerSettings|null>(null)
  editingContainer=signal<Container|null>(null)
  containerSettings(c:Container){
    if(c.owner.startsWith('compose-')){
      this.closeContainer();this.tab='Compose';this.query='';this.editProject(c.owner.slice(8));return
    }
    this.selected.set(null);this.updateImage=false;this.editMountIndex=-1
    this.act(async()=>{
      const r=await this.call<ContainerSettings>('docker','settings',{id:c.id})
      this.settings.set({...r,cpu:Number((r.cpu/100).toFixed(2))})
      this.editStart=r.state==='running'
      this.editingContainer.set(c)
    })
  }
  closeEdit(){this.settings.set(null);this.editingContainer.set(null);this.editMountIndex=-1;this.error.set('')}
  addPort(s:ContainerSettings){s.ports.push({ip:'127.0.0.1',host:8080,container:80,proto:'tcp'})}
  removePort(s:ContainerSettings,i:number){s.ports.splice(i,1)}
  addMount(s:ContainerSettings){s.mounts.push({kind:'bind',source:'',destination:'/data',readonly:false})}
  removeMount(s:ContainerSettings,i:number){if(this.editMountIndex===i)this.editMountIndex=-1;s.mounts.splice(i,1)}
  pickMountDir(i:number,path:string){const s=this.settings();if(s?.mounts[i])s.mounts[i].source=path;this.editMountIndex=-1}
  predecessor(c:Container){
    if(!c.previous)return
    return this.data()?.containers.find(old=>old.id===c.previous&&old.state==='exited'&&old.name==='ag-old-'+old.id.slice(0,12))
  }
  async revert(c:Container){
    const old=this.predecessor(c)
    if(!old||!await this.dialogs.confirm('将使用 '+old.name+' 的镜像、配置和容器文件恢复 '+c.name+'。当前容器会保留为已停止的副本，共享卷数据保持现状。','回退至上次重建前？'))return
    this.act(async()=>{
      const result=await this.call<{saved:string}>('docker','revert',{id:c.id})
      await this.afterContainerChange(c.name+' 已回退，替换下来的容器保留为 '+result.saved)
    })
  }
  async recreate(c:Container){
    const values=this.settings()
    if(!values)return
    const title=c.name===values.name.trim()?'保存容器配置？':'保存并重命名容器？'
    if(!await this.dialogs.confirm('仅修改名称、CPU、内存或重启策略时将直接热更新；若变更镜像、环境变量、端口或挂载，将重建容器并在停止前保留旧副本为 ag-old 副本，挂载卷数据保留。',title))return
    this.act(async()=>{
      const r=await this.call<{saved?:string;updated?:boolean}>('docker','recreate',{
        id:c.id,name:values.name.trim(),image:values.image.trim(),env:values.env,rotate:this.updateImage,
        memory:values.memory,cpu:Math.round(values.cpu*100),restart:values.restart,
        ports:values.ports,mounts:values.mounts,start:this.editStart
      })
      this.closeEdit()
      await this.afterContainerChange(r.saved?'已重建容器，旧容器保留为 '+r.saved+'。确认正常后可手动移除。':'容器配置已更新')
    })
  }
  async removeContainer(c:Container){
    const running=c.state==='running'
    const extra=c.owner.startsWith('engine-')?'移除旧版数据库容器将中断相关应用的连接，数据卷会保留。':c.owner.startsWith('compose-')?'此容器属于 Compose 项目，建议在「Compose」页整体移除；仍要单独移除此容器？':'移除容器后，挂载目录、命名卷和匿名卷均会保留。'
    const msg=(running?'容器正在运行，将先强制停止再移除。':'')+extra
    if(!await this.dialogs.confirm(msg,'移除容器 '+c.name+'？'))return
    this.act(async()=>{
      await this.call('docker','remove',{id:c.id,force:running})
      await this.afterContainerChange(c.name+' 已移除')
    })
  }
  private async afterContainerChange(message:string){
    try{await this.load()}catch{this.error.set('容器列表刷新失败，请刷新列表，无需重复操作。')}
    this.notice.set(message)
  }
  @Input() importPath=''
  readonly data=signal<Inventory|null>(null)
  readonly stores=signal<Database[]>([])
  readonly version=signal('')
  readonly selected=signal<Container|null>(null)
  readonly logText=signal<string|null>(null)
  readonly logTruncated=signal(false)
  logQuery=''
  get matchingLogs(){
    const needle=this.logQuery.trim().toLowerCase(),body=this.logText()||''
    return needle?body.split('\n').filter(line=>line.toLowerCase().includes(needle)).join('\n'):body
  }
  showContainer(c:Container,tab:'概览'|'日志'|'终端'='概览'){
    this.selected.set(c);this.error.set('');this.logQuery='';this.logText.set(null)
    this.openDetail(tab,c)
  }
  closeContainer(){this.settings.set(null);this.selected.set(null);this.logText.set(null);this.error.set('')}
  readLogs(c:Container){
    this.act(async()=>{
      const result=await this.call<{logs:string;truncated?:boolean}>('docker','logs',{id:c.id})
      this.logTruncated.set(!!result.truncated)
      this.logText.set(result.logs)
    })
  }
  get projects(){return this.data()?.projects.filter(n=>n.toLowerCase().includes(this.query.toLowerCase()))??[]}
  async parseProject(){
    if(new TextEncoder().encode(this.yaml).length>48000)throw Error('编排上限 48 KB')
    const {parse}=await import('yaml')
    let compose:unknown
    try{compose=parse(this.yaml,{maxAliasCount:0,strict:true})}catch(e){throw Error('YAML 格式错误 · '+(e instanceof Error?e.message.slice(0,230):'请检查缩进'))}
    if(!compose||typeof compose!=='object'||!('services' in compose)||!compose.services||typeof compose.services!=='object'||Array.isArray(compose.services)||!Object.keys(compose.services).length)throw Error('请在 services 段中至少定义一项服务')
    return compose
  }
  verified=''
  checkProject(){
    this.act(async()=>{
      const project=await this.parseProject()
      this.verified='YAML 解析成功 · '+Object.keys(project.services as object).join('、')+'。部署时仍会校验服务配置。'
    })
  }
  readonly restore=signal<Database|null>(null)
  readonly creating=signal(false)
  tab:Section='容器'
  tabs=signal<Section[]>(['MariaDB','PostgreSQL','SQLite'])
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
    this.verified='';this.yaml=await f.text();this.error.set('')
  }
  @ViewChild(DockerStats) private stats?:DockerStats
  copied=signal(false)
  async copyConnection(){
    const c=this.credentials()
    if(!c)return
    const config=['DB_HOST='+c.host,'DB_PORT='+c.port,'DB_DATABASE='+c.database,'DB_USERNAME='+c.login]
    if(c.password)config.push('DB_PASSWORD='+c.password)
    try{await navigator.clipboard.writeText(config.join('\n'));this.copied.set(true)}
    catch{this.error.set('无法写入剪贴板，请手动复制')}
  }
  copyMode=false
  backupId=''
  target=''
  query=''
  private disposed=false
  selectedImages:string[]=[]
  get filteredImages(){
    const q=this.query.trim().toLowerCase(),list=this.data()?.images??[]
    return q?list.filter(i=>i.image.toLowerCase().includes(q)):list
  }
  imageSelected(image:string){return this.selectedImages.includes(image)}
  toggleImage(image:string){
    this.selectedImages=this.imageSelected(image)?this.selectedImages.filter(x=>x!==image):[...this.selectedImages,image]
  }
  get allImagesSelected(){
    const visible=this.filteredImages
    return visible.length>0&&visible.every(i=>this.selectedImages.includes(i.image))
  }
  get selectedLocalImages(){
    const local=new Set((this.data()?.images??[]).filter(i=>i.size!==null).map(i=>i.image))
    return this.selectedImages.filter(img=>local.has(img))
  }
  selectAllImages(){
    const visible=this.filteredImages.map(i=>i.image)
    if(!visible.length)return
    if(this.allImagesSelected){
      const set=new Set(visible)
      this.selectedImages=this.selectedImages.filter(x=>!set.has(x))
    }else{
      this.selectedImages=[...new Set([...this.selectedImages,...visible])]
    }
  }
  invertImages(){
    const visible=this.filteredImages.map(i=>i.image)
    const current=new Set(this.selectedImages)
    const next=new Set(this.selectedImages.filter(x=>!visible.includes(x)))
    for(const img of visible)if(!current.has(img))next.add(img)
    this.selectedImages=[...next]
  }
  clearImages(){this.selectedImages=[]}
  async batchImages(action:'pull'|'remove'){
    const targets=action==='remove'?this.selectedLocalImages:[...this.selectedImages]
    if(!targets.length)return
    const title=action==='remove'?'批量移除镜像':'批量拉取 / 更新镜像'
    const msg=action==='remove'?'确认移除选中的 '+targets.length+' 个本地镜像？被容器引用的镜像将保留并提示失败。':'将依次拉取或更新选中的 '+targets.length+' 个镜像，不会改变正在运行的容器。'
    if(!await this.dialogs.confirm(msg,title))return
    this.act(async()=>{
      const failed:string[]=[]
      let ok=0
      for(let i=0;i<targets.length;i++){
        if(this.disposed)return
        const image=targets[i]
        this.notice.set((action==='remove'?'正在移除 ':'正在拉取 ')+(i+1)+' / '+targets.length+' · '+image)
        try{
          const r=await this.call<{task_id:number}|null>('image',action,{image})
          if(r?.task_id)await this.wait(r.task_id)
          ok++
        }catch(e){
          failed.push(image+'（'+(e instanceof Error?e.message:'失败')+'）')
        }
      }
      await this.load()
      const kept=new Set(failed.map(f=>f.split('（',1)[0]))
      this.selectedImages=this.selectedImages.filter(img=>kept.has(img))
      if(failed.length){
        this.notice.set(ok?'已完成 '+ok+' 个镜像':'')
        throw Error((ok?'已处理 '+ok+' 个，':'')+failed.length+' 个失败：'+failed.slice(0,3).join('；')+(failed.length>3?'…':''))
      }
      this.notice.set((action==='remove'?'已移除 ':'已拉取/更新 ')+ok+' 个镜像')
    })
  }
  get engine(): 'mariadb'|'pgsql'|'sqlite' {
    switch(this.tab){
      case 'MariaDB':return 'mariadb'
      case 'PostgreSQL':return 'pgsql'
      default:return 'sqlite'
    }
  }
  get nativeDb(){return this.engine==='mariadb'||this.engine==='pgsql'}
  get isPostgres(){return this.engine==='pgsql'}
  get counts(){return {total:this.data()?.containers.length??0,running:this.data()?.containers.filter(c=>c.state==='running').length??0,backups:this.stores().reduce((sum,s)=>sum+s.backups.length,0)}}
  get available(){return this.data()?.images.filter(i=>i.size!==null)??[]}
  get filtered(){
    const q=this.query.trim().toLowerCase()
    return this.data()?.containers.filter(c=>
      (!this.stateFilter||(this.stateFilter==='running')===(c.state==='running'))&&
      [c.name,c.image,c.id,c.ports].join(' ').toLowerCase().includes(q))??[]
  }
  get databases(){return this.stores().filter(d=>d.name.toLowerCase().includes(this.query.toLowerCase()))}
  get valid(){return /^[a-z][a-z0-9_]{0,31}$/.test(this.name)}
  get dbValid(){return this.engine==='sqlite'?/^[a-zA-Z0-9_-]{1,48}$/.test(this.name):this.valid}
  ngOnInit(){
    if(this.docker)this.tabs.set(['容器','Compose','镜像','网络','数据卷','资源监控'])
    else this.tabs.set(['MariaDB','PostgreSQL','SQLite'])
    this.switchTo(this.docker?'容器':this.importPath?'SQLite':'MariaDB')
    if(!this.docker&&this.importPath){
      this.openTransfer()
      this.filePath=this.importPath
      this.databaseName=(this.importPath.split('/').pop()||'').replace(/\.[^.]+$/,'').replace(/[^a-zA-Z0-9_-]/g,'_').slice(0,48)
    }
  }
  ngOnDestroy(){this.lifetime.abort();this.disposed=true}
  bytes(n:number){
    const i=Math.min(4,Math.floor(Math.log2(n||1)/10))
    return (n/1024**i).toFixed(i?1:0)+' '+['B','KiB','MiB','GiB','TiB'][i]
  }
  project(name:string){return this.data()?.containers.filter(c=>c.owner==='compose-'+name)??[]}
  running(name:string){return this.project(name).some(c=>c.state==='running')}
  switchTo(tab:Section){
    if(this.busy())return
    this.tab=tab;this.query='';this.stateFilter='';this.name='';this.selectedImages=[];this.stores.set([]);this.version.set('')
    this.refresh()
  }
  refresh(){if(this.tab==='资源监控'){this.stats?.sample();return}this.act(()=>this.load())}
  private async load(){
    if(this.disposed)return
    if(this.docker){
      try{
        const inventory=await this.call<Inventory>('docker','list')
        if(this.disposed)return
        this.data.set(inventory)
        if(this.tab==='容器')void this.sampleContainers(inventory)
        const valid=new Set((this.data()?.images??[]).map(i=>i.image))
        this.selectedImages=this.selectedImages.filter(img=>valid.has(img))
      }
      catch(e){this.data.set(null);throw e}
    }else if(this.engine==='sqlite'){
      const r=await this.api<{list:{db_name:string;size_bytes:number;backups:Backup[]}[]}>('/databases')
      this.stores.set(r.list.map(d=>({name:d.db_name,size:d.size_bytes,backups:d.backups})))
    }else{
      this.version.set('')
      try{
        const r=await this.call<{list:Database[];version:string}>(this.engine,'list')
        this.version.set(r.version);this.stores.set(r.list)
      }catch(e){
        if(!(e instanceof Error&&'status' in e&&e.status===503))throw e
      }
    }
  }
  private call<T>(engine:string,action:string,fields:object={}){
    return this.api<T>('/operations','POST',{engine,action,...fields})
  }
  private readonly operation=new OperationState()
  readonly busy=this.operation.busy
  readonly notice=this.operation.notice
  readonly error=this.operation.error
  private readonly act=this.operation.run
  private async wait(id:number){
    this.notice.set('任务 #'+id+' 执行中，可在「任务」查看进度')
    try{
      const job=await this.feed.wait(id,this.lifetime.signal)
      if(job.stage!=='done')throw Error(job.detail)
      this.notice.set(job.detail)
    }catch(e){this.notice.set('');throw e}
  }
  openCreate(image=''){
    this.verified='';this.name='';this.image=image;this.port=null;this.env='';this.volume='';this.network='';this.memory=128
    this.containerPort=80;this.restart='unless-stopped';this.cpu=0.5;this.storage='none';this.mount='';this.destination=''
    this.publicPort=false;this.dbNetwork=false;this.readonly=true;this.projectRevision=''
    this.yaml='services:\n  web:\n    image: nginx:alpine\n    ports:\n      - "8080:80"\n    restart: unless-stopped\n'
    this.error.set('');this.creating.set(true)
  }
  editProject(name:string){
    this.act(async()=>{
      const data=await this.call<{compose:unknown;id:string}>('compose','read',{name})
      this.verified='';this.yaml=(await import('yaml')).stringify(data.compose)
      this.name=name;this.projectRevision=data.id;this.creating.set(true)
    })
  }
  create(){
    this.act(async()=>{
      if(!this.valid)throw Error('请输入小写字母开头的名称，可使用数字、下划线，最多 32 位')
      if(this.tab==='Compose'){
        const compose=await this.parseProject()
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
      this.creating.set(false);this.env='';this.yaml='';this.query='';this.stateFilter='';this.notice.set(this.tab==='Compose'?'项目已部署':'容器已创建')
      await this.load()
    })
  }
  async operate(engine:string,action:string,resource:string,id?:string){
    if(action==='remove'&&!await this.dialogs.confirm(engine==='network'?'移除内部网络 '+resource+'？仅空闲网络可移除。':engine==='volume'?'永久删除数据卷 '+resource+' 中的全部数据？':engine==='compose'?'移除项目 '+resource+' 及其容器？命名卷和宿主机目录会保留。':'确认移除 '+resource+'？移除容器后数据卷会保留。','移除资源'))return
    this.act(async()=>{
      const payload=engine==='image'?{image:resource}:engine==='compose'||engine==='volume'||engine==='network'?{name:resource}:{id}
      const r=await this.call<{task_id:number}|null>(engine,action,payload)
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
  get extension(){return this.engine==='sqlite'?'.db':!this.isPostgres?'.sql':'.dump'}
  get format(){return this.engine==='sqlite'?'独立的 SQLite 快照（不依赖 WAL）':!this.isPostgres?'单库 SQL 文件（不含 CREATE DATABASE 或 USE）':'pg_dump -Fc 自定义格式备份'}
  private freeName(raw:string,suffix=''){
    const sqlite=this.engine==='sqlite',max=sqlite?48:32
    let base=sqlite?raw.replace(/[^a-zA-Z0-9_-]/g,'_'):raw.toLowerCase().replace(/[^a-z0-9_]/g,'_')
    if(!sqlite&&!/^[a-z]/.test(base))base='db_'+base
    if(!base)base='db'
    const used=new Set(this.stores().map(d=>d.name))
    for(let i=1;;i++){
      const end=suffix+(i===1?'':'_'+i)
      const candidate=base.slice(0,max-end.length)+end
      if(!used.has(candidate))return candidate
    }
  }
  get targetHint(){
    if(!this.target)return ''
    if(this.stores().some(x=>x.name===this.target))return '库名已存在，请换一个名称。已有数据库不会被覆盖。'
    return this.validTarget?'':this.engine==='sqlite'?'请输入 1 至 48 个字母、数字、下划线或短横线':'请以小写字母开头，仅使用小写字母、数字和下划线，最多 32 位'
  }
  private suggested=''
  beginImport(){
    if(!this.canCreateDb)return
    this.suggested='';this.target=this.name;this.upload=undefined;this.error.set('');this.importing.set(true)
  }
  chooseFile(input:HTMLInputElement){
    this.upload=input.files?.[0];input.value=''
    this.error.set('')
    if(!this.upload)return
    if(!this.upload.size||this.upload.size>16*1024*1024){this.error.set('请选择非空且不超过 16 MiB 的文件');this.upload=undefined;return}
    if(!this.target||this.target===this.suggested)this.target=this.suggested=this.freeName(this.upload.name.replace(/\.[^.]*$/,''))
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
  newDb=false
  closeNewDb(){this.newDb=false;this.name='';this.error.set('')}
  createDb(){
    if(!this.canCreateDb)return
    this.act(async()=>{
      if(!this.dbValid)throw Error('请检查数据库名')
      let info:Connection|null=null
      if(this.engine==='sqlite')await this.api('/databases','POST',{db_name:this.name})
      else info=await this.call<Connection|null>(this.engine,'create',{name:this.name,access:this.withAccount?'schema':undefined})
      this.newDb=false
      this.created(this.name,info,'已创建')
      await this.load()
    })
  }
  backupList=signal<string|null>(null)
  readonly backupSource=computed(()=>this.stores().find(d=>d.name===this.backupList()))
  showBackups(d:Database){
    this.notice.set('');this.error.set('');this.backupList.set(d.name)
  }
  closeBackups(){this.error.set('');this.notice.set('');this.backupList.set(null)}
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
  sqlMode=false
  tableSearch=''
  expanded=false
  selectedTable=''
  get filteredTables(){
    const term=this.tableSearch.trim().toLowerCase()
    return this.tables().filter(t=>t.toLowerCase().includes(term))
  }
  readonly grid=signal<Grid|null>(null)
  readonly editing=signal<{table:string;column:string;key:string;id:string;kind:string;original:string;value:string}|null>(null)
  executed=''
  readonly filter=signal('')
  readonly conflict=signal(false)
  private readonly encoder=new TextEncoder()
  raw=false
  readonly visibleRows=computed(()=>{
    const rows=this.grid()?.rows??[],s=this.filter().trim().toLowerCase()
    return s?rows.filter(row=>row.some(v=>v[1].toLowerCase().includes(s))):rows
  })
  readonly writable=computed(()=>{
    const g=this.grid(),cells=new Set<Cell>()
    if(g&&g.keyIndex>=0){
      const columns=g.columns.map((name,i)=>i!==g.keyIndex&&/^[A-Za-z_][A-Za-z0-9_]{0,62}$/.test(name))
      for(const row of g.rows){
        if(row[g.keyIndex]?.[0]!=='integer')continue
        row.forEach((cell,i)=>{
          if(columns[i]&&(cell[0]==='integer'||cell[0]==='text')&&!this.fieldHint(...cell))cells.add(cell)
        })
      }
    }
    return cells
  })
  fieldHint(kind:string,value:string){
    if(kind==='integer'&&!/^[+-]?\d+$/.test(value))return '请输入整数'
    if(value.includes('\0'))return '字段不能包含空字符'
    return this.encoder.encode(value).length>8192?'字段内容不能超过 8192 字节（UTF-8）':''
  }
  cancelCell(){this.editing.set(null);this.conflict.set(false);this.error.set('')}
  async reloadCell(name:string){
    const edit=this.editing()
    if(!edit||!await this.dialogs.confirm('这会丢弃当前字段的修改，重新读取上次查询结果。','放弃修改并刷新？'))return
    if(this.editing()!==edit||this.busy())return
    this.cancelCell()
    this.act(()=>this.execute(name,this.executed,true))
  }
  editCell(g:Grid,row:Cell[],i:number){
    this.notice.set('');this.error.set('');this.conflict.set(false)
    const [kind,value]=row[i]
    this.editing.set({table:g.table,column:g.columns[i],key:g.columns[g.keyIndex],id:row[g.keyIndex][1],kind,value,original:value})
  }
  saveCell(name:string){
    const edit=this.editing()
    if(!edit||edit.value===edit.original||this.fieldHint(edit.kind,edit.value))return
    this.act(async()=>{
      try{
        if(this.engine==='sqlite')await this.api('/databases/'+encodeURIComponent(name)+'/query','POST',{edit})
        else await this.call(this.engine,'edit_cell',{name,edit})
      }catch(e){
        this.conflict.set(e instanceof Error&&'status' in e&&e.status===409)
        throw e
      }
      this.cancelCell()
      this.notice.set('字段已保存')
      try{await this.execute(name,this.executed,true)}
      catch{this.error.set('结果刷新失败，请重新运行查询，无需再次提交字段。')}
    })
  }
  closeTool(){this.grid.set(null);this.editing.set(null);this.credentials.set(null);this.copied.set(false);this.result.set('');this.error.set('');this.tool.set(null)}
  openTool(name:string,kind:'sql'|'account'){
    this.tableSearch='';this.sqlMode=false;this.expanded=false;this.selectedTable=''
    this.error.set('');this.tables.set([]);this.sql='';this.access='';this.rotate=false;this.tool.set({name,kind})
    if(kind==='account')this.act(async()=>{
      const c=await this.call<Connection>(this.engine,'connection',{name})
      this.credentials.set(c);if(!c.exists)this.access='schema'
    })
    if(kind==='sql')this.act(async()=>{
      const r=await this.select(name)
      this.tables.set(r.tables)
      if(r.tables.length){
        this.selectedTable=r.tables[0]
        this.sql=this.tableQuery(this.selectedTable)
        await this.execute(name,this.sql)
      }
    })
  }
  private tableQuery(table:string){return 'SELECT * FROM '+table+' LIMIT 50'}
  pickTable(table:string){
    if(!table||this.busy()||this.editing())return
    if(!this.sql||this.sql===this.tableQuery(this.selectedTable))this.sql=this.tableQuery(table)
    this.selectedTable=table;this.sqlMode=false
    this.act(()=>this.execute(this.tool()!.name,this.tableQuery(table)))
  }
  viewTable(){
    if(this.busy()||this.editing())return
    this.sqlMode=false
    if(this.selectedTable&&(!this.grid()||this.executed!==this.tableQuery(this.selectedTable)))this.pickTable(this.selectedTable)
  }
  private select(name:string,sql?:string){
    return this.engine==='sqlite'?this.api<Rows>('/databases/'+encodeURIComponent(name)+'/query','POST',{sql})
      :this.call<Rows>(this.engine,sql===undefined?'tables':'query',{name,sql})
  }
  private async execute(name:string,sql:string,refresh=false){
    this.result.set('');this.grid.set(null);this.raw=false
    if(!refresh)this.filter.set('')
    const r=await this.select(name,sql)
    this.executed=sql;this.result.set(r.output);this.grid.set(grid(r))
  }
  runSql(name:string){if(!this.busy()&&!this.editing()&&this.sql.trim())this.act(()=>this.execute(name,this.sql))}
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
  openRestore(d:Database,copy=false,id?:string){
    this.closeBackups()
    this.setupAccount=true;this.copyMode=copy;this.backupId=id??d.backups[0]?.id??'';this.target=this.freeName(d.name,copy?'_copy':'_restore');this.error.set('');this.restore.set(d)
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
  setupAccount=true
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
      if(!this.disposed&&this.engine!=='sqlite'&&this.setupAccount){
        const name=this.target
        this.credentials.set(null);this.copied.set(false);this.rotate=false;this.access='schema'
        this.tool.set({name,kind:'account'})
        this.credentials.set(await this.call<Connection>(this.engine,'connection',{name}))
        if(this.credentials()?.exists)this.access=''
      }
    })
  }
}
