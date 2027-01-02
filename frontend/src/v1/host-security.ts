import {Component,Input,OnInit,ViewChild,computed,inject,signal} from '@angular/core'
import {FormsModule} from '@angular/forms'
import {MatButtonModule} from '@angular/material/button'
import {MatCheckboxModule} from '@angular/material/checkbox'
import {MatFormFieldModule} from '@angular/material/form-field'
import {MatInputModule} from '@angular/material/input'
import {Feedback,OperationState} from './feedback'
import {MatSlideToggleChange,MatSlideToggleModule} from '@angular/material/slide-toggle'
import {DialogIcon,Dialogs,PanelDialog} from './dialogs'
import {EmptyState} from './empty-state'

import {Network} from './network'
import {SshSettings} from './ssh-settings'
interface PortRule{
  id:string;protocol:'tcp'|'udp'|'tcp/udp';ports:string;source:string
  strategy:'allow'|'deny';direction:'in'|'out';remark:string;created_at:number
}
type Family='ipv4'|'ipv6'
interface ForwardRule{
  family?:Family
  id:string;protocol:'tcp'|'udp'|'tcp/udp';src_port:number;dst_ip:string;dst_port:number
  remark:string;created_at:number
}
interface FirewallStatus{
  installed:boolean;enabled:boolean;block_ping:boolean;ssh_port:number;panel_ports?:number[]
  rules:PortRule[];forwards:ForwardRule[];relay_running?:boolean|null
}
interface RuleForm{
  id:string;protocol:'tcp'|'udp'|'tcp/udp';ports:string
  sourceMode:'all'|'custom';sourceIp:string
  strategy:'allow'|'deny';direction:'in'|'out';remark:string
}
interface ForwardForm{
  family:Family
  id:string;protocol:'tcp'|'udp'|'tcp/udp';src_port:string;dst_ip:string;dst_port:string;remark:string
}

@Component({
  selector:'ag-host-security',standalone:true,
  imports:[
    FormsModule,DialogIcon,EmptyState,PanelDialog,
    MatButtonModule,MatCheckboxModule,MatFormFieldModule,MatInputModule,
    Network,SshSettings,Feedback,MatSlideToggleModule
  ],
  templateUrl:'./host-security.html',
  styleUrl:'./host-security.scss'
})
export class HostSecurity implements OnInit{
  @Input({required:true}) api!:<T>(path:string,method?:string,body?:unknown)=>Promise<T>
  private dialogs=inject(Dialogs)
  @ViewChild(SshSettings) sshSettings?:SshSettings
  @ViewChild(Network) network?:Network
  get switchingDisabled(){return this.busy()||!!this.network?.state.busy()||!!this.sshSettings?.busy()}

  private readonly state=new OperationState()
  readonly busy=this.state.busy
  readonly notice=this.state.notice
  readonly error=this.state.error
  private readonly run=this.state.run
  private admin<T>(op:'security_fw'|'security_ssh',name:string,target='',content?:string){
    const body:Record<string,unknown>={op,name,target}
    if(content!==undefined)body['content']=content
    return this.api<T>('/admin','POST',body)
  }

  readonly section=signal<'firewall'|'network'|'ssh'>('firewall')
  readonly fwTab=signal<'rules'|'forwards'>('rules')
  // Firewall state
  readonly fw=signal<FirewallStatus|null>(null)
  readonly ruleFilter=signal('')
  readonly forwardFilter=signal('')
  readonly selectedRules=signal<string[]>([])
  readonly ruleModal=signal<RuleForm|null>(null)
  readonly forwardModal=signal<ForwardForm|null>(null)

  readonly filteredRules=computed(()=>{
    const rules=this.fw()?.rules??[]
    const q=this.ruleFilter().trim().toLowerCase()
    if(!q)return rules
    return rules.filter(r=>
      (r.ports+' '+r.protocol+' '+r.source+' '+r.remark+' '+(r.strategy==='allow'?'放行':'拒绝')+' '+(r.direction==='in'?'入站':'出站'))
        .toLowerCase().includes(q)
    )
  })
  readonly allRulesSelected=computed(()=>{
    const list=this.filteredRules()
    const sel=this.selectedRules()
    return list.length>0&&list.every(r=>sel.includes(r.id))
  })
  readonly filteredForwards=computed(()=>{
    const list=this.fw()?.forwards??[]
    const q=this.forwardFilter().trim().toLowerCase()
    if(!q)return list
    return list.filter(f=>[f.src_port,f.dst_ip,f.dst_port,f.protocol,f.remark,this.direction(f),this.local(f)?'本机':'远程'].join(' ').toLowerCase().includes(q))
  })

