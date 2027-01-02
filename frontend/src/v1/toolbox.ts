import {Feedback,OperationState} from './feedback'
import {Component,Input,OnInit,computed,inject,signal} from '@angular/core'
import {FormsModule} from '@angular/forms'
import {MatButtonModule} from '@angular/material/button'
import {MatFormFieldModule} from '@angular/material/form-field'
import {MatInputModule} from '@angular/material/input'
import {MatProgressBarModule} from '@angular/material/progress-bar'
import {MatSlideToggleModule} from '@angular/material/slide-toggle'
import {Dialogs} from './dialogs'
import {EmptyState} from './empty-state'

type Api=<T>(url:string,method?:string,body?:unknown)=>Promise<T>
export type ToolId='dns'|'swap'|'tz'|'passwd'|'ramdisk'|'hosts'|'mirror'

interface Overview{
  dns:string;dns_mode:string;swap_total_mb:number;swap_used_mb:number
  timezone:string;local_time:string;ramdisk_count:number;hosts_count:number
  mirror_preset:string;os_name:string
}
interface DnsData{mode:'resolved'|'resolv_conf';servers:string[];active:string[];custom:boolean}
interface DnsTest{ok:boolean;domain:string;ips:string[];elapsed_ms:number}
interface SwapDevice{path:string;kind:string;size_mb:number;used_mb:number;priority:number;managed:boolean}
interface SwapData{mem_total_mb:number;mem_avail_mb:number;swap_total_mb:number;swap_used_mb:number;disk_free_mb:number;swappiness:number|null;managed_path:string;managed_size_mb:number;devices:SwapDevice[]}
interface TzData{timezone:string;ntp:boolean;synced:boolean;local_time:string;timezones:string[]}
interface PasswdUser{name:string;uid:number;home:string;shell:string}
interface RamdiskItem{path:string;size_mb:number;used_mb:number;avail_mb:number;mounted:boolean;persist:boolean}
interface RamdiskData{mem_total_mb:number;mem_avail_mb:number;max_size_mb:number;list:RamdiskItem[]}
interface HostEntry{line:number;ip:string;hosts:string;comment:string}
interface HostsData{raw:string;revision:string;entries:HostEntry[];has_backup:boolean}
interface MirrorData{os_id:string;pretty_name:string;codename:string;arch:string;format:string;path:string;current_uris:string[];current_preset:string;has_backup:boolean;raw:string}

const MIRROR_LABELS:Record<string,string>={
  official:'官方源',aliyun:'阿里云',tencent:'腾讯云',tuna:'清华大学',ustc:'中科大',huawei:'华为云',custom:'自定义源'
}

@Component({
  selector:'ag-toolbox',standalone:true,
  imports:[Feedback,FormsModule,MatButtonModule,MatFormFieldModule,MatInputModule,MatProgressBarModule,MatSlideToggleModule,EmptyState],
  templateUrl:'./toolbox.html',styleUrl:'./toolbox.scss'
})
export class Toolbox implements OnInit{
  @Input({required:true}) api!:Api
  private dialogs=inject(Dialogs)

