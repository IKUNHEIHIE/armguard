import {Component,Input,OnInit,computed,inject,signal} from '@angular/core'
import {FormsModule} from '@angular/forms'
import {MatButtonModule} from '@angular/material/button'
import {MatCheckboxModule} from '@angular/material/checkbox'
import {MatFormFieldModule} from '@angular/material/form-field'
import {MatInputModule} from '@angular/material/input'
import {MatPaginatorModule,PageEvent} from '@angular/material/paginator'
import {MatProgressBarModule} from '@angular/material/progress-bar'
import {MatSlideToggleChange,MatSlideToggleModule} from '@angular/material/slide-toggle'
import {DialogIcon,Dialogs,PanelDialog} from './dialogs'
import {EmptyState} from './empty-state'
import {panelPagination} from './pagination'

interface PortRule{
  id:string;protocol:'tcp'|'udp'|'tcp/udp';ports:string;source:string
  strategy:'allow'|'deny';direction:'in'|'out';remark:string;created_at:number
}
interface ForwardRule{
  id:string;protocol:'tcp'|'udp'|'tcp/udp';src_port:number;dst_ip:string;dst_port:number
  remark:string;created_at:number
}
interface FirewallStatus{
  installed:boolean;enabled:boolean;block_ping:boolean;ssh_port:number;panel_ports?:number[]
  rules:PortRule[];forwards:ForwardRule[]
}
interface DayCounts{success:number;failed:number}
interface Fail2banStatus{
  installed:boolean;running:boolean;maxretry:number;findtime:number;bantime:number
  ignoreip:string;currently_banned:number;total_banned:number;banned_ips:string[]
}
interface SshOverview{
  unit:string;running:boolean;enabled:boolean;port:number
  password_auth:boolean;pubkey_auth:boolean;permit_root:'yes'|'prohibit-password'|'no'
  has_root_key:boolean
  stats:{today:DayCounts;yesterday:DayCounts;week:DayCounts}
  fail2ban:Fail2banStatus
}
interface SshAccount{name:string;uid:number;home:string;shell:string;locked:boolean;keys_count:number}
interface AuthKey{line:number;kind:string;preview:string;comment:string;raw:string}
interface SshLogRow{time:string;status:'success'|'failed';user:string;ip:string;port:string;method:string}

interface RuleForm{
  id:string;protocol:'tcp'|'udp'|'tcp/udp';ports:string
  sourceMode:'all'|'custom';sourceIp:string
  strategy:'allow'|'deny';direction:'in'|'out';remark:string
}
interface ForwardForm{
  id:string;protocol:'tcp'|'udp'|'tcp/udp';src_port:string;dst_ip:string;dst_port:string;remark:string
}

@Component({
  selector:'ag-host-security',standalone:true,
  imports:[
    FormsModule,DialogIcon,EmptyState,PanelDialog,
    MatButtonModule,MatCheckboxModule,MatFormFieldModule,MatInputModule,
    MatPaginatorModule,MatProgressBarModule,MatSlideToggleModule
  ],
  providers:[panelPagination],
  templateUrl:'./host-security.html',
  styleUrl:'./host-security.scss'
})
export class HostSecurity implements OnInit{
  @Input({required:true}) api!:<T>(path:string,method?:string,body?:unknown)=>Promise<T>
  private dialogs=inject(Dialogs)

