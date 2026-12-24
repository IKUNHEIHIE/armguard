import type {Routes} from '@angular/router'

export const paths={
  '概览':'','监控':'monitor','文件':'files','网站':'websites',
  '应用商店':'store','Docker':'docker','数据库':'databases','终端':'terminal',
  '任务':'tasks','安全设置':'host-security','日志':'logs','设置':'security','账户':'account'
} as const
export type Tab=keyof typeof paths
const pages=Object.keys(paths) as Tab[]
// The authenticated shell retains drafts and activates deferred page views.
export const routes:Routes=[
  ...pages.map(tab=>({path:paths[tab],pathMatch:'full' as const,children:[]})),
  {path:'backups',redirectTo:'tasks',pathMatch:'full'},
  {path:'**',redirectTo:''}
]
export function pageAt(url:string):Tab{
  const path=url.split(/[?#]/,1)[0]
  if(path==='/backups')return '任务'
  return pages.find(t=>'/'+paths[t]===path)??'概览'
}
