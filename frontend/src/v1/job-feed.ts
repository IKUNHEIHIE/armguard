import {signal} from '@angular/core'

export interface Job {kind:string;task_id:number;stage:string;detail:string;created_at:number;finished_at?:number;retryable?:boolean}
export const stages:Record<string,string>={queued:'排队中',running:'执行中',done:'完成',failed:'失败',interrupted:'已中断',cancelled:'已取消',success:'成功',blocked:'已阻止'}
export const kinds:Record<string,string>={module:'基础应用',xray_update:'更新 Xray 管理插件',stack_upgrade:'更新应用',stack_rollback:'回退镜像',stack_backup:'备份应用',stack_restore:'恢复应用',stack_install:'部署应用项目',app_install:'安装应用',panel_update:'面板升级',panel_backup:'面板备份',site_backup:'网站备份',site_restore:'网站恢复',certificate:'SSL 证书',image_pull:'镜像拉取',mariadb_backup:'MariaDB 备份',mariadb_restore:'MariaDB 恢复',pgsql_backup:'PostgreSQL 备份',pgsql_restore:'PostgreSQL 恢复',mysql_backup:'MySQL 备份',mysql_restore:'MySQL 恢复',postgres_backup:'PostgreSQL 备份',postgres_restore:'PostgreSQL 恢复'}
export const categories:Record<string,string>={mariadb:'MariaDB',pgsql:'PostgreSQL',mysql:'MySQL（容器）',postgres:'PostgreSQL（容器）',sqlite:'SQLite',database:'SQLite',image:'镜像',volume:'数据卷',docker:'容器',compose:'Compose'}
export const operations:Record<string,string>={create:'创建',start:'启动',stop:'停止',restart:'重启',remove:'移除',logs:'查看日志',query:'查询',account:'变更账号',backup:'备份',restore:'恢复',clone:'复制',ship:'上传异地备份',migrate:'异地迁入',update:'更新'}
export function jobName(j:Job){
  if(j.kind.startsWith('schedule_'))return '计划 #'+j.kind.slice(9)
  const [group,op]=j.kind.split('_')
  return kinds[j.kind]||(categories[group]&&operations[op]?categories[group]+' · '+operations[op]:j.kind)
}

const active=(job:Job)=>job.stage==='queued'||job.stage==='running'
type Listener=(result?:Job)=>void

// Pages observe the toolbar's feed. Only jobs outside the latest 50 need a separate read.
export class JobFeed{
  readonly rows=signal<Job[]>([])
  readonly loaded=signal(false)
  readonly failed=signal(false)
  private timer?:ReturnType<typeof setTimeout>
  private generation=0
  private failures=0
  private listeners=new Map<number,Set<Listener>>()
  private lookingUp=new WeakSet<Set<Listener>>()
  constructor(private read:()=>Promise<{list:Job[]}>,private enabled:()=>boolean,
              private watching:()=>boolean,private readOne:(id:number)=>Promise<Job>){}
  reset(){
    clearTimeout(this.timer);this.generation++;this.failures=0
    this.rows.set([]);this.loaded.set(false);this.failed.set(false)
    for(const id of this.listeners.keys())this.notify(id)
  }
  wait(id:number,signal:AbortSignal):Promise<Job>{
    return new Promise((resolve,reject)=>{
      const group=this.listeners.get(id)??new Set<Listener>()
      const abort=()=>finish()
      const finish:Listener=job=>{
        signal.removeEventListener('abort',abort)
        group.delete(finish)
        if(!group.size)this.listeners.delete(id)
        if(job)resolve(job)
        else reject(Error('请在任务中心核对任务 #'+id+' 的结果'))
      }
      if(signal.aborted||!this.enabled()){abort();return}
      const current=this.rows().find(j=>j.task_id===id)
      if(current&&!active(current)){finish(current);return}
      group.add(finish);this.listeners.set(id,group)
      signal.addEventListener('abort',abort,{once:true})
      // A POST already triggers a refresh. The next shared poll also covers re-opened pages.
    })
  }
  private notify(id:number,job?:Job){
    if(job&&active(job))return
    this.listeners.get(id)?.forEach(finish=>finish(job))
  }
  async refresh(){
    clearTimeout(this.timer)
    const generation=++this.generation
    if(!this.enabled()||document.hidden)return
    try{
      const {list}=await this.read()
      if(generation!==this.generation)return
      this.rows.set(list);this.loaded.set(true);this.failed.set(false)
      this.failures=0
      for(const [id,group] of this.listeners){
        const job=list.find(j=>j.task_id===id)
        if(job)this.notify(id,job)
        else if(!this.lookingUp.has(group)){
          this.lookingUp.add(group)
          void this.readOne(id).then(result=>{
            if(this.listeners.get(id)===group)this.notify(id,result)
          }).catch((err:{status?:number})=>{
            if(this.listeners.get(id)!==group)return
            if(err.status===404||err.status===403)this.notify(id)
            else this.failed.set(true)
          }).finally(()=>this.lookingUp.delete(group))
        }
      }
    }catch{
      if(generation!==this.generation)return
      this.failed.set(true)
      this.failures++
    }
    if(generation!==this.generation||!this.enabled()||document.hidden)return
    const fast=this.listeners.size>0||this.watching()||this.rows().some(active)
    const delay=fast?4000:20000
    this.timer=setTimeout(()=>this.refresh(),Math.min(30000,delay*2**Math.min(3,this.failures)))
  }
}
