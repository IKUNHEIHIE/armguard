import {Feedback} from './feedback'
import {DialogIcon} from './dialogs'
import {EmptyState} from './empty-state'
import {Backups} from './backups'
import {Monitor,names} from './monitor'
import {Notifications,Inbox} from './notifications'
import {PanelSettings,type SettingsSection} from './panel-settings'
import {Store,type ModuleName} from './store'
import {computed,inject} from '@angular/core'
import {plotTrend,Reading,sampleCursor,rate} from './trend'
import {TrendChart} from './trend-chart'
import {MatSidenavModule} from '@angular/material/sidenav'
import {MatToolbarModule} from '@angular/material/toolbar'
import {MatInputModule} from '@angular/material/input'
import {MatFormFieldModule} from '@angular/material/form-field'
import {MatProgressBarModule} from '@angular/material/progress-bar'
import {Dialogs,PanelDialog} from './dialogs'
import {Records} from './records'
import {JobFeed} from './job-feed'
import { MatCardModule } from '@angular/material/card'
import { MatButtonModule } from '@angular/material/button'
import { Schedules } from './schedules'
import { Resources } from './resources'
import { Websites } from './websites'
import { TerminalView } from './terminal'
import { Component, HostListener, OnDestroy, ViewChild, signal } from '@angular/core'
import { bootstrapApplication } from '@angular/platform-browser'
import { FormsModule } from '@angular/forms'
import { DatePipe,DecimalPipe } from '@angular/common'
import type { SystemInfo, RealtimeMonitorData } from './system-types'

interface SetupState {initial:boolean; backup:boolean; vault:boolean; modules:null|{web:boolean;docker:boolean;mariadb:boolean;pgsql:boolean;running:boolean}}
interface User { initial_password?:boolean; username: string; role: 'admin'|'readonly' }
interface LoginPuzzle {id:string;board:string;piece:string}
interface DocumentFile { name:string;path:string;size:number;is_dir:boolean;modified:number }
interface Removed { id:string;path:string;modified:number }
interface FileDialog {paths?:string[];action:'mkdir'|'move'|'copy'|'trash'|'restore'|'zip'|'extract';title:string;source:string;target:string}
import {TaskCenter} from './task-center'
import {NavigationEnd,provideRouter,Router} from '@angular/router'
import {routes,paths,pageAt,accountPath,type Tab,type Destination} from './routes'
import {HostFiles} from './host'
import {HostSecurity} from './host-security'
type TaskView='plans'|'backups'|'history'

