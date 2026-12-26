import {Component, Input, Output, EventEmitter, OnInit, inject, signal} from '@angular/core'
import {FormsModule} from '@angular/forms'
import {MatButtonModule} from '@angular/material/button'
import {MatCardModule} from '@angular/material/card'
import {MatFormFieldModule} from '@angular/material/form-field'
import {MatInputModule} from '@angular/material/input'
import {MatMenuModule} from '@angular/material/menu'
import {MatCheckboxModule} from '@angular/material/checkbox'
import {MatSelectModule} from '@angular/material/select'
import {Feedback} from '../feedback'
import {Dialogs,PanelDialog} from '../dialogs'

interface Service {reason?:string;unit:string;active:boolean;managed:boolean;supported:boolean;version:string;count:number}
interface Inventory {enabled:boolean;instances:Service[];arch:string;external:boolean;more:boolean}
interface Row {bound:boolean|null;id:string;name:string;port:number;publicPort?:number;host?:string;network:string;security:string;protocol:string;disabled:boolean;devices:string[];cert?:string;expiry?:string}
interface Instance extends Service {
  address?:string;checked:boolean;
  boot:boolean;owned:boolean;user:string;binary:string;files:string[];nodes:Row[];port:number|null
  previousBinary?:string;revision:string;restore:string[];pinned:boolean;external:boolean;renewError:boolean
}
interface Release {version:string;date:string;preview:boolean;size:number}
interface Certificate {id:string;expires:string;fingerprint:string;pem?:string}
interface CertList {certs:Certificate[];certbot:boolean;webroot:boolean}
interface Target {name:string;ms:number}
interface Event {time:number;message:string;level:string}
type Payload=Record<string,unknown>
type Api=<T>(url:string,method?:string,body?:unknown)=>Promise<T>
function empty(){
 return {id:'',name:'',host:'',port:443 as number|null,publicPort:null as number|null,security:'reality',sni:'',
  listen:'0.0.0.0',dest:'',destPort:443,vision:true,uuid:'',sid:'',rotate:false,clone:false,cert:'',alpn:''}
}

