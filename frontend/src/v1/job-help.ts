import type {Job} from './job-feed'
import type {Tab} from './routes'

interface Help {page:Tab;hint:string}

// Read-only navigation for actions that must not be replayed after a disconnect.
export function jobHelp(job:Job):Help|undefined {
  if(job.stage!=='failed'&&job.stage!=='interrupted')return
  const kind=job.kind
  if(kind==='panel_update')return {page:'设置',hint:'查看当前面板版本和升级结果，再决定是否需要升级。'}
  if(kind==='certificate')return {page:'网站',hint:'检查域名解析、80 端口和证书状态后再申请。'}
  if(kind==='site_restore')return {page:'网站',hint:'先确认目标网站是否已经创建，核对文件后再启用。'}
  if(kind==='site_backup')return {page:'网站',hint:'检查网站根目录和磁盘空间。'}
  if(kind==='panel_backup')return {page:'任务',hint:'先核对最新的面板备份和可用磁盘空间。'}
  if(kind.startsWith('schedule_'))return {page:'任务',hint:'核对计划的最近执行记录、下次运行时间和备份副本。'}
  if(kind==='module'||kind==='xray_update')return {page:'应用商店',hint:'检查已安装版本和运行状态，确认维护是否完成。'}
  if(/^(mariadb|mysql|postgres|pgsql|sqlite|database)_/.test(kind))
    return {page:'数据库',hint:'核对数据库和备份状态，避免重复导入或覆盖数据。'}
  if(/^(stack|image|volume|docker|compose)_/.test(kind))
    return {page:'Docker',hint:'核对容器运行状态和镜像版本。'}
  return {page:'日志',hint:'查看相同时间的操作日志，核对实际结果。'}
}
