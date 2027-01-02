import {MatDialog} from '@angular/material/dialog'
import {firstValueFrom} from 'rxjs'
import {NginxReview,ConfigReview,NginxOptions} from './nginx-review'
import {JobFeed} from './job-feed'
import {Feedback} from './feedback'
import {DirectoryPicker} from './directory-picker'
import {MatCheckboxModule} from '@angular/material/checkbox'
import {MatSlideToggleChange,MatSlideToggleModule} from '@angular/material/slide-toggle'
import {MatMenuModule} from '@angular/material/menu'
import {DialogIcon} from './dialogs'
import {EmptyState} from './empty-state'
import {MatButtonModule} from '@angular/material/button'
import {MatProgressBarModule} from '@angular/material/progress-bar'
import {inject,Output,EventEmitter} from '@angular/core'
import {MatInputModule} from '@angular/material/input'
import {MatFormFieldModule} from '@angular/material/form-field'
import {Dialogs,PanelDialog} from './dialogs'
import {Component, Input, OnDestroy, OnInit, signal} from '@angular/core'
import {DatePipe} from '@angular/common'
import {FormsModule} from '@angular/forms'

interface RenewalResult {
  checked:number;outcome:'renewed'|'failed'|'unchanged';automatic:boolean
  last:'renewed'|'failed'|null;at:number|null
}
interface Certificate { renewal_result?:RenewalResult|null;kind?:string; names?:string[];fingerprint?:string;xray?:string[]; issuer:string; serial:string; expires:number|null; renewal:boolean }
interface Host { standalone?:boolean; domain:string; revision?:string; certificate:Certificate|null; enabled?:boolean; tls?:boolean; aliases?:string[] }
interface Site extends Host { root?:string; remark?:string; bundle?:boolean; route?:string; revision:string; enabled:boolean; tls:boolean; force_https:boolean; upstream?:string; port:number|null }
interface Inventory {
  list:Site[]
  panel:string
  panels?:Host[]
  standalone?:Host[]
  certificate:Certificate|null
  timer:boolean
  nginx:boolean
}
interface Rules{nginx?:NginxOptions;directives:string;paths:{from:string;to:string;mode:string}[]}
interface Draft {
  external?:boolean;rules?:Rules
  domain:string; revision?:string; remark?:string; route?:string
  type:'static'|'proxy'|'folder'|'html'; upstream:string; html:string
  root?:string; existingRoot?:string; directory?:string
 adopt?:boolean; issue?:boolean; welcome?:boolean; site?:Site
}
const sectionOrder=['basic','content','ssl','routing','nginx','logs','backup','history'] as const
type SiteSection=typeof sectionOrder[number]

type Api=<T>(path:string,method?:string,body?:unknown)=>Promise<T>