  ngOnInit(){void this.loadFirewall()}

  switchSection(next:'firewall'|'network'|'ssh'){
    if(this.switchingDisabled || this.section()===next)return
    this.section.set(next)
    this.error.set('')
    this.notice.set('')
    if(next==='firewall')void this.loadFirewall()
  }

  selectTab(tab:'rules'|'forwards'){
    if(tab!==this.fwTab())this.selectedRules.set([])
    this.fwTab.set(tab)
  }

  // ---- Firewall actions ----
  async loadFirewall(){
    await this.run(async()=>{
      const data=await this.admin<FirewallStatus>('security_fw','read')
      this.fw.set(data)
      this.selectedRules.set([])
    })
  }

  installFirewall(){
    void this.run(async()=>{
      const data=await this.admin<FirewallStatus>('security_fw','install')
      this.fw.set(data)
    },'nftables 防火墙组件已安装就绪')
  }

  currentBrowserPort(){
    const p=Number(location.port)
    if(Number.isInteger(p)&&p>0&&p<=65535)return p
    return location.protocol==='https:'?443:80
  }

  protectedPorts(){
    const set=new Set<number>(this.fw()?.panel_ports??[])
    set.add(this.currentBrowserPort())
    return Array.from(set).sort((a,b)=>a-b)
  }

  async toggleFirewall(ev:MatSlideToggleChange){
    const enabled=ev.checked
    const prev=!!this.fw()?.enabled
    const sshPort=this.fw()?.ssh_port??22
    const clientPort=this.currentBrowserPort()
    const panelList=this.protectedPorts().join('、')
    const tip=enabled
      ?`开启系统防火墙后，默认拒绝未放行的入站连接。系统会自动放行当前 SSH 端口（${sshPort}）与面板访问端口（${panelList}），防止断开连接。确认开启？`
      :'关闭系统防火墙后，将清空 MintPanel 管理的入站过滤规则（不影响端口转发与 Docker 规则）。确认关闭？'
    if(!await this.dialogs.confirm(tip,enabled?'开启系统防火墙':'关闭系统防火墙')){
      ev.source.checked=prev;return
    }
    await this.run(async()=>{
      const payload=enabled?JSON.stringify({client_port:clientPort}):undefined
      const data=await this.admin<FirewallStatus>('security_fw','toggle',enabled?'on':'off',payload)
      this.fw.set(data)
    },enabled?'系统防火墙已开启并加载规则':'系统防火墙已关闭')
    ev.source.checked=!!this.fw()?.enabled
  }

  togglePing(block:boolean){
    void this.run(async()=>{
      const data=await this.admin<FirewallStatus>('security_fw','ping',block?'on':'off')
      this.fw.set(data)
    },block?'已开启禁 ping（丢弃 ICMP 回显请求）':'已允许 ping 响应')
  }

  syncFirewall(){
    void this.run(async()=>{
      const data=await this.admin<FirewallStatus>('security_fw','sync')
      this.fw.set(data)
    },'防火墙和转发规则已同步')
  }

  openRuleModal(rule?:PortRule){
    this.error.set('')
    if(rule){
      this.ruleModal.set({
        id:rule.id,protocol:rule.protocol,ports:rule.ports,
        sourceMode:rule.source==='all'?'all':'custom',
        sourceIp:rule.source==='all'?'':rule.source,
        strategy:rule.strategy,direction:rule.direction,remark:rule.remark
      })
    }else{
      this.ruleModal.set({
        id:'',protocol:'tcp',ports:'',sourceMode:'all',sourceIp:'',
        strategy:'allow',direction:'in',remark:''
      })
    }
  }

  saveRule(){
    const form=this.ruleModal()
    if(!form)return
    const source=form.sourceMode==='all'?'all':form.sourceIp.trim()
    if(form.sourceMode==='custom'&&!source){
      this.error.set('请填写指定来源 IP 或 CIDR 网段');return
    }
    const payload=JSON.stringify({
      id:form.id,protocol:form.protocol,ports:form.ports.trim(),
      source,strategy:form.strategy,direction:form.direction,remark:form.remark.trim()
    })
    void this.run(async()=>{
      const data=await this.admin<FirewallStatus>('security_fw','rule_save','',payload)
      this.fw.set(data)
      this.ruleModal.set(null)
    },form.id?'端口规则已更新':'端口规则已添加')
  }

