import {JobFeed} from './job-feed'
import {Component,ElementRef,EventEmitter,Input,Output,ViewChild,signal} from '@angular/core'
import {MatButtonModule} from '@angular/material/button'
import {MatCardModule} from '@angular/material/card'
import {Feedback} from './feedback'
import type {PluginHost,PluginManifest,PluginStatus} from './plugin-api'
import {loadPage} from './plugin-page'

@Component({
  selector:'ag-extensions',standalone:true,
  imports:[MatButtonModule,MatCardModule,Feedback],
  template:`
    @if(available?.['xray']!==false&&!opened()){
      <h2>扩展插件</h2>
      <mat-card appearance="outlined" class="store-tile">
        <div class="row"><span class="mark" aria-hidden="true"><svg viewBox="0 0 24 24"><path d="M5 5l14 14M5 19 19 5"/><circle cx="5" cy="5" r="2"/><circle cx="19" cy="5" r="2"/><circle cx="5" cy="19" r="2"/><circle cx="19" cy="19" r="2"/></svg></span><h2>Xray 管理</h2></div>
        <p>管理本机内核、节点和证书，分享节点链接。</p>
        <button matButton="outlined" [disabled]="loading()" (click)="open()">
          {{error()?'重新检测':disabled()?'安装插件':'打开 Xray 管理'}}
        </button>
      </mat-card>
      <ag-feedback [busy]="loading()" [error]="error()" label="正在加载 Xray 管理"/>
    }
    @if(warning()){<p class="alert" role="status">{{warning()}}</p>}
    <div #outlet></div>
  `,
  styles:`
    :host{display:block}
    h2{font-size:17px;margin:0}
    .store-tile,.row{display:flex;align-items:center;gap:12px;flex-wrap:wrap}
    .store-tile{flex-direction:row;margin:14px 0;padding:18px 22px;border-radius:18px;background:var(--paper);border:1px solid var(--line);box-shadow:var(--elevation)}
    .mark{display:grid;place-items:center;width:44px;height:44px;border-radius:15px;background:var(--bg);color:var(--violet)}
    svg{width:25px;fill:var(--bg);stroke:currentColor;stroke-width:1.7}
    .store-tile button{margin-left:auto}
    p{margin:0;flex:1 1 210px;color:var(--muted);font-size:13px}
  `
})
export class Extensions{
  @Input({required:true}) feed!:JobFeed
  @Input() available?:Record<string,boolean>
  @Input({required:true}) api!:<T>(url:string,method?:string,body?:unknown)=>Promise<T>
  @Output() expanded=new EventEmitter<boolean>()
  @ViewChild('outlet',{static:true}) outlet!:ElementRef<HTMLElement>
  readonly loading=signal(false)
  readonly opened=signal(false)
  readonly disabled=signal(false)
  readonly error=signal('')
  readonly warning=signal('')
  private generation=0
  private dispose?:()=>void

  ngOnDestroy(){
    this.generation++
    this.dispose?.()
  }

  private close(){
    this.generation++
    this.dispose?.()
    this.dispose=undefined
    this.outlet.nativeElement.replaceChildren()
    this.opened.set(false)
    this.loading.set(false)
    this.warning.set('')
    this.expanded.emit(false)
  }

  async open(notice=''){
    if(this.loading())return
    // Only an explicit click after a disabled status may install a plugin.
    const name=this.disabled()&&!this.error()?'enable':'status'
    this.disabled.set(false)
    this.error.set('')
    this.loading.set(true)
    const generation=++this.generation
    const current=()=>generation===this.generation
    const request:PluginHost['request']=body=>{
      if(!current())return Promise.reject(Error('插件页面已关闭'))
      return this.api('/admin','POST',{...body,op:'xray'})
    }
    try{
      const status=await request<PluginStatus>({name})
      if(!current())return
      if(status.enabled===false){this.disabled.set(true);return}
      if(status.enabled!==true)throw Error('未能确认插件状态，请重新检测')
      const host:PluginHost={
        status,notice,request,
        wait:(id,signal)=>this.feed.wait(id,signal),
        close:()=>{if(current())this.close()},
        updated:message=>{
          if(!current())return
          this.close()
          void this.open(message)
        }
      }
      const mount=async(manifest?:PluginManifest)=>{
        const page=await loadPage(manifest,target=>request({name:'plugin_ui',target}))
        if(!current())return
        const element=document.createElement('ag-xray')
        this.outlet.nativeElement.replaceChildren(element)
        const dispose=await page.mount(element,host)
        if(typeof dispose!=='function')throw Error('管理页面接口不兼容')
        if(!current()){dispose();return}
        this.dispose=dispose
        this.opened.set(true)
        this.expanded.emit(true)
      }
      try{await mount(status.plugin_ui)}
      catch(error){
        if(!current()||!status.plugin_ui)throw error
        await mount()
        if(current())this.warning.set('插件页面加载失败，已使用随面板提供的兼容页面。返回商店后可重试。')
      }
    }catch(error){
      if(!current())return
      this.outlet.nativeElement.replaceChildren()
      this.error.set(error instanceof Error?error.message:'管理页面加载失败，请重试')
    }finally{if(current())this.loading.set(false)}
  }
}
