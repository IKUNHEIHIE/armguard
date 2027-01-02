import {Feedback} from './feedback'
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

import {Job,jobName,stages,kinds,categories,operations} from './job-feed'
interface Log {id:number;action:string;target:string;status:string;username:string;created_at:string}
interface Row {id:number;title:string;time:string|number;detail:string;state:string;user?:string}
const labels:Record<string,string>={
  ...kinds,host_chmod:'修改宿主机文件权限',host_upload:'上传宿主机文件',host_cancel:'取消宿主机上传',host_download:'下载宿主机文件',host_module_service:'启动或重启应用',host_initialize:'安装基础应用',host_module_change:'修改基础应用设置',host_copy:'复制宿主机文件',host_move:'移动宿主机项目',host_trash:'移入宿主机回收站',host_recover:'恢复宿主机项目',host_save:'保存宿主机文本',host_read:'查看宿主机文本',host_mkdir:'创建宿主机目录',host_rename:'重命名宿主机文件',vault_publish:'上传异地备份',file_batch:"批量文件操作",alert_rule:"告警规则",website_backup:"备份网站",website_restore:"恢复网站",factor_enable:'启用双因素',factor_disable:'关闭双因素',factor_check:'验证身份',factor_begin:'绑定验证器',factor_recovery:'恢复账号',vault_restore:'取回异地备份',stack_start:'启动应用项目',stack_remove:'卸载应用项目',stack_purge:'删除应用数据',stack_stop:'停止应用项目',backup_prune:'清理过期版本',security_update:'修改安全策略',session_revoke:'注销其他会话',viewer_toggle:'变更只读账号',service_start:'启动服务',service_restart:'重启服务',service_stop:'停止服务',service_reload:'重载服务',login:'登录',logout:'退出登录',bootstrap:'初始化',password_changed:'修改密码',create_viewer:'创建只读用户',
  login_ban:'限制来源登录',login_unban:'解除来源限制',login_trust:'添加可信 IP',login_untrust:'移除可信 IP',
  diagnose:'系统诊断',terminal_open:'打开终端',terminal_close:'关闭终端',site_publish:'发布预览',site_unpublish:'下线预览',login_unlock:'解除登录锁定',password_reset:'重置管理员密码',entry_update:'修改面板安全入口',
  website_create:'创建网站',website_update:'更新网站',website_rules:'修改网站规则',website_force_https:'切换强制 HTTPS',host_panel_access:'修改面板入口',host_toolbox:'系统工具箱配置',host_security_fw:'系统防火墙配置',host_security_ssh:'SSH 安全配置',website_toggle:'切换网站状态',website_remove:'移除网站',
  certificate_issue:'签发证书',certificate_renew:'检查续期',certificate_test:'续期演练',
  file_create:'创建文件',file_save:'保存文件',file_upload:'上传文件',file_move:'移动文件',file_copy:'复制文件',
  folder_create:'创建目录',file_restore:'恢复文件',file_trash:'移入回收站',schedule_create:'创建计划',
  schedule_edit:'编辑计划',schedule_run:'手动执行',schedule_retry:'重新执行备份',schedule_cancel:'取消排队备份',schedule_pause:'暂停计划',schedule_resume:'恢复计划',
  schedule_remove:'删除计划',schedule_backup:'定时备份'
}
@Component({
  selector:'ag-records',standalone:true,
  imports:[Feedback,DialogIcon,EmptyState,PanelDialog,MatTableModule,MatPaginatorModule,MatSortModule,MatButtonModule,MatFormFieldModule,MatInputModule,FormsModule,DatePipe],
  providers:[panelPagination],
  templateUrl:'./records.html',styleUrl:'./records.scss'
})
export class Records implements OnInit,OnDestroy{
  @Input({required:true}) api!:<T>(path:string)=>Promise<T>
  @Input() audit=false
  @Input() icons:Partial<Record<string,string>>={}
  iconFor(action:string){
    if(!this.audit)return 'M21 12a9 9 0 1 1-18 0 9 9 0 0 1 18 0M12 7v5l3 2'
    if(action==='login')return 'M13 4h7v16h-7M3 12h12m-4-4 4 4-4 4'
    if(action==='logout')return 'M11 4H4v16h7m-2-8h12m-4-4 4 4-4 4'
    const group=action.split('_')[0]
    let tab='日志'
    if(/^(host_security|login_|factor_|password_|security_|session_)/.test(action))tab='安全设置'
    else if(/^(host_module|host_initialize)/.test(action))tab='应用商店'
    else if(group==='terminal')tab='终端'
    else if(/^host_(toolbox|panel)/.test(action))tab='设置'
    else if(['file','folder','host'].includes(group))tab='文件'
    else if(['website','certificate','site'].includes(group))tab='网站'
    else if(['sqlite','mysql','mariadb','pgsql','postgres','database'].includes(group))tab='数据库'
    else if(['docker','compose','image','volume'].includes(group))tab='Docker'
    else if(['backup','vault','schedule'].includes(group))tab='任务'
    return this.icons[tab]??'M5 3h14v18H5zM9 8h6M9 12h6M9 16h3'
  }
  @Input() set jobs(list:Job[]){
    this.latest=list.map(j=>({id:j.task_id,title:'#'+j.task_id+' '+jobName(j),
      time:j.created_at*1000,detail:j.detail,state:j.stage}))
    if(!this.audit)this.filterJobs()
  }
  private latest:Row[]=[]
  readonly shortcuts=['running','queued','failed','interrupted']
  countJobs(stage:string){return this.latest.filter(r=>r.state===stage).length}
  toggleStage(stage:string){this.state=this.state===stage?'':stage;this.search()}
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
  readonly results=['','success','failed','blocked']
  action=''
  get selectedIndex(){return this.rows().findIndex(row=>row.id===this.selected()?.id)}
  moveDetail(offset:number){
    const index=this.selectedIndex
    const row=this.rows()[index+offset]
    if(index>=0&&row)this.selected.set(row)
  }
  filterAction(action:string){
    this.selected.set(null)
    this.action=action
    this.search()
  }
  keyword=''
  state=''
  ascending=false
  page=0
  size=10
  columns=['title','time','detail','state']
  ngOnInit(){if(this.audit){this.columns=['title','user','detail','time','state','inspect'];this.load()}}
  ngOnDestroy(){clearTimeout(this.timer);this.generation++}
  change(e:PageEvent){this.size=e.pageSize;this.page=e.pageIndex;this.load()}
  reset(){this.action='';this.keyword='';this.state='';this.page=0;this.load()}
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
      const params=new URLSearchParams({page:String(this.page+1),page_size:String(this.size),search,action:this.action,status:this.state,ascending:String(this.ascending)})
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