  toggleSelectRule(id:string){
    this.selectedRules.update(list=>list.includes(id)?list.filter(x=>x!==id):[...list,id])
  }

  toggleSelectAllRules(checked:boolean){
    this.selectedRules.set(checked?this.filteredRules().map(r=>r.id):[])
  }

  async deleteRules(ids:string[]){
    if(!ids.length)return
    const f=this.fw()
    const critical=new Set<string>([String(f?.ssh_port??22),String(this.currentBrowserPort()),...(f?.panel_ports??[]).map(String)])
    const hitsCritical=!!f?.enabled&&(f.rules??[]).some(r=>ids.includes(r.id)&&r.direction==='in'&&r.strategy==='allow'&&r.ports.split(',').some(p=>critical.has(p)))
    const msg=hitsCritical
      ?`警告：所选规则包含当前 SSH 或面板访问端口，删除后可能导致无法连接面板或服务器！确认仍要删除这 ${ids.length} 条规则？`
      :`确认删除选中的 ${ids.length} 条端口规则？删除后若防火墙处于开启状态将立即生效。`
    if(!await this.dialogs.confirm(msg,'删除端口规则'))return
    await this.run(async()=>{
      const data=await this.admin<FirewallStatus>('security_fw','rule_delete','',JSON.stringify({ids}))
      this.fw.set(data)
      this.selectedRules.set([])
    },`已删除 ${ids.length} 条端口规则`)
  }

  targetIp(f:ForwardRule|ForwardForm){
    const ip=f.dst_ip.trim()
    return (ip.startsWith('[')&&ip.endsWith(']')?ip.slice(1,-1):ip)||(f.family==='ipv6'?'::1':'127.0.0.1')
  }

  direction(f:ForwardRule|ForwardForm){
    return (f.family==='ipv6'?'IPv6':'IPv4')+' → '+(this.targetIp(f).includes(':')?'IPv6':'IPv4')
  }

  local(f:ForwardRule|ForwardForm){
    return ['127.0.0.1','::1'].includes(this.targetIp(f))
  }

  destination(f:ForwardRule|ForwardForm){
    const ip=this.targetIp(f)
    return (ip.includes(':')?'['+ip+']':ip)+':'+(f.dst_port||'…')
  }

  openForwardModal(fwd?:ForwardRule){
    this.error.set('')
    if(fwd){
      this.forwardModal.set({
        id:fwd.id,family:fwd.family??'ipv4',protocol:fwd.protocol,src_port:String(fwd.src_port),
        dst_ip:fwd.dst_ip===(fwd.family==='ipv6'?'::1':'127.0.0.1')?'':fwd.dst_ip,
        dst_port:String(fwd.dst_port),remark:fwd.remark
      })
    }else{
      this.forwardModal.set({
        id:'',family:'ipv4',protocol:'tcp',src_port:'',dst_ip:'',dst_port:'',remark:''
      })
    }
  }

  saveForward(){
    const form=this.forwardModal()
    if(!form)return
    const src=Number(form.src_port),dst=Number(form.dst_port)
    if(!Number.isInteger(src)||src<1||src>65535||!Number.isInteger(dst)||dst<1||dst>65535){
      this.error.set('入口和目标端口需为 1 至 65535 的整数');return
    }
    const payload=JSON.stringify({
      id:form.id,family:form.family,protocol:form.protocol,src_port:src,
      dst_ip:form.dst_ip.trim(),dst_port:dst,remark:form.remark.trim()
    })
    void this.run(async()=>{
      const data=await this.admin<FirewallStatus>('security_fw','forward_save','',payload)
      this.fw.set(data)
      this.forwardModal.set(null)
    },form.id?'端口转发规则已更新':'端口转发规则已添加并生效')
  }

  async deleteForward(fwd:ForwardRule){
    if(!await this.dialogs.confirm(`确认删除 ${fwd.protocol.toUpperCase()} 转发规则「${fwd.family==='ipv6'?'IPv6':'IPv4'} :${fwd.src_port} → ${this.destination(fwd)}」？`,'删除端口转发'))return
    await this.run(async()=>{
      const data=await this.admin<FirewallStatus>('security_fw','forward_delete',fwd.id)
      this.fw.set(data)
    },'端口转发规则已删除')
  }
}