  readonly tools:{id:ToolId;label:string;desc:string;tone:string;icon:string}[]=[
    {id:'dns',label:'DNS 设置',desc:'域名解析与公共 DNS',tone:'blue',icon:'M12 2a10 10 0 1 0 0 20 10 10 0 0 0 0-20M2 12h20M12 2c3 3.5 4.5 7 4.5 10s-1.5 6.5-4.5 10c-3-3.5-4.5-7-4.5-10S9 5.5 12 2'},
    {id:'swap',label:'Swap / 虚拟内存',desc:'低内存主机防 OOM',tone:'green',icon:'M4 6h16v12H4zM8 10h2v4H8zM14 10h2v4h-2zM2 10h2M2 14h2M20 10h2M20 14h2'},
    {id:'tz',label:'时区设置',desc:'系统时区与 NTP 同步',tone:'amber',icon:'M12 2a10 10 0 1 0 0 20 10 10 0 0 0 0-20M12 6v6l4 2'},
    {id:'passwd',label:'系统密码',desc:'修改 Linux 登录密码',tone:'rose',icon:'M7 11V7a5 5 0 0 1 10 0v4M5 11h14v10H5zM12 15v2'},
    {id:'ramdisk',label:'内存盘',desc:'高速 tmpfs 内存挂载',tone:'violet',icon:'M3 7l9-4 9 4-9 4-9-4zM3 12l9 4 9-4M3 17l9 4 9-4'},
    {id:'hosts',label:'Hosts 映射',desc:'本地域名与 IP 绑定',tone:'teal',icon:'M4 5h16M4 10h16M4 15h10M4 20h10M17 15l3 3-3 3'},
    {id:'mirror',label:'镜像源',desc:'APT 软件源切换与测速',tone:'azure',icon:'M12 3v12m0 0l-4-4m4 4l4-4M4 17v2a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2v-2'},
  ]

  readonly groups=[
    {label:'网络设置',ids:['dns','hosts']},
    {label:'系统配置',ids:['tz','passwd']},
    {label:'存储与内存',ids:['swap','ramdisk']},
    {label:'软件源管理',ids:['mirror']}
  ].map(group=>({label:group.label,items:this.tools.filter(t=>group.ids.includes(t.id))}))
  active=signal<ToolId>('dns')
  overview=signal<Overview|null>(null)

  // 1. DNS
  dns=signal<DnsData|null>(null)
  dnsPrimary=''
  dnsSecondary=''
  dnsExtra=''
  dnsTestDomain='deb.debian.org'
  dnsTestResult=signal<DnsTest|null>(null)
  readonly dnsPresets=[
    {name:'Cloudflare',a:'1.1.1.1',b:'1.0.0.1'},
    {name:'Google',a:'8.8.8.8',b:'8.8.4.4'},
    {name:'阿里云',a:'223.5.5.5',b:'223.6.6.6'},
    {name:'腾讯云',a:'119.29.29.29',b:'119.28.28.28'},
    {name:'Quad9',a:'9.9.9.9',b:'149.112.112.112'},
  ]

  // 2. Swap
  swap=signal<SwapData|null>(null)
  swapSize=1024
  readonly swapPresets=[0,512,1024,2048,4096]

  // 3. Timezone
  tz=signal<TzData|null>(null)
  tzRegion='Asia'
  tzQuery=''
  tzSelected='Asia/Shanghai'
  readonly tzQuick=[
    {label:'北京时间',value:'Asia/Shanghai'},
    {label:'中国香港',value:'Asia/Hong_Kong'},
    {label:'东京',value:'Asia/Tokyo'},
    {label:'新加坡',value:'Asia/Singapore'},
    {label:'UTC',value:'UTC'},
    {label:'纽约',value:'America/New_York'},
    {label:'伦敦',value:'Europe/London'},
  ]
  readonly tzRegions=computed(()=>{
    const set=new Set<string>(['全部'])
    for(const z of this.tz()?.timezones??[]){
      const r=z.includes('/')?z.split('/',1)[0]:'Other'
      set.add(r)
    }
    return [...set]
  })
  readonly filteredZones=computed(()=>{
    const q=this.tzQuery.trim().toLowerCase()
    return (this.tz()?.timezones??[]).filter(z=>{
      if(this.tzRegion!=='全部'){
        const r=z.includes('/')?z.split('/',1)[0]:'Other'
        if(r!==this.tzRegion)return false
      }
      return !q||z.toLowerCase().includes(q)
    })
  })

  // 4. System Password
  users=signal<PasswdUser[]>([])
  selectedUser='root'
  newPass=''
  confirmPass=''
  revealPass=false
  copiedPass=false
  get passBytes(){return new TextEncoder().encode(this.newPass).length}
  get passValid(){return !!this.selectedUser&&this.passBytes>=8&&this.passBytes<=128&&this.newPass===this.confirmPass&&!/[\r\n\0]/.test(this.newPass)}