  readonly section=signal<'firewall'|'ssh'>('firewall')
  readonly fwTab=signal<'rules'|'forwards'>('rules')
  readonly sshTab=signal<'basic'|'accounts'|'logs'>('basic')
  readonly busy=signal(false)
  readonly error=signal('')
  readonly notice=signal('')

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
    return list.filter(f=>(f.src_port+' '+f.dst_ip+' '+f.dst_port+' '+f.protocol+' '+f.remark).toLowerCase().includes(q))
  })

  // SSH state
  readonly ssh=signal<SshOverview|null>(null)
  sshPortInput=''
  rootPolicy:'yes'|'prohibit-password'|'no'='prohibit-password'
  rootPassword=''
  revealRootPwd=false

  // Root key modal
  readonly rootKeyModal=signal<{has_private:boolean;public_key:string|null;private_key?:string;authorized_count?:number}|null>(null)

  // Fail2ban modals
  readonly f2bConfigModal=signal<{maxretry:number;findtime:number;bantime:number;ignoreip:string}|null>(null)
  readonly f2bLogsModal=signal<{status:Fail2banStatus;logs:string}|null>(null)

  // SSH accounts
  readonly accounts=signal<SshAccount[]>([])
  readonly accountKeysModal=signal<{user:string;keys:AuthKey[];draft:string}|null>(null)
  readonly accountPwdModal=signal<{user:string;password:string;reveal:boolean}|null>(null)

  // SSH login logs
  readonly logs=signal<SshLogRow[]>([])
  readonly logStatus=signal<'all'|'success'|'failed'>('all')
  readonly logDays=signal<number>(7)
  logQuery=''
  logPage=0
  logPageSize=15

  readonly pagedLogs=computed(()=>{
    const all=this.logs()
    const start=this.logPage*this.logPageSize
    return all.slice(start,start+this.logPageSize)
  })

  ngOnInit(){void this.loadFirewall()}

  private admin<T>(op:'security_fw'|'security_ssh',name:string,target='',content?:string){
    const body:Record<string,unknown>={op,name,target}
    if(content!==undefined)body['content']=content
    return this.api<T>('/admin','POST',body)
  }

  private async run(fn:()=>Promise<void>,okMsg=''){
    if(this.busy())return
    this.busy.set(true);this.error.set('');this.notice.set('')
    try{
      await fn()
      if(okMsg)this.notice.set(okMsg)
    }catch(e){
      this.error.set(e instanceof Error?e.message:'操作失败')
    }finally{
      this.busy.set(false)
    }
  }

  switchSection(next:'firewall'|'ssh'){
    this.section.set(next);this.error.set('');this.notice.set('')
    if(next==='firewall'&&!this.fw())void this.loadFirewall()
    if(next==='ssh'&&!this.ssh())void this.loadSsh()
  }

  switchSshTab(next:'basic'|'accounts'|'logs'){
    this.sshTab.set(next);this.error.set('');this.notice.set('')
    if(next==='accounts')void this.loadAccounts()
    if(next==='logs')void this.loadLogs()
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
      :'关闭系统防火墙后，将清空 ArmGuard 管理的入站过滤规则（不影响端口转发与 Docker 规则）。确认关闭？'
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
    },'已重新同步防火墙规则到内核')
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

  openForwardModal(fwd?:ForwardRule){
    this.error.set('')
    if(fwd){
      this.forwardModal.set({
        id:fwd.id,protocol:fwd.protocol,src_port:String(fwd.src_port),
        dst_ip:fwd.dst_ip==='127.0.0.1'?'':fwd.dst_ip,dst_port:String(fwd.dst_port),remark:fwd.remark
      })
    }else{
      this.forwardModal.set({
        id:'',protocol:'tcp',src_port:'',dst_ip:'',dst_port:'',remark:''
      })
    }
  }

  saveForward(){
    const form=this.forwardModal()
    if(!form)return
    const src=Number(form.src_port),dst=Number(form.dst_port)
    if(!Number.isInteger(src)||src<1||src>65535||!Number.isInteger(dst)||dst<1||dst>65535){
      this.error.set('源端口和目标端口需为 1 至 65535 的整数');return
    }
    const payload=JSON.stringify({
      id:form.id,protocol:form.protocol,src_port:src,
      dst_ip:form.dst_ip.trim(),dst_port:dst,remark:form.remark.trim()
    })
    void this.run(async()=>{
      const data=await this.admin<FirewallStatus>('security_fw','forward_save','',payload)
      this.fw.set(data)
      this.forwardModal.set(null)
    },form.id?'端口转发规则已更新':'端口转发规则已添加并生效')
  }

  async deleteForward(fwd:ForwardRule){
    if(!await this.dialogs.confirm(`确认删除端口转发：${fwd.protocol.toUpperCase()} :${fwd.src_port} → ${fwd.dst_ip}:${fwd.dst_port}？`,'删除端口转发'))return
    await this.run(async()=>{
      const data=await this.admin<FirewallStatus>('security_fw','forward_delete',fwd.id)
      this.fw.set(data)
    },'端口转发规则已删除')
  }

  // ---- SSH actions ----
  private applySsh(data:SshOverview){
    this.ssh.set(data)
    this.sshPortInput=String(data.port)
    this.rootPolicy=data.permit_root
  }

  async loadSsh(){
    await this.run(async()=>{
      const data=await this.admin<SshOverview>('security_ssh','read')
      this.applySsh(data)
    })
  }

  statBar(row:DayCounts){
    const total=row.success+row.failed
    if(!total)return {ok:0,fail:0}
    return {ok:Math.round(row.success*100/total),fail:Math.round(row.failed*100/total)}
  }

  async toggleSshService(ev:MatSlideToggleChange){
    const enable=ev.checked
    const prev=!!this.ssh()?.running
    if(!enable){
      if(!await this.dialogs.confirm('停止 SSH 服务后，新的 SSH 远程连接将无法建立（可通过面板终端或此处重新开启）。确认停止？','停止 SSH 服务')){
        ev.source.checked=prev;return
      }
    }
    await this.run(async()=>{
      const data=await this.admin<SshOverview>('security_ssh','service',enable?'start':'stop')
      this.applySsh(data)
    },enable?'SSH 服务已启动':'SSH 服务已停止')
    ev.source.checked=!!this.ssh()?.running
  }

  restartSshService(){
    void this.run(async()=>{
      const data=await this.admin<SshOverview>('security_ssh','service','restart')
      this.applySsh(data)
    },'SSH 服务已重启')
  }

  async updateSshToggle(field:'password_auth'|'pubkey_auth',ev:MatSlideToggleChange){
    const value=ev.checked
    const cur=this.ssh()
    if(!cur)return
    const prev=cur[field]
    if(field==='password_auth'&&!value&&!cur.pubkey_auth){
      ev.source.checked=prev;this.error.set('密码登录与密钥登录不能同时关闭，请先开启密钥登录');return
    }
    if(field==='pubkey_auth'&&!value&&!cur.password_auth){
      ev.source.checked=prev;this.error.set('密码登录与密钥登录不能同时关闭，请先开启密码登录');return
    }
    if(!value){
      const name=field==='password_auth'?'SSH 密码登录':'SSH 密钥登录'
      if(!await this.dialogs.confirm(`关闭${name}前，请确认您已保留另一种可用的登录方式。确认保存？`,'修改 SSH 认证方式')){
        ev.source.checked=prev;return
      }
    }
    await this.run(async()=>{
      const data=await this.admin<SshOverview>('security_ssh','config','',JSON.stringify({[field]:value}))
      this.applySsh(data)
    },'SSH 认证配置已保存并生效')
    ev.source.checked=!!this.ssh()?.[field]
  }

  randomSshPort(){
    this.sshPortInput=String(Math.floor(20000+Math.random()*35000))
  }

  async saveSshPort(){
    const port=Number(this.sshPortInput)
    if(!Number.isInteger(port)||port<1||port>65535){
      this.error.set('SSH 端口需为 1 至 65535 的整数');return
    }
    if(port!==this.ssh()?.port){
      if(!await this.dialogs.confirm(`确认将 SSH 端口修改为 ${port}？系统会自动在防火墙与 Fail2ban 中放行新端口；若使用云服务器，请同时在云安全组放行端口 ${port}。`,'修改 SSH 端口'))return
    }
    await this.run(async()=>{
      const data=await this.admin<SshOverview>('security_ssh','config','',JSON.stringify({port}))
      this.applySsh(data)
    },`SSH 端口已更新为 ${port}`)
  }

  async saveRootPolicy(){
    const label={yes:'允许密码和密钥登录','prohibit-password':'仅允许密钥登录',no:'禁止 Root 登录'}[this.rootPolicy]
    if(!await this.dialogs.confirm(`确认将 Root 登录策略修改为「${label}」并立即重载 SSH？`,'修改 Root 登录策略'))return
    await this.run(async()=>{
      const data=await this.admin<SshOverview>('security_ssh','config','',JSON.stringify({permit_root:this.rootPolicy}))
      this.applySsh(data)
    },'Root 登录策略已生效')
  }

  passwordStrength(pwd:string):{level:'empty'|'weak'|'medium'|'strong';text:string}{
    if(!pwd)return {level:'empty',text:'修改密码会进行弱密码检测'}
    if(pwd.length<8)return {level:'weak',text:'密码过短：至少需要 8 位字符'}
    let score=0
    if(/[a-z]/.test(pwd))score++
    if(/[A-Z]/.test(pwd))score++
    if(/\d/.test(pwd))score++
    if(/[^A-Za-z0-9]/.test(pwd))score++
    if(pwd.length>=12)score++
    if(score<=2)return {level:'weak',text:'弱密码：建议至少 12 位，包含大小写字母、数字和符号'}
    if(score<=3)return {level:'medium',text:'中等强度：可增加长度或特殊符号进一步加固'}
    return {level:'strong',text:'强密码：符合服务器安全复杂度建议'}
  }

  generateStrongPassword(){
    const chars='ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz23456789!@#$%^&*_+-='
    const buf=new Uint32Array(16)
    crypto.getRandomValues(buf)
    return Array.from(buf,v=>chars[v%chars.length]).join('')
  }

  fillRootPassword(){
    this.rootPassword=this.generateStrongPassword()
    this.revealRootPwd=true
  }

  async resetRootPassword(){
    if(this.rootPassword.length<8){
      this.error.set('Root 密码长度不能少于 8 位');return
    }
    const strength=this.passwordStrength(this.rootPassword)
    const msg=strength.level==='weak'
      ?'当前输入的密码为弱密码，存在暴力破解风险。确定仍要重置 Root 密码吗？'
      :'确认重置系统 root 账号密码？请妥善记录新密码。'
    if(!await this.dialogs.confirm(msg,'重置 Root 密码'))return
    await this.run(async()=>{
      await this.admin('security_ssh','root_password','',this.rootPassword)
      this.rootPassword=''
      this.revealRootPwd=false
    },'Root 系统密码已重置')
  }

  openRootKeyModal(){
    void this.run(async()=>{
      const data=await this.admin<{has_private:boolean;public_key:string|null;authorized_count:number}>('security_ssh','root_key_read')
      this.rootKeyModal.set(data)
    })
  }

  async generateRootKey(){
    const has=this.rootKeyModal()?.has_private
    if(has&&!await this.dialogs.confirm('重新生成会覆盖 /root/.ssh/id_ed25519 并追加新公钥到 authorized_keys，确认继续？','重新生成 Root 密钥'))return
    await this.run(async()=>{
      const data=await this.admin<{has_private:boolean;public_key:string;private_key:string}>('security_ssh','root_key_gen')
      this.rootKeyModal.set(data)
      this.ssh.update(s=>s?{...s,has_root_key:true}:s)
    },'已生成新的 Root Ed25519 密钥对并写入 authorized_keys')
  }

  downloadRootKey(){
    void this.run(async()=>{
      const data=await this.admin<{filename:string;private_key:string}>('security_ssh','root_key_download')
      const blob=new Blob([data.private_key],{type:'text/plain;charset=utf-8'})
      const a=document.createElement('a')
      a.href=URL.createObjectURL(blob);a.download=data.filename;a.click()
      setTimeout(()=>URL.revokeObjectURL(a.href),15000)
    },'已下载 Root 私钥文件')
  }

  copyText(text:string,label='内容'){
    void navigator.clipboard?.writeText(text).then(()=>this.notice.set(`已复制${label}`)).catch(()=>{})
  }

  // ---- Fail2ban ----
  toggleFail2ban(enable:boolean){
    const cur=this.ssh()?.fail2ban
    if(enable&&cur&&!cur.installed){
      this.installFail2ban();return
    }
    void this.run(async()=>{
      const data=await this.admin<SshOverview>('security_ssh','f2b_toggle',enable?'on':'off')
      this.applySsh(data)
    },enable?'SSH 安全防护（Fail2ban）已启用':'SSH 安全防护（Fail2ban）已停用')
  }

  installFail2ban(){
    void this.run(async()=>{
      const data=await this.admin<SshOverview>('security_ssh','f2b_install')
      this.applySsh(data)
    },'Fail2ban 安装完成并已启用 SSH 防爆破保护')
  }

  openF2bConfig(){
    const f=this.ssh()?.fail2ban
    if(!f)return
    this.error.set('')
    this.f2bConfigModal.set({maxretry:f.maxretry,findtime:f.findtime,bantime:f.bantime,ignoreip:f.ignoreip})
  }

  saveF2bConfig(){
    const cfg=this.f2bConfigModal()
    if(!cfg)return
    void this.run(async()=>{
      const data=await this.admin<SshOverview>('security_ssh','f2b_config','',JSON.stringify({
        maxretry:Number(cfg.maxretry),findtime:Number(cfg.findtime),bantime:Number(cfg.bantime),ignoreip:cfg.ignoreip
      }))
      this.applySsh(data)
      this.f2bConfigModal.set(null)
    },'Fail2ban 防护参数已保存并生效')
  }

  openF2bLogs(){
    void this.run(async()=>{
      const data=await this.admin<{status:Fail2banStatus;logs:string}>('security_ssh','f2b_logs')
      this.f2bLogsModal.set(data)
    })
  }

  unbanIp(ip:string){
    void this.run(async()=>{
      const data=await this.admin<{status:Fail2banStatus;logs:string}>('security_ssh','f2b_unban',ip)
      this.f2bLogsModal.set(data)
      this.ssh.update(s=>s?{...s,fail2ban:data.status}:s)
    },`已解封 IP：${ip}`)
  }

  // ---- SSH Accounts ----
  async loadAccounts(){
    await this.run(async()=>{
      const data=await this.admin<{list:SshAccount[]}>('security_ssh','accounts')
      this.accounts.set(data.list)
    })
  }

  openAccountKeys(user:string){
    void this.run(async()=>{
      const data=await this.admin<{user:string;keys:AuthKey[]}>('security_ssh','account_keys_read',user)
      this.accountKeysModal.set({user:data.user,keys:data.keys,draft:''})
    })
  }

  addAccountKey(){
    const modal=this.accountKeysModal()
    if(!modal||!modal.draft.trim())return
    void this.run(async()=>{
      const data=await this.admin<{user:string;keys:AuthKey[]}>('security_ssh','account_keys_add',modal.user,modal.draft.trim())
      this.accountKeysModal.set({user:data.user,keys:data.keys,draft:''})
      this.accounts.update(list=>list.map(a=>a.name===data.user?{...a,keys_count:data.keys.length}:a))
    },`已为 ${modal.user} 添加 SSH 公钥`)
  }

  async removeAccountKey(key:AuthKey){
    const modal=this.accountKeysModal()
    if(!modal)return
    if(!await this.dialogs.confirm(`确认从账号 ${modal.user} 的 authorized_keys 中移除该公钥？`,'删除 SSH 公钥'))return
    await this.run(async()=>{
      const data=await this.admin<{user:string;keys:AuthKey[]}>('security_ssh','account_keys_remove',modal.user,key.raw)
      this.accountKeysModal.set({user:data.user,keys:data.keys,draft:modal.draft})
      this.accounts.update(list=>list.map(a=>a.name===data.user?{...a,keys_count:data.keys.length}:a))
    },'已移除 SSH 公钥')
  }

  openAccountPwd(user:string){
    this.error.set('')
    this.accountPwdModal.set({user,password:'',reveal:false})
  }

  saveAccountPwd(){
    const modal=this.accountPwdModal()
    if(!modal||modal.password.length<8){
      this.error.set('密码长度至少为 8 位');return
    }
    void this.run(async()=>{
      await this.admin('security_ssh','account_password',modal.user,modal.password)
      this.accountPwdModal.set(null)
    },`账号 ${modal.user} 密码已重置`)
  }

  async toggleLockAccount(acc:SshAccount){
    const lock=!acc.locked
    if(!await this.dialogs.confirm(`确认${lock?'锁定':'解锁'}系统账号 ${acc.name}？`,lock?'锁定账号':'解锁账号'))return
    await this.run(async()=>{
      const data=await this.admin<{list:SshAccount[]}>('security_ssh','account_lock',acc.name,lock?'lock':'unlock')
      this.accounts.set(data.list)
    },lock?`账号 ${acc.name} 已锁定`:`账号 ${acc.name} 已解锁`)
  }

  // ---- SSH Login Logs ----
  async loadLogs(){
    await this.run(async()=>{
      const payload=JSON.stringify({status:this.logStatus(),days:this.logDays(),query:this.logQuery.trim()})
      const data=await this.admin<{list:SshLogRow[]}>('security_ssh','logs','',payload)
      this.logs.set(data.list)
      this.logPage=0
    })
  }

  setLogStatus(status:'all'|'success'|'failed'){
    this.logStatus.set(status);void this.loadLogs()
  }

  setLogDays(days:number){
    this.logDays.set(days);void this.loadLogs()
  }

  changeLogPage(e:PageEvent){
    this.logPage=e.pageIndex;this.logPageSize=e.pageSize
  }

  async blockIpFromLog(ip:string){
    if(!await this.dialogs.confirm(`确认在系统防火墙中添加入站拒绝规则，拉黑来源 IP「${ip}」的所有连接？`,'拉黑异常 IP'))return
    await this.run(async()=>{
      const payload=JSON.stringify({
        id:'',protocol:'tcp/udp',ports:'all',source:ip,strategy:'deny',direction:'in',
        remark:'SSH 登录日志拉黑'
      })
      const data=await this.admin<FirewallStatus>('security_fw','rule_save','',payload)
      this.fw.set(data)
    },`已将 ${ip} 加入防火墙黑名单${this.fw()?.enabled?'并立即生效':'（开启防火墙后生效）'}`)
  }
}
