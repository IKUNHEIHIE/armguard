import {Component,Input,OnInit,signal} from '@angular/core'
import {FormsModule} from '@angular/forms'
import {MatButtonModule} from '@angular/material/button'
import {MatInputModule} from '@angular/material/input'
import {MatFormFieldModule} from '@angular/material/form-field'
import {Feedback,OperationState} from './feedback'

interface Addresses{ipv4:string|null;ipv6:string|null}
interface Report{
  manual:Addresses;observed:Addresses|null;https:number|null;dns:boolean|null;port:number;protocol:string
  interfaces:{name:string;ip:string;prefix:number;family:number;scope:string}[]
  families:{family:number;listen:string[]|null;route:string|null;policy:string;ufw:string[]|null}[]
  dual:boolean;ufw:string|null;firewalld:string|null;nft:string|null;fail2ban:string|null;docker:boolean
}

@Component({
  selector:'ag-network',standalone:true,imports:[FormsModule,MatButtonModule,MatInputModule,MatFormFieldModule,Feedback],
  templateUrl:'./network.html',
  styles:`
    article{border-radius:18px;padding:20px 22px;margin-bottom:16px}
    h2{font-size:17px;margin:0 0 16px}h3{font-size:15px;margin-top:22px}
    .fields,.items,.entry-check,.shortcuts{display:flex;gap:12px;flex-wrap:wrap;align-items:center}
    .entry-check{justify-content:space-between;padding:12px 16px;background:var(--bg);border-radius:14px}
    .entry-check code{display:block;font-size:14px;margin-top:4px}
    .shortcuts{margin-top:12px;gap:6px}
    .shortcuts button[matButton]{min-width:0;padding-inline:10px}
    @media(max-width:600px){article{padding:15px}.fields button[matButton]{flex:1 1 auto}}

    .fields mat-form-field{flex:1 1 138px;min-width:0}
    @media(max-width:540px){
      .diagnostic .fields{display:grid;grid-template-columns:minmax(0,2fr) minmax(0,3fr);gap:8px}
      .diagnostic .fields button[matButton]{padding-inline:6px;font-size:13px}
      .diagnostic .fields button[matButton]:last-child{font-size:12px}
      .shortcuts{gap:1px}
      .diagnostic .shortcuts button[matButton]{padding-inline:7px}
    }
    .cards{display:grid;grid-template-columns:repeat(auto-fit,minmax(min(100%,310px),1fr));gap:16px}
    .cards section,pre{padding:16px;border-radius:16px;background:var(--bg)}
    .fields,.cards,details{margin-top:16px}details{border-top:1px solid var(--line);padding-top:16px}summary{cursor:pointer;font-weight:600}
    dl{margin-bottom:0;font-size:14px;display:grid;grid-template-columns:auto minmax(0,1fr);gap:12px}dd{margin:0}
    dd,code,pre{overflow-wrap:anywhere;white-space:pre-wrap}pre{font-size:13px;max-height:300px;overflow:auto}
    .items{padding:10px 0;border-bottom:1px solid var(--line)}.items b{min-width:98px}
    .items code{flex:1 1 190px}small,dt{color:var(--muted)}article{min-width:0}
  `
})
export class Network implements OnInit{
  @Input({required:true}) api!:<T>(path:string,method?:string,body?:unknown)=>Promise<T>
  @Input() ports:number[]=[]
  @Input() ssh=22
  readonly state=new OperationState()
  readonly report=signal<Report|null>(null)
  port=Number(location.port)||(location.protocol==='https:'?443:80)
  protocol='tcp'
  v4=''
  v6=''
  readonly browser=location.origin
  readonly connectivity=signal('')
  checkEntry(){
    void this.state.run(async()=>{
      this.connectivity.set('')
      try{
        const res=await fetch('/healthz',{cache:'no-store',redirect:'error',credentials:'omit',signal:AbortSignal.timeout(6000)})
        this.connectivity.set(res.ok?'当前浏览器可访问面板，健康检查正常':'入口有响应，健康检查返回 HTTP '+res.status)
      }catch{this.connectivity.set('当前浏览器无法完成健康检查，请核对连接、证书和代理设置')}
    })
  }
  ngOnInit(){this.inspect(false)}
  get shortcuts(){return [...new Set([this.ssh,...this.ports,80,443])]}
  inspect(probe:boolean,port=this.port){
    if(this.state.busy())return
    this.port=port
    void this.state.run(async()=>{
      if(!Number.isInteger(port)||port<1||port>65535)throw Error('端口范围为 1 至 65535')
      const data=await this.api<Report>('/admin','POST',{op:'security_fw',name:probe?'probe':'network',scope:this.protocol,target:String(port)})
      if(!this.report()){this.v4=data.manual.ipv4??'';this.v6=data.manual.ipv6??''}
      this.report.set(data)
    })
  }
  save(){
    void this.state.run(async()=>{
      const manual=await this.api<Addresses>('/admin','POST',{op:'security_fw',name:'addresses',content:JSON.stringify({ipv4:this.v4.trim()||null,ipv6:this.v6.trim()||null})})
      this.v4=manual.ipv4??'';this.v6=manual.ipv6??''
      this.report.update(r=>r&&{...r,manual})
    },'已保存入口地址。仅影响地址提示，不修改监听、证书或防火墙。')
  }
  base(ip:string,port:number){return 'https://'+(ip.includes(':')?'['+ip+']':ip)+':'+port}
  copy(ip:string,port:number){
    void this.state.run(async()=>{
      const s=await this.api<{entry_path:string|null}>('/security')
      await navigator.clipboard.writeText(this.base(ip,port)+'/'+(s.entry_path??''))
    },'已复制含安全入口的完整面板地址，请妥善保管。')
  }
}
