import {Component,OnDestroy,Input,signal} from '@angular/core'
import {MatButtonModule} from '@angular/material/button'
import {TerminalSession} from './terminal-session'

@Component({
  selector:'ag-terminal',standalone:true,imports:[MatButtonModule,TerminalSession],
  template:`
    <div class="title"><h1>交互式终端</h1>
      <div class="tabs" role="group" aria-label="终端会话">
        @for(id of sessions();track id){
          <div [class.current]="id===selected()">
            <button matButton="text" [attr.aria-pressed]="id===selected()" [title]="'Alt+'+($index+1)" (click)="selected.set(id)">会话 {{id}}</button>
            @if(sessions().length>1){<button matIconButton [attr.aria-label]="'关闭会话 '+id" (click)="close(id)">×</button>}
          </div>
        }
        <button matIconButton aria-label="新建终端" [disabled]="sessions().length>=2" title="最多两个会话 · Alt+1 / Alt+2 切换" (click)="add()">+</button>
      </div>
    </div>
    @for(id of sessions();track id){
      <ag-terminal-session [hidden]="id!==selected()" [selected]="id===selected()" [number]="id" [token]="token"/>
    }
  `,
  styles:[`
    .tabs,.tabs div{display:flex;align-items:center;gap:2px}
    .tabs{background:var(--paper);padding:4px;border-radius:24px;flex-wrap:wrap}
    .tabs .current{border-radius:22px;background:var(--soft)}
    .tabs button[matIconButton]{font-size:20px;line-height:1;padding:4px;width:32px;height:32px}
    ag-terminal-session[hidden]{display:none}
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
