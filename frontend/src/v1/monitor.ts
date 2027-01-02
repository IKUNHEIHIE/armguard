import {Feedback} from './feedback'
import {EmptyState} from './empty-state'
import {plotSeries,rate,sampleCursor} from './trend'
import {TrendChart} from './trend-chart'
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
export interface Notice{id:number;metric:Metric|'web_renew'|'web_expiry'|'xray_expiry'|'xray_renew'|'login_ban';domain?:string;source_ip?:string;value:number;active:boolean;at:number;threshold:number;seen:boolean}
export const names={web_renew:'SSL 证书续期',web_expiry:'网站与面板证书到期提醒',login_ban:'登录保护',xray_expiry:'Xray 证书到期提醒',xray_renew:'Xray 证书同步',cpu:'CPU',memory:'内存',disk:'磁盘'}
interface Stats{samples:Point[];rules:Rule[]}
@Component({selector:'ag-monitor',standalone:true,imports:[TrendChart,Feedback,EmptyState,MatButtonModule,MatInputModule,MatFormFieldModule,MatSlideToggleModule,FormsModule,DatePipe,DecimalPipe],templateUrl:'./monitor.html',styleUrl:'./monitor.scss'})
export class Monitor implements OnInit,OnDestroy{
 @Input({required:true}) api!:<T>(path:string,method?:string,body?:unknown)=>Promise<T>
 data=signal<Stats|null>(null)
 rules:Rule[]=[]
 names=names
 hours=1
 pending=signal(0)
 inspected=signal<number|null>(null)
 readonly rate=rate
 readonly preview=signal<number|null>(null)
 readonly editing=signal(false)
 readonly alarms=computed(()=>this.data()?.rules.filter(r=>r.active&&r.enabled)??[])
 readonly graph=computed(()=>{
   const samples=this.data()?.samples??[]
   const scale=samples.reduce((m,p)=>Math.max(m,p.rx??0,p.tx??0),1)
   const gap=this.hours===1?30:this.hours===24?600:3600
   return {scale,samples,cpu:plotSeries(samples,'cpu',gap),
     memory:plotSeries(samples,'memory',gap),disk:plotSeries(samples,'disk',gap),
     network:[plotSeries(samples,'rx',gap,scale),plotSeries(samples,'tx',gap,scale)]}
 })
 // Store the timestamp, since the window moves on each automatic refresh.
 readonly cursor=computed(()=>sampleCursor(this.graph().samples,this.inspected()??this.preview()))
 inspect(index:number){
   this.preview.set(null)
   this.inspected.set(this.graph().samples[index]?.at??null)
 }
 pin(at:number){
   this.inspect(sampleCursor(this.graph().samples,at).index)
 }
 latest(){this.inspected.set(null);this.preview.set(null)}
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
     const pinned=this.inspected()
     if(this.hours!==h||!d.samples.length||pinned!==null&&pinned<d.samples[0].at)this.latest()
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
}
