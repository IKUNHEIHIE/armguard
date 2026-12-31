import {Feedback} from './feedback'
import {EmptyState} from './empty-state'
import {plotSeries} from './trend'
import {Component,computed,Input,OnInit,OnDestroy,signal} from '@angular/core'
import {DatePipe,DecimalPipe} from '@angular/common'
import {FormsModule} from '@angular/forms'
import {MatButtonModule} from '@angular/material/button'
import {MatInputModule} from '@angular/material/input'
import {MatFormFieldModule} from '@angular/material/form-field'
import {MatSlideToggleModule} from '@angular/material/slide-toggle'
type Metric='cpu'|'memory'|'disk'
interface Rule{metric:Metric;threshold:number;enabled:boolean;active:boolean}
interface Point{at:number;cpu:number|null;memory:number|null;disk:number|null;rx:number|null;tx:number|null}
export interface Notice{id:number;metric:Metric|'xray_expiry'|'xray_renew'|'login_ban';source_ip?:string;value:number;active:boolean;at:number;threshold:number;seen:boolean}
export const names={login_ban:'登录保护',xray_expiry:'Xray 证书到期提醒',xray_renew:'Xray 证书同步',cpu:'CPU',memory:'内存',disk:'磁盘'}
interface Stats{samples:Point[];rules:Rule[]}
@Component({selector:'ag-monitor',standalone:true,imports:[Feedback,EmptyState,MatButtonModule,MatInputModule,MatFormFieldModule,MatSlideToggleModule,FormsModule,DatePipe,DecimalPipe],templateUrl:'./monitor.html',styleUrl:'./monitor.scss'})
export class Monitor implements OnInit,OnDestroy{
 @Input({required:true}) api!:<T>(path:string,method?:string,body?:unknown)=>Promise<T>
 data=signal<Stats|null>(null)
 rules:Rule[]=[]
 names=names
 hours=1
 pending=signal(0)
 inspected=signal<number|null>(null)
 readonly graph=computed(()=>{
   const samples=this.data()?.samples??[]
   const start=samples[0]?.at??0,end=samples.at(-1)?.at??0
   const scale=samples.reduce((m,p)=>Math.max(m,p.rx??0,p.tx??0),1)
   const gap=this.hours===1?30:this.hours===24?600:3600
   return {start,end,scale,samples,cpu:plotSeries(samples,'cpu',gap),
     memory:plotSeries(samples,'memory',gap),disk:plotSeries(samples,'disk',gap),
     rx:plotSeries(samples,'rx',gap,scale),tx:plotSeries(samples,'tx',gap,scale)}
 })
 // Preserve the inspected instant when a new sample arrives.
 readonly cursor=computed(()=>{
   const {samples,start,end}=this.graph(),at=this.inspected()
   let index=samples.length-1
   if(at!==null&&at>=start){
     while(index>0&&samples[index].at>at)index--
   }
   const point=samples[index]
   return {point,index,x:point&&end>start?(point.at-start)*100/(end-start):100,active:!!point&&at!==null&&at>=start}
 })
 inspect(index:number){this.inspected.set(this.graph().samples[index]?.at??null)}
 error=signal('')
 notice=signal('')
 busy=signal(false)
 private timer?:ReturnType<typeof setInterval>
 private seq=0
 ngOnInit(){this.refresh();this.timer=setInterval(()=>{if(!document.hidden&&!this.busy()&&!this.pending())this.refresh()},15000)}
 ngOnDestroy(){clearInterval(this.timer);this.seq++}
 async refresh(h=this.hours,interactive=false){
   if(interactive)this.pending.set(h)
   const seq=++this.seq
   try{
     const d=await this.api<Stats>('/monitor?hours='+h)
     if(seq!==this.seq)return
     if(this.hours!==h)this.inspected.set(null)
     this.hours=h;this.data.set(d);this.error.set('')
     if(!this.rules.length)this.rules=d.rules.map(r=>({...r}))
   }catch{if(seq===this.seq)this.error.set('读取监控历史失败')}
   finally{if(seq===this.seq)this.pending.set(0)}
 }
 async update(rule:Rule){
   if(this.busy())return
   this.busy.set(true);this.error.set('');this.notice.set('')
   try{
     await this.api('/monitor','POST',{action:'set',metric:rule.metric,threshold:rule.threshold,enabled:rule.enabled})
     await this.refresh()
     this.notice.set(this.names[rule.metric]+' 规则已保存')
   }catch(e){this.error.set(e instanceof Error?e.message:'保存失败')}
   finally{this.busy.set(false)}
 }
 rate(value:number|null|undefined){
   if(value==null)return '—'
   const k=value>=1048576?2:value>=1024?1:0
   return (value/(1024**k)).toFixed(1)+' '+['B','KiB','MiB'][k]+'/s'
 }
}