  // 5. RAM Disk
  ramdisk=signal<RamdiskData|null>(null)
  ramPath='/mnt/ramdisk'
  ramSize=128
  ramPersist=true

  // 6. Hosts
  hosts=signal<HostsData|null>(null)
  hostsTab:'table'|'raw'='table'
  hostsDraft=''
  hostsSearch=''
  newHostIp=''
  newHostNames=''
  newHostComment=''
  get hostsDirty(){const h=this.hosts();return !!h&&this.hostsDraft!==h.raw}
  get filteredHostEntries(){
    const q=this.hostsSearch.trim().toLowerCase()
    const list=this.hosts()?.entries??[]
    return q?list.filter(e=>(e.ip+' '+e.hosts+' '+e.comment).toLowerCase().includes(q)):list
  }

  // 7. APT Mirrors
  mirror=signal<MirrorData|null>(null)
  mirrorPreset='official'
  mirrorCustomUrl=''
  mirrorUpdateIndex=true
  mirrorLatency=signal<Record<string,number|null>>({})
  benching=signal(false)
  readonly mirrorCards=[
    {id:'official',name:'官方源',host:'deb.debian.org / ubuntu.com',desc:'发行版上游默认源，适合海外服务器'},
    {id:'aliyun',name:'阿里云',host:'mirrors.aliyun.com',desc:'国内覆盖广，同步及时'},
    {id:'tencent',name:'腾讯云',host:'mirrors.cloud.tencent.com',desc:'腾讯云内网与公网访问快'},
    {id:'tuna',name:'清华大学 TUNA',host:'mirrors.tuna.tsinghua.edu.cn',desc:'高校开源镜像站，组件齐全'},
    {id:'ustc',name:'中科大 USTC',host:'mirrors.ustc.edu.cn',desc:'稳定性高，南北线路均衡'},
    {id:'huawei',name:'华为云',host:'mirrors.huaweicloud.com',desc:'国内多线加速，适合 ARM / x86'},
    {id:'custom',name:'自定义镜像源',host:'自定义 HTTP/HTTPS 地址',desc:'使用企业内网或私有 APT 镜像'},
  ]

  get currentTool(){return this.tools.find(t=>t.id===this.active())!}

  summary(id:ToolId):string{
    const o=this.overview()
    if(!o)return ''
    switch(id){
      case 'dns': return o.dns||'默认解析'
      case 'swap': return o.swap_total_mb?o.swap_total_mb+' MiB':'未启用'
      case 'tz': return o.timezone||'UTC'
      case 'passwd': return 'Linux 账号'
      case 'ramdisk': return o.ramdisk_count?o.ramdisk_count+' 个挂载':'未挂载'
      case 'hosts': return o.hosts_count+' 条映射'
      case 'mirror': return MIRROR_LABELS[o.mirror_preset]||o.mirror_preset||'默认'
    }
  }

  private call<T>(scope:string,name:string,extra:object={}){
    return this.api<T>('/admin','POST',{op:'toolbox',scope,name,...extra})
  }

  ngOnInit(){
    void this.loadOverview()
    void this.loadTool(this.active())
  }

  async loadOverview(){
    try{this.overview.set(await this.call<Overview>('overview','read'))}catch{/* non-fatal */}
  }

  select(id:ToolId){
    if(this.busy()||this.active()===id)return
    this.active.set(id);this.error.set('');this.notice.set('')
    void this.loadTool(id)
  }

  refresh(){void this.loadOverview();void this.loadTool(this.active())}

  private readonly operation=new OperationState()
  readonly busy=this.operation.busy
  readonly notice=this.operation.notice
  readonly error=this.operation.error
  private readonly act=this.operation.run

