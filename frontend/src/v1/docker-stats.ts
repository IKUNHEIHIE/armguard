import {Component,HostListener,Input,OnDestroy,OnInit,signal} from '@angular/core'
import {MatProgressBarModule} from '@angular/material/progress-bar'
import {EmptyState} from './empty-state'

export interface Stats {Name:string;CPUPerc:string;MemUsage:string;MemPerc:string;NetIO:string;BlockIO:string;PIDs:string}

@Component({
  selector:'ag-docker-stats',standalone:true,imports:[MatProgressBarModule,EmptyState],
  styles:'mat-progress-bar{margin-top:6px} th:first-child{width:22%} th:nth-child(2){width:12%} th:nth-child(3){width:26%}',
  template:`
      @if(failed()){<p role="alert" class="alert">采样失败，稍后自动重试</p>}
      <div class="summary-line"><span class="dot">运行中 {{metrics().length}}</span><span>每 5 秒刷新</span><span>{{sampled()||'正在采样…'}}</span></div>
      @if(metrics().length){
        <table class="records"><thead><tr><th>容器名称</th><th>CPU</th><th>内存用量 / 上限</th><th>网络收发</th><th>磁盘读写</th></tr></thead>
          <tbody>@for(m of metrics();track m.Name){
            <tr><td><b>{{m.Name}}</b><small>{{m.PIDs}} 个进程</small></td>
              <td data-label="CPU">{{m.CPUPerc}}</td>
              <td data-label="内存"><div>{{m.MemUsage}}<small>{{m.MemPerc}}</small><mat-progress-bar aria-label="内存占比" mode="determinate" [value]="+m.MemPerc.replace('%','')"/></div></td>
              <td data-label="网络收发">{{m.NetIO}}</td><td data-label="磁盘读写" style="text-align:right">{{m.BlockIO}}</td>
            </tr>
          }</tbody>
        </table>
      }@else if(sampled()){<ag-empty scene="box" heading="暂无运行中的容器" hint="启动容器后即可查看资源占用。"/>}
  `
})
export class DockerStats implements OnInit,OnDestroy{
  @Input({required:true}) api!:<T>(path:string,method?:string,body?:unknown)=>Promise<T>
  readonly metrics=signal<Stats[]>([])
  readonly sampled=signal('')
  readonly failed=signal(false)
  private timer?:ReturnType<typeof setTimeout>
  private sampling=false
  private disposed=false

  ngOnInit(){void this.sample()}
  ngOnDestroy(){this.disposed=true;clearTimeout(this.timer)}
  @HostListener('document:visibilitychange')
  async sample(){
    clearTimeout(this.timer)
    if(this.disposed||this.sampling||document.hidden)return
    this.sampling=true
    try{
      const r=await this.api<{stats:Stats[]}>('/operations','POST',{engine:'docker',action:'stats'})
      this.metrics.set(r.stats);this.sampled.set(new Date().toLocaleTimeString())
      this.failed.set(false)
    }catch{this.failed.set(true)}
    finally{
      this.sampling=false
      if(!this.disposed&&!document.hidden)this.timer=setTimeout(()=>this.sample(),5000)
    }
  }
}
