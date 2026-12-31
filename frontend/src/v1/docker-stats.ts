import {Component,HostListener,Input,OnDestroy,OnInit,signal} from '@angular/core'
import {MatProgressBarModule} from '@angular/material/progress-bar'
import {EmptyState} from './empty-state'

interface Stats {Name:string;CPUPerc:string;MemUsage:string;MemPerc:string;NetIO:string;BlockIO:string;PIDs:string}

@Component({
  selector:'ag-docker-stats',standalone:true,imports:[MatProgressBarModule,EmptyState],
  styles:'.entry mat-progress-bar{margin-top:8px}',
  template:`
      @if(failed()){<p role="alert" class="alert">采样失败，稍后自动重试</p>}
      <p>运行中的容器 · 每次采样后 5 秒刷新 · {{sampled()||'正在采样…'}}</p>
      @for(m of metrics();track m.Name){
        <div class="entry"><div><b>{{m.Name}}</b><small>{{m.PIDs}} 个进程</small></div>
          <div>CPU {{m.CPUPerc}}<small>内存 {{m.MemUsage}} · {{m.MemPerc}}</small><mat-progress-bar aria-label="内存占比" mode="determinate" [value]="+m.MemPerc.replace('%','')"/></div>
          <div><small>网络收发 {{m.NetIO}}</small><small>磁盘读写 {{m.BlockIO}}</small></div>
        </div>
      }@empty{ @if(sampled()){<ag-empty scene="box" heading="暂无运行中的容器" hint="启动容器后即可查看资源占用。"/>} }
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
