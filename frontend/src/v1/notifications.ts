import {Component,computed,EventEmitter,Input,input,Output,signal} from '@angular/core'
import {DatePipe,DecimalPipe} from '@angular/common'
import {CdkTrapFocus} from '@angular/cdk/a11y'
import {CdkConnectedOverlay,CdkOverlayOrigin,ConnectedPosition} from '@angular/cdk/overlay'
import {MatButtonModule} from '@angular/material/button'
import {MatProgressBarModule} from '@angular/material/progress-bar'
import {EmptyState} from './empty-state'
import {names,Notice} from './monitor'

export interface Inbox{events:Notice[];channels:string[];pending:number}

@Component({
  selector:'ag-notifications',standalone:true,
  imports:[CdkConnectedOverlay,CdkOverlayOrigin,CdkTrapFocus,MatButtonModule,MatProgressBarModule,DatePipe,DecimalPipe,EmptyState],
  templateUrl:'./notifications.html',styleUrl:'./notifications.scss'
})
export class Notifications {
  @Input({required:true}) api!:<T>(path:string,method?:string,body?:unknown)=>Promise<T>
  readonly inbox=input.required<Inbox|null>()
  readonly failed=input(false)
  @Output() refresh=new EventEmitter<void>()
  @Output() readThrough=new EventEmitter<number>()
  readonly positions:ConnectedPosition[]=[{originX:'end',originY:'bottom',overlayX:'end',overlayY:'top',offsetY:10}]
  readonly names=names
  readonly opened=signal(false)
  readonly marking=signal(false)
  readonly asking=signal(false)
  readonly desktop=signal(false)
  readonly error=signal('')
  readonly message=signal('')
  readonly unread=computed(()=>this.inbox()?.events.filter(e=>!e.seen).length??0)
  open(){
    this.error.set('');this.message.set('')
    try{this.desktop.set('Notification' in window&&Notification.permission==='granted'&&localStorage.getItem('ag-notify')==='yes')}
    catch{this.desktop.set(false)}
    this.opened.set(true)
    this.refresh.emit()
  }
  async markRead(){
    const through=this.inbox()?.events[0]?.id
    if(!through||this.marking()||!this.unread())return
    this.error.set('');this.message.set('');this.marking.set(true)
    try{
      await this.api('/monitor','POST',{action:'seen',through})
      this.readThrough.emit(through)
      this.message.set('通知已读')
    }catch{this.error.set('标记已读失败，请重试')}
    finally{this.marking.set(false)}
  }
  async notify(){
    this.error.set('');this.message.set('');this.asking.set(true)
    try{
      if(this.desktop()){localStorage.removeItem('ag-notify');this.desktop.set(false);return}
      if(!('Notification' in window)||await Notification.requestPermission()!=='granted')throw Error()
      new Notification('MintPanel',{body:'桌面通知已启用'})
      localStorage.setItem('ag-notify','yes');this.desktop.set(true)
    }catch{this.error.set('浏览器未允许桌面通知，仍可在铃铛中查看告警。')}
    finally{this.asking.set(false)}
  }
}
