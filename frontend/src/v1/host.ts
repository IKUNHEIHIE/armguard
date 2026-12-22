import {DirectoryPicker} from './directory-picker'
import {HostTransfer} from './host-transfer'
import {MatCheckboxModule} from '@angular/material/checkbox'
import {DialogIcon} from './dialogs'
import {EmptyState} from './empty-state'
import {MatMenuModule} from '@angular/material/menu'
import {Component,HostListener,computed,Output,EventEmitter,Input,OnInit,OnDestroy,signal,inject} from '@angular/core'
import {DatePipe} from '@angular/common'
import {FormsModule} from '@angular/forms'
import {MatFormFieldModule} from '@angular/material/form-field'
import {MatInputModule} from '@angular/material/input'
import {MatButtonModule} from '@angular/material/button'
import {MatProgressBarModule} from '@angular/material/progress-bar'
import {Dialogs,PanelDialog} from './dialogs'

type Api=<T>(path:string,method?:string,body?:unknown)=>Promise<T>
interface Entry{id?:string;name:string;dir:boolean;size:number;mode:string;modified:number;uid:number;gid:number;kind:'file'|'dir'|'special'|'link';link:string|null;linkDir:boolean}
interface Page{entries:Entry[];root:string;truncated:boolean}
type Mode='save'|'mkdir'|'rename'|'copy'|'move'|'recover'
type Column='name'|'mode'|'size'|'modified'
@Component({
 selector:'ag-host',standalone:true,imports:[DirectoryPicker,MatCheckboxModule,DialogIcon,EmptyState,FormsModule,DatePipe,MatFormFieldModule,MatMenuModule,MatInputModule,MatButtonModule,MatProgressBarModule,PanelDialog],
 templateUrl:'./host.html',styleUrl:'./host.scss'
})
export class HostFiles implements OnInit,OnDestroy{
 @Input({required:true}) request!:(body:Blob)=>Promise<Response>
 readonly transfer=new HostTransfer(body=>this.request(body))
 get unfinished(){return !!(this.transfer.meter()||this.transfer.paused()||(this.mode()&&this.changed))}
 private disposed=false
 ngOnDestroy(){this.disposed=true;this.transfer.destroy()}
 @Input({required:true}) api!:Api
 @Input() sourceName=''
 @Input() sourceText=''
 @Output() publish=new EventEmitter<string>()
 @Output() terminal=new EventEmitter<void>()
 readonly art={
   dir:'M2 6a2 2 0 0 1 2-2h5l3 3h8a2 2 0 0 1 2 2v9a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2zM2 10h20',
   file:'M5 2h9l5 5v15H5zM14 2v6h5M9 12h6m-6 4h4',
   link:'M10 7l2-2a5 5 0 0 1 7 7l-2 2M7 10l-2 2a5 5 0 0 0 7 7l2-2M8 16l8-8',
   special:'M4 5h16v14H4zM8 10l3 2-3 2m5 0h3'
 }
 readonly columns:{key:Column;label:string}[]=[{key:'name',label:'文件名'},{key:'mode',label:'权限 / 所有者'},{key:'size',label:'大小'},{key:'modified',label:'修改时间'}]
 titles={save:'编辑宿主机文本',mkdir:'新建宿主机目录',rename:'重命名',move:'移动到其他目录',copy:'复制文件',recover:'恢复宿主机项目'}
 bin=false;startName='';parts:string[]=[];address:string|null=null;offset=0
 tabs=['']
 activeTab=0
 grid=signal(false)
 async switchTab(index:number){
   if(this.busy()||index===this.activeTab)return
   await this.act(async()=>{
     const path=this.tabs[index]??this.path
     await this.list(path,false,0,index)
   })
 }
 async closeTab(index:number){
   if(this.busy()||this.tabs.length===1)return
   if(index===this.activeTab)await this.switchTab(index?index-1:1)
   if(this.activeTab===index)return
   this.tabs.splice(index,1)
   if(this.activeTab>index)this.activeTab--
 }
 path='';name='';original='';body='';before='';revision?:string
 busy=signal(false);page=signal<Page|null>(null);mode=signal<Mode|null>(null);error=signal('');note=signal('')
 permission=signal<Entry|null>(null)
 octal=''
 readonly roles=['所有者','用户组','其他人']
 readonly bits=[{label:'读取',bit:4},{label:'写入',bit:2},{label:'执行',bit:1}]
 permissions(f:Entry){
   this.error.set('');this.note.set('');this.octal=f.mode.slice(-3);this.permission.set(f)
 }
 has(i:number,bit:number){return !!(Number(this.octal[i])&bit)}
 flip(i:number,bit:number){
   if(this.octalValid)this.octal=this.octal.slice(0,i)+(Number(this.octal[i])^bit)+this.octal.slice(i+1)
 }
 get octalValid(){return /^[0-7]{3}$/.test(this.octal)}
 applyMode(f:Entry){
   if(!this.octalValid||f.mode.slice(-3)===this.octal)return
   this.act(async()=>{
     const result=await this.api<{mode:string}>('/admin','POST',{op:'chmod',scope:'system',path:this.path,name:f.name,target:this.octal,revision:f.mode})
     this.permission.set(null);this.note.set(f.name+' 权限已更新为 '+result.mode);await this.list()
   })
 }
 filter=signal('');order=signal<Column>('name');desc=signal(false)
 private names=new Intl.Collator('zh-CN',{numeric:true})
 visible=computed(()=>{
   const query=this.filter().trim().toLowerCase(),k=this.order(),dir=this.desc()?-1:1
   const list=(this.page()?.entries??[]).filter(f=>!query||f.name.toLowerCase().includes(query))
   return list.sort((a,b)=>Number(b.dir)-Number(a.dir)||dir*(k==='name'?this.names.compare(a.name,b.name):Number(a[k])-Number(b[k]))||this.names.compare(a.name,b.name))
 })
 private readonly systemDirs=new Set(['etc','usr','root','boot','sys','dev','proc','run','var','lib','lib64','sbin','bin','tmp','srv','home','opt'])
 movable(f:Entry){return f.kind!=='special'&&(!!this.path||!this.systemDirs.has(f.name))}
 selectable=computed(()=>this.visible().filter(f=>this.movable(f)))
 chosen=new Set<string>()
 choose(name:string){if(!this.chosen.delete(name))this.chosen.add(name)}
 selectAll(){this.chosen=this.chosen.size===this.selectable().length?new Set():new Set(this.selectable().map(f=>f.name))}
 query=''
 search(value:string){this.chosen.clear();this.query=value;this.filter.set(value)}
 find(){if(!this.busy()){this.search(this.query.trim());this.load(this.path,this.bin,0)}}
 clipboard:{path:string;names:string[];action:'copy'|'move'}|null=null
 choosing=false
 archive=signal<{names:string[];extract:boolean;target:string}|null>(null)
 clip(move:boolean,f?:Entry){
  const names=f?[f.name]:[...this.chosen]
  if(!names.length)return
  if(names.length>100){this.error.set('每次最多选择 100 项');return}
  this.clipboard={path:this.path,names,action:move?'move':'copy'}
  this.note.set('进入目标目录，点击「粘贴」即可'+(move?'移动':'复制')+'所选项目。')
  this.chosen.clear();this.error.set('')
 }
 paste(dest=this.path){
  const c=this.clipboard;if(!c||this.busy())return
  if(c.path===dest){this.error.set('请先进入另一个目录，或点击「选择目标」');return}
  this.choosing=false
  this.act(async()=>{
    let done=0
    try{
     for(const name of c.names){
      const target='/'+[dest,name].filter(Boolean).join('/')
      await this.api('/admin','POST',{op:c.action,scope:'system',path:c.path,name,target})
      done++
     }
    }finally{
     if(done===c.names.length)this.clipboard=null
     else c.names.splice(0,done)
     this.note.set('已'+(c.action==='move'?'移动':'复制')+' '+done+' 项到 /'+dest)
     await this.list()
    }
  })
 }
 compress(extract:boolean,f?:Entry){
  const names=f?[f.name]:[...this.chosen]
  if(!names.length||names.length>100){this.error.set('请选择 1 到 100 项');return}
  this.error.set('');this.archive.set({names,extract,target:extract?names[0].slice(0,-4):((names.length===1?names[0]:'archive')+'.zip')})
 }
 runArchive(){
  const a=this.archive();if(!a)return
  this.act(async()=>{
    const name=a.extract?a.names[0]:a.target
    await this.api('/admin','POST',{op:a.extract?'extract':'zip',scope:'system',path:this.path,name,target:a.extract?a.target:'',content:a.extract?undefined:JSON.stringify(a.names)})
    this.archive.set(null);this.search('');this.note.set('已'+(a.extract?'解压到 ':'创建 ')+a.target);await this.list(this.path,false,0)
  })
 }
 @HostListener('document:keydown',['$event'])
 shortcuts(e:KeyboardEvent){
  if(this.busy()||this.bin||this.dialogs.opened||e.defaultPrevented||e.altKey||e.shiftKey||e.repeat||(e.target as HTMLElement)?.closest('input,textarea,select,[contenteditable]')||window.getSelection()?.toString())return
  const k=e.key.toLowerCase()
  if(e.ctrlKey||e.metaKey){
   if(k==='a')this.selectAll()
   else if((k==='c'||k==='x')&&this.chosen.size)this.clip(k==='x')
   else if(k==='v'&&this.clipboard)this.paste()
   else return
  }else if(k==='delete'&&this.chosen.size)this.removeSelected()
  else if(k==='f2'&&this.chosen.size===1)this.edit('rename',[...this.chosen][0])
  else return
  e.preventDefault()
 }
 sort(k:Column){this.desc.set(this.order()===k?!this.desc():k==='modified'||k==='size');this.order.set(k)}
 owner(f:Entry){return f.uid===0?'root':'UID '+f.uid}
 format(n:number){const k=n>=1073741824?3:n>=1048576?2:n>=1024?1:0;return (n/1024**k).toFixed(k?1:0)+' '+['B','KiB','MiB','GiB'][k]}
 fromWorkspace(){this.edit('save');this.name=this.sourceName;this.body=this.sourceText}
 private dialogs=inject(Dialogs)
 get changed(){return this.name!==this.startName||this.body!==this.before}
 @Input() initialPath=''
 ngOnInit(){this.load(this.initialPath)}
 async act(fn:()=>Promise<void>){
  if(this.busy())return
  this.busy.set(true);this.error.set('');this.note.set('')
  try{await fn()}catch(e){this.error.set(e instanceof Error?e.message:'操作失败')}
  finally{this.busy.set(false)}
 }
 async list(path=this.path,bin=this.bin,offset=this.offset,index=this.activeTab):Promise<void>{
  const reset=path!==this.path||this.bin!==bin||index!==this.activeTab
  const page=await this.api<Page>('/admin','POST',{op:bin?'recycle':'list',scope:'system',path,name:reset?'':this.filter(),target:String(offset)})
  if(offset&&!page.entries.length)return this.list(path,bin,0,index)
  if(reset)this.search('')
  this.chosen.clear();this.bin=bin;this.path=path;this.parts=path.split('/').filter(Boolean);this.offset=offset
  this.activeTab=index;this.tabs[index]=path
  this.address=null;this.page.set(page)
  requestAnimationFrame(()=>{
    const trail=document.querySelector('ag-host .trail')
    if(trail)trail.scrollLeft=trail.scrollWidth
  })
 }
 load(path:string,bin=false,offset=0){this.act(()=>this.list(path,bin,offset))}
 reload(){this.load(this.path,this.bin,this.offset)}
 up(){this.load(this.bin?this.path:this.parts.slice(0,-1).join('/'))}
 editPath(){this.address='/'+this.path;requestAnimationFrame(()=>document.querySelector<HTMLInputElement>('ag-host .address')?.select())}
 go(){this.load((this.address??'').split('/').filter(Boolean).join('/'))}
 async trash(f:Entry){
   if(await this.dialogs.confirm('可在当前目录回收站恢复。此操作不会释放磁盘空间。','移除 '+f.name+'？'))this.remove([f.name])
 }
 async removeSelected(){
   const list=[...this.chosen]
   if(list.length>100){this.error.set('一次最多移除 100 项');return}
   if(await this.dialogs.confirm(list.slice(0,4).join('、')+(list.length>4?'…':'')+' 将移入本目录回收站。','移除所选 '+list.length+' 项？'))this.remove(list)
 }
 remove(names:string[]){
  this.act(async()=>{
   let count=0
   try{
    for(const name of names){
     await this.api('/admin','POST',{op:'trash',scope:'system',path:this.path,name});count++
    }
   }finally{this.note.set('已移入回收站 '+count+' 项');await this.list()}
  })
 }
 edit(m:Mode,name='',content='',revision?:string){
  this.note.set('');this.error.set('');this.original=name
  this.name=this.startName=m==='copy'||m==='move'?'/'+[this.path,name].filter(Boolean).join('/'):name
  this.body=this.before=content;this.revision=revision;this.mode.set(m)
 }
 async cancel(){if(!this.changed||await this.dialogs.confirm('当前内容尚未保存。','放弃修改？')){this.error.set('');this.mode.set(null)}}
 open(f:Entry){
  if(f.dir)return this.load([...this.parts,f.name].join('/'))
  if(f.kind==='link'){
    if(!f.link){this.error.set('链接目标已失效');return}
    const parts=f.link.split('/').filter(Boolean)
    if(f.linkDir)return this.load(parts.join('/'))
    const leaf=parts.pop()||''
    this.act(async()=>{await this.list(parts.join('/'),false,0);this.search(leaf);await this.list()})
    return
  }
  this.act(async()=>{
    const doc=await this.api<{content:string;revision:string}>('/admin','POST',{op:'read',scope:'system',path:this.path,name:f.name})
    this.edit('save',f.name,doc.content,doc.revision)
  })
 }
 save(m:Mode){
  if((!this.changed&&m!=='recover')||!this.name)return
  const to=['rename','move','copy','recover'].includes(m)
  this.act(async()=>{
   await this.api('/admin','POST',{op:m,scope:'system',path:this.path,name:to?this.original:this.name,target:to?this.name:'',revision:this.revision,content:m==='save'?this.body:undefined})
   this.mode.set(null);this.search('');this.note.set(this.titles[m]+'成功 · '+this.name);await this.list(this.path,false)
  })
 }
 upload(input:HTMLInputElement){
   const files=Array.from(input.files??[]);input.value=''
   if(files.length)this.sendFiles({path:this.path,files})
 }
 sendFiles(job:{path:string;files:File[]}){
   this.act(async()=>{
     try{
       const count=await this.transfer.upload(job,(file,old)=>this.dialogs.collision(file.name,this.format(old.size)+' · '+new Date(old.modified*1000).toLocaleString(),this.format(file.size)+' · '+new Date(file.lastModified).toLocaleString()))
       if(!this.transfer.paused())this.note.set(count?'已上传 '+count+' 个文件':'已跳过上传')
       if(this.transfer.stop()==='cancel')this.note.set('已取消剩余上传')
       this.search('')
     }finally{if(!this.disposed)await this.list()}
   })
 }
 skipFile(job:{path:string;files:File[]}){
   this.act(async()=>{
     await this.transfer.discard(job)
     this.transfer.paused.set({path:job.path,files:job.files.slice(1)})
     this.note.set('已跳过 '+job.files[0].name)
   })
 }
 discardUpload(job:{path:string;files:File[]}){
   this.act(async()=>{await this.transfer.discard(job);this.note.set('已取消上传');await this.list()})
 }
 download(f:Entry){this.act(()=>this.transfer.download(this.path,f))}
 workspace(){this.act(async()=>{
  if(!this.name||this.name.includes('/'))throw Error('请填写文件名')
  await this.api('/files/content','PUT',{path:this.name,content:this.body})
  this.note.set('已另存至工作区根目录 · '+this.name+'。宿主机原文件未修改。');this.mode.set(null)
 })}
}