@Component({
  selector:'ag-console', standalone:true, imports:[Feedback,TaskCenter,DialogIcon,EmptyState,HostFiles,HostSecurity,Backups,Monitor,Notifications,PanelSettings,Store,FormsModule, DatePipe, DecimalPipe, TrendChart, TerminalView, Websites, Resources, MatCardModule, MatButtonModule, Schedules, MatToolbarModule, MatSidenavModule, MatFormFieldModule, MatInputModule, MatProgressBarModule, PanelDialog, Records],
  templateUrl:'./console.html'
})
class Console implements OnDestroy {
  readonly webApi=this.api.bind(this)
  readonly hostRequest=async(body:Blob,path='/admin/transfer')=>{
    const token=this.token
    if(!token)throw Error('请重新登录')
    const response=await fetch('/api/v1'+path,{method:'POST',cache:'no-store',headers:{Authorization:'Bearer '+token},body,signal:AbortSignal.timeout(270000)})
    if(this.token!==token)throw Error('会话已变更')
    if(response.status===401)this.reset(true)
    return response
  }
  guide=signal(false)
  setup=signal<SetupState|null>(null)
  guideError=signal('')
  checking=signal(false)
  private setupRequest=0
  async inspectSetup(){
    const n=++this.setupRequest
    this.checking.set(true);this.guideError.set('')
    try{
      const result=await this.api<SetupState>('/setup')
      if(n===this.setupRequest)this.setup.set(result)
    }catch(e){if(n===this.setupRequest)this.guideError.set(e instanceof Error?e.message:'检查未完成')}
    finally{if(n===this.setupRequest)this.checking.set(false)}
  }
  toggleGuide(){
    this.guide.update(g=>!g)
    if(this.guide())void this.inspectSetup()
  }
  token = ''
  user = signal<User|null>(null)
  readonly restoring=signal(true)
  async ngOnInit(){
    try{
      const result=await this.api<{token:string,user:User}|null>('/auth/restore','POST')
      if(result?.token&&result.user)this.enter(result)
    }catch{
      this.error.set('无法恢复登录状态，请刷新重试或重新登录')
    }finally{this.restoring.set(false)}
  }
  host = signal<SystemInfo|null>(null)
  data = signal<RealtimeMonitorData|null>(null)
  private history=signal<Reading[]>([])
  private lastOverviewAt=0
  readonly rate=rate
  readonly trendTime=signal<number|null>(null)
  readonly overviewCursor=computed(()=>sampleCursor(this.trend().points,this.trendTime()))
  readonly trend=computed(()=>{
    const d=this.data()
    const history=this.history()
    const now=d?.timestamp?Math.floor(d.timestamp/1000):0
    const points=now&&d?[...history.filter(r=>r.at<now&&r.at>=now-3600),
      {at:now,cpu:d.cpu.percent,memory:d.memory.percent}]:history
    return plotTrend(points,this.user()?.role==='admin'?30:6)
  })
  private readonly systemTheme=window.matchMedia('(prefers-color-scheme: dark)')
  readonly theme=signal(localStorage.getItem('ag.theme')||'light')
  readonly dark=signal(this.theme()==='system'?this.systemTheme.matches:this.theme()==='dark')
  private readonly applyTheme=()=>{
    this.dark.set(this.theme()==='system'?this.systemTheme.matches:this.theme()==='dark')
    document.documentElement.classList.toggle('night',this.dark())
  }
  setTheme(mode:string){
    this.theme.set(mode);localStorage.setItem('ag.theme',mode);this.applyTheme()
  }
  readonly editingPassword=signal(false)
  passwordDialog(open:boolean){
    this.clearPasswordForm();this.error.set('');this.editingPassword.set(open)
  }
  readonly loginHost=location.host
  loginHelp=signal(false)
  puzzle=signal<LoginPuzzle|null>(null)
  slide=signal(0)
  capsLock=signal(false)
  private resumeGuideFor=''
  reveal=signal(false)
  toggleTheme(){this.setTheme(this.dark()?'light':'dark')}
  uptime(seconds:number){return Math.floor(seconds/86400)+' 天 '+Math.floor(seconds%86400/3600)+' 小时 '+Math.floor(seconds%3600/60)+' 分钟'}
  readonly icons:Record<Destination,string>={
    '概览':'M3 3h7v8H3zM14 3h7v5h-7zM14 12h7v9h-7zM3 15h7v6H3z',
    '文件':'M2 6a2 2 0 0 1 2-2h5l3 3h8a2 2 0 0 1 2 2v9a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2zM2 10h20',
    '监控':'M2 12h5l3-9 4 18 3-9h5',
    '网站':'M21 12A9 9 0 1 1 3 12a9 9 0 1 1 18 0M3 12h18M12 3c-5 5-5 13 0 18 5-5 5-13 0-18',
    '应用商店':'M4 11v10h16V11M4 3h16l2 6a3 3 0 0 1-5 2 3 3 0 0 1-5 0 3 3 0 0 1-5 0 3 3 0 0 1-5-2zM9 21v-6h6v6',
    'Docker':'M12 2 3 7v10l9 5 9-5V7zM3 7l9 5 9-5M12 12v10M8 5l9 5',
    '数据库':'M4 6a8 3 0 1 0 16 0 8 3 0 1 0-16 0M4 6v12a8 3 0 1 0 16 0V6M4 12c0 4 16 4 16 0',
    '终端':'M3 4h18v16H3zM7 9l3 3-3 3M13 15h4',
    '任务':'M21 12a9 9 0 1 1-18 0 9 9 0 1 1 18 0M12 7v5l4 2',
    '安全设置':'M12 2 3 6v6q0 7 9 10 9-3 9-10V6zM8 12l3 3 5-6',
    '日志':'M5 2h10l4 4v16H5zM9 9h6M9 13h6M9 17h4',
    '设置':'M4 21v-7M4 10V3M12 21v-9M12 8V3M20 21v-5M20 12V3M1 14h6M9 8h6M17 16h6',
    '基础设置':'M16 8a4 4 0 1 1-8 0 4 4 0 1 1 8 0M4 21v-2c0-7 16-7 16 0v2'
  }
  readonly feed=new JobFeed(()=>this.api('/tasks'),()=>this.user()?.role==='admin',
    ()=>!!this.center?.opened()||this.tab()==='任务'&&this.taskView==='history',id=>this.api('/tasks/'+id))
  private dialogs=inject(Dialogs)
  compact=signal(window.innerWidth<=900)
  drawer=signal(!this.compact())
  repeatPassword=''
  readonly shortcuts:{tab:Tab;label:string}[]=[
    {tab:'文件',label:'浏览文件'},{tab:'网站',label:'网站与证书'},{tab:'Docker',label:'容器管理'},{tab:'任务',label:'定时备份'}
  ]
  get passwordBytes(){return new TextEncoder().encode(this.newPassword).length}
  get validPassword(){return this.passwordBytes>=12&&this.passwordBytes<=256&&this.password!==this.newPassword&&this.newPassword===this.repeatPassword}
  hostMode=signal(true)
  readonly fileOrder=signal('name')
  private readonly textContent=signal('')
  private readonly encodedSize=computed(()=>new TextEncoder().encode(this.textContent()).length)
  get bytesUsed(){return this.encodedSize()}
  get content(){return this.textContent()}
  set content(value:string){this.textContent.set(value)}
  readonly fileCount=computed(()=>this.files().filter(f=>!f.is_dir).length)
  get folderCount(){return this.files().length-this.fileCount()}
  get ready(){return !!this.name&&this.dirty&&!this.busy()&&!this.dialog()&&this.bytesUsed<=49152}
  private router=inject(Router)
  private navigation=this.router.events.subscribe(event=>{
    if(!(event instanceof NavigationEnd)||!this.user())return
    const target=pageAt(event.urlAfterRedirects)
    if(target===this.destination)return
    if(!this.tabs.includes(this.pageFor(target))||this.busy()||this.dialogs.opened){
      this.syncPath(true)
      return
    }
    this.open(target)
  })
  settingsSection:SettingsSection='基础设置'
  get destination():Destination{
    return this.tab()==='设置'&&this.settingsSection==='基础设置'?'基础设置':this.tab()
  }
  private pageFor(target:Destination):Tab{
    return target==='基础设置'?'设置':target
  }
  private activate(target:Destination){
    const tab=this.pageFor(target)
    this.tab.set(this.tabs.includes(tab)?tab:'概览')
    this.settingsSection='基础设置'
  }
  selectSettings(section:SettingsSection){
    if(this.busy()||this.user()?.role!=='admin')return
    if(this.settingsSection==='基础设置'&&section!=='基础设置')this.clearPasswordForm()
    this.settingsSection=section
    this.error.set('');this.message.set('')
    this.syncPath()
  }
  private clearPasswordForm(){
    this.editingPassword.set(false);this.password='';this.newPassword='';this.repeatPassword=''
  }
  private syncPath(replaceUrl=false){
    const path=this.destination==='基础设置'?accountPath:'/'+paths[this.tab()]
    if(this.router.url!==path)void this.router.navigateByUrl(path,{replaceUrl})
  }
  constructor(){this.applyTheme();this.systemTheme.addEventListener('change',this.applyTheme)}
  @HostListener('window:resize')
  resize(){
    const small=innerWidth<=900
    if(this.compact()!==small){this.compact.set(small);this.drawer.set(!small)}
  }
  @HostListener('window:keydown',['$event'])
  shortcut(e:KeyboardEvent){
    if(!this.user()||this.tab()!=='文件'||this.hostMode()||this.recycle()||this.dialogs.opened||this.notifications?.opened())return
    if((e.ctrlKey||e.metaKey)&&e.key.toLowerCase()==='s'){e.preventDefault();if(this.ready)this.save()}
  }
  files = signal<DocumentFile[]>([])
  removed = signal<Removed[]>([])
  directory = signal('')
  recycle = signal(false)
  transfer = signal('')
  dialog = signal<FileDialog|null>(null)
  readonly filter=signal('')
  private readonly fileNames=new Intl.Collator('zh-CN',{numeric:true})
  private readonly sortedFiles=computed(()=>{
    const order=this.fileOrder()
    return [...this.files()].sort((a,b)=>Number(b.is_dir)-Number(a.is_dir)||
      (order==='size'?b.size-a.size:order==='time'?b.modified-a.modified:0)||
      this.fileNames.compare(a.name,b.name))
  })
  readonly visibleFiles=computed(()=>{
    const term=this.filter().trim().toLowerCase()
    return term?this.sortedFiles().filter(f=>f.name.toLowerCase().includes(term)):this.sortedFiles()
  })
  get crumbs(){return this.directory().split('/').filter(Boolean)}
  join(name:string){return [this.directory(),name].filter(Boolean).join('/')}
  tab = signal<Tab>('概览')
  busy = signal(false)
  offline = signal(false)
  message = signal('')
  error = signal('')
  username = 'admin'
  otp=''
  password = ''
  newPassword = ''
  name = ''
  saved = ''
  revision: string | undefined
  private refreshTimer?: ReturnType<typeof setTimeout>
  private generation = 0