  loadTool(id:ToolId){
    return this.act(async()=>{
      if(id==='dns'){
        const d=await this.call<DnsData>('dns','read')
        this.applyDnsData(d)
      }else if(id==='swap'){
        const s=await this.call<SwapData>('swap','read')
        this.swap.set(s)
        this.swapSize=s.managed_size_mb||(s.mem_total_mb<=1024?1024:2048)
      }else if(id==='tz'){
        const t=await this.call<TzData>('tz','read')
        this.tz.set(t)
        this.tzSelected=t.timezone
        this.tzRegion=t.timezone.includes('/')?t.timezone.split('/',1)[0]:'全部'
      }else if(id==='passwd'){
        const r=await this.call<{users:PasswdUser[]}>('passwd','read')
        this.users.set(r.users)
        if(!r.users.some(u=>u.name===this.selectedUser)&&r.users.length)this.selectedUser=r.users[0].name
      }else if(id==='ramdisk'){
        const r=await this.call<RamdiskData>('ramdisk','read')
        this.ramdisk.set(r)
        if(this.ramSize>r.max_size_mb)this.ramSize=Math.max(16,Math.min(128,r.max_size_mb))
      }else if(id==='hosts'){
        const h=await this.call<HostsData>('hosts','read')
        this.hosts.set(h);this.hostsDraft=h.raw
      }else if(id==='mirror'){
        const m=await this.call<MirrorData>('mirror','read')
        this.mirror.set(m)
        this.mirrorPreset=m.current_preset
        if(m.current_preset==='custom'&&m.current_uris[0])this.mirrorCustomUrl=m.current_uris[0]
      }
    })
  }

  // --- DNS actions ---
  private applyDnsData(d:DnsData){
    this.dns.set(d)
    this.dnsPrimary=d.servers[0]||''
    this.dnsSecondary=d.servers[1]||''
    this.dnsExtra=d.servers.slice(2).join(', ')
  }
  pickDnsPreset(a:string,b:string){this.dnsPrimary=a;this.dnsSecondary=b;this.dnsExtra=''}
  saveDns(){
    const servers=[this.dnsPrimary,this.dnsSecondary,...this.dnsExtra.split(/[,\s]+/)].map(s=>s.trim()).filter(Boolean)
    if(!servers.length){this.error.set('请至少填写一个 DNS 服务器 IP');return}
    this.act(async()=>{
      const d=await this.call<DnsData>('dns','save',{content:JSON.stringify({servers})})
      this.applyDnsData(d)
      this.notice.set('DNS 配置已保存并生效')
      void this.loadOverview()
    })
  }
  async restoreDns(){
    if(!await this.dialogs.confirm('将移除 MintPanel 写入的自定义 DNS 配置并恢复系统默认 DNS。','恢复默认 DNS？'))return
    this.act(async()=>{
      const d=await this.call<DnsData>('dns','restore')
      this.applyDnsData(d)
      this.notice.set('已恢复系统默认 DNS')
      void this.loadOverview()
    })
  }
  testDns(){
    this.dnsTestResult.set(null)
    this.act(async()=>{
      this.dnsTestResult.set(await this.call<DnsTest>('dns','test',{target:this.dnsTestDomain.trim()||'deb.debian.org'}))
    })
  }

  // --- Swap actions ---
  async saveSwap(){
    const size=Math.round(Number(this.swapSize))
    if(!Number.isFinite(size)||(size!==0&&(size<64||size>32768))){
      this.error.set('请填写 0（关闭）或 64 至 32768 之间的整数 MiB');return
    }
    const msg=size===0?'将停用并删除 /swapfile 及对应的开机挂载项。':'将在根分区创建或调整 /swapfile 为 '+size+' MiB，并写入 /etc/fstab 开机自动启用。调整期间可能需要数秒至数十秒。'
    if(!await this.dialogs.confirm(msg,size===0?'关闭 Swap？':'应用 Swap 设置？'))return
    this.act(async()=>{
      const s=await this.call<SwapData>('swap','set',{content:JSON.stringify({size_mb:size})})
      this.swap.set(s)
      this.swapSize=s.managed_size_mb
      this.notice.set(size===0?'已关闭并清理 /swapfile':'Swap 已设置为 '+size+' MiB 并启用')
      void this.loadOverview()
    })
  }

