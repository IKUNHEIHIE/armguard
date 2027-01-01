import {JobFeed} from '../job-feed'
import {PluginMenu} from './plugin-menu'
import {Component, Input, Output, EventEmitter, OnInit, inject, signal} from '@angular/core'
import {FormsModule} from '@angular/forms'
import {MatButtonModule} from '@angular/material/button'
import {MatCardModule} from '@angular/material/card'
import {MatFormFieldModule} from '@angular/material/form-field'
import {MatMenuModule} from '@angular/material/menu'
import {MatCheckboxModule} from '@angular/material/checkbox'
import {MatSelectModule} from '@angular/material/select'
import {Feedback} from '../feedback'
import {Dialogs,PanelDialog,DialogIcon} from '../dialogs'
import {XrayIcon} from './icon'

interface Service {reason?:string;unit:string;active:boolean;managed:boolean;supported:boolean;version:string;count:number;shared?:boolean}
interface Inventory {plugin_version?:string;enabled:boolean;instances:Service[];arch:string;external:boolean;more:boolean}
interface Row {bound:boolean|null;id:string;name:string;port:number;publicPort?:number;host?:string;network:string;security:string;protocol:string;disabled:boolean;devices:string[];cert?:string;expiry?:string;shared?:boolean;portMode?:string}
interface Instance extends Service {
  address?:string;checked:boolean;sharedReady?:boolean;
  boot:boolean;owned:boolean;user:string;binary:string;files:string[];nodes:Row[];port:number|null
  revision:string;pinned:boolean;external:boolean;renewError:boolean
}
interface Release {version:string;date:string;preview:boolean;size:number}
interface Certificate {id:string;expires:string;fingerprint:string;pem?:string}
interface CertList {certs:Certificate[];certbot:boolean;webroot:boolean}
interface Target {name:string;ms:number;source?:string}
interface Probe {
 names:string[];results:Target[];cached?:boolean;alternatePort?:number
 network?:{region?:string;ipv4?:string;ipv6?:string}
}
interface Event {time:number;message:string;level:string}
type Payload=Record<string,unknown>
type Api=<T>(url:string,method?:string,body?:unknown)=>Promise<T>
function empty(){
 return {id:'',name:'',host:'',portMode:'auto',port:443 as number|null,publicPort:null as number|null,security:'reality',sni:'',
  listen:'0.0.0.0',dest:'',destPort:443,vision:true,uuid:'',sid:'',rotate:false,clone:false,cert:'',alpn:''}
}