  get tabs(): Tab[] {
    return this.user()?.role==='admin' ? ['概览','监控','文件','网站','应用商店','Docker','数据库','终端','任务','安全设置','日志','设置'] : ['概览','设置']
  }
  get dirty() { return this.content!==this.saved || (!this.revision && !!this.name) }
  @HostListener('window:beforeunload',['$event'])
  warn(e:BeforeUnloadEvent){
    if(this.dirty||this.transfer()||this.hostFiles?.unfinished)e.preventDefault()
  }
  @ViewChild(Notifications) private notifications?:Notifications
  @ViewChild(HostFiles) private hostFiles?:HostFiles
  private leaveHost(){
    const files=this.hostFiles
    if(!files?.unfinished)return true
    const info=files.transfer.meter()
    const message=files.batch()?'离开将停止剩余操作，当前项目会继续处理。':
      info&&!info.upload?'离开会中断下载，未完成的文件需要重新下载。':
      files.mode()||files.editor?.unfinished?'编辑标签还有未保存的修改。离开会丢失所有未保存的草稿。':
      '离开会结束本次上传队列。已上传的分片会保留，可回到原目录重选文件续传。'
    return this.dialogs.confirm(message,'离开文件管理？')
  }
  discard(){ return !this.dirty || this.dialogs.confirm('文件尚未保存，确定放弃修改？','放弃修改') }
  format(bytes:number|null|undefined) {
    if(bytes==null) return '—'
    const i=Math.min(4,Math.max(0,Math.floor(Math.log2(bytes||1)/10)))
    return (bytes/1024**i).toFixed(i?1:0)+' '+['B','KiB','MiB','GiB','TiB'][i]
  }
  async api<T>(path:string,method='GET',body?:unknown):Promise<T>{
    const t=this.token
    let r:Response
    try{r=await fetch('/api/v1'+path,{method,cache:'no-store',signal:AbortSignal.timeout(path==='/copies'||path==='/admin'&&['zip','copy','extract','remote_download','toolbox','security_fw','security_ssh','xray'].includes((body as {op?:string})?.op??'')||path==='/operations'||path.startsWith('/vault')||path==='/files/batch'||path.endsWith('/transfer')?270000:path==='/websites'||path==='/setup'||path==='/admin'?30000:10000),
      headers:{'Content-Type':'application/json',...(path.startsWith('/auth/')?{'X-MintPanel-Session':'1'}:{}),...(t?{Authorization:'Bearer '+t}:{})},
      body:body===undefined?undefined:JSON.stringify(body)})}
    catch(e){
      if(t!==this.token)throw Error('会话已变更')
      if(t)this.offline.set(true)
      const reason=e instanceof Error&&e.name==='TimeoutError'?'请求超时':'无法连接面板，请检查网络'
      throw Error(reason+(method==='GET'?'，稍后可重试':'。操作结果未知，请刷新核对后再提交。'))
    }
    if(t!==this.token) throw Error('会话已变更')
    this.offline.set(false)
    if(r.status===401 && t) this.reset(true)
    const response = await r.json().catch(()=>null)
    if(!r.ok||response?.code!==0){
      const fallback:Record<number,string>={401:'会话已过期，请重新登录',403:'当前账号没有此操作权限',413:'提交内容过大，请缩小文件或分批操作',429:'操作频繁，请稍后重试',502:'服务未响应，请检查服务状态',503:'服务暂不可用，请稍后刷新',504:'服务响应超时，请刷新核对结果'}
      throw Object.assign(Error(response?.message||fallback[r.status]||'请求未完成，HTTP '+r.status),{status:r.status,data:response?.data})
    }
    if(method==='POST'&&(response.data?.task_id||path==='/schedules'))void this.feed.refresh()
    return response.data
  }
  async act(fn:()=>Promise<void>){
    if(this.busy())return
    this.busy.set(true);this.error.set('');this.message.set('')
    try{await fn()}catch(e){this.error.set(e instanceof Error?e.message:'操作失败')}
    finally{this.busy.set(false)}
  }
  login(refresh=false){
    this.act(async()=>{
      const puzzle=this.puzzle()
      if(puzzle&&!refresh&&!this.slide())throw Error('请先拖动滑块完成拼图')
      let result:{token:string,user:User}
      try{
        result=await this.api<typeof result>('/auth/login','POST',{
          username:this.username,password:refresh?'':this.password,code:refresh?'':this.otp.trim(),refresh,new_form:!puzzle,
          puzzle:puzzle&&!refresh?{id:puzzle.id,x:this.slide()}:undefined
        })
      }catch(e){
        const error=e as Error&{status?:number,data?:{puzzle?:LoginPuzzle,retry_after?:number}}
        if(error.status===401||error.data?.retry_after){
          this.puzzle.set(error.data?.puzzle??null);this.slide.set(0)
          if(!refresh)this.otp=''
          if(error.data?.retry_after){
            const until=new Date(Date.now()+error.data.retry_after*1000)
            throw Error('此 IP 已暂停登录，请在 '+until.toLocaleTimeString()+' 后重试。')
          }
          if(refresh)return
        }
        throw e
      }
      this.enter(result)
    })
  }
  private enter(result:{token:string,user:User}){
    this.puzzle.set(null);this.slide.set(0)
    this.otp='';this.password='';this.reveal.set(false);this.token=result.token;this.user.set(result.user)
    this.drawer.set(!this.compact())
    this.activate(pageAt(this.router.url))
    this.hostDirectory='';this.workspaceSource='';this.bindPort=null
    this.moduleTarget=undefined;this.resourcePreset=undefined;this.taskView='plans'
    this.syncPath(true)
    void this.feed.refresh()
    this.refresh(++this.generation)
    this.guide.set(!!result.user.initial_password||this.resumeGuideFor===result.user.username)
    this.resumeGuideFor='';this.capsLock.set(false);this.loginHelp.set(false)
    if(this.guide())void this.inspectSetup()
  }
  async logout(){
    if(!await this.leaveHost()||!await this.discard())return
    this.act(async()=>{await this.api('/auth/logout','POST');this.reset()})
  }
  reset(expired=false){
    this.cancelUpload(true);this.paused.set(null);this.searchOpen.set(false)
    this.inbox.set(null);this.noticeFailed.set(false);this.nextCheck=0;this.lastNotice=-1;this.noticeRequest++;this.seenThrough=0
    this.feed.reset()
    if(!expired)void this.router.navigateByUrl('/',{replaceUrl:true})
    this.setupRequest++;this.guide.set(false);this.setup.set(null);this.checking.set(false);this.guideError.set('')
    this.generation++;clearTimeout(this.refreshTimer)
    this.dialogs.closeAll();this.clearPasswordForm();this.message.set('');this.drawer.set(false)
    this.otp='';this.token=''; this.user.set(null)
    this.host.set(null);this.data.set(null);this.history.set([]);this.trendTime.set(null);this.lastOverviewAt=0;this.files.set([])
    this.hostMode.set(true);this.selected=[];this.findText='';this.filter.set('');this.removed.set([]);this.recycle.set(false);this.dialog.set(null);this.transfer.set('')
    if(!expired||!this.dirty)this.directory.set('')
    if(!expired||!this.dirty)this.clearEditor()
    this.error.set(expired?'登录已过期，请重新登录':'')
  }
  ngOnDestroy(){this.systemTheme.removeEventListener('change',this.applyTheme);this.feed.reset();this.navigation.unsubscribe();this.generation++;clearTimeout(this.refreshTimer)}
  inbox=signal<Inbox|null>(null)
  noticeFailed=signal(false)
  private lastNotice=-1
  private nextCheck=0
  private noticeRequest=0
  private seenThrough=0
  readNotices(through:number){
    this.seenThrough=Math.max(this.seenThrough,through)
    this.inbox.update(d=>d&&({...d,events:d.events.map(e=>e.id<=through?{...e,seen:true}:e)}))
  }
  async checkNotices(force=false){
    if(this.user()?.role!=='admin'||(!force&&Date.now()<this.nextCheck))return
    this.nextCheck=Date.now()+15000
    const request=++this.noticeRequest
    try{
      const refreshTrend=this.tab()==='概览'&&Date.now()-this.lastOverviewAt>30000
      const {events,samples,channels,pending}=await this.api<Inbox&{samples:Reading[]}>(
        refreshTrend?'/monitor?hours=1':'/monitor')
      if(request!==this.noticeRequest)return
      this.noticeFailed.set(false)
      // A GET started before the bulk update may finish after it.
      this.inbox.set({channels,pending,events:events.map(e=>e.id<=this.seenThrough?{...e,seen:true}:e)})
      if(refreshTrend){
        const end=samples.at(-1)?.at??0
        this.history.update(h=>[...samples,...h.filter(r=>r.at>end)].slice(-241))
      }
      const last=this.lastNotice;this.lastNotice=events[0]?.id??0
      try{
      if(last<0||localStorage.getItem('ag-notify')!=='yes'||!('Notification' in window)||Notification.permission!=='granted')return
      for(const e of events.filter(e=>!e.seen&&e.id>last&&e.id>this.seenThrough).slice(0,3))
        new Notification('MintPanel · '+names[e.metric],{body:e.metric==='web_renew'?e.domain+(e.active?' 续期失败，请检查证书中心':' 续期已恢复'):e.metric==='web_expiry'?(e.active?'最早到期还剩 '+e.value+' 天':'已恢复'):e.metric==='login_ban'?'已暂停该来源登录 '+e.value+' 分钟，请查看登录安全':e.metric.startsWith('xray_')?(e.active?'请在应用商店检查 Xray 证书':'已恢复'):(e.active?'告警':'已恢复')+' · '+e.value.toFixed(1)+'%',tag:'ag-'+e.metric+(e.domain??'')})
      }catch{/* Browser notifications are optional. */}
    }catch{if(request===this.noticeRequest)this.noticeFailed.set(true)}
  }
  private backgroundNotices(){
    try{return this.user()?.role==='admin'&&localStorage.getItem('ag-notify')==='yes'&&'Notification' in window&&Notification.permission==='granted'}
    catch{return false}
  }
  async refresh(gen:number){
    if(gen!==this.generation)return
    if(document.hidden&&!this.backgroundNotices())return
    try{
      void this.checkNotices()
      if(!document.hidden&&(this.tab()==='概览'||!this.host())){
        const {host,metrics:data}=await this.api<{host:SystemInfo;metrics:RealtimeMonitorData}>('/system/overview')
        if(gen!==this.generation)return
        this.lastOverviewAt=Date.now()
        this.host.set(host); this.data.set(data); this.offline.set(false)
        if(data.timestamp){
          const at=Math.floor(data.timestamp/1000)
          const admin=this.user()?.role==='admin'
          if(at-(this.history().at(-1)?.at??0)>=(admin?15:1)){
            this.history.update(h=>[...h.slice(admin?-240:-59),{at,cpu:data.cpu.percent,memory:data.memory.percent}])
          }
        }
      }
    }catch{if(gen===this.generation)this.offline.set(true)}
    finally{if(gen===this.generation)this.refreshTimer=setTimeout(()=>this.refresh(gen),document.hidden?15000:this.tab()==='概览'?2000:15000)}
  }
  @HostListener('document:visibilitychange')
  @HostListener('window:online')
  resumePolling(){
    void this.feed.refresh()
    if(this.user()){
      clearTimeout(this.refreshTimer)
      const gen=++this.generation
      if(!document.hidden)void this.refresh(gen)
      else if(this.backgroundNotices())this.refreshTimer=setTimeout(()=>this.refresh(gen),15000)
    }
  }
  searchOpen=signal(false)
  searchText=''
  cursor=0
  readonly keywords:Record<Destination,string>={
    '概览':'主机 资源 仪表盘 入门 设置向导 dashboard','监控':'CPU 内存 历史 告警规则','文件':'宿主机 上传 下载 编辑器 回收站 ZIP',
    '网站':'Nginx 域名 证书 SSL HTTPS','应用商店':'应用 安装 Nginx Docker MariaDB PostgreSQL PGSQL','Docker':'容器 网络 镜像 数据卷 Compose',
    '数据库':'MariaDB PostgreSQL SQLite SQL 迁移','终端':'SSH Shell',
    '任务':'计划 定时 备份 恢复 副本 异地 迁入 迁移 执行记录','安全设置':'防火墙 端口 规则 转发 禁ping SSH 密码 密钥 Root 账号 登录日志 Fail2ban 拉黑 安全','日志':'审计 操作记录','设置':'面板安全 二次验证 会话 账号 域名 端口 更新 DNS Swap 虚拟内存 时区 系统密码 内存盘 hosts 镜像源 APT 工具箱','基础设置':'账户 修改密码 账号设置 主题 登录 访问设置 域名 HTTPS 标签页 名称 标题'
  }
  get matches(){
    const q=this.searchText.trim().toLowerCase()
    const items:Destination[]=this.user()?.role==='readonly'?['概览','基础设置']:[...this.tabs,'基础设置']
    return items.filter(t=>(t+' '+this.keywords[t]).toLowerCase().includes(q))
  }
  showSearch(){
    if(!this.user()||this.busy()||this.dialogs.opened||this.notifications?.opened())return
    this.searchText='';this.cursor=0;this.searchOpen.set(true)
  }
  choose(t?:Destination){if(t){this.searchOpen.set(false);this.open(t)}}
  moveCursor(e:KeyboardEvent){
    if(!this.matches.length||!['ArrowUp','ArrowDown'].includes(e.key))return
    e.preventDefault()
    this.cursor=(this.cursor+(e.key==='ArrowUp'?-1:1)+this.matches.length)%this.matches.length
    document.getElementById('jump-'+this.cursor)?.scrollIntoView({block:'nearest'})
  }
  @HostListener('window:keydown',['$event'])
  searchHotkey(e:KeyboardEvent){
    if(!this.user()||this.tab()==='终端'||this.dialogs.opened||this.notifications?.opened())return
    if((e.ctrlKey||e.metaKey)&&e.key.toLowerCase()==='k'){e.preventDefault();this.showSearch()}
  }
  bindPort:number|null=null
  workspaceSource=''
  hostDirectory=''
  isDatabase(name:string){return /\.(db|sqlite|sqlite3)$/i.test(name)}
  taskView:TaskView='plans'
  resourcePreset?:{engine:string;name:string}
  moduleTarget?:ModuleName
  openStore(name:ModuleName){
    this.open('应用商店',null,'',undefined,name)
  }
  openTasks(view:TaskView,preset?:{engine:string;name:string}){
    this.open('任务',null,'',preset,undefined,view)
  }
  open(target:Destination,port:number|null=null,directory='',preset?:{engine:string;name:string},moduleTarget?:ModuleName,view:TaskView='plans'){
    const t=this.pageFor(target)
    if(!this.tabs.includes(t))return
    this.act(async()=>{
      if(t!=='文件'&&!await this.leaveHost()){this.syncPath(true);return}
      if(this.compact())this.drawer.set(false)
      if(this.destination==='基础设置'&&target!=='基础设置')this.clearPasswordForm()
      this.hostDirectory=t==='文件'?directory.replace(/^\/+/, ''):''
      if(t==='文件'&&(this.hostDirectory||this.tab()!=='文件'))this.hostMode.set(true)
      this.taskView=view;this.resourcePreset=preset;this.moduleTarget=moduleTarget;this.trendTime.set(null)
      if(view==='history')void this.feed.refresh()
      this.bindPort=port;this.workspaceSource=directory;this.activate(target);this.syncPath();document.querySelector('mat-sidenav-content')?.scrollTo(0,0)
      clearTimeout(this.refreshTimer)
      void this.refresh(++this.generation)
      if(t==='文件'&&!this.hostMode())await this.loadFiles()
      if(t==='概览'&&this.guide())void this.inspectSetup()
    })
  }
  showTaskView(view:TaskView,preset?:{engine:string;name:string}){
    this.taskView=view;this.resourcePreset=preset
    document.querySelector('mat-sidenav-content')?.scrollTo(0,0)
    if(view==='history')void this.feed.refresh()
    clearTimeout(this.refreshTimer)
    void this.refresh(++this.generation)
  }
  @ViewChild(TaskCenter) private center?:TaskCenter
  showJobs(){this.openTasks('history')}
  workspaceFiles(){
    this.act(async()=>{
      if(!await this.leaveHost())return
      this.hostMode.set(false)
      await this.loadFiles()
    })
  }
  async loadFiles(dir=this.directory()){
    if(this.recycle()){
      this.removed.set((await this.api<{list:Removed[]}>('/files/trash')).list)
      return
    }
    const response=await this.api<{files:DocumentFile[]}>('/files/list?path='+encodeURIComponent(dir))
    this.selected=[];this.directory.set(dir);this.files.set(response.files)
  }
  async navigate(dir:string){
    if(!await this.discard())return
    this.act(async()=>{await this.loadFiles(dir);this.filter.set('');this.clearEditor()})
  }
  toggleTrash(){this.act(async()=>{this.recycle.update(v=>!v);await this.loadFiles()})}
  ask(action:FileDialog['action'],source='',path=''){
    const title={zip:'压缩为 ZIP',extract:'解压到新目录',mkdir:'新建目录',move:'移动或重命名',copy:'复制文件',trash:'移入回收站',restore:'恢复到工作区'}[action]
    if(source && (action==='move'||action==='trash') && this.dirty && this.join(this.name)===source){
      this.error.set('请先保存正在编辑的文件');return
    }
    this.error.set('');this.dialog.set({action,title,source,target:action==='mkdir'?this.join('')+(this.directory()?'/':''):path})
  }
  selected:string[]=[]
  findText=''
  replaceText=''
  findNext(editor:HTMLTextAreaElement){
    if(!this.findText)return
    const from=this.content.indexOf(this.findText,editor.selectionEnd)
    const index=from<0?this.content.indexOf(this.findText):from
    if(index<0){this.error.set('未找到匹配内容');return}
    this.error.set('');editor.focus();editor.setSelectionRange(index,index+this.findText.length)
  }
  replaceAll(){
    if(!this.findText||!this.content.includes(this.findText))return
    const matches=this.content.split(this.findText)
    if((matches.length-1)*this.replaceText.length>49152){this.error.set('替换结果过长');return}
    const next=matches.join(this.replaceText)
    if(new TextEncoder().encode(next).length>49152){this.error.set('替换结果超过 48 KiB');return}
    this.content=next;this.error.set('');this.message.set('已替换 '+(matches.length-1)+' 处，请检查后保存')
  }
  selectVisible(){this.selected=this.selected.length?[]:this.visibleFiles().map(f=>f.path)}
  pick(path:string){
    this.selected=this.selected.includes(path)?this.selected.filter(s=>s!==path):[...this.selected,path]
  }
  batch(action:'move'|'trash'|'zip'|'extract',paths=this.selected){
    if(!paths.length||paths.length>100){this.error.set('请选择 1 至 100 项');return}
    if((action==='move'||action==='trash')&&this.dirty&&paths.includes(this.join(this.name))){this.error.set('请先保存正在编辑的文件');return}
    const title={move:'批量移动',trash:'批量移除',zip:'压缩为 ZIP',extract:'解压到新目录'}[action]
    const target=action==='zip'?this.join('archive.zip'):action==='extract'?paths[0].slice(0,-4)+'-解压':''
    this.error.set('');this.dialog.set({action,title,target,source:paths.length+' 项',paths:[...paths]})
  }
  confirmFile(op:FileDialog){
    this.act(async()=>{
      if(op.paths)await this.api('/files/batch','POST',{action:op.action,paths:op.paths,target:op.target})
      else await this.api('/files/operate','POST',{action:op.action,path:op.action==='mkdir'?op.target:op.source,target:op.action==='mkdir'?undefined:op.target||undefined})
      if((op.action==='move'||op.action==='trash')&&(op.source===this.join(this.name)||op.paths?.includes(this.join(this.name))))this.clearEditor()
      this.dialog.set(null);this.message.set(op.title+'成功');await this.loadFiles()
    })
  }
  async raw(path:string,upload?:File){
    const token=this.token
    const r=await fetch('/api/v1/files/'+(upload?'upload':'download')+'?path='+encodeURIComponent(path),
      {method:upload?'POST':'GET',headers:{Authorization:'Bearer '+token},body:upload,signal:AbortSignal.timeout(300000)})
    if(token!==this.token)throw Error('会话已变更')
    if(!r.ok){
      if(r.status===401)this.reset(true)
      throw Error((await r.json().catch(()=>null))?.message||'传输失败，HTTP '+r.status)
    }
    return r
  }
  progress=signal(0)
  sending=signal(false)
  private controller?:AbortController
  private stopMode:'pause'|'cancel'='pause'
  paused=signal<{files:File[];directory:string}|null>(null)
  transportNote=signal('')
  downloading=signal(false)
  cancelUpload(pause=false){
    this.stopMode=pause?'pause':'cancel'
    this.controller?.abort()
  }
  private async digest(bytes:ArrayBuffer){
    const digest=await crypto.subtle.digest('SHA-256',bytes)
    return Array.from(new Uint8Array(digest),b=>b.toString(16).padStart(2,'0')).join('')
  }
  private async sendFile(path:string,file:File,signal:AbortSignal){
    const token=this.token
    const base='/api/v1/files/chunk?path='+encodeURIComponent(path)+'&total='+file.size
    const scope=JSON.stringify([this.user()?.username,path,file.size])
    const key=crypto.subtle?'ag.resume.'+await this.digest(new TextEncoder().encode(scope).buffer):''
    let id=''
    try{if(key)id=localStorage.getItem(key)||''}catch{}
    const forget=()=>{try{if(key)localStorage.removeItem(key)}catch{}}
    const request=async(action:string,offset=0,body?:Blob)=>{
      if(token!==this.token)throw Error('会话已变更')
      const res=await fetch(base+'&action='+action+'&offset='+offset+(id?'&id='+id:''),{
        method:'POST',headers:{Authorization:'Bearer '+token},body,
        signal:action==='part'?AbortSignal.any([signal,AbortSignal.timeout(180000)]):AbortSignal.timeout(30000)})
      if(action==='status'&&res.status===404)return null
      if(res.status===401)this.reset(true)
      const value=await res.json().catch(()=>null)
      if(!res.ok||value?.code!==0)throw Error(value?.message||'传输失败，HTTP '+res.status)
      return value.data
    }
    try{
      this.progress.set(0)
      if(!file.size){await this.raw(path,file);return}
      let offset=0
      if(id){
        const prior=await request('status')
        if(!prior){forget();id=''}
        else{
          this.transportNote.set('正在核对已上传的分片')
          for(const expected of prior.hashes){
            if(signal.aborted)throw Error()
            const end=Math.min(offset+4*1024*1024,prior.offset)
            if(await this.digest(await file.slice(offset,end).arrayBuffer())!==expected){
              if(!await this.dialogs.confirm('已上传的内容和所选文件不同。删除临时分片，从头上传所选文件？','文件内容有变化'))throw Error('未继续传输，原有分片已保留')
              await request('cancel');forget();id='';offset=0;break
            }
            offset=end
          }
          if(id&&offset!==prior.offset)throw Error('续传进度有误')
        }
      }
      if(!id){
        id=(await request('start')).id
        try{if(key)localStorage.setItem(key,id)}catch{}
      }
      const begin=performance.now(),start=offset
      this.progress.set(Math.floor(100*offset/file.size))
      this.transportNote.set((offset?'继续上传 · ':'')+this.format(offset)+' / '+this.format(file.size))
      while(offset<file.size){
        const end=Math.min(offset+4*1024*1024,file.size)
        const response=await request('part',offset,file.slice(offset,end))
        if(response.offset!==end)throw Error('分片进度不一致，请重新上传')
        offset=end;this.progress.set(Math.floor(100*offset/file.size))
        const rate=(offset-start)*1000/Math.max(1,performance.now()-begin)
        this.transportNote.set(this.format(offset)+' / '+this.format(file.size)+' · '+this.format(rate)+'/s')
      }
      if(signal.aborted)throw Error()
      await request('finish')
      forget()
    }catch(e){
      if(signal.aborted&&this.stopMode==='cancel'){
        if(id)await request('cancel').catch(()=>{})
        forget()
        throw Error('已取消上传，已完成的文件仍保留')
      }
      if(signal.aborted)throw Error('已暂停')
      throw e
    }
  }
  upload(input:HTMLInputElement){
    const list=Array.from(input.files||[]);input.value=''
    this.startUpload(list,this.directory())
  }
  startUpload(list:File[],directory:string){
    if(!list.length)return
    this.act(async()=>{
      this.paused.set(null);this.stopMode='pause'
      let completed=0
      const controller=this.controller=new AbortController()
      this.sending.set(true)
      try{
        for(const file of list){
          this.transfer.set('上传 '+(completed+1)+' / '+list.length+' · '+file.name)
          if(controller.signal.aborted)throw Error('已取消上传')
          if(file.size>1024**3)throw Error(file.name+' 超过 1 GiB')
          await this.sendFile([directory,file.name].filter(Boolean).join('/'),file,controller.signal);completed++
        }
      }catch(e){
        if(this.token&&this.stopMode==='pause'&&list[completed]?.size<=1024**3){
          this.paused.set({files:list.slice(completed),directory})
          if(controller.signal.aborted)return
        }
        throw e
      }finally{
        this.transportNote.set('')
        this.sending.set(false);this.controller=undefined
        this.transfer.set('')
        if(completed&&this.token){this.message.set('已上传 '+completed+' 个文件');await this.loadFiles()}
      }
    })
  }
  download(file:DocumentFile){
    this.act(async()=>{
      this.transfer.set('下载 '+file.name)
      try{
        const browser=window as Window & {showSaveFilePicker?:(options:{suggestedName:string})=>Promise<FileSystemFileHandle>}
        if(file.size>=16*1024*1024&&browser.showSaveFilePicker){
          const handle=await browser.showSaveFilePicker({suggestedName:file.name})
          const controller=this.controller=new AbortController()
          this.downloading.set(true);this.progress.set(0)
          const stream=(await this.raw(file.path)).body
          if(!stream)throw Error('无法打开文件流')
          let bytes=0
          const counter=new TransformStream<Uint8Array,Uint8Array>({transform:(chunk,out)=>{
            bytes+=chunk.byteLength
            this.progress.set(Math.floor(100*bytes/file.size))
            out.enqueue(chunk)
          }})
          await stream.pipeThrough(counter).pipeTo(await handle.createWritable(),{signal:controller.signal})
          this.message.set('下载完成 · '+file.name)
          return
        }
        const blob=await (await this.raw(file.path)).blob()
        const a=document.createElement('a')
        a.href=URL.createObjectURL(blob);a.download=file.name;a.click()
        setTimeout(()=>URL.revokeObjectURL(a.href),30000)
      }catch(e){
        if(!(e instanceof DOMException&&e.name==='AbortError'))throw e
      }finally{this.controller=undefined;this.downloading.set(false);this.transfer.set('')}
    })
  }
  clearEditor(){this.revision=undefined;this.content='';this.saved='';this.name=''}
  async edit(name?:string){
    if(!await this.discard())return
    this.act(async()=>{
      requestAnimationFrame(()=>{if(!name)document.querySelector<HTMLInputElement>('.workspace input[aria-label=文件名]')?.focus()})
      if(!name){this.clearEditor();return}
      const d=await this.api<{content:string;revision:string}>('/files/content?path='+encodeURIComponent(this.join(name)))
      this.name=name;this.saved=this.content=d.content;this.revision=d.revision
      if(this.compact())requestAnimationFrame(()=>document.querySelector('.workspace .code-editor')?.scrollIntoView({block:'center'}))
    })
  }
  save(){this.act(async()=>{
    const edit={path:this.join(this.name),content:this.content,revision:this.revision}
    const r=await this.api<{revision:string}>('/files/content','PUT',edit)
    this.revision=r.revision;this.saved=edit.content;this.message.set('文件已保存');await this.loadFiles()
  })}
  change(){this.act(async()=>{
    if(!this.validPassword)throw Error("请检查密码长度及两次输入是否一致")
    if(!await this.discard())return
    await this.api('/auth/password','PUT',{current_password:this.password,new_password:this.newPassword})
    if(this.guide())this.resumeGuideFor=this.user()?.username??''
    this.reset();this.message.set('密码已更新，请重新登录')
  })}
}
bootstrapApplication(Console,{providers:[provideRouter(routes)]}).catch(console.error)
