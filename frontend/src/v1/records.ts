import {DialogIcon} from './dialogs'
import {EmptyState} from './empty-state'
import {Component,Input,OnInit,OnDestroy,signal} from '@angular/core'
import {DatePipe} from '@angular/common'
import {FormsModule} from '@angular/forms'
import {MatButtonModule} from '@angular/material/button'
import {MatInputModule} from '@angular/material/input'
import {MatFormFieldModule} from '@angular/material/form-field'
import {MatTableModule} from '@angular/material/table'
import {MatSortModule} from '@angular/material/sort'
import {PanelDialog} from './dialogs'
import {panelPagination} from './pagination'
import {MatPaginatorModule,PageEvent} from '@angular/material/paginator'
import {MatProgressBarModule} from '@angular/material/progress-bar'

export interface Job {kind:string;task_id:number;stage:string;detail:string;created_at:number}
interface Log {id:number;action:string;target:string;status:string;username:string;created_at:string}
interface Row {id:number;title:string;time:string|number;detail:string;state:string;user?:string}
const stages:Record<string,string>={queued:'排队中',running:'执行中',done:'完成',failed:'失败',interrupted:'已中断',success:'成功',blocked:'已阻止'}
const kinds:Record<string,string>={stack_upgrade:'更新应用',stack_rollback:'回退镜像',stack_backup:'备份应用',stack_restore:'恢复应用',stack_install:'部署应用项目',app_install:'安装应用',panel_backup:'面板备份',certificate:'SSL 证书',image_pull:'镜像拉取',mysql_backup:'MySQL 备份',mysql_restore:'MySQL 恢复',postgres_backup:'PostgreSQL 备份',postgres_restore:'PostgreSQL 恢复'}
const labels:Record<string,string>={
  ...kinds,host_chmod:'修改宿主机文件权限',host_upload:'上传宿主机文件',host_cancel:'取消宿主机上传',host_download:'下载宿主机文件',host_initialize:'提交模块初始化',host_copy:'复制宿主机文件',host_move:'移动宿主机项目',host_trash:'移入宿主机回收站',host_recover:'恢复宿主机项目',host_save:'保存宿主机文本',host_read:'查看宿主机文本',host_mkdir:'创建宿主机目录',host_rename:'重命名宿主机文件',vault_publish:'上传异地备份',file_batch:"批量文件操作",alert_rule:"告警规则",website_backup:"备份网站",website_restore:"恢复网站",factor_enable:'启用双因素',factor_disable:'关闭双因素',factor_check:'验证身份',factor_begin:'绑定验证器',factor_recovery:'恢复账号',vault_restore:'取回异地备份',stack_start:'启动应用项目',stack_remove:'卸载应用项目',stack_purge:'删除应用数据',stack_stop:'停止应用项目',backup_prune:'清理过期版本',security_update:'修改安全策略',session_revoke:'注销其他会话',viewer_toggle:'变更只读账号',service_start:'启动服务',service_restart:'重启服务',service_stop:'停止服务',service_reload:'重载服务',login:'登录',logout:'退出登录',bootstrap:'初始化',password_changed:'修改密码',create_viewer:'创建只读用户',
  diagnose:'系统诊断',terminal_open:'打开终端',terminal_close:'关闭终端',site_publish:'发布预览',site_unpublish:'下线预览',
  website_create:'创建网站',website_update:'更新网站',website_toggle:'切换网站状态',website_remove:'移除网站',
  certificate_issue:'签发证书',certificate_renew:'检查续期',certificate_test:'续期演练',
  file_create:'创建文件',file_save:'保存文件',file_upload:'上传文件',file_move:'移动文件',file_copy:'复制文件',
  folder_create:'创建目录',file_restore:'恢复文件',file_trash:'移入回收站',schedule_create:'创建计划',
  schedule_edit:'编辑计划',schedule_run:'手动执行',schedule_pause:'暂停计划',schedule_resume:'恢复计划',
  schedule_remove:'删除计划',schedule_backup:'定时备份'
}
const categories:Record<string,string>={mysql:'MySQL',postgres:'PostgreSQL',sqlite:'SQLite',database:'SQLite',image:'镜像',volume:'数据卷',docker:'容器',compose:'Compose'}
const operations:Record<string,string>={create:'创建',start:'启动',stop:'停止',restart:'重启',remove:'移除',logs:'查看日志',query:'查询',account:'变更账号',backup:'备份',restore:'恢复'}
@Component({
  selector:'ag-records',standalone:true,
  imports:[DialogIcon,EmptyState,PanelDialog,MatTableModule,MatPaginatorModule,MatSortModule,MatButtonModule,MatFormFieldModule,MatInputModule,MatProgressBarModule,FormsModule,DatePipe],
  providers:[panelPagination],
  templateUrl:'./records.html',styleUrl:'./records.scss'
})
export class Records implements OnInit,OnDestroy{
  @Input({required:true}) api!:<T>(path:string)=>Promise<T>
  @Input() audit=false
  @Input() set jobs(list:Job[]){
    this.latest=list.map(j=>({id:j.task_id,title:'#'+j.task_id+' '+(j.kind.startsWith('schedule_')?'计划 #'+j.kind.slice(9):kinds[j.kind]||j.kind),
      time:j.created_at*1000,detail:j.detail,state:j.stage}))
    if(!this.audit)this.filterJobs()
  }
  private latest:Row[]=[]
  private generation=0
  private timer?:ReturnType<typeof setTimeout>
  readonly stages=stages
  description(key:string){
    const [group,op]=key.split('_')
    return labels[key]||(categories[group]&&operations[op]?categories[group]+' · '+operations[op]:'')
  }
  readonly rows=signal<Row[]>([])
  readonly selected=signal<Row|null>(null)
  readonly rowId=(_:number,row:Row)=>row.id
  get detail(){
    const selected=this.selected()
    if(!selected||this.audit)return selected
    return this.latest.find(r=>r.id===selected.id)??selected
  }
  readonly total=signal(0)
  readonly busy=signal(false)
  readonly error=signal('')
  keyword=''
  state=''
  ascending=false
  page=0
  size=10
  columns=['title','time','detail','state']
  ngOnInit(){if(this.audit){this.columns=['title','time','user','detail','state'];this.load()}}
  ngOnDestroy(){clearTimeout(this.timer);this.generation++}
  change(e:PageEvent){this.size=e.pageSize;this.page=e.pageIndex;this.load()}
  reset(){this.keyword='';this.state='';this.page=0;this.load()}
  search(delay=false){
    this.page=0
    clearTimeout(this.timer)
    this.generation++
    if(delay&&this.audit)this.timer=setTimeout(()=>this.load(),300)
    else this.load()
  }
  private filterJobs(){
    const term=this.keyword.trim().toLowerCase()
    const matches=this.latest.filter(j=>(!this.state||this.state===j.state)&&(j.title+' '+j.detail).toLowerCase().includes(term))
    if(this.ascending)matches.reverse()
    this.total.set(matches.length)
    if(this.page*this.size>=matches.length)this.page=0
    this.rows.set(matches.slice(this.page*this.size,(this.page+1)*this.size))
  }
  async load():Promise<void>{
    clearTimeout(this.timer)
    if(!this.audit){this.filterJobs();return}
    const gen=++this.generation
    this.busy.set(true);this.error.set('')
    try{
      const search=this.keyword.trim()
      const params=new URLSearchParams({page:String(this.page+1),page_size:String(this.size),search,status:this.state,ascending:String(this.ascending)})
      const data=await this.api<{list:Log[];total:number}>('/logs/operation?'+params)
      if(gen!==this.generation)return
      if(data.total>0&&!data.list.length&&this.page>0){
        this.page=0
        return this.load()
      }
      this.total.set(data.total)
      this.rows.set(data.list.map(r=>({id:r.id,title:r.action,user:r.username,time:r.created_at,detail:r.target,state:r.status})))
    }catch(e){if(gen===this.generation)this.error.set(e instanceof Error?e.message:'读取失败')}
    finally{if(gen===this.generation)this.busy.set(false)}
  }
}