  // --- Timezone actions ---
  applyTimezone(zone=this.tzSelected){
    if(!zone)return
    this.act(async()=>{
      const t=await this.call<TzData>('tz','set',{target:zone})
      this.tz.set(t);this.tzSelected=t.timezone
      this.notice.set('系统时区已切换为 '+t.timezone+'（'+t.local_time+'）')
      void this.loadOverview()
    })
  }
  toggleNtp(enabled:boolean){
    this.act(async()=>{
      const t=await this.call<TzData>('tz','ntp',{target:enabled?'on':'off'})
      this.tz.set(t)
      this.notice.set(enabled?'已开启 NTP 自动时间同步':'已关闭 NTP 自动时间同步')
    })
  }

  // --- Password actions ---
  generatePassword(){
    const chars='ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz23456789!@#$%^&*-_'
    const bytes=new Uint8Array(18)
    crypto.getRandomValues(bytes)
    const pwd=Array.from(bytes,b=>chars[b%chars.length]).join('')
    this.newPass=pwd;this.confirmPass=pwd;this.revealPass=true;this.copiedPass=false
  }
  async copyPassword(){
    if(!this.newPass)return
    try{await navigator.clipboard.writeText(this.newPass);this.copiedPass=true}
    catch{this.error.set('无法写入剪贴板，请手动复制')}
  }
  async savePassword(){
    if(!this.passValid)return
    if(!await this.dialogs.confirm('即将修改 Linux 系统用户「'+this.selectedUser+'」的登录密码（用于 SSH / 终端登录，不影响 MintPanel 面板密码）。请确认已妥善保存新密码。','确认修改系统密码？'))return
    const user=this.selectedUser,pwd=this.newPass
    this.act(async()=>{
      await this.call('passwd','set',{target:user,content:pwd})
      this.newPass='';this.confirmPass='';this.revealPass=false;this.copiedPass=false
      this.notice.set('系统账号「'+user+'」的密码已更新')
    })
  }

  // --- RAM Disk actions ---
  async addRamdisk(){
    const path=this.ramPath.trim(),size=Math.round(Number(this.ramSize))
    if(!path.startsWith('/')){this.error.set('请填写以 / 开头的绝对路径');return}
    if(!await this.dialogs.confirm('将在 '+path+' 挂载 '+size+' MiB 的 tmpfs 内存盘。内存盘数据断电或重启后不会保留，仅建议存放缓存或临时文件。','创建内存盘？'))return
    this.act(async()=>{
      const r=await this.call<RamdiskData>('ramdisk','add',{content:JSON.stringify({path,size_mb:size,persist:this.ramPersist})})
      this.ramdisk.set(r)
      this.notice.set('内存盘已挂载至 '+path)
      void this.loadOverview()
    })
  }
  async removeRamdisk(item:RamdiskItem){
    if(!await this.dialogs.confirm('卸载内存盘 '+item.path+' 将立即丢失其中的全部临时数据，并移除开机自动挂载项。','卸载内存盘？'))return
    this.act(async()=>{
      const r=await this.call<RamdiskData>('ramdisk','remove',{target:item.path})
      this.ramdisk.set(r)
      this.notice.set('已卸载内存盘 '+item.path)
      void this.loadOverview()
    })
  }