@Component({
  selector:'ag-websites',standalone:true,imports:[Feedback,DirectoryPicker,MatCheckboxModule,MatSlideToggleModule,MatMenuModule,DialogIcon,EmptyState,MatButtonModule,MatProgressBarModule,MatFormFieldModule,MatInputModule,PanelDialog,FormsModule,DatePipe],
  templateUrl:'./websites.html',styleUrl:'./websites.scss'
})
export class Websites implements OnInit,OnDestroy {
  private dialogs=inject(Dialogs)
  private material=inject(MatDialog)
  versions=signal<{id:string;time:number}[]>([])
  readonly timeouts=[{key:'connect',name:'连接'},{key:'read',name:'读取'},{key:'send',name:'发送'}] as const
  readonly buffers=[{key:'buffering',name:'响应缓冲'},{key:'request_buffering',name:'请求缓冲'}] as const
  preset(d:Draft,kind:string){
    const o=d.rules?.nginx
    if(!o)return
    const disk=kind==='disk', stream=kind==='ai'
    d.route=kind==='socket'?'socket':kind==='static'?'spa':'plain'
    Object.assign(o,{connect:5,read:disk?3600:stream?600:kind==='socket'?300:60,send:disk?3600:stream?600:60,
      buffering:!(stream||disk),request_buffering:!(stream||disk)})
    if(d.rules && kind==='static' && !d.rules.directives.split(';').some(line=>line.trim().startsWith('expires ')))
      d.rules.directives=(d.rules.directives+'\nexpires 1h;').trim()
    if(d.rules && (disk||kind==='static')){
      const key=disk?'client_max_body_size':'gzip'
      if(!d.rules.directives.split(';').some(line=>line.trim().startsWith(key+' ')))
        d.rules.directives=(d.rules.directives+'\n'+(disk?'client_max_body_size 1024m;':'gzip on;')).trim()
    }
  }
  private async applyConfig(body:{domain:string;action:string;[key:string]:unknown},always=true):Promise<Site|null>{
    const review=await this.api<ConfigReview>('/websites','POST',{...body,preview:true})
    if(always||review.external){
      const dialog=this.material.open(NginxReview,{data:{...review,domain:body.domain,rollback:body.action==='rollback'},width:'780px',maxWidth:'94vw',maxHeight:'92dvh',autoFocus:'first-tabbable'})
      if(!await firstValueFrom(dialog.afterClosed()))return null
    }
    const saved=await this.api<Site>('/websites','POST',{...body,confirm:review.confirm})
    return saved??({domain:body.domain} as Site)
  }
  history(site:Site){
    this.act(async()=>this.versions.set(await this.api<{id:string;time:number}[]>('/websites','POST',{action:'history',domain:site.domain})))
  }
  rollback(site:Site,version:string){
    this.act(async()=>{
      if(!await this.applyConfig({domain:site.domain,revision:site.revision,action:'rollback',version}))return
      this.draft.set(null);this.message.set('已回退 Nginx 配置并完成重载');await this.load()
    })
  }
  @Output() configure=new EventEmitter<void>()
  @Input({required:true}) feed!:JobFeed
  private readonly lifetime=new AbortController()
  @Input({required:true}) api!:Api
  @Input() source=''
  @Input() publishDirectory=''
  @Input() bindPort:number|null=null
  readonly info=signal<Inventory|null>(null)
  readonly ssl=signal(false)
  certHost=signal<Host|null>(null)
  certMode='csr'
  eab={email:'',kid:'',hmac:''}
  addingCert=false
  details=signal<Host|null>(null)
  newDomain=''
  addStandalone(){
    const domain=this.newDomain.trim().toLowerCase()
    if(!domain)return
    this.addingCert=false
    this.openCert({domain,standalone:true,certificate:null})
  }
  pem=''
  privateKey=''
  sourceDomain=''
  csr=''
  get sources(){
    const i=this.info()
    return [...this.panelHosts,...i?.list??[],...i?.standalone??[]].filter(s=>s.certificate&&s.domain!==this.certHost()?.domain)
  }
  get certCount(){return this.hosts.filter(host=>host.certificate).length}
  get hasManaged(){return this.hosts.some(host=>host.certificate?.renewal)}
  renewalSummary(c:Certificate){
    const r=c.renewal_result
    if(!r)return '暂无续期记录'
    const when=(at:number)=>new Date(at*1000).toLocaleString('zh-CN',{hour12:false})
    const last=r.last&&r.at?'上次续期'+(r.last==='failed'?'失败':'成功')+' · '+when(r.at):'暂无续期记录'
    return r.outcome==='unchanged'?last+' · 最近检查未换发 · '+when(r.checked):last
  }
  renewStatus(c:Certificate){
    return c.renewal?(this.info()?.timer?'自动续期已启用':'自动续期已停用 · 可手动检查'):'手动更新'
  }
  openCert(host:Host){
    this.clearCert()
    this.certHost.set(host)
  }
  clearCert(){
    this.pem='';this.privateKey='';this.sourceDomain='';this.csr=''
    this.eab={email:'',kid:'',hmac:''}
    this.certMode='csr';this.certHost.set(null);this.error.set('')
  }
  async deployCert(host:Host){
    const mode=this.certMode
    if(mode==='zerossl'){
      if(!await this.dialogs.confirm('确认所有域名均解析至本机，并同意 ZeroSSL 服务条款。将使用 EAB 凭据申请证书，放行内置防火墙 TCP 80 和 443，并启用 HTTPS。','向 ZeroSSL 申请证书？',false))return
      await this.act(async()=>{
        await this.queueCertificate(host,'issue',this.eab)
        this.clearCert();this.draft.set(null);this.created.set(null)
      })
      return
    }
    if(mode!=='csr'&&!await this.dialogs.confirm(
      (host.certificate?'将替换当前证书，保留上一份文件。':host.standalone?'仅存储证书，需另行绑定服务。':'将启用 HTTPS。')+
      (mode==='self_signed'?'自签名证书默认不受浏览器信任。':'')+
      (host.certificate?.xray?.length?'请在 Xray 服务设置中同步使用此证书的节点。':''),
      '为 '+host.domain+' 部署证书？',false))return
    this.act(async()=>{
      const result=await this.api<{csr?:string}>('/websites','POST',{domain:host.domain,revision:host.revision,action:mode,
        pem:{standalone:!!host.standalone,serial:host.certificate?.serial,chain:['import','sign_csr'].includes(mode)?this.pem:'',key:mode==='import'?this.privateKey:'',source:mode==='reuse'?this.sourceDomain:''}})
      if(result.csr){this.csr=result.csr;this.certMode='sign_csr';return}
      this.clearCert();this.draft.set(null);this.created.set(null)
      this.newDomain=''
      this.message.set(host.domain+(host.standalone?' 的证书已保存，可用于专用面板域名或关联服务。':' 的证书已验证并部署。')+(host.certificate?.xray?.length?'请同步关联的 Xray 节点。':''))
      await this.load()
    })
  }
  readonly busy=signal(false)
  readonly draft=signal<Draft|null>(null)
  readonly error=signal('')
  readonly message=signal('')
  readonly job=signal<number|null>(null)
  private disposed=false
  search=''
  readonly sectionOrder=sectionOrder
  sections(d:Draft):Record<SiteSection,string>{
    const content={proxy:'反向代理',static:'网站目录',folder:'发布目录',html:'首页内容'}[d.type]
    return {basic:'基础设置',content,ssl:'SSL 证书',routing:'访问规则',nginx:'高级配置',logs:'网站日志',backup:'网站备份',history:'配置历史'}
  }
  get rulesPage(){return this.section==='nginx'||this.section==='routing'}
  get basicPage(){return this.section==='basic'||this.section==='content'}
  canSwitch(next:SiteSection){
    if(this.busy())return false
    if(!this.modified)return true
    // Each pair shares a draft and a single backend save operation.
    return this.rulesPage?(next==='nginx'||next==='routing'):this.basicPage&&(next==='basic'||next==='content')
  }
  get traffic(){
    const visitors=new Set<string>(),paths=new Map<string,number>()
    let requests=0,failed=0,bytes=0
    for(const line of (this.log()?.body||'').split('\n')){
      const m=/^(\S+) .*?"\S+ ([^ "]+) HTTP\/[\d.]+" (\d{3}) (\d+|-)/.exec(line)
      if(!m)continue
      const path=m[2].split('?')[0]
      visitors.add(m[1]);requests++;bytes+=Number(m[4])||0
      if(Number(m[3])>=400)failed++
      paths.set(path,(paths.get(path)||0)+1)
    }
    return {requests,ips:visitors.size,failed,kib:(bytes/1024).toFixed(1),top:[...paths].sort((a,b)=>b[1]-a[1]).slice(0,3)}
  }
  readonly log=signal<{configured:boolean;body:string}|null>(null)
  logType:'access_log'|'error_log'='access_log'
  keyword=''
  switchSection(index:SiteSection,d:Draft){
    if(!this.canSwitch(index))return
    this.section=index;this.error.set('');this.picking=false
    if(index==='history'&&d.site)this.history(d.site)
    if(index==='logs'&&d.site)this.readLog(d.site,'access_log')
  }
  readLog(site:Site,action:'access_log'|'error_log'){
    if(this.busy())return
    if(this.logType!==action)this.keyword=''
    this.logType=action;this.log.set(null)
    this.act(async()=>this.log.set(await this.api<{configured:boolean;body:string}>('/websites','POST',{domain:site.domain,action})))
  }
  get lines(){
    const term=this.keyword.trim().toLowerCase()
    return (this.log()?.body||'').split('\n').filter(line=>!term||line.toLowerCase().includes(term)).reverse().join('\n')
  }
  async enableLog(site:Site){
    if(!await this.dialogs.confirm('按面板记录重新生成该站点的 Nginx 配置并重载。手动添加的配置将被替换，已有文件会保留。','启用独立日志？',false))return
    await this.act(async()=>{
      if(!await this.applyConfig({action:'toggle',domain:site.domain,revision:site.revision,enabled:site.enabled}))return
      this.draft.set(null);this.message.set('已启用 '+site.domain+' 的独立日志。访问网站后即可查看新记录。')
      await this.load()
    })
  }
  section:SiteSection='basic'
  picking=false
  created=signal<Site|null>(null)
  @Output() backups=new EventEmitter<void>()
  stateFilter=''
  kindFilter=''
  tlsFilter=''
  clearFilters(){this.search='';this.stateFilter='';this.kindFilter='';this.tlsFilter=''}
  matches(s:Host,remark=''){
    const keyword=this.search.trim().toLowerCase()
    return [s.domain,remark,...s.aliases??[]].some(v=>v.toLowerCase().includes(keyword))
  }
  get visible(){return this.info()?.list.filter(s=>this.matches(s,s.remark??'')
    &&(!this.stateFilter||s.enabled===(this.stateFilter==='on'))
    &&(!this.kindFilter||!!this.target(s)===(this.kindFilter==='proxy'))
    &&(!this.tlsFilter||s.tls===(this.tlsFilter==='https')))??[]}
  get panelHosts():Host[]{
    const i=this.info()
    return i?.panels??(i?.panel?[{domain:i.panel,certificate:i.certificate}]:[])
  }
  get panelDomains(){return this.panelHosts.map(host=>host.domain)}
  get hosts():Host[]{
    const i=this.info()
    if(!i)return []
    return [...this.panelHosts,...i.list,...i.standalone??[]]
  }
  private priority(s:Host){
    const c=s.certificate
    if(c?.renewal_result?.last==='failed')return 0
    if(c?.expires&&this.days(c)<=30)return c.expires
    return Number.MAX_SAFE_INTEGER
  }
  get certificates(){
    return this.hosts.filter(s=>this.matches(s)).sort((a,b)=>this.priority(a)-this.priority(b))
  }
  days(c:Certificate){return c.expires?Math.ceil((c.expires*1000-Date.now())/86400000):0}
  expiry(c:Certificate){
    if(!c.expires)return '无法读取'
    const remaining=this.days(c)
    return remaining<=0?'已过期':'剩余 '+remaining+' 天'
  }
  ngOnInit(){
    this.act(async()=>{
      await this.load()
      if(!this.info())return
      if(!this.feed.loaded())await this.feed.refresh()
      const pending=this.feed.rows().find(j=>j.kind==='certificate' && j.stage==='running')
      if(pending)this.watch(pending.task_id)
      if(!this.info()?.nginx)return
      if(this.publishDirectory.startsWith('/www/wwwroot/')){
        const leaf=this.publishDirectory.split('/').at(-1)||''
        this.draft.set({domain:leaf.includes('.')?leaf:'',html:'',type:'static',upstream:'',route:'plain',root:this.publishDirectory,adopt:true})
        this.original=JSON.stringify(this.draft())
      }else if(this.publishDirectory){
        this.draft.set({domain:'',html:'',type:'folder',upstream:'',route:'plain',directory:this.publishDirectory})
        this.original=JSON.stringify(this.draft())
      }else if(this.bindPort){
        this.draft.set({domain:'',html:'',type:'proxy',upstream:'http://127.0.0.1:'+this.bindPort,route:'plain'})
        this.original=JSON.stringify(this.draft())
      }
    })
  }
  ngOnDestroy(){this.lifetime.abort();this.disposed=true}
  async act(fn:()=>Promise<void>){
    if(this.busy())return
    this.busy.set(true);this.error.set('');this.message.set('')
    try{await fn()}catch(e){this.error.set(e instanceof Error?e.message:'操作失败')}
    finally{this.busy.set(false)}
  }
  private async load(){
    try{this.info.set(await this.api<Inventory>('/websites'))}
    catch(e){
      this.info.set(null)
      if(!(e instanceof Error&&'status' in e&&e.status===503))throw e
    }
  }
  refresh(){this.act(()=>this.load())}
  private original=''
  get modified(){return this.original!==JSON.stringify(this.draft())}
  async cancel(){
    if(this.modified&&!await this.dialogs.confirm('当前未保存的网站设置和规则将丢失。','放弃网站修改？'))return
    this.draft.set(null);this.error.set('')
  }
  target(site:Site){
    return site.upstream||(site.port?'http://127.0.0.1:'+site.port:'')
  }
  @Output() files=new EventEmitter<string>()
  domains(d:Draft){return d.domain.toLowerCase().trim().split(/[\s，,]+/).filter(Boolean)}
  rootPath(d:Draft){
    return d.root??('/www/wwwroot/'+(this.domains(d)[0]||''))
  }
  choose(d:Draft,path:string){this.picking=false;d.root=path;d.adopt=true}
  edit(site?:Site,section:SiteSection='basic'){
    if(!site&&!this.info()?.nginx)return
    this.keyword='';this.log.set(null)
    this.section=section;this.picking=false;this.created.set(null)
    this.act(async()=>{
      let html='<!doctype html>\n<html lang="zh-CN">\n<meta charset="utf-8">\n<title>欢迎访问</title>\n<h1>网站已上线</h1>\n</html>'
      this.versions.set([])
      let external=false,rules:Rules={directives:'',paths:[]}
      if(site){
        const data=await this.api<{html:string;revision:string;rules?:Rules;external:boolean}>('/websites','POST',{domain:site.domain,action:'read'})
        if(data.revision!==site.revision)throw Error('网站有更新，请刷新')
        external=data.external;html=data.html;rules=data.rules??rules
      }
      const upstream=site?this.target(site):''
      rules.nginx??={}
      this.draft.set({html,rules,external,route:site?.route||'plain',domain:site?[site.domain,...site.aliases??[]].join('\n'):'',revision:site?.revision,site,welcome:true,adopt:!!site?.root,
        type:upstream?'proxy':site?.bundle?'folder':site&&!site.root?'html':'static',
        existingRoot:site?.root,root:site?.root,remark:site?.remark??'',upstream})
      this.original=JSON.stringify(this.draft())
    })
  }
  save(d:Draft){
    if(this.rulesPage&&d.site&&d.rules){
      const site=d.site,rules=d.rules
      this.act(async()=>{
        const names=new Set<string>()
        for(const p of rules.paths){
          if(!p.from.startsWith('/')||!p.to||names.has(p.from))throw Error('请填写完整且不重复的来源路径和目标地址')
          if(rules.paths.some(other=>other.from===p.to))throw Error('目标不能指向另一条规则的来源，请填写最终地址')
          names.add(p.from)
        }
        if(!await this.applyConfig({action:'rules',domain:site.domain,revision:site.revision,route:d.route,rules}))return
        this.draft.set(null);this.message.set(site.domain+' 的规则已保存，Nginx 配置检查通过。')
        await this.load()
      })
      return
    }
    if(!this.basicPage)return
    this.act(async()=>{
      const names=this.domains(d)
      const [domain,...aliases]=names
      if(!domain||names.length>20||names.some(n=>n.length>200||!/^(?:[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?\.)+[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?$/.test(n)))throw Error('请逐行填写有效域名，最多 20 个，不含协议、端口或路径')
      if(new Set(names).size!==names.length)throw Error('域名重复，请每个域名只填一次')
      if(d.site&&domain!==d.site.domain)throw Error('首行是主域名，不能修改。请在下方添加其他域名。')
      const protectedName=this.panelDomains.find(name=>names.includes(name))
      if(protectedName)throw Error(protectedName+' 已用于面板，请换一个网站域名')
      const proxy=d.type==='proxy'
      const upstream=d.upstream.trim()
      if(proxy&&!upstream)throw Error('请填写代理目标地址')
      const directory=d.type==='folder'?d.directory?.trim():''
      if(d.type==='folder'&&!directory)throw Error('请填写要发布的工作区目录')
      const root=this.rootPath(d).trim()
      if(d.type==='static'){
        const rel=root.slice('/www/wwwroot/'.length).split('/')
        if(!root.startsWith('/www/wwwroot/')||(!d.adopt&&rel.length!==1)||rel.some(s=>!/^[a-zA-Z0-9][a-zA-Z0-9_.-]{0,199}$/.test(s)))throw Error('请在 /www/wwwroot/ 下新建一级目录，或选择已有目录')
        if(d.adopt&&root!==d.existingRoot&&!await this.dialogs.confirm('将通过 '+domain+' 公开 '+root+' 中的内容。现有文件会保留，请确认目录内没有私密数据。','使用已有目录？',false))return
      }
      if(directory&&!await this.dialogs.confirm('将公开工作区「'+directory+'」的全部静态文件。请确认不含私密数据。'+(d.revision?'原站点内容将被替换，建议先备份。':''),'发布到 '+domain+'？',false))return
      if(d.type==='html'&&new TextEncoder().encode(d.html).length>49152)throw Error('静态首页最多 48 KiB')
      const issue=!!d.issue
      if(issue&&!await this.confirmIssue(names,true))return
      const saved=await this.applyConfig({action:d.revision?'update':'create',domain,aliases,revision:d.revision,route:d.route,
        remark:d.remark?.trim()??'',...(proxy?{upstream}:directory?{directory}:d.type==='static'?{root,adopt:!!d.adopt,welcome:d.welcome!==false}:{html:d.html})},!!d.revision)
      if(!saved)return
      this.draft.set(null);this.clearFilters();if(d.revision)this.message.set(domain+' 已保存，Nginx 将在几秒内生效')
      if(!d.revision)this.created.set(saved)
      if(issue){
        try{await this.queueCertificate(saved,'issue')}
        catch(e){this.error.set('网站已创建，证书未提交。'+(e instanceof Error?e.message:''))}
      }
      await this.load()
    })
  }
  backup(site:Site){
    this.act(async()=>{
      const task=await this.api<{task_id:number}>('/copies','POST',{action:'backup',domain:site.domain,background:true})
      this.draft.set(null)
      this.message.set(site.domain+' 已提交备份任务 #'+task.task_id+'，可离开页面，在任务中心查看结果。')
    })
  }
  async change(site:Site,action:'toggle'|'remove'){
    if(action==='remove' && site.certificate?.xray?.length){
      await this.dialogs.confirm('使用此证书的 Xray 节点有 '+site.certificate.xray.join('、')+'。请先更换节点证书并保留网站续期验证。','证书仍在使用',false)
      return
    }
    if(action==='remove' && !await this.dialogs.confirm(site.root?'将移除 '+site.domain+' 的网站配置，保留 '+site.root+' 及其中所有文件。':'确定移除 '+site.domain+' 的配置与全部已发布内容？此操作无法撤销。','移除网站'))return
    this.act(async()=>{
      this.created.set(null)
      const result=await this.applyConfig({action,domain:site.domain,revision:site.revision,enabled:!site.enabled},false)
      if(!result)return
      this.message.set(site.domain+(action==='remove'?' 已移除':site.enabled?' 已停用':' 已启用'))
      await this.load()
    })
  }
  forceHttps(site:Site,event:MatSlideToggleChange){
    const enabled=event.checked
    event.source.checked=site.force_https
    if(this.job()||this.modified||!site.tls)return
    this.act(async()=>{
      const saved=await this.applyConfig({action:'force_https',domain:site.domain,revision:site.revision,enabled},false)
      if(!saved)return
      const updated={...site,force_https:saved.force_https,revision:saved.revision}
      this.info.update(i=>i&&{...i,list:i.list.map(s=>s.domain===site.domain?updated:s)})
      const draft=this.draft()
      if(draft?.site===site){
        this.draft.set({...draft,site:updated,revision:updated.revision})
        this.original=JSON.stringify(this.draft())
      }
      this.message.set(site.domain+(updated.force_https?' 已开启强制 HTTPS':' 已关闭强制 HTTPS，证书继续生效'))
    })
  }
  private confirmIssue(names:string[],creating=false){
    return this.dialogs.confirm(
      '请确认 '+names.join('、')+' 已解析到本机。点击确认即同意 Let’s Encrypt 服务条款。若没有账户，Certbot 将使用无邮箱方式注册。内置防火墙会放行 TCP 80 和 443。签发后自动跳转到 HTTPS，切换共享 443 时节点会短暂重启。',
      creating?'创建网站并申请证书？':'申请网站证书？',false)
  }
  async certificate(host:Host,action:'issue'|'renew'){
    if(this.job()||this.busy())return
    if(this.draft()&&this.modified){this.error.set('请先保存或放弃网站修改，再操作证书。');return}
    if(action==='issue'&&!await this.confirmIssue([host.domain,...host.aliases??[]]))return
    this.act(async()=>{
      await this.queueCertificate(host,action)
      this.draft.set(null);this.created.set(null)
    })
  }
  private async queueCertificate(host:Host,action:string,eab?:{email:string;kid:string;hmac:string}){
    const r=await this.api<{task_id:number}>('/websites','POST',{action,domain:host.domain,revision:host.revision,
      ...(action==='issue'?{agree_tos:true,eab}:{})})
    this.watch(r.task_id)
  }
  private async watch(id:number){
    if(this.disposed)return
    this.job.set(id)
    try{
      const task=await this.feed.wait(id,this.lifetime.signal)
      if(this.disposed)return
      this.job.set(null)
      if(task.stage==='done')this.message.set(task.detail)
      else this.error.set(task.detail)
      await this.load()
      const created=this.created()
      if(created)this.created.set(this.info()?.list.find(s=>s.domain===created.domain)??null)
    }catch(e){
      this.job.set(null);this.error.set((e as Error).message)
    }
  }
}
