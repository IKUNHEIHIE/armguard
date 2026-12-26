import {Component, Input, signal} from '@angular/core'
import {MatProgressBarModule} from '@angular/material/progress-bar'

@Component({
  selector:'ag-feedback', standalone:true, imports:[MatProgressBarModule],
  styles:[':host{display:contents}'],
  template:`
    @if(busy){<mat-progress-bar mode="indeterminate" [attr.aria-label]="label"/>}
    @if(error){<p class="alert" role="alert">{{error}} <ng-content/></p>}
    @else if(notice){<p class="notice" role="status">{{notice}}</p>}
  `
})
export class Feedback {
  @Input() busy=false
  @Input() error=''
  @Input() notice=''
  @Input() label='正在处理'
}

export class OperationState {
  readonly busy=signal(false)
  readonly error=signal('')
  readonly notice=signal('')
  readonly run=async (operation:()=>Promise<void>,success='')=>{
    if(this.busy())return
    this.busy.set(true)
    this.error.set('')
    this.notice.set('')
    try{
      await operation()
      if(success)this.notice.set(success)
    }catch(error){
      this.notice.set('')
      this.error.set(error instanceof Error && error.message ? error.message : '操作失败，请稍后重试')
    }finally{this.busy.set(false)}
  }
}
