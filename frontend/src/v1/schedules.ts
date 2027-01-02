import {Feedback} from './feedback'
import {DialogIcon} from './dialogs'
import {EmptyState} from './empty-state'
import {MatMenuModule} from '@angular/material/menu'
import {MatSlideToggleModule} from '@angular/material/slide-toggle'
import {Dialogs,PanelDialog} from './dialogs'
import {inject} from '@angular/core'
import {managedModules,engines} from './database-modules'
import {Component, Output, EventEmitter, Input, OnDestroy, OnInit, signal} from '@angular/core'
import {DatePipe} from '@angular/common'
import {FormsModule} from '@angular/forms'
import {MatButtonModule} from '@angular/material/button'
import {MatFormFieldModule} from '@angular/material/form-field'
import {MatInputModule} from '@angular/material/input'


interface Plan{
  offsite:boolean;weekdays:number;offset:number;manual:boolean;detail:string|null;finished:number|null
  id:number; engine:string; name:string; minutes:number; daily:number|null; retries:number;keep:number;tracked:number
  next_at:number; attempt:number; enabled:boolean; running:boolean; last:string|null
}
@Component({
 selector:'ag-schedules',standalone:true,
 imports:[MatMenuModule,Feedback,DialogIcon,EmptyState,MatSlideToggleModule,DatePipe,FormsModule,MatButtonModule,MatFormFieldModule,MatInputModule,PanelDialog],
 templateUrl:'./schedules.html',styleUrl:'./schedules.scss'
})
export class Schedules implements OnInit,OnDestroy{
 @Input({required:true}) api!:<T>(path:string,method?:string,body?:unknown)=>Promise<T>
 @Input() preset?:{engine:string;name:string}
 @Output() backups=new EventEmitter<{engine:string;name:string}>()
 readonly days=['一','二','三','四','五','六','日']
 readonly localOffset=-new Date().getTimezoneOffset()
 offset=this.localOffset
 mask=31
 search=''
 filter='all'
 get activeCount(){return this.plans().filter(p=>p.enabled).length}
 get failedCount(){return this.plans().filter(p=>this.failed(p)).length}
 get visible(){
   const query=this.search.trim().toLowerCase()
   return this.plans().filter(p=>(this.engines[p.engine]+' '+p.name+' #'+p.id).toLowerCase().includes(query)&&
     (this.filter==='all'||(this.filter==='paused'&&!p.enabled)||(this.filter==='active'&&p.enabled)||(this.filter==='failed'&&this.failed(p))))
 }
 failed(p:Plan){return p.last==='failed'||p.last==='interrupted'}
 zone(offset:number){return 'UTC'+(offset?(offset<0?'−':'+')+this.clock(Math.abs(offset)):'')}
 selected(mask:number,i:number){return !!(mask&(1<<i))}
 toggle(i:number){this.mask^=1<<i}
 summary(p:Plan){
   if(p.daily===null)return p.minutes%60?'每 '+p.minutes+' 分钟':'每 '+p.minutes/60+' 小时'
   const days=p.weekdays===127?'每天':p.weekdays===31?'周一至周五':'周'+this.days.filter((_,i)=>this.selected(p.weekdays,i)).join('、')
   return days+' '+this.clock(p.daily)+' · '+this.zone(p.offset)
 }
 status(p:Plan){
   return p.running?'执行中':p.manual?'等待执行':!p.enabled?'已暂停':p.attempt?'等待重试':this.failed(p)?'上次失败':'已启用'
 }
 loaded=signal(false)
 plans=signal<Plan[]>([])
 busy=signal(false)
 error=signal('')
 editing=signal(false)
 names=signal<string[]>([])
 engines:Record<string,string>={panel:'面板',site:'网站',sqlite:'SQLite',mariadb:'MariaDB',pgsql:'PostgreSQL',mysql:'MySQL（容器）',postgres:'PostgreSQL（容器）'}
 id=0
 engine='panel'
 name=''
 mode='daily'
 time='02:00'
 minutes=1440
 retries=1
 keep=0
 originalKeep=0
 offsite=false
 ready=signal(false)
 notice=signal('')
 private dialogs=inject(Dialogs)
 private timer?:ReturnType<typeof setTimeout>
 private generation=0
 private disposed=false
 available=signal<string[]>(['panel','site','sqlite'])
 async ngOnInit(){
   managedModules(this.api).then(has=>{
     if(!this.disposed)this.available.set(['panel','site',...engines.filter(k=>has(k)||this.preset?.engine===k)])
   })
   await this.refresh()
   if(!this.disposed&&this.preset&&this.loaded()){
     this.openFor(this.preset)
   }
 }
 openFor(preset:{engine:string;name:string}){
   const {engine,name}=preset
   const plan=this.plans().find(p=>p.engine===engine&&p.name===name)
   if(plan?.running||plan?.manual){this.notice.set('计划正在执行，完成后可编辑');return}
   this.open(plan)
   if(!plan){this.engine=engine;this.name=name;this.names.set(name?[name]:[])}
 }
 ngOnDestroy(){this.disposed=true;clearTimeout(this.timer);this.generation++}
 async refresh(){
   if(this.disposed)return
   clearTimeout(this.timer)
   const gen=++this.generation
   try{
     const data=await this.api<{list:Plan[];vault:boolean}>('/schedules')
     if(gen!==this.generation)return
     this.plans.set(data.list);this.ready.set(data.vault);this.loaded.set(true)
     if(this.error()==='读取计划失败')this.error.set('')
   }catch{if(gen===this.generation)this.error.set('读取计划失败')}
   finally{
     if(gen===this.generation){
       const poll=()=>{
         if(document.hidden||this.busy()||this.editing())this.timer=setTimeout(poll,5000)
         else this.refresh()
       }
       const soon=this.plans().some(p=>p.running||p.manual||p.enabled&&p.next_at*1000<Date.now()+15000)
       this.timer=setTimeout(poll,soon?2000:15000)
     }
   }
 }
 clock(m:number){return String(Math.floor(m/60)).padStart(2,'0')+':'+String(m%60).padStart(2,'0')}
 open(p?:Plan){
   this.offsite=p?.offsite??false;this.id=p?.id??0;this.engine=p?.engine??'panel';this.name=p?.name??''
   this.offset=p?.offset??this.localOffset;this.mask=p&&p.weekdays!==127?p.weekdays:31
   this.mode=p?.daily===null?'interval':p&&p.weekdays!==127?'weekly':'daily';this.time=this.clock(p?.daily??120)
   this.minutes=p?.minutes??1440;this.retries=p?.retries??1;this.originalKeep=this.keep=p?.keep??0
   this.names.set([]);this.error.set('');this.editing.set(true)
 }
 async loadTargets(){
   this.name='';this.names.set([]);this.error.set('')
   if(this.engine==='panel')return
   this.busy.set(true)
   try{
     const names=this.engine==='site'?(await this.api<{list:{domain:string}[]}>('/websites')).list.map(s=>s.domain)
       :this.engine==='sqlite'?(await this.api<{list:{db_name:string}[]}>('/databases')).list.map(d=>d.db_name)
       :(await this.api<{list:{name:string}[]}>('/operations','POST',{engine:this.engine,action:'list'})).list.map(d=>d.name)
     this.names.set(names);this.name=names[0]??''
     if(!names.length)this.error.set(this.engine==='site'?'请先创建网站':'请先在数据库页创建目标库')
   }catch{this.error.set('无法读取备份目标列表')}
   finally{this.busy.set(false)}
 }
 async save(){
   if(!Number.isInteger(this.keep)||this.keep<0||this.keep>365){this.error.set('保留数量应为 0 至 365 的整数');return}
   if(this.keep>0&&(!this.originalKeep||this.keep<this.originalKeep)&&!await this.dialogs.confirm('下次成功执行后，仅保留此计划最近 '+this.keep+' 份备份。更早的计划版本将被永久删除，手动备份不受影响。','启用备份清理？'))return
   if(this.mode==='interval'&&!Number.isInteger(this.minutes)){this.error.set('请填写整数分钟');return}
   if(this.mode==='weekly'&&!this.mask){this.error.set('至少选择一天');return}
   const [hour,minute]=(this.time||'00:00').split(':').map(Number)
   this.change(this.id?'edit':'create',this.id||undefined,{engine:this.engine,name:this.name,
    weekdays:this.mode==='weekly'?this.mask:127,offset:this.offset,
    minutes:this.mode==='interval'?this.minutes:1440,daily:this.mode==='interval'?null:hour*60+minute,retries:this.retries,keep:this.keep,offsite:this.offsite})
 }
 async change(action:string,id?:number,fields:object={}){
   if(this.busy()||(action==='remove'&&!await this.dialogs.confirm('已生成的备份和执行记录将保留。','删除计划 #'+id+'？')))return
   this.busy.set(true);this.error.set('')
   try{
     await this.api('/schedules','POST',{action,id,...fields})
     this.notice.set(({run:'已提交单次执行，原排期不变',pause:'已暂停计划',resume:'计划已恢复',remove:'已删除计划，保留现有备份'} as Record<string,string>)[action]||'计划已保存')
     this.editing.set(false);await this.refresh()
   }catch(e){this.error.set(e instanceof Error?e.message:'操作失败')}
   finally{this.busy.set(false)}
 }
}
