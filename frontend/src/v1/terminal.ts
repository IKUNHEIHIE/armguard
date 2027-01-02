import {Component,OnDestroy,Input,signal} from '@angular/core'
import {MatButtonModule} from '@angular/material/button'
import {TerminalSession} from './terminal-session'

@Component({
  selector:'ag-terminal',standalone:true,imports:[MatButtonModule,TerminalSession],
  template:`
    <div class="title">
      <h1>交互式终端</h1>
      <div class="tabs" role="group" aria-label="终端会话">
        @for(id of sessions();track id){
          <div [class.current]="id===selected()">
            <button matButton="text" [attr.aria-pressed]="id===selected()" [title]="'Alt+'+($index+1)" (click)="selected.set(id)">
              <svg viewBox="0 0 24 24" aria-hidden="true"><path d="m4 6 6 6-6 6m9 0h7"/></svg>会话 {{id}}
            </button>
            @if(sessions().length>1){
              <button matIconButton [attr.aria-label]="'关闭会话 '+id" (click)="close(id)">
                <svg viewBox="0 0 24 24" aria-hidden="true"><path d="m6 6 12 12M18 6 6 18"/></svg>
              </button>
            }
          </div>
        }
        <button matIconButton aria-label="新建终端" [disabled]="sessions().length>=2" title="最多两个会话 · Alt+1 / Alt+2 切换" (click)="add()">
          <svg viewBox="0 0 24 24" aria-hidden="true"><path d="M12 4v16M4 12h16"/></svg>
        </button>
      </div>
    </div>
    @for(id of sessions();track id){
      <ag-terminal-session [hidden]="id!==selected()" [selected]="id===selected()" [number]="id" [token]="token"/>
    }
  `,
  styles:[`
    .tabs,.tabs div{display:flex;align-items:center;gap:3px}
    .tabs{padding:4px;border-radius:16px;background:var(--paper);border:1px solid var(--line);max-width:100%;overflow-x:auto}
    .tabs div{flex:none;gap:0;border-radius:12px}
    .tabs .current{background:var(--soft)}
    .tabs button[matButton]{color:var(--muted);padding:0 11px;min-width:0;white-space:nowrap}
    .tabs .current button{color:var(--accent)}
    .tabs button[matIconButton]{display:grid;place-items:center;width:32px;height:32px;padding:0}
    .tabs svg{width:17px;height:17px;fill:none;stroke:currentColor;stroke-width:1.8;stroke-linecap:round;stroke-linejoin:round;vertical-align:middle}
    .tabs button[matButton] svg{margin-right:6px}
    ag-terminal-session[hidden]{display:none}
    @media(max-width:530px){
      .title{margin-bottom:12px}
      .tabs:has(>div+div){width:100%}
      .tabs:has(>div+div)>div{flex:1;justify-content:center}
      .tabs button[matButton]{font-size:13px;padding:0 7px}
    }
    @media(max-width:365px){.tabs button[matButton] svg{display:none}}
  `]
})
export class TerminalView implements OnDestroy{
  @Input({required:true}) token=''
  readonly sessions=signal([1])
  readonly selected=signal(1)
  private counter=1
  add(){
    if(this.sessions().length>=2)return
    const id=++this.counter
    this.sessions.update(list=>[...list,id]);this.selected.set(id)
  }
  close(id:number){
    if(this.sessions().length<=1)return
    this.sessions.update(list=>list.filter(x=>x!==id))
    this.selected.set(this.sessions()[0])
  }
  // Capture before xterm consumes Alt combinations as shell input.
  constructor(){document.addEventListener('keydown',this.hotkey,true)}
  ngOnDestroy(){document.removeEventListener('keydown',this.hotkey,true)}
  private readonly hotkey=(event:KeyboardEvent)=>{
    if(!event.altKey||event.ctrlKey||event.metaKey||event.isComposing)return
    const id=this.sessions()[Number(event.key)-1]
    if(id){event.preventDefault();event.stopPropagation();this.selected.set(id)}
  }
}
