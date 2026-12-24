import {signal} from '@angular/core'

export interface Job {kind:string;task_id:number;stage:string;detail:string;created_at:number;finished_at?:number;retryable?:boolean}
export const stages:Record<string,string>={queued:'排队中',running:'执行中',done:'完成',failed:'失败',interrupted:'已中断',cancelled:'已取消',success:'成功',blocked:'已阻止'}
export const kinds:Record<string,string>={module:'基础应用',stack_upgrade:'更新应用',stack_rollback:'回退镜像',stack_backup:'备份应用',stack_restore:'恢复应用',stack_install:'部署应用项目',app_install:'安装应用',panel_backup:'面板备份',certificate:'SSL 证书',image_pull:'镜像拉取',mariadb_backup:'MariaDB 备份',mariadb_restore:'MariaDB 恢复',pgsql_backup:'PostgreSQL 备份',pgsql_restore:'PostgreSQL 恢复',mysql_backup:'MySQL 备份',mysql_restore:'MySQL 恢复',postgres_backup:'PostgreSQL 备份',postgres_restore:'PostgreSQL 恢复'}
export const categories:Record<string,string>={mariadb:'MariaDB',pgsql:'PostgreSQL',mysql:'MySQL（容器）',postgres:'PostgreSQL（容器）',sqlite:'SQLite',database:'SQLite',image:'镜像',volume:'数据卷',docker:'容器',compose:'Compose'}
export const operations:Record<string,string>={create:'创建',start:'启动',stop:'停止',restart:'重启',remove:'移除',logs:'查看日志',query:'查询',account:'变更账号',backup:'备份',restore:'恢复'}
export function jobName(j:Job){
  if(j.kind.startsWith('schedule_'))return '计划 #'+j.kind.slice(9)
  const [group,op]=j.kind.split('_')
  return kinds[j.kind]||(categories[group]&&operations[op]?categories[group]+' · '+operations[op]:j.kind)
}

// Shared between the toolbar and execution history. No background polling while hidden.
export class JobFeed{
  readonly rows=signal<Job[]>([])
  readonly loaded=signal(false)
  readonly failed=signal(false)
  private timer?:ReturnType<typeof setTimeout>
  private generation=0
  constructor(private read:()=>Promise<{list:Job[]}>,private enabled:()=>boolean,private watching:()=>boolean){}
  reset(){
    clearTimeout(this.timer);this.generation++
    this.rows.set([]);this.loaded.set(false);this.failed.set(false)
  }
  async refresh(){
    clearTimeout(this.timer)
    const id=++this.generation
    if(!this.enabled()||document.hidden)return
    try{
      const {list}=await this.read()
      if(id!==this.generation)return
      this.rows.set(list);this.loaded.set(true);this.failed.set(false)
    }catch{if(id===this.generation)this.failed.set(true)}
    if(id!==this.generation||!this.enabled())return
    const fast=this.watching()||this.rows().some(j=>['running','queued'].includes(j.stage))
    this.timer=setTimeout(()=>this.refresh(),fast?4000:20000)
  }
}