@Component({
 selector:'ag-xray',standalone:true,templateUrl:'./manager.html',styleUrl:'./manager.scss',
 imports:[PluginMenu,FormsModule,MatCardModule,MatButtonModule,MatMenuModule,MatCheckboxModule,MatSelectModule,MatFormFieldModule,PanelDialog,Feedback,DialogIcon,XrayIcon]
})
export class XrayManager implements OnInit {
 @Input({required:true}) feed!:JobFeed
 @Input({required:true}) api!:Api
 @Output() expanded=new EventEmitter<boolean>()
 private dialogs=inject(Dialogs)
 inventory=signal<Inventory|null>(null)
 current=signal<Instance|null>(null)
 open=signal(false)
 busy=signal(false)
 error=signal('')
 notice=signal('')
 modal=signal<'edit'|'share'|'devices'|''>('')
 readonly tabs=[
  {label:'节点管理',icon:'nodes'},
  {label:'服务与内核',icon:'tune'}
 ] as const
 tab=0
 query=''
 filter='all'
 releaseLoaded=false
 readingVersions=false
 probing=false
 picking:'link'|'qr'|null=null
 get rows(){
   const nodes=this.current()?.nodes??[],term=this.query.trim().toLowerCase()
   return nodes.filter(n=>(this.filter==='all'||(this.filter==='off')===n.disabled)&&
     (!term||[n.name,n.protocol,n.host,n.security,n.port,n.publicPort].some(v=>String(v??'').toLowerCase().includes(term))))
 }
 clearFilters(){this.query='';this.filter='all'}
 endpointText(n:Row){
   if(!n.host)return '未设置公网地址'
   const host=n.host.includes(':')&&!n.host.startsWith('[')?'['+n.host+']':n.host
   return host+':'+(n.publicPort||n.port)
 }
 get arch(){
   const cpu=this.inventory()?.arch
   return cpu==='x86_64'?'AMD64':cpu==='aarch64'?'ARM64':cpu
 }
 installed(version:string){
   return !!this.current()&&version.replace(/^v/,'')===this.current()?.version.replace(/^v/,'')
 }
 get intent(){
   if(!this.current())return '安装 Xray'
   return this.installed(this.version)?'重新安装':'切换版本'
 }
 versions:Release[]=[]
 page=1
 more=false
 version=''
 preview=false
 logs:Event[]=[]
 draft=empty()
 raw=''
 custom=false
 onlyRaw=false
 creating=false
 private original=empty()
 private initialJson:Payload={}
 candidates=''
 targets:Target[]=[]
 recommendation=''
 networkHint=''
 private autoTarget=''
 private probePort:number|null=null
 certs:Certificate[]=[]
 certMode='existing'
 pem=''
 privateKey=''
 agree=false
 certbot=false
 webroot=false
 selected?:Row
 deviceName=''
 link=''
 qr=''
 address=''
 client=0
 ngOnInit(){
  void this.task(async()=>{
   await this.scan()
   if(this.inventory()?.enabled)await this.show()
  })
 }
 private call<T>(name:string,data:Payload={},i:Instance|null=this.current()){
  return this.api<T>('/admin','POST',{op:'xray',name,target:i?.unit??'',revision:i?.revision,content:JSON.stringify(data)})
 }
 async task(work:()=>Promise<void>){
  if(this.busy())return
  this.busy.set(true);this.error.set('');this.notice.set('')
  try{await work()}catch(e){this.error.set((e as Error).message)}finally{this.busy.set(false)}
 }
 private async scan(enable=false){
  this.inventory.set(await this.call<Inventory>(enable?'enable':'status',{},null))
 }
 refresh(){return this.task(async()=>{
  await this.scan()
  if(this.open())await this.focus(this.current()?.unit,true)
 })}
 private async focus(unit?:string,refresh=false){
  const list=this.inventory()?.instances??[]
  const pick=list.find(x=>x.unit===unit&&x.supported)??list.find(x=>x.supported&&x.managed&&x.shared)??list.find(x=>x.supported&&x.managed)??list.find(x=>x.supported)
  const keep=refresh&&pick?.unit===unit&&pick?.managed
  if(!keep){
    this.clearFilters();this.tab=0;this.logs=[];this.current.set(null)
    this.versions=[];this.releaseLoaded=false;this.preview=false
  }
  if(pick?.supported){
    const i=await this.api<Instance>('/admin','POST',{op:'xray',name:'inspect',target:pick.unit})
    this.current.set(i)
    if(!i.managed)this.tab=0
  }else if(!list.length&&!this.inventory()?.external){
    this.tab=1
    if(!this.releaseLoaded||refresh)await this.fetch(1)
  }
 }
 get canRemovePlugin(){
  const inv=this.inventory()
  return !!inv&&!inv.more&&!inv.instances.some(i=>i.managed||i.shared)
 }
 pluginChanged(version:string){
  if(!version){
   this.inventory.set({enabled:false,instances:[],arch:'',external:false,more:false})
   this.current.set(null);this.open.set(false);this.expanded.emit(false)
   this.versions=[];this.releaseLoaded=false;this.preview=false
  }else{
   this.inventory.update(inv=>inv&&{...inv,plugin_version:version})
  }
 }
 private async show(){
  this.open.set(true);this.expanded.emit(true)
  await this.focus()
 }
 enter(){return this.task(async()=>{
  // A failed status request must never turn a retry into an installation.
  await this.scan(this.inventory()?.enabled===false)
  if(this.inventory()?.enabled)await this.show()
 })}
 leave(){
  this.current.set(null);this.open.set(false);this.expanded.emit(false);this.notice.set('')
  this.versions=[];this.releaseLoaded=false;this.preview=false;void this.refresh()
 }
 choose(unit:string){void this.task(()=>this.focus(unit))}
 switchTab(index:number){
   if(this.busy())return
   this.error.set('');this.notice.set('');this.tab=index
 }
 private async fetch(page:number){
   this.readingVersions=true
   try{
     const r=await this.call<{versions:Release[];more:boolean}>('releases',{page})
     this.versions=r.versions;this.more=r.more;this.page=page;this.pickVersion()
     this.releaseLoaded=true
   }finally{this.readingVersions=false}
 }
 get choices(){return this.versions.filter(v=>!v.preview||this.preview)}
 pickVersion(){this.version=this.choices[0]?.version||''}
 check(page=1){return this.task(()=>this.fetch(page))}
 async install(){
   if(!this.version||this.current()?.pinned||this.busy())return
   const msg=this.current()?'切换前会校验当前配置，切换失败会尝试自动回滚。运行中的连接会短暂中断。':'将安装官方 Linux 内核和独立服务。创建首个节点前不会启动。'
   if(!await this.dialogs.confirm(msg,this.intent+' '+this.version+'？',!!this.current()))return
   await this.run('install',{version:this.version,preview:this.preview,migrate:true},'已安装 '+this.version)
 }
 async run(action:string,data:Payload={},message='设置已保存',confirm=''){
  if(confirm&&!await this.dialogs.confirm(confirm))return
  await this.task(async()=>{
    const result=await this.call<Instance>(action,data)
    this.current.set(result.unit?result:null)
    await this.scan()
    if(!result.unit)await this.focus()
    else if(action==='install'&&!result.nodes.length)this.tab=0
    if(this.selected)this.selected=result.nodes?.find(n=>n.id===this.selected?.id)
    if(action==='device')this.deviceName=''
    if(action==='adopt'){this.tab=0;this.clearFilters()}
    this.notice.set(message)
  })
 }
 history(){return this.task(async()=>{this.logs=await this.call<Event[]>('logs');if(!this.logs.length)this.notice.set('暂无日志')})}
 close(){
  this.modal.set('');this.error.set('');this.notice.set('')
  this.raw=this.link=this.qr=this.privateKey=this.pem=this.deviceName=''
  this.draft=empty();this.original=empty();this.initialJson={};this.selected=undefined;this.certs=[];this.address='';this.picking=null
 }
 get endpoint(){
   const h=location.hostname.replace(/^\[|\]$/g,'')
   // Only a direct IP can be suggested without mistaking a CDN hostname for the origin.
   return h!=='127.0.0.1'&&h!=='::1'&&(/^[0-9.]+$/.test(h)||h.includes(':'))?h:(this.current()?.address||'')
 }
 async edit(row?:Row,clone=false){
  await this.task(async()=>{
   const i=this.current()!
   this.recommendation=this.networkHint=this.autoTarget='';this.probePort=null
   this.selected=row;this.targets=[];this.certs=[];this.custom=false;this.onlyRaw=false;this.raw=''
   this.certMode='existing';this.agree=false;this.candidates='';this.certbot=this.webroot=false
   this.creating=!row||clone
   const d=this.draft={...empty(),port:i.sharedReady?443:i.port,host:this.endpoint,name:'节点 '+(i.nodes.length+1)}
   if(row){
    const result=await this.call<{inbound:Record<string,any>;meta:Record<string,any>}>('node',{id:row.id})
    const v=result.inbound,t=v.streamSettings??{},r=t.realitySettings??{},client=v.settings?.clients?.[0]??{}
    const dest=String(r.target||r.dest||'').split(':')
    this.initialJson=v;this.raw=JSON.stringify(v,null,2)
    this.onlyRaw=this.custom=row.protocol!=='vless'||!['reality','tls'].includes(row.security)||!['raw','tcp',''].includes(row.network||'')||!client.id
    Object.assign(d,{id:row.id,name:row.name+(clone?' 副本':''),clone,host:row.host||this.endpoint,
     portMode:clone?'auto':row.shared?'shared':row.portMode||'auto',
     port:clone?i.port:row.shared?443:row.port,publicPort:clone||row.shared?null:row.publicPort??null,listen:row.shared?'0.0.0.0':v.listen||'0.0.0.0',security:row.security||'custom',
     vision:client.flow==='xtls-rprx-vision',uuid:clone?'':client.id,cert:row.cert||'',
     sni:r.serverNames?.[0]||result.meta?.sni||t.tlsSettings?.serverName||'',sid:clone?'':r.shortIds?.[0]||'',
     dest:dest[0],destPort:Number(dest[1]||443),alpn:(t.tlsSettings?.alpn||[]).join(',')})
   }
   this.original={...d}
   this.modal.set('edit')
   if(!row)await this.detect()
   if(!this.custom&&d.security==='tls'&&d.sni&&row?.cert)await this.loadCerts()
  })
 }
 async detect(remember=false,refresh=false){
   this.probing=true
   const d=this.draft,{dest,sni,port,portMode,destPort}=d
   const suggestPort=!this.selected&&portMode==='auto'&&port===443&&!dest&&!d.publicPort
   const inputs=this.candidates
   this.targets=[];this.networkHint=this.recommendation=''
   try{
     const names=remember?inputs.split(/[\s,]+/).filter(Boolean):[]
     const r=await this.call<Probe>('probe',{names,remember,port,refresh,suggestPort})
     if(d!==this.draft||this.custom||d.security!=='reality')return
     if(this.candidates===inputs)this.candidates=r.names.join('\n')
     const net=r.network
     if(net){
       const region=net.region&&new Intl.DisplayNames(['zh-CN'],{type:'region'}).of(net.region)
       this.networkHint=[region,net.ipv4&&'IPv4',net.ipv6&&'IPv6',r.cached&&'24 小时内的检测结果'].filter(Boolean).join(' · ')
       if(!d.host&&!this.selected&&!this.endpoint&&net.ipv4){
         d.host=net.ipv4
         this.networkHint+=' · 已填入出口 IP，请确认可从公网直连'
       }
     }
     if(d.port!==port||d.portMode!==portMode)return
     if(r.alternatePort){
       if(!suggestPort||d.dest||d.sni||d.publicPort||!r.results.length||destPort!==d.destPort)return
       d.port=r.alternatePort
       this.recommendation='网站仍使用 443，已为新节点建议端口 '+d.port+'。请确认防火墙和安全组已放行。'
     }
     this.probePort=d.port
     this.targets=r.results
     if(!r.results.length)return
     if(!dest&&!sni||dest===this.autoTarget&&sni===dest){
       if(dest===d.dest&&d.sni===sni&&d.destPort===443)this.target(r.results[0].name,true)
     }
   }finally{this.probing=false}
 }
 probe(remember=false){return this.task(()=>this.detect(remember,true))}
 get matches(){return this.draft.port===this.probePort?this.targets:[]}
 target(name:string,auto=false){
   this.autoTarget=auto?name:''
   this.draft.dest=this.draft.sni=name;this.draft.destPort=443
 }
 manualTarget(name:string){this.autoTarget='';this.draft.sni=name}
 protocol(value:string){
   if(this.draft.security===value)return
   this.draft.security=value;this.notice.set('');this.error.set('')
   this.draft.sni=value==='tls'?(this.original.security==='tls'&&this.original.sni||this.draft.host||(location.hostname.includes('.')&&location.hostname!=='127.0.0.1'?location.hostname:'')):this.draft.dest
   if(value==='tls'&&this.draft.sni)void this.certAction('certs')
 }
 get selectedCert(){return this.certs.find(c=>c.id===this.draft.cert)}
 async loadCerts(action='certs'){
   const request:Payload={domain:this.draft.sni}
   if(action==='import')Object.assign(request,{pem:this.pem,key:this.privateKey})
   if(action==='issue')request.agree=this.agree
   const r=await this.call<CertList>(action,request)
   this.certs=r.certs;this.certbot=r.certbot;this.webroot=r.webroot
   const kind=action==='issue'?'acme':action
   if(action==='certs'&&this.draft.cert&&!this.selectedCert){
     this.draft.cert='';this.certMode='existing'
     throw Error('原证书已不可用，请重新选择证书')
   }
   this.draft.cert=(action==='certs'?this.selectedCert:r.certs.find(c=>c.id===kind+'/'+this.draft.sni))?.id||r.certs[0]?.id||''
   this.certMode=r.certs.length?'existing':'self'
   this.privateKey=this.pem=''
   this.notice.set(r.certs.length?'已匹配证书':'未找到匹配证书，请申请、生成自签证书或导入。')
 }
 async installCertbot(){
  if(await this.dialogs.confirm('使用系统软件源安装 Certbot，不会安装 Nginx。','安装证书工具？',false)){
    await this.task(async()=>{await this.loadCerts('certbot');this.certMode='issue';this.notice.set('Certbot 已安装')})
  }
 }
 certAction(action:string){return this.task(()=>this.loadCerts(action))}
 get sharing(){
   return this.draft.portMode==='shared'||(this.draft.portMode==='auto'&&!this.custom&&this.draft.port===443&&this.current()?.sharedReady)
 }
 selectMode(mode:string){
   const d=this.draft
   d.portMode=mode
   if(mode==='shared'){d.port=443;d.publicPort=null}
   if(mode==='direct'&&d.port===443&&this.current()?.sharedReady){d.port=this.current()?.port||8443}
 }
 async save(){
  const d=this.draft
  if(!d.name.trim()||!d.host.trim()){this.error.set('请填写节点名称和客户端连接地址');return}
  if((!this.custom||d.clone)&&(!d.port||!Number.isInteger(d.port)||d.port<1||d.port>65535)){
    this.error.set('监听端口需要填写 1 至 65535 的整数');return
  }
  if(!this.custom&&d.security==='reality'&&!d.dest.trim()){this.error.set('请填写目标域名，或从候选域名中自动选择');return}
  if(!this.custom&&d.security==='tls'&&this.certMode!=='existing'){this.error.set('请先完成证书操作或选择已有证书');return}
  if(!this.custom&&d.security==='tls'&&!d.cert&&(!d.id||this.selected?.cert||this.selected?.security!=='tls')){
    this.error.set('请先选择或生成匹配证书');return
  }
  const old=this.selected
  const changes:Partial<Record<keyof typeof d,string>>={name:'名称',host:'连接地址',portMode:'端口模式',port:'端口',listen:'监听地址',publicPort:'公网端口',dest:'目标',destPort:'目标端口',security:'协议',sni:'SNI',vision:'Vision',rotate:'密钥',sid:'Short ID',uuid:'首个设备 UUID',cert:'证书',alpn:'ALPN'}
  const diff=old&&!d.clone?(Object.keys(changes) as (keyof typeof d)[]).filter(k=>d[k]!==this.original[k]).map(k=>changes[k]):[]
  let inbound:Payload|undefined
  if(this.custom){
    try{
      inbound=JSON.parse(this.raw)
      if(!inbound||typeof inbound!=='object'||Array.isArray(inbound))throw Error()
    }catch{this.error.set('请填写有效的单个入站 JSON 对象');return}
    const fields=['protocol','port','listen','settings','streamSettings','sniffing','allocate','tag']
    const changed=fields.filter(k=>JSON.stringify(inbound?.[k])!==JSON.stringify(this.initialJson[k]))
    diff.push(changed.length?'入站字段 '+changed.join('、'):'高级 JSON')
  }
  if(old&&!d.clone&&diff.length)diff.push('涉及 '+old.devices.length+' 台设备')
  if((!!old||this.current()?.active)&&!await this.dialogs.confirm((diff.length?'变更项为 '+diff.join('、')+'。':'')+(this.current()?.active?'应用配置可能重启当前实例，所有节点可能短暂断线。':'')+'变更连接参数后需要重新导入链接。','确认应用节点配置？',false))return
  await this.task(async()=>{
   const payload:Payload={...d}
   if(inbound)payload.inbound=inbound
   if(d.alpn||this.original.alpn)payload.alpn=d.alpn.split(',').map(v=>v.trim()).filter(Boolean)
   const result=await this.call<Instance>('save',payload)
   this.current.set(result);this.clearFilters();this.close()
   this.notice.set('节点已保存。请用客户端验证外网连接。')
  })
 }
 devicePanel(n:Row,pick:'link'|'qr'|null=null){
  this.selected=n;this.picking=pick;this.modal.set('devices');this.notice.set('');this.error.set('')
 }
 shareNode(n:Row,qr=false){
  if(n.devices.length>1)this.devicePanel(n,qr?'qr':'link')
  else void this.share(n,0,qr)
 }
 device(operation:string,k=0){
  const name=this.selected!.id
  void this.run('device',{id:name,operation,device:k,label:this.deviceName},'设备凭据已更新',operation==='add'?'新增设备将重启当前实例。':'原链接会立即失效，当前实例将重启。')
 }
 share(n:Row,device=0,qr=false,manual=false){
  this.selected=n;this.client=device
  if(!manual)this.address=n.host||this.endpoint
  return this.task(async()=>{
   this.link='';this.qr=''
   if(!this.address.trim()){this.picking=qr?'qr':'link';this.modal.set('share');return}
   const {link}=await this.call<{link:string}>('share',{id:n.id,device,host:this.address})
   if(!qr){
    try{await navigator.clipboard.writeText(link);this.close();this.notice.set('已复制节点链接，请妥善保管');return}catch{}
   }
   this.link=link;this.modal.set('share')
   if(qr){
    const canvas=document.createElement('canvas')
    await (await import('qrcode')).default.toCanvas(canvas,link,{margin:3,width:280})
    this.qr=canvas.toDataURL()
   }
  })
 }
 async copyVisible(){
  try{
   await navigator.clipboard.writeText(this.link)
   this.notice.set('链接已复制')
  }catch{this.notice.set('浏览器未允许自动复制，请选中下方链接手动复制。')}
 }
 date(value:string|number,short=false){
  const date=new Date(value)
  return short?date.toLocaleDateString():date.toLocaleString()
 }
}
