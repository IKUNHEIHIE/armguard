import {MatPaginatorModule} from '@angular/material/paginator'
import {panelPagination} from './pagination'
import {DialogIcon} from './dialogs'
import {EmptyState} from './empty-state'
import {Component,Input,Output,EventEmitter,OnInit,OnDestroy,signal} from '@angular/core'
import {DatePipe,DecimalPipe} from '@angular/common'
import {FormsModule} from '@angular/forms'
import {MatFormFieldModule} from '@angular/material/form-field'
import {MatInputModule} from '@angular/material/input'
import {MatButtonModule} from '@angular/material/button'
import {MatProgressBarModule} from '@angular/material/progress-bar'
import {inject} from '@angular/core'
import {Dialogs,PanelDialog} from './dialogs'

const labels={panel:'面板',site:'网站',stack:'应用项目',sqlite:'SQLite',mysql:'MySQL',postgres:'PostgreSQL'}
type Engine=keyof typeof labels
interface Target{engine:Engine;name:string;reason?:string}
interface Copy extends Target{remote?:boolean;id:string;created_at:number;size:number}
interface Stack{name:string;present:number;active:number;port:number}
interface Database{name:string;db_name:string;backups:Copy[]}
@Component({
  selector:'ag-backups',standalone:true,
  providers:[panelPagination],
  imports:[DialogIcon,EmptyState,MatPaginatorModule,FormsModule,DatePipe,DecimalPipe,MatFormFieldModule,MatButtonModule,MatInputModule,MatProgressBarModule,PanelDialog],
  templateUrl:'./backups.html',styleUrl:'./backups.scss'
})
export class Backups implements OnInit,OnDestroy{
 @Input({required:true}) api!:<T>(url:string,method?:string,body?:unknown)=>Promise<T>
 @Input() preset?:{engine:string;name:string}
 @Output() plan=new EventEmitter<Target>()
 private dialogs=inject(Dialogs)
 readonly sections=[{key:'local',title:'本地版本'},{key:'remote',title:'异地版本'},{key:'sources',title:'备份对象'}] as const
 tab:'local'|'remote'|'sources'='local'
 remote=signal<Copy[]>([])
 vaultReady=signal<boolean|null>(null)
 select(tab:'local'|'remote'|'sources'){
   if(this.busy())return
   this.tab=tab;this.page=0;this.message.set('');this.error.set('')
   if(tab==='remote')this.refresh()
 }
 async browse(){
   this.remote.set([])
   const data=await this.api<{ready:boolean;list:(Copy&{date:string})[]}>('/vault')
   this.vaultReady.set(data.ready)
   this.remote.set(data.list.map(c=>({...c,remote:true,created_at:Date.parse(c.date)/1000})))
   this.page=0
 }
 async retrieve(c:Copy){
   if(!await this.dialogs.confirm('校验并保存为独立的本地备份，现有数据保持不变。','取回 '+(c.name||'面板')+' 的备份？',false))return
   this.act(async()=>{
     const data=await this.fetchCopy(c)
     this.message.set('已校验并保存至本地版本')
     this.tab='local';this.resetFilters()
     await this.load()
     if(c.engine==='panel')this.open({...c,remote:false,id:data.id})
   })
 }
 private fetchCopy(c:Copy){
   return this.api<{id:string}>('/vault','POST',{engine:c.engine,name:c.name,id:c.id})
 }
 private async wait(id:number){
   this.message.set('任务 #'+id+' 执行中，可在「任务 → 执行记录」查看')
   while(!this.disposed){
     await new Promise(resolve=>setTimeout(resolve,1600))
     if(this.disposed)return
     const job=await this.api<{stage:string;detail:string}>('/tasks/'+id)
     if(['running','queued'].includes(job.stage))continue
     if(job.stage!=='done')throw Error(job.detail)
     return
   }
 }
 async ship(c:Copy){
   if(!await this.dialogs.confirm('将此版本上传到已配置的加密存储并回读校验。目标服务器可在「备份 → 异地版本」中取回。','上传 '+this.labels[c.engine]+' 备份？',false))return
   this.act(async()=>{
    const {name,engine,id}=c
    if(engine==='mysql'||engine==='postgres'){
     const job=await this.api<{task_id:number}>('/operations','POST',{engine,name,id,action:'ship'})
     await this.wait(job.task_id)
     this.message.set('已加密上传并通过回读校验 · '+name)
    }else{
     await this.api('/vault/publish','POST',{engine,name:engine==='panel'?'panel':name,id})
     this.message.set('已加密上传并通过回读校验 · '+(name||'面板'))
    }
   })
 }
 labels=labels
 keys=Object.keys(labels) as Engine[]
 rows=signal<Copy[]>([])
 sources=signal<Target[]>([])
 busy=signal(false)
 message=signal('')
 error=signal('')
 warning=signal('')
 modal=signal<Copy|null>(null)
 target=''
 port=0
 ports:number[]=[]
 engine:Engine|'all'='all'
 query=''
 page=0
 size=10
 get filtered(){return this.engine!=='all'||!!this.query.trim()}
 resetFilters(){this.page=0;this.engine='all';this.query=''}
 private disposed=false
 get visible(){return (this.tab==='remote'?this.remote():this.rows()).filter(c=>this.matches(c))}
 get targets(){return this.sources().filter(c=>this.matches(c))}
 matches(c:Target){return (this.engine==='all'||c.engine===this.engine)&&(c.name+' '+labels[c.engine]).toLowerCase().includes(this.query.trim().toLowerCase())}
 ngOnInit(){
   if(this.preset){
     this.engine=this.preset.engine as Engine;this.query=this.preset.name
   }
   this.refresh()
 }
 ngOnDestroy(){this.disposed=true}
 async load(){
   const rows:Copy[]=[]
   const sources:Target[]=[{engine:'panel',name:''}]
   const unavailable:string[]=[]
   const read=async(label:string,f:()=>Promise<void>)=>{try{await f()}catch{unavailable.push(label)}}
   await Promise.all([
    read('本地快照',async()=>{rows.push(...(await this.api<{list:Copy[]}>('/copies','POST',{action:'list'})).list)}),
    read('网站',async()=>{for(const site of (await this.api<{list:{domain:string}[]}>('/websites')).list)sources.push({engine:'site',name:site.domain})}),
    read('应用项目',async()=>{
     const data=await this.api<{stacks:Stack[];copies:Copy[];ports:number[];containers:{ports:string}[]}>('/operations','POST',{engine:'docker',action:'list'})
     for(const s of data.stacks)sources.push({engine:'stack',name:s.name,reason:s.active?'请先在商店停止项目':!s.present?'已卸载，请先恢复部署':''})
     this.ports=data.ports.filter(p=>!data.stacks.some(s=>s.port===p)&&!data.containers.some(c=>c.ports.includes(':'+p+'->')))
     rows.push(...data.copies.map(c=>({...c,engine:'stack' as const})))
    }),
    ...(['sqlite','mysql','postgres'] as const).map(engine=>read(labels[engine],async()=>{
     const data=engine==='sqlite'?await this.api<{list:Database[];archived?:Database[]}>('/databases'):await this.api<{list:Database[];archived?:Database[]}>('/operations','POST',{engine,action:'list'})
     for(const db of data.archived??[]){
       rows.push(...db.backups.map(c=>({...c,name:db.name,engine,reason:'原库已移除'})))
     }
     for(const db of data.list){
       const name=db.db_name??db.name
       sources.push({engine,name})
       rows.push(...db.backups.map(c=>({...c,name,engine})))
     }
    }))
   ])
   this.warning.set(unavailable.length?'以下来源不可用 · '+unavailable.join('、'):'')
   this.sources.set(sources.sort((a,b)=>this.keys.indexOf(a.engine)-this.keys.indexOf(b.engine)))
   this.rows.set(rows.sort((a,b)=>b.created_at-a.created_at))
   this.page=0
 }
 async act(task:()=>Promise<void>){
   if(this.busy())return
   this.busy.set(true);this.message.set('');this.error.set('')
   try{await task()}catch(e){this.message.set('');this.error.set(e instanceof Error?e.message:'操作失败')}
   finally{this.busy.set(false)}
 }
 refresh(){this.act(()=>this.tab==='remote'?this.browse():this.load())}
 get validTarget(){
   const c=this.modal(),n=this.target.trim()
   if(!c)return false
   if(c.engine==='site')return n.length<=200&&/^[a-z0-9-]+(\.[a-z0-9-]+)+$/.test(n)
   if(this.sources().some(s=>s.engine===c.engine&&s.name===n))return false
   return (c.engine==='sqlite'?/^[a-zA-Z0-9_-]{1,48}$/:/^[a-z][a-z0-9_]{0,31}$/).test(n)
 }
 open(c:Copy){this.target='';this.port=this.ports[0]??0;this.error.set('');this.modal.set(c)}
 close(){this.error.set('');this.modal.set(null)}
 async run(s:Target,copy?:Copy){
   const {engine,name}=s
   const action=copy?'restore':'backup'
   const dest=this.target.trim()
   if(copy&&!this.validTarget)return
   await this.act(async()=>{
     let task:{task_id?:number}|null=null
     if(copy?.remote&&(engine==='site'||engine==='sqlite')){
       const data=await this.fetchCopy(copy)
       copy={...copy,remote:false,id:data.id.replace(/\.(db|json|agsite)$/,'')}
     }
     if(engine==='panel')task=await this.api('/settings/backup/create','POST',{})
     else if(engine==='site')await this.api('/copies','POST',{action,domain:copy?dest:name,id:copy?.id})
     else if(engine==='sqlite')await this.api('/databases/'+encodeURIComponent(name)+'/'+action,'POST',copy?{target:dest,id:copy.id}:undefined)
     else task=await this.api('/operations','POST',{engine,name,action:copy?.remote?'migrate':action,...(copy?{id:copy.id,target:dest,port:engine==='stack'?this.port:undefined}:{})})
     this.close()
     if(task?.task_id)await this.wait(task.task_id)
     if(this.disposed)return
     this.message.set(copy?'已恢复至 '+dest+(engine==='site'?'，请核对网站后再启用':engine==='mysql'||engine==='postgres'?'，请在数据库页设置连接账号':''):'已完成备份 · '+labels[engine]+' '+name)
     if(!copy){this.tab='local';this.engine=engine;this.query=name}
     await this.load()
   })
 }
}
