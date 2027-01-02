import {MatButtonModule} from '@angular/material/button'
import {MatCardModule} from '@angular/material/card'
import {afterNextRender, Component, ElementRef, Input, OnDestroy, ViewChild, signal} from '@angular/core'
import type {Terminal} from '@xterm/xterm'
import type {FitAddon} from '@xterm/addon-fit'

@Component({
  selector:'ag-terminal-session',standalone:true,imports:[MatButtonModule,MatCardModule],
  template:`
    @if(local){
      <div class="console" [class.embedded]="!!container" [class.expanded]="expanded()" [style.height.px]="expanded()?viewportHeight():null">
        <div class="top">
          <div class="session">
            <b>{{container?'容器 · sh':'Bash '+number}}</b>
            <span role="status" [class.online]="ready()">{{status()}}</span>
            @if(ready()){<span class="dimensions" title="列数 × 行数">{{dimensions()}}</span>}
          </div>
          <div class="tools">
            <div class="zoom" role="group" aria-label="终端字号">
              <button matIconButton aria-label="缩小字号" title="缩小字号" [disabled]="font()<=11" (click)="zoom(-1)">−</button>
              <span class="size">{{font()}}</span>
              <button matIconButton aria-label="增大字号" title="增大字号" [disabled]="font()>=24" (click)="zoom(1)">+</button>
            </div>
            <button matIconButton aria-label="清屏" title="清屏" [disabled]="!ready()" (click)="clear()">
              <svg viewBox="0 0 24 24" aria-hidden="true"><path d="m4 16 11-12 6 6-10 11H8l-4-4zM9 11l6 6m-5 4h11"/></svg>
            </button>
            <button matIconButton [attr.aria-label]="expanded()?'退出全屏':'全屏'" [title]="expanded()?'退出全屏 · Esc':'全屏'" (click)="expand()">
              <svg viewBox="0 0 24 24" aria-hidden="true"><path [attr.d]="expanded()?'M9 3v6H3m12-6v6h6M3 15h6v6m6 0v-6h6':'M9 3H3v6m12-6h6v6M3 15v6h6m6 0h6v-6'"/></svg>
            </button>
          </div>
          <div class="connection-action">
            @if(retrying()){<button matButton="text" (click)="stop()">取消重连</button>}
            @else if(active()){
              <button matButton="text" class="disconnect" (click)="stop()">
                <svg viewBox="0 0 24 24" aria-hidden="true"><path d="M12 3v9m-5-6a8 8 0 1 0 10 0"/></svg>断开
              </button>
            }@else if(ended()){<button matButton="text" (click)="connect()">重新连接</button>}
          </div>
        </div>
        <div class="screen" #screen></div>
        <div class="keys" role="group" aria-label="终端快捷键">
          <button type="button" [disabled]="!ready()" (click)="interrupt()">Ctrl+C</button>
          @for(key of keys;track key.name){
            <button type="button" [disabled]="!ready()" (click)="press(key.code)">{{key.name}}</button>
          }
          @if(!container){<small>Alt + 1 / 2 切换会话</small>}
        </div>
      </div>
      @if(container){<p>直接操作容器内的 /bin/sh，会话最长约 4 分钟。使用 exit 退出。</p>}@else{
        <details class="session-help">
          <summary>会话说明 <span>离开页面或闲置 15 分钟将结束会话</span></summary>
          <p>从工作区启动 Bash。隔离不可用时使用面板服务账号。切换终端标签保留进程，网络中断后最多重试三次，每次重连都会新建会话。</p>
        </details>
      }
    }@else{
      <mat-card appearance="outlined" class="dashboard-card">
        <mat-card-header><mat-card-title>请使用 HTTPS 或 SSH 隧道</mat-card-title></mat-card-header>
        <mat-card-content>
          <p>在本机打开仓库根目录，使用 PowerShell 运行连接脚本。按提示输入服务器地址和密钥路径。</p>
          <pre>.\\backend-rust\\deploy\\Connect-MintPanel.ps1</pre>
          <p>保持隧道窗口开启，在本机面板重新登录，选择「终端」。</p>
          <a matButton="outlined" href="http://127.0.0.1:18089/" target="_blank" rel="noreferrer">打开本机面板 ↗</a>
          <p>本机面板 http://127.0.0.1:18089/ · 终端端口 18091。公网访问请使用 HTTPS。</p>
        </mat-card-content>
      </mat-card>
    }
  `,
  styleUrl:'./terminal.scss'
})
export class TerminalSession implements OnDestroy {
  @Input({required:true}) token=''
  @Input() container=''
  @Input() number=1
  private visible=true
  @Input() set selected(value:boolean){
    this.visible=value
    if(!value)this.expanded.set(false)
    else this.fitSoon(true)
  }
  @ViewChild('screen') screen?:ElementRef<HTMLElement>
  readonly local=location.protocol==='https:'||location.hostname==='127.0.0.1' && location.protocol==='http:' && !!location.port
  readonly status=signal('连接中…')
  readonly ready=signal(false)
  readonly active=signal(false)
  readonly expanded=signal(false)
  readonly viewportHeight=signal<number|null>(null)
  private readonly viewportChanged=()=>{
    const viewport=window.visualViewport
    this.viewportHeight.set(viewport&&viewport.scale===1?Math.floor(viewport.height):null)
    if(this.visible)this.fitSoon()
  }
  readonly dimensions=signal('')
  readonly font=signal(Math.min(24,Math.max(11,Number(localStorage.getItem('ag.terminal.font'))||14)))
  readonly keys=[{name:'Ctrl+L',code:'\x0c'},{name:'Tab',code:'\t'},{name:'Esc',code:'\x1b'},{name:'↑',code:'\x1b[A'},{name:'↓',code:'\x1b[B'},{name:'←',code:'\x1b[D'},{name:'→',code:'\x1b[C'}]
  readonly ended=signal(false)
  private frame=0
  private focusNext=false
  private fitSoon(focus=false){
    this.focusNext ||= focus
    cancelAnimationFrame(this.frame)
    this.frame=requestAnimationFrame(()=>{
      if(!this.visible)return
      this.fit?.fit()
      if(this.focusNext)this.terminal?.focus()
      this.focusNext=false
    })
  }
  zoom(delta:number){
    this.font.update(f=>Math.max(11,Math.min(24,f+delta)))
    if(this.terminal){this.terminal.options.fontSize=this.font();this.fitSoon();this.terminal.focus()}
    try{localStorage.setItem('ag.terminal.font',String(this.font()))}catch{}
  }
  expand(){this.expanded.update(v=>!v);this.fitSoon();this.terminal?.focus()}
  // xterm consumes Escape before document-level bubbling listeners see it.
  private readonly onKey=(event:KeyboardEvent)=>{
    if(!this.visible)return
    if(this.expanded()&&event.key==='Escape'&&!event.isComposing){
      event.preventDefault()
      event.stopPropagation()
      this.expand()
    }
  }
  constructor(){
    document.addEventListener('keydown',this.onKey,true)
    window.addEventListener('online',this.resume)
    window.visualViewport?.addEventListener('resize',this.viewportChanged)
    afterNextRender(()=>{this.viewportChanged();if(this.local)void this.connect()})
  }
  press(code:string){this.send(code);this.terminal?.focus()}
  private socket?:WebSocket
  private terminal?:Terminal
  private observer?:ResizeObserver
  private fit?:FitAddon
  private generation=0
  private encoder=new TextEncoder()
  private timer?:ReturnType<typeof setTimeout>