type ModuleName='web'|'docker'|'mysql'|'postgres'
type Status=Record<ModuleName,boolean>&{running:boolean;last:string;panel:string|null}
@Component({
 selector:'ag-initialize',standalone:true,imports:[FormsModule,MatFormFieldModule,MatInputModule,MatButtonModule,MatProgressBarModule],
 template:`
 <article>
  <div class="title"><h2>初始化</h2><button matButton="outlined" [disabled]="busy()" (click)="refresh()">检查环境</button></div>
  <p>由 root 安装所选组件。SQLite 已内置，MySQL 和 PostgreSQL 可分别启用，缺少 Docker 时会一并安装。</p>
  @if(error()){<p class="alert" role="alert">{{error()}}</p>}
  @if(state();as s){
   @if(!s.web){<mat-form-field appearance="outline" subscriptSizing="dynamic"><mat-label>受保护的面板域名</mat-label><input matInput [readonly]="!!s.panel" [(ngModel)]="domain"></mat-form-field>}
   @if(s.running){<p role="status">正在初始化，可离开此页面，稍后返回查看。</p><mat-progress-bar mode="indeterminate" aria-label="正在初始化"/>}
   @else if(s.last){<p [class.alert]="!s.last.endsWith(' done')" role="status">{{describe(s.last)}}</p>}
   <section>
    @for(k of keys;track k){
     <div class="entry module-row"><div><b>{{names[k]}}</b><small>{{tips[k]}}</small></div>
     @if(s[k]){<span class="status">已就绪</span>}@else{<button matButton="outlined" [disabled]="s.running||busy()||(k==='web'&&!domain.trim())" (click)="start(k)">初始化 {{names[k]}}</button>}
     </div>
    }
   </section>
  }
 </article>`,
 styles:['article{margin-top:16px}section{display:grid;grid-template-columns:repeat(auto-fit,minmax(min(100%,330px),1fr));column-gap:26px}.entry.module-row{display:flex;justify-content:space-between;align-items:center;gap:12px;flex-wrap:wrap}.module-row>div{flex:1 1 155px}.module-row b{white-space:nowrap}.entry>div{min-width:0}']
})
export class Initialize implements OnInit,OnDestroy{
 @Input({required:true}) api!:Api
 private dialogs=inject(Dialogs)
 state=signal<Status|null>(null);busy=signal(false);error=signal('')
 names={web:'网站',docker:'Docker',mysql:'MySQL',postgres:'PostgreSQL'}
 tips={web:'安装 Nginx 与 Certbot，启动 HTTP 服务。保留已有站点，不自动签发证书。',docker:'安装并启动 Docker、Compose 和管理服务。',mysql:'MySQL 8.4 · 容器内存上限 512 MiB',postgres:'PostgreSQL 17 · 容器内存上限 256 MiB'}
 keys=Object.keys(this.names) as ModuleName[]
 domain=location.hostname.includes('.')&&!/^[0-9.]+$/.test(location.hostname)?location.hostname:''
 private timer?:ReturnType<typeof setTimeout>
 private disposed=false
 ngOnInit(){this.refresh()}
 ngOnDestroy(){this.disposed=true;clearTimeout(this.timer)}
 describe(last:string){
  const [name,step]=last.split(' ')
  const labels:Record<string,string>={packages:'请检查软件源和可用空间',compose:'请安装与当前 Docker 配套的 Compose v2',engine:'请检查镜像下载、内存和已有容器',locked:'请等待其他维护任务结束',nginx:'请核对 80 端口与 Nginx 配置',domain:'请核对面板域名',docker:'请检查 Docker 服务',vault:'请检查加密存储配置'}
  return (this.names[name as ModuleName]||name)+(step==='done'?' 初始化完成':' 初始化未完成 · '+(labels[step]||'请查看服务器日志 journalctl -u armguard-init'))
 }
 async refresh(){
  if(this.disposed||this.busy())return
  clearTimeout(this.timer);this.busy.set(true);this.error.set('')
  try{
   const s=await this.api<Status>('/admin','POST',{op:'modules'})
   this.state.set(s);if(s.panel)this.domain=s.panel
   if(s.running&&!this.disposed)this.timer=setTimeout(()=>this.refresh(),4500)
  }catch(e){this.error.set(e instanceof Error?e.message:'无法检查环境')}
  finally{this.busy.set(false)}
 }
 async start(name:ModuleName){
  const target=this.domain.trim().toLowerCase()
  const detail=name==='web'?' 保护域名 '+target+'。':name==='docker'?'':' 首次使用将同时安装 Docker 并下载镜像，不发布数据库端口。'
  if(!await this.dialogs.confirm(this.tips[name]+detail,'初始化 '+this.names[name]+'？',false))return
  this.busy.set(true);this.error.set('')
  try{
   await this.api('/admin','POST',{op:'initialize',name,target:name==='web'?target:''})
   await new Promise(r=>setTimeout(r,850))
  }catch(e){this.error.set(e instanceof Error?e.message:'初始化未启动');return}
  finally{this.busy.set(false)}
  await this.refresh()
 }
}