  // --- Hosts actions ---
  addHostMapping(){
    const h=this.hosts()
    const ip=this.newHostIp.trim(),names=this.newHostNames.trim(),comment=this.newHostComment.trim()
    if(!h||!ip||!names){this.error.set('请填写 IP 地址和至少一个主机名');return}
    const line=ip+'\t'+names+(comment?' # '+comment:'')
    const base=h.raw.endsWith('\n')||!h.raw?h.raw:h.raw+'\n'
    const next=base+line+'\n'
    this.act(async()=>{
      const saved=await this.call<HostsData>('hosts','save',{content:next,revision:h.revision})
      this.hosts.set(saved);this.hostsDraft=saved.raw
      this.newHostIp='';this.newHostNames='';this.newHostComment=''
      this.notice.set('已添加 Hosts 映射')
      void this.loadOverview()
    })
  }
  async deleteHostEntry(entry:HostEntry){
    const h=this.hosts()
    if(!h)return
    if(entry.hosts.split(/\s+/).includes('localhost')&&!await this.dialogs.confirm('删除 localhost 映射可能导致本机服务异常，确定继续？','删除本机回环映射？'))return
    const lines=h.raw.split('\n')
    lines.splice(entry.line-1,1)
    const next=lines.join('\n')
    this.act(async()=>{
      const saved=await this.call<HostsData>('hosts','save',{content:next,revision:h.revision})
      this.hosts.set(saved);this.hostsDraft=saved.raw
      this.notice.set('已删除映射 · '+entry.ip+' '+entry.hosts)
      void this.loadOverview()
    })
  }
  saveHostsRaw(){
    const h=this.hosts()
    if(!h||!this.hostsDirty)return
    this.act(async()=>{
      const saved=await this.call<HostsData>('hosts','save',{content:this.hostsDraft,revision:h.revision})
      this.hosts.set(saved);this.hostsDraft=saved.raw
      this.notice.set('/etc/hosts 已保存')
      void this.loadOverview()
    })
  }
  async restoreHosts(){
    if(!await this.dialogs.confirm('将恢复首次修改前备份的 /etc/hosts 内容。','恢复原始 Hosts？'))return
    this.act(async()=>{
      const saved=await this.call<HostsData>('hosts','restore')
      this.hosts.set(saved);this.hostsDraft=saved.raw
      this.notice.set('已恢复原始 /etc/hosts')
      void this.loadOverview()
    })
  }

  // --- Mirror actions ---
  async benchMirrors(){
    if(this.benching()||this.busy())return
    this.benching.set(true);this.error.set('')
    try{
      const r=await this.call<{latency:Record<string,number|null>}>('mirror','bench')
      this.mirrorLatency.set(r.latency)
    }catch(e){this.error.set(e instanceof Error?e.message:'测速失败')}
    finally{this.benching.set(false)}
  }
  latencyLabel(id:string):string{
    const map=this.mirrorLatency()
    if(!(id in map))return ''
    return map[id]==null?'超时':map[id]+' ms'
  }
  latencyTone(id:string):string{
    const v=this.mirrorLatency()[id]
    if(v==null)return 'warn'
    return v<100?'fast':v<260?'mid':'slow'
  }
  async saveMirror(){
    const name=MIRROR_LABELS[this.mirrorPreset]||this.mirrorPreset
    if(this.mirrorPreset==='custom'&&!this.mirrorCustomUrl.trim()){
      this.error.set('请填写自定义镜像源 URL');return
    }
    const hint='将切换系统 APT 软件源至「'+name+'」，首次切换前会自动备份原配置。'+(this.mirrorUpdateIndex?'切换后将自动运行 apt-get update 校验可用性，失败会自动回退。':'')
    if(!await this.dialogs.confirm(hint,'切换软件源？',false))return
    this.act(async()=>{
      const m=await this.call<MirrorData>('mirror','set',{
        content:JSON.stringify({preset:this.mirrorPreset,custom_url:this.mirrorCustomUrl.trim(),update_index:this.mirrorUpdateIndex})
      })
      this.mirror.set(m)
      this.notice.set('镜像源已切换至「'+name+'」'+(this.mirrorUpdateIndex?'并完成索引更新':''))
      void this.loadOverview()
    })
  }
  async restoreMirror(){
    if(!await this.dialogs.confirm('将恢复首次换源前的系统 APT 配置文件并刷新软件索引。','恢复原始镜像源？'))return
    this.act(async()=>{
      const m=await this.call<MirrorData>('mirror','restore')
      this.mirror.set(m);this.mirrorPreset=m.current_preset
      this.notice.set('已恢复原始系统镜像源')
      void this.loadOverview()
    })
  }
}