  private retries=0
  private retryTimer?:ReturnType<typeof setTimeout>
  readonly retrying=signal(false)
  private waitingOnline=false
  private readonly resume=()=>{
    if(this.waitingOnline&&this.retrying())this.retry()
  }
  private retry(){
    if(!navigator.onLine){
      this.stop('网络已断开，联网后将新建会话')
      this.waitingOnline=true
      this.retrying.set(true)
      return
    }
    if(this.retries>=3){this.stop('重连失败，请检查网络后手动连接');return}
    const seconds=2**(this.retries+1)
    this.stop(seconds+' 秒后重连 · '+(this.retries+1)+'/3')
    this.retrying.set(true)
    this.retryTimer=setTimeout(()=>this.connect(true),seconds*1000)
  }
  async connect(retrying=false){
    if(!this.local||this.active()||!this.screen)return
    clearTimeout(this.retryTimer);this.retrying.set(false)
    if(!retrying)this.retries=0
    if(!navigator.onLine){this.retry();return}
    if(retrying)this.retries++
    this.ended.set(false);this.active.set(true)
    this.status.set('连接中…')
    const id=++this.generation
    try{
      const {Terminal,FitAddon}=await import('./xterm')
      if(id!==this.generation)return
      this.terminal?.dispose()
      const term=this.terminal=new Terminal({fontSize:this.font(),cursorBlink:false,scrollback:1500,
        theme:{background:'#10201e',foreground:'#e5f4ef',cursor:'#77ebc6',selectionBackground:'#396057'}})
      this.fit=new FitAddon()
      term.loadAddon(this.fit)
      term.open(this.screen.nativeElement)
      if(this.visible)this.fit.fit()
      this.observer=new ResizeObserver(()=>this.fitSoon())
      this.observer.observe(this.screen.nativeElement)
      const socket=this.socket=new WebSocket((location.protocol==='https:'?'wss://'+location.host:'ws://127.0.0.1:'+(Number(location.port)+2))+'/api/v1/terminal/ws')
      socket.binaryType='arraybuffer'
      this.timer=setTimeout(()=>{if(id===this.generation)this.retry()},12000)
      socket.onopen=()=>{if(id===this.generation)socket.send(this.token+(this.container?'\n'+this.container:''))}
      const resize=()=>{
        if(id!==this.generation)return
        this.dimensions.set(term.cols+' × '+term.rows)
        if(this.ready() && socket.readyState===WebSocket.OPEN)
          socket.send(JSON.stringify({cols:term.cols,rows:term.rows}))
      }
      term.onResize(resize)
      term.onData(text=>this.send(text))
      let connectedAt=0
      socket.onmessage=event=>{
        if(id!==this.generation)return
        if(event.data==='ready'){
          clearTimeout(this.timer)
          this.ready.set(true);this.status.set('已连接')
          connectedAt=performance.now()
          if(retrying)term.writeln('[已重新连接到新会话，原进程不会恢复]')
          resize();if(this.visible)term.focus()
        }else if(event.data==='busy')this.stop('会话已满')
        else if(event.data instanceof ArrayBuffer)term.write(new Uint8Array(event.data))
      }
      socket.onclose=event=>{
        if(id!==this.generation)return
        if(event.code===1006){
          if(this.ready()&&performance.now()-connectedAt>=30000)this.retries=0
          this.retry();return
        }
        this.stop(this.ready()?'会话已结束':'连接失败，请检查终端服务或重新登录')
      }
    }catch{if(id===this.generation)this.stop('终端初始化失败')}
  }
  private send(text:string){
    const socket=this.socket
    if(!this.ready()||socket?.readyState!==WebSocket.OPEN)return
    const bytes=this.encoder.encode(text)
    for(let i=0;i<bytes.length;i+=8192)socket.send(bytes.subarray(i,i+8192))
  }
  interrupt(){this.send('\x03');this.terminal?.focus()}
  clear(){this.terminal?.clear();this.terminal?.focus()}
  stop(reason='已断开'){
    this.generation++
    this.waitingOnline=false
    clearTimeout(this.retryTimer);this.retrying.set(false)
    clearTimeout(this.timer)
    this.ready.set(false);this.active.set(false);this.ended.set(true);this.status.set(reason)
    cancelAnimationFrame(this.frame)
    this.observer?.disconnect();this.socket?.close()
    if(this.terminal)this.terminal.options.disableStdin=true
  }
  ngOnDestroy(){
    document.removeEventListener('keydown',this.onKey,true)
    window.removeEventListener('online',this.resume)
    window.visualViewport?.removeEventListener('resize',this.viewportChanged)
    this.stop();this.terminal?.dispose()
  }
}
