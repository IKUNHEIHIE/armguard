import {Feedback} from './feedback'
import {DirectoryPicker} from './directory-picker'
import {HostTransfer} from './host-transfer'
import {MatCheckboxModule} from '@angular/material/checkbox'
import {DialogIcon} from './dialogs'
import {EmptyState} from './empty-state'
import {HostEditor} from './host-editor'
import {MatMenuModule,MatMenuTrigger} from '@angular/material/menu'
import {Component,HostListener,ViewChild,computed,Output,EventEmitter,Input,OnInit,OnDestroy,signal,inject} from '@angular/core'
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
type Mode='mkdir'|'rename'|'recover'
type Column='name'|'mode'|'size'|'modified'
@Component({
 selector:'ag-host',standalone:true,imports:[Feedback,HostEditor,DirectoryPicker,MatCheckboxModule,DialogIcon,EmptyState,FormsModule,DatePipe,MatFormFieldModule,MatMenuModule,MatInputModule,MatButtonModule,MatProgressBarModule,PanelDialog],
 templateUrl:'./host.html',styleUrl:'./host.scss'
})
export class HostFiles implements OnInit,OnDestroy{
 @Input({required:true}) request!:(body:Blob)=>Promise<Response>
 readonly transfer=new HostTransfer(body=>this.request(body))
 get unfinished(){return !!(this.editor?.unfinished||this.batch()||this.transfer.meter()||this.transfer.paused()||(this.mode()&&this.changed))}
 private disposed=false
 ngOnDestroy(){this.disposed=true;this.closePreview();this.transfer.destroy()}
 @Input({required:true}) api!:Api
 @Input() sourceName=''
 @Input() sourceText=''
 @Output() publish=new EventEmitter<string>()
 @Input() blocked=false
 @Output() workspace=new EventEmitter<void>()
 @Output() terminal=new EventEmitter<void>()
 readonly art={
   dir:'M2 6a2 2 0 0 1 2-2h5l3 3h8a2 2 0 0 1 2 2v9a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2zM2 10h20',
   file:'M5 2h9l5 5v15H5zM14 2v6h5M9 12h6m-6 4h4',
   link:'M10 7l2-2a5 5 0 0 1 7 7l-2 2M7 10l-2 2a5 5 0 0 0 7 7l2-2M8 16l8-8',
   image:'M3 4h18v16H3zM4 17l5-6 4 4 2-2 5 5M15 8h1v1h-1z',
   archive:'M5 2h14v20H5zM11 2v3h2v3h-2v3h2v3h-2v3h2',
   code:'M8 8l-5 4 5 4m8-8 5 4-5 4M14 4l-4 16',
   special:'M4 5h16v14H4zM8 10l3 2-3 2m5 0h3'
 }
 fileFormat(f:Entry){
   if(f.kind!=='file')return f.kind
   if(/\.(jpg|jpeg|webp|png|gif|avif|svg)$/i.test(f.name))return 'image'
   if(/\.(zip|tar|gz|bz2|7z|xz|rar)$/i.test(f.name))return 'archive'
   if(/\.(sh|py|json|js|ts|html|css|conf|toml|ya?ml|xml|php)$/i.test(f.name))return 'code'
   return 'file'
 }
 readonly columns:{key:Column;label:string}[]=[{key:'name',label:'文件名'},{key:'mode',label:'权限 / 所有者'},{key:'size',label:'大小'},{key:'modified',label:'修改时间'}]
 titles={mkdir:'新建宿主机目录',rename:'重命名',recover:'恢复宿主机项目'}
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
 path='';name='';original='';revision?:string
 @ViewChild(HostEditor) editor?:HostEditor
 @ViewChild('context') context?:MatMenuTrigger
 dragging=signal(false)
 contextMenu(e:MouseEvent,f:Entry){
   if(this.busy()||this.bin||!this.context||(!this.path&&['sys','dev','proc','run'].includes(f.name))||f.kind==='special')return
   e.preventDefault()
   if(this.context.menuOpen)this.context.closeMenu()
   const target=document.getElementById('host-context')
   if(!target)return
   target.style.left=e.clientX+'px';target.style.top=e.clientY+'px'
   this.context.menuData={file:f}
   this.context.openMenu()
 }
 @HostListener('window:dragover',['$event'])
 over(e:DragEvent){
   if(!e.dataTransfer?.types.includes('Files'))return
   e.preventDefault()
   const allowed=!!(e.target as HTMLElement)?.closest('ag-host .explorer')&&!this.dialogs.opened&&!this.bin&&!this.busy()&&!this.transfer.paused()
   e.dataTransfer.dropEffect=allowed?'copy':'none'
   this.dragging.set(allowed)
 }
 @HostListener('window:dragleave',['$event'])
 leave(e:DragEvent){if(!e.relatedTarget)this.dragging.set(false)}
 @HostListener('window:drop',['$event'])
 drop(e:DragEvent){
   if(!e.dataTransfer?.types.includes('Files'))return
   e.preventDefault();this.dragging.set(false)
   if(!(e.target as HTMLElement)?.closest('ag-host .explorer')||this.dialogs.opened||this.bin||this.busy()||this.transfer.paused())return
   if(Array.from(e.dataTransfer.items).some(x=>x.webkitGetAsEntry?.()?.isDirectory)){this.error.set('请先将目录压缩成 ZIP 再上传');return}
   const files=Array.from(e.dataTransfer.files)
   if(files.length)this.sendFiles({path:this.path,files})
 }
 newText(name='',content=''){
   this.error.set('');this.note.set('')
   try{this.editor?.open(this.path,name,content)}catch(e){this.error.set((e as Error).message)}
 }
 batch=signal<{done:number;total:number;cancel:boolean}|null>(null)
 stopBatch(){this.batch.update(v=>v&&{...v,cancel:true})}
 private async each(names:string[],op:(name:string)=>Promise<unknown>){
   const remaining:string[]=[],errors:string[]=[]
   let done=0
   this.batch.set({done,total:names.length,cancel:false})
   try{
     for(const [i,name] of names.entries()){
       if(this.batch()?.cancel||this.disposed){remaining.push(...names.slice(i));break}
       try{await op(name);done++}
       catch(e){
         errors.push(name+' · '+(e instanceof Error?e.message:'操作失败'))
         remaining.push(name)
         if(!(e instanceof Error&&'status' in e&&[400,403,404,409,413,422].includes(Number(e.status)))){
           remaining.push(...names.slice(i+1));break
         }
       }
       this.batch.update(v=>v&&{...v,done:i+1})
     }
     return {done,remaining,errors}
   }finally{this.batch.set(null)}
 }
 private batchResult(result:{remaining:string[];errors:string[]},summary:string){
   const {remaining,errors}=result
   const pending=remaining.length-errors.length
   if(errors.length){
     this.error.set(summary+' · 失败 '+errors.length+' 项'+(pending?' · 未执行 '+pending+' 项':'')+'。'+errors.slice(0,3).join('；'))
   }else this.note.set(summary+(pending?' · 未执行 '+pending+' 项':''))
 }
 private async refreshAfterBatch(){
   try{await this.list()}
   catch{
     const summary=this.error()||this.note()
     this.error.set(summary+'。目录刷新失败，请刷新后核对结果。')
   }
 }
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
   const k=this.order(),dir=this.desc()?-1:1
   const list=[...this.page()?.entries??[]]
   return list.sort((a,b)=>Number(b.dir)-Number(a.dir)||dir*(k==='name'?this.names.compare(a.name,b.name):Number(a[k])-Number(b[k]))||this.names.compare(a.name,b.name))
 })
 private readonly systemDirs=new Set(['etc','usr','root','boot','sys','dev','proc','run','var','lib','lib64','sbin','bin','tmp','srv','home','opt'])
 movable(f:Entry){return f.kind!=='special'&&(!!this.path||!this.systemDirs.has(f.name))}
 directoryCount=computed(()=>this.visible().filter(f=>f.dir).length)
 selectable=computed(()=>this.visible().filter(f=>this.movable(f)))
 chosen=new Set<string>()
 choose(name:string){if(!this.chosen.delete(name))this.chosen.add(name)}
 selectAll(){this.chosen=this.chosen.size===this.selectable().length?new Set():new Set(this.selectable().map(f=>f.name))}
 query=''
 search(value:string){this.chosen.clear();this.query=value;this.filter.set(value)}
 find(){this.act(()=>this.list(this.path,this.bin,0,this.activeTab,this.query.trim()))}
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
    const result=await this.each(c.names,name=>
      this.api('/admin','POST',{op:c.action,scope:'system',path:c.path,name,target:'/'+[dest,name].filter(Boolean).join('/')}))
    const {done,remaining}=result
    this.clipboard=remaining.length?{...c,names:remaining}:null
    this.batchResult(result,'已'+(c.action==='move'?'移动':'复制')+' '+done+' 项到 /'+dest+(remaining.length?' · 剩余项目保留在剪贴板':''))
    if(!this.disposed)await this.refreshAfterBatch()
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
  }else if(k==='/'&&this.address===null){
    document.querySelector<HTMLInputElement>('ag-host input[type=search]')?.select()
  }else if(k==='delete'&&this.chosen.size)this.removeSelected()
  else if(k==='f2'&&this.chosen.size===1)this.edit('rename',[...this.chosen][0])
  else return
  e.preventDefault()
 }
 sort(k:Column){this.desc.set(this.order()===k?!this.desc():k==='modified'||k==='size');this.order.set(k)}
 owner(f:Entry){return f.uid===0?'root':'UID '+f.uid}
 format(n:number){const k=n>=1073741824?3:n>=1048576?2:n>=1024?1:0;return (n/1024**k).toFixed(k?1:0)+' '+['B','KiB','MiB','GiB'][k]}
 fromWorkspace(){this.newText(this.sourceName,this.sourceText)}
 private dialogs=inject(Dialogs)
 get changed(){return this.name!==this.startName}
 @Input() initialPath=''
 ngOnInit(){this.load(this.initialPath)}
 async act(fn:()=>Promise<void>){
  if(this.busy())return
  this.busy.set(true);this.error.set('');this.note.set('')
  try{await fn()}catch(e){this.error.set(e instanceof Error?e.message:'操作失败')}
  finally{this.busy.set(false)}
 }
 readonly pageSize=100
 async list(path=this.path,bin=this.bin,offset=this.offset,index=this.activeTab,search?:string):Promise<void>{
  const reset=path!==this.path||this.bin!==bin||index!==this.activeTab
  const name=search??(reset?'':this.filter())
  const page=await this.api<Page>('/admin','POST',{op:bin?'recycle':'list',scope:'system',path,name,target:offset+':'+this.pageSize})
  if(offset&&!page.entries.length&&!page.truncated)return this.list(path,bin,0,index,name)
  if(reset||search!==undefined)this.search(name)
  this.chosen.clear();this.bin=bin;this.path=path;this.parts=path.split('/').filter(Boolean);this.offset=offset
  this.activeTab=index;this.tabs[index]=path
  this.address=null;this.page.set(page)
  requestAnimationFrame(()=>{
    const trail=document.querySelector('ag-host .trail')
    if(trail)trail.scrollLeft=trail.scrollWidth
    const active=document.querySelector<HTMLElement>('ag-host .directories .active')
    const strip=active?.parentElement
    if(active&&strip){
      const left=active.getBoundingClientRect().left-strip.getBoundingClientRect().left
      strip.scrollLeft+=left<0?left:Math.max(0,left+active.offsetWidth-strip.clientWidth)
    }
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
   const result=await this.each(names,name=>this.api('/admin','POST',{op:'trash',scope:'system',path:this.path,name}))
   this.batchResult(result,'已移入回收站 '+result.done+' 项')
   if(this.disposed)return
   this.chosen.clear()
   await this.refreshAfterBatch()
   for(const f of this.selectable())if(result.remaining.includes(f.name))this.chosen.add(f.name)
  })
 }
 edit(m:Mode,name='',revision?:string){
  this.note.set('');this.error.set('');this.original=name
  this.name=this.startName=name
  this.revision=revision;this.mode.set(m)
 }
 async cancel(){if(!this.changed||await this.dialogs.confirm('当前内容尚未保存。','放弃修改？')){this.error.set('');this.mode.set(null)}}
 readonly preview=signal<{url:string;file:Entry}|null>(null)
 readonly remote=signal(false)
 source=''
 saveAs=''
 imageType(f:Entry){
   const ext=/\.(png|jpe?g|webp|gif|avif)$/i.exec(f.name)?.[1].toLowerCase()
   return ext&&f.kind==='file'&&f.size<=8388608?'image/'+(ext==='jpg'?'jpeg':ext):''
 }
 closePreview(){
   const p=this.preview()
   if(p)URL.revokeObjectURL(p.url)
   this.preview.set(null)
 }
 suggest(url:string){
   this.source=url
   try{this.saveAs=decodeURIComponent(new URL(url).pathname.split('/').pop()||'').replace(/[/\\]/g,'_')}catch{this.saveAs=''}
 }
 fetchUrl(){
   this.act(async()=>{
     const name=this.saveAs.trim()
     if(!name||name.includes('/'))throw Error('请填写文件名，不要包含路径')
     await this.api('/admin','POST',{op:'remote_download',scope:'system',path:this.path,name,content:this.source.trim()})
     this.source='';this.remote.set(false);this.note.set('已下载 '+name)
     await this.list()
   })
 }
 open(f:Entry){
  const type=this.imageType(f)
  if(type){
    this.act(async()=>{
      const url=await this.transfer.preview(this.path,f,type)
      if(this.disposed)URL.revokeObjectURL(url)
      else this.preview.set({url,file:f})
    })
    return
  }
  if(f.dir)return this.load([...this.parts,f.name].join('/'))
  if(f.kind==='link'){
    if(!f.link){this.error.set('链接目标已失效');return}
    const parts=f.link.split('/').filter(Boolean)
    if(f.linkDir)return this.load(parts.join('/'))
    const leaf=parts.pop()||''
    this.act(()=>this.list(parts.join('/'),false,0,this.activeTab,leaf))
    return
  }
  if(this.editor?.resume(this.path,f.name))return
  this.act(async()=>{
    const doc=await this.api<{content:string;revision:string}>('/admin','POST',{op:'read',scope:'system',path:this.path,name:f.name})
    this.editor?.open(this.path,f.name,doc.content,doc.revision)
  })
 }
 save(m:Mode){
  if((!this.changed&&m!=='recover')||!this.name)return
  const to=m!=='mkdir'
  this.act(async()=>{
   await this.api('/admin','POST',{op:m,scope:'system',path:this.path,name:to?this.original:this.name,target:to?this.name:'',revision:this.revision})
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
     }catch(e){
       this.error.set(e instanceof Error?e.message:'上传中断，请核对目录后继续')
     }
     if(!this.disposed)await this.refreshAfterBatch()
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
 eta(left:number,speed:number){
   const s=Math.ceil(left/speed)
   return s>60?Math.floor(s/60)+' 分 '+s%60+' 秒':s+' 秒'
 }
 download(f:Entry){this.act(async()=>{await this.transfer.download(this.path,f)})}
 saved(message:string){this.act(async()=>{this.note.set(message);await this.list()})}
}