@Component({
 selector:'ag-xray',standalone:true,templateUrl:'./manager.html',styleUrl:'./manager.scss',
 imports:[FormsModule,MatCardModule,MatButtonModule,MatMenuModule,MatCheckboxModule,MatInputModule,MatSelectModule,MatFormFieldModule,PanelDialog,Feedback]
})
export class XrayManager implements OnInit {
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
 tabs=['节点管理','内核管理','高级设置']
 tab=0
 versions:Release[]=[]
 page=1
 more=false
 version=''
 preview=false
 logs:Event[]=[]
 slot=''
 labels:Record<string,string>={version:'上次切换内核前',previous:'上次修改前',initial:'首次接管时',backup:'手动备份'}
 draft=empty()
 raw=''
 custom=false
 onlyRaw=false
 creating=false
 private original=empty()
 private initialJson:Payload={}
 candidates=''
 targets:Target[]=[]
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
 ngOnInit(){void this.refresh()}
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
  if(this.open())await this.focus(this.current()?.unit)
 })}
 private async focus(unit?:string){
  const list=this.inventory()?.instances??[]
  const pick=list.find(x=>x.unit===unit)??(list.length===1?list[0]:undefined)
  this.current.set(null);this.logs=[];this.tab=0
  if(pick?.supported){
    const i=await this.api<Instance>('/admin','POST',{op:'xray',name:'inspect',target:pick.unit})
    this.current.set(i);this.slot=i.restore[0]||''
  }else if(!list.length&&!this.inventory()?.external){this.tab=1;await this.fetch(1)}
 }
 enter(){return this.task(async()=>{
  await this.scan(!this.inventory()?.enabled)
  this.open.set(true);this.expanded.emit(true)
  await this.focus()
 })}
 leave(){
  this.current.set(null);this.open.set(false);this.expanded.emit(false);this.notice.set('');void this.refresh()
 }
 choose(unit:string){void this.task(()=>this.focus(unit))}
 private async fetch(page:number){
   const r=await this.call<{versions:Release[];more:boolean}>('releases',{page})
   this.versions=r.versions;this.more=r.more;this.page=page;this.pickVersion()
 }
 get choices(){return this.versions.filter(v=>!v.preview||this.preview)}
 pickVersion(){this.version=this.choices[0]?.version||''}
 check(page=1){return this.task(()=>this.fetch(page))}
 async install(){
   if(!this.version)return
   const msg=this.current()?'将保留原内核和配置快照，通过专属 systemd 配置切换版本。运行中的连接会短暂中断。':'将安装官方 Linux 内核和独立服务。创建首个节点前不会启动。'
   if(!await this.dialogs.confirm(msg,'安装 '+this.version+'？',!!this.current()))return
   await this.run('install',{version:this.version,preview:this.preview,migrate:true},'已安装 '+this.version)
 }
 async run(action:string,data:Payload={},message='设置已保存',confirm=''){
  if(confirm&&!await this.dialogs.confirm(confirm))return
  await this.task(async()=>{
    const result=await this.call<Instance>(action,data)
    this.current.set(result.unit?result:null)
    await this.scan()
    if(!result.unit)await this.focus()
    else {this.slot=result.restore[0]||'';if(['adopt','install'].includes(action))this.tab=0}
    if(this.selected)this.selected=result.nodes?.find(n=>n.id===this.selected?.id)
    this.notice.set(message)
  })
 }
 history(){return this.task(async()=>{this.logs=await this.call<Event[]>('logs');if(!this.logs.length)this.notice.set('暂无日志')})}
 close(){
  this.modal.set('');this.error.set('');this.notice.set('')
  this.raw=this.link=this.qr=this.privateKey=this.pem=this.deviceName=''
  this.draft=empty();this.original=empty();this.initialJson={};this.selected=undefined;this.certs=[];this.address=''
 }
 get endpoint(){
   const h=location.hostname.replace(/^\[|\]$/g,'')
   // Only a direct IP can be suggested without mistaking a CDN hostname for the origin.
   return h!=='127.0.0.1'&&h!=='::1'&&(/^[0-9.]+$/.test(h)||h.includes(':'))?h:(this.current()?.address||'')
 }
 async edit(row?:Row,clone=false){
  await this.task(async()=>{
   const i=this.current()!
   this.selected=row;this.targets=[];this.certs=[];this.custom=false;this.onlyRaw=false;this.raw=''
   this.certMode='existing';this.agree=false
   this.creating=!row||clone
   const d=this.draft={...empty(),port:i.port,host:this.endpoint,name:'节点 '+(i.nodes.length+1)}
   if(row){
    const result=await this.call<{inbound:Record<string,any>;meta:Record<string,any>}>('node',{id:row.id})
    const v=result.inbound,t=v.streamSettings??{},r=t.realitySettings??{},client=v.settings?.clients?.[0]??{}
    const dest=String(r.target||r.dest||'').split(':')
    this.initialJson=v;this.raw=JSON.stringify(v,null,2)
    this.onlyRaw=this.custom=row.protocol!=='vless'||!['reality','tls'].includes(row.security)||!['raw','tcp',''].includes(row.network||'')||!client.id
    Object.assign(d,{id:row.id,name:row.name+(clone?' 副本':''),clone,host:row.host||this.endpoint,
     port:clone?i.port:row.port,publicPort:clone?null:row.publicPort??null,listen:v.listen||'0.0.0.0',security:row.security||'custom',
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
 async detect(remember=false){
   const r=await this.call<{names:string[];results:Target[]}>('probe',{names:this.candidates.split(/[\s,]+/).filter(Boolean),remember,port:this.draft.port})
   this.candidates=r.names.join('\n');this.targets=r.results
   if(r.results.length)this.target(r.results[0].name)
   else this.notice.set('未找到合适的目标。可填写自有或获准使用的域名后重新检测，或手动指定。')
 }
 probe(){return this.task(()=>this.detect(true))}
 target(name:string){this.draft.dest=this.draft.sni=name;this.draft.destPort=443}
 protocol(value:string){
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
 async save(){
  const d=this.draft
  if(!this.custom&&d.security==='tls'&&this.certMode!=='existing'){this.error.set('请先完成证书操作或选择已有证书');return}
  if(!this.custom&&d.security==='tls'&&!d.cert&&(!d.id||this.selected?.cert||this.selected?.security!=='tls')){
    this.error.set('请先选择或生成匹配证书');return
  }
  const old=this.selected
  const changes:Partial<Record<keyof typeof d,string>>={name:'名称',host:'连接地址',port:'端口',listen:'监听地址',publicPort:'公网端口',dest:'目标',destPort:'目标端口',security:'协议',sni:'SNI',vision:'Vision',rotate:'密钥',sid:'Short ID',uuid:'首个设备 UUID',cert:'证书',alpn:'ALPN'}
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
   this.current.set(result);this.slot=result.restore[0];this.close()
   this.notice.set('节点已保存，可直接复制链接。外网连通性请使用客户端验证。')
  })
 }
 devicePanel(n:Row){this.selected=n;this.modal.set('devices');this.notice.set('');this.error.set('')}
 device(operation:string,k=0){
  const name=this.selected!.id
  void this.run('device',{id:name,operation,device:k,label:this.deviceName},'设备凭据已更新',operation==='add'?'新增设备将重启当前实例。':'原链接会立即失效，当前实例将重启。')
 }
 share(n:Row,device=0,qr=false,manual=false){
  this.selected=n;this.client=device
  if(!manual)this.address=n.host||this.endpoint
  return this.task(async()=>{
   this.link='';this.qr=''
   if(!this.address){this.modal.set('share');return}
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
 date(value:string|number){return new Date(value).toLocaleString()}
}
