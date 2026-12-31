import {Component,Input,Output,EventEmitter,inject} from '@angular/core'
import {MatButtonModule} from '@angular/material/button'
import {MatMenuModule} from '@angular/material/menu'
import {Dialogs} from '../dialogs'
import {JobFeed} from '../job-feed'

interface Release {version:string;newer:boolean;hash?:string}

@Component({
  selector:'ag-plugin-menu',standalone:true,imports:[MatButtonModule,MatMenuModule],
  template:`
    <button matButton="outlined" [disabled]="disabled" [matMenuTriggerFor]="menu">管理插件 ▾</button>
    <mat-menu #menu="matMenu">
      <button mat-menu-item disabled>当前插件 v{{version}}</button>
      <button mat-menu-item (click)="check()">检查插件更新</button>
      <button mat-menu-item (click)="remove()" [disabled]="!removable">{{removable?'卸载管理插件':'仍有托管实例，暂不能卸载'}}</button>
    </mat-menu>
  `
})
export class PluginMenu{
  @Input({required:true}) api!:<T>(url:string,method?:string,body?:unknown)=>Promise<T>
  @Input({required:true}) feed!:JobFeed
  @Input({required:true}) version!:string
  @Input() disabled=false
  @Input() removable=false
  @Output() pending=new EventEmitter<boolean>()
  @Output() changed=new EventEmitter<string>()
  @Output() failure=new EventEmitter<string>()
  @Output() notice=new EventEmitter<string>()
  private dialogs=inject(Dialogs)
  private lifetime=new AbortController()
  ngOnDestroy(){this.lifetime.abort()}

  private async run(work:()=>Promise<void>){
    if(this.disabled)return
    this.failure.emit('');this.notice.emit('');this.pending.emit(true)
    try{await work()}catch(e){this.notice.emit('');this.failure.emit((e as Error).message)}
    finally{this.pending.emit(false)}
  }
  check(){
    this.run(async()=>{
      const r=await this.api<Release>('/admin','POST',{op:'xray',name:'plugin_check'})
      if(this.lifetime.signal.aborted)return
      if(!r.newer){this.notice.emit('管理插件 v'+this.version+' 暂无可用更新');return}
      if(!r.hash)throw Error('未找到插件校验值，请重新检查更新')
      if(!await this.dialogs.confirm('仅更新管理插件。Xray 内核、节点配置和运行中的连接均会保留。','更新管理插件至 v'+r.version+'？',false)||this.lifetime.signal.aborted)return
      const job=await this.api<{task_id:number}>('/admin','POST',{op:'xray',name:'plugin_update',target:r.version,revision:r.hash})
      this.notice.emit('正在更新管理插件，请在任务中心查看 #'+job.task_id)
      const result=await this.feed.wait(job.task_id,this.lifetime.signal)
      if(result.stage!=='done')throw Error(result.detail)
      this.changed.emit(r.version);this.notice.emit(result.detail)
    })
  }
  async remove(){
    if(!this.removable||!await this.dialogs.confirm('保留本机 Xray 内核和配置。之后可从应用商店重新安装。','卸载管理插件？')||this.lifetime.signal.aborted)return
    this.run(async()=>{
      await this.api('/admin','POST',{op:'xray',name:'plugin_remove'})
      this.changed.emit('')
    })
  }
}
