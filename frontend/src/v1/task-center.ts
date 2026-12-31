import {Component,computed,EventEmitter,input,Output,signal,inject} from '@angular/core'
import {DatePipe} from '@angular/common'
import {MatButtonModule} from '@angular/material/button'
import {DialogIcon,Dialogs,PanelDialog} from './dialogs'
import {Job,jobName,stages} from './job-feed'
import {jobHelp} from './job-help'
import type {Tab} from './routes'

@Component({
  standalone:true, selector:'ag-task-center',
  imports:[MatButtonModule,PanelDialog,DialogIcon,DatePipe],
  template:`
    <button matIconButton class="trigger" title="任务中心" aria-label="任务中心" (click)="show()">
      <svg viewBox="0 0 24 24" aria-hidden="true"><path d="M10 6h11M10 12h11M10 18h11M2 6l2 2 3-4M2 12l2 2 3-4M2 18l2 2 3-4"/></svg>
      @if(count()){<span>{{count()}}</span>}
    </button>
    @if(opened()){
      <ng-template agDialog="任务中心" width="620px" [pending]="pending()" (dismissed)="opened.set(false)">
        <article>
          <h2><ag-dialog-icon kind="clock"/>任务中心</h2>
          @if(failed()){<p class="alert" role="status">任务状态暂时无法同步，正在自动重连。{{loaded()?'当前显示上次结果。':''}}</p>}
          <div class="title">
            <div class="switch">
              @for(label of filters;track label){
                <button matButton="text" [class.chosen]="filter()===label" [attr.aria-pressed]="filter()===label" (click)="filter.set(label)">{{label}}{{label==='进行中'?' '+count():''}}</button>
              }
            </div>
            <button matButton="text" (click)="refresh.emit()">刷新</button>
          </div>
          @if(error()){<p class="alert" role="alert">{{error()}}</p>}
          @if(message()){<p class="notice" role="status">{{message()}}</p>}
          <div class="list">
            @for(j of visible();track j.task_id){
              <div class="row">
                <b>{{name(j)}}</b>
                <span class="status" [class.active]="active(j)" [class.warn]="j.stage==='failed'||j.stage==='interrupted'" [class.cancelled]="j.stage==='cancelled'">{{stages[j.stage]}}</span>
                <small>#{{j.task_id}} · {{j.created_at*1000|date:'MM-dd HH:mm:ss'}}@if(j.finished_at){ · 耗时 {{j.finished_at-j.created_at}} 秒}</small>
                @if(j.detail){<p>{{j.detail}}</p>}
                @if(help(j);as action){
                  <small>{{action.hint}}</small>
                  <div class="actions">
                    <button matButton="text" [disabled]="pending()" (click)="opened.set(false);navigate.emit(action.page)">前往{{action.page}}</button>
                    @if(j.retryable){
                      <button matButton="tonal" [disabled]="pending()||failed()" (click)="change(j,false)">重新备份</button>
                    }
                  </div>
                }@else if(j.stage==='queued'&&j.kind.startsWith('schedule_')){
                  <button matButton="text" [disabled]="pending()||failed()" (click)="change(j,true)">取消排队</button>
                }
              </div>
            }@empty{<p>{{loaded()?'暂无符合条件的任务':failed()?'请稍后重试':'正在读取任务…'}}</p>}
          </div>
          <div class="controls">
            <button matButton="text" (click)="opened.set(false)">关闭</button>
            <button matButton="filled" (click)="opened.set(false);history.emit()">查看执行记录</button>
          </div>
        </article>
      </ng-template>
    }`,
  styles:[`
    :host{display:flex}
    .trigger{position:relative;background:var(--paper);color:var(--fg);width:40px;height:40px}
    svg{width:21px;height:21px;fill:none;stroke:currentColor;stroke-width:1.8;stroke-linecap:round;stroke-linejoin:round}
    .trigger span{position:absolute;top:0;right:-3px;border-radius:12px;min-width:17px;color:white;background:#1967d2;font:600 11px/17px system-ui}
    .title{margin-block:14px;flex-wrap:wrap}
    .list{max-height:50dvh;overflow:auto;overscroll-behavior:contain}
    .row{display:grid;grid-template-columns:1fr auto;align-items:center;gap:4px 10px;padding:14px 3px;border-top:1px solid var(--line)}
    .row small,.row p{grid-column:1/-1;overflow-wrap:anywhere;margin:0}
    .row p{font-size:14px}
    .row>.actions,.row>button{grid-column:1/-1;justify-self:end}
    .actions{display:flex;flex-wrap:wrap;gap:6px;margin-top:6px}
    .cancelled{background:var(--bg);color:var(--fg)}
    .active{color:var(--accent);background:var(--soft)}
    .controls{margin-top:14px}
  `]
})
export class TaskCenter{
  jobs=input.required<Job[]>()
  failed=input(false)
  loaded=input(false)
  @Output() refresh=new EventEmitter<void>()
  @Output() history=new EventEmitter<void>()
  @Output() navigate=new EventEmitter<Tab>()
  help=jobHelp
  opened=signal(false)
  filters=['最近','进行中','失败']
  filter=signal('最近')
  name=jobName
  stages=stages
  active=(j:Job)=>j.stage==='running'||j.stage==='queued'
  count=computed(()=>this.jobs().filter(this.active).length)
  visible=computed(()=>this.jobs().filter(j=>this.filter()==='最近'||(this.filter()==='进行中'?this.active(j):['failed','interrupted'].includes(j.stage))))
  api=input.required<(path:string,method:string,body:object)=>Promise<unknown>>()
  private dialogs=inject(Dialogs)
  pending=signal(false)
  message=signal('')
  error=signal('')
  async change(j:Job,cancel:boolean){
    if(this.pending()||this.failed())return
    const title=cancel?'取消这次排队备份？':'重新备份？'
    const hint=cancel?'只撤回本次手动执行，原排期不变。':'将按当前配置创建一份新备份，已有备份保留。'
    if(!await this.dialogs.confirm(this.name(j)+' #'+j.task_id+' · '+hint,title,false))return
    if(this.failed()||this.pending())return
    this.pending.set(true);this.message.set('');this.error.set('')
    try{
      const result=await (j.kind.startsWith('schedule_')
        ?this.api()('/schedules','POST',{id:Number(j.kind.slice(9)),job:j.task_id,action:cancel?'cancel':'retry'})
        :this.api()('/tasks/'+j.task_id+'/retry','POST',{})) as {task_id?:number}
      this.message.set(cancel?'已取消本次排队备份':'已提交新备份'+(result?.task_id?' #'+result.task_id:''))
      this.filter.set('最近')
    }catch(e){this.error.set(e instanceof Error?e.message:'未能提交操作，请刷新核对任务状态')}
    finally{this.pending.set(false);this.refresh.emit()}
  }
  show(){this.error.set('');this.message.set('');this.filter.set('最近');this.opened.set(true);this.refresh.emit()}
}
