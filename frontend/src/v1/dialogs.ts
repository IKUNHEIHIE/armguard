import {Component,Directive,EventEmitter,Injectable,Input,OnDestroy,OnInit,Output,TemplateRef,ViewContainerRef,inject} from '@angular/core'
import {MAT_DIALOG_DATA,MatDialog,MatDialogModule,MatDialogRef} from '@angular/material/dialog'
import {MatButtonModule} from '@angular/material/button'
import {firstValueFrom} from 'rxjs'

const symbols={
  file:'M3 7a2 2 0 0 1 2-2h5l3 3h6a2 2 0 0 1 2 2v9H3Z M3 11h18',
  website:'M21 12A9 9 0 1 1 3 12a9 9 0 1 1 18 0M3 12h18M12 3c-5 5-5 13 0 18 5-5 5-13 0-18',
  security:'M12 2 3 6v6q0 7 9 10 9-3 9-10V6zM8 12l3 3 5-6',
  database:'M4 6a8 3 0 1 0 16 0 8 3 0 1 0-16 0M4 6v12a8 3 0 1 0 16 0V6M4 12c0 4 16 4 16 0',
  box:'M12 2 3 7v10l9 5 9-5V7zM3 7l9 5 9-5M12 12v10',
  backup:'M3 6h18v15H3zM2 2h20v4H2zM9 11h6',
  clock:'M21 12a9 9 0 1 1-18 0 9 9 0 0 1 18 0M12 7v5l4 2',
  log:'M5 2h10l4 4v16H5zM9 9h6M9 13h6M9 17h4',
  warning:'M12 3 2 20h20ZM12 10v4m0 3v.1',
  info:'M21 12a9 9 0 1 1-18 0 9 9 0 0 1 18 0M12 11v5m0-9v.2'
}

@Component({
  selector:'ag-dialog-icon',standalone:true,
  template:`<svg viewBox="0 0 24 24" aria-hidden="true" [attr.data-icon]="kind"><path [attr.d]="symbols[kind]"/></svg>`
})
export class DialogIcon {
  @Input({required:true}) kind!:keyof typeof symbols
  readonly symbols=symbols
}

function motion(){
  const reduce=window.matchMedia('(prefers-reduced-motion: reduce)').matches
  return {enterAnimationDuration:reduce?0:170,exitAnimationDuration:reduce?0:110}
}

@Component({
  standalone:true,imports:[MatDialogModule,MatButtonModule,DialogIcon],
  template:`
    <h2 mat-dialog-title><ag-dialog-icon [kind]="data.danger?'warning':'info'"/>{{data.title}}</h2>
    <mat-dialog-content>{{data.description}}</mat-dialog-content>
    <mat-dialog-actions align="end">
      <button matButton="outlined" [mat-dialog-close]="false">取消</button>
      <button matButton="filled" [class.destructive]="data.danger" [mat-dialog-close]="true">确认</button>
    </mat-dialog-actions>`
})
class Confirmation {
  readonly data=inject<{title:string;description:string;danger:boolean}>(MAT_DIALOG_DATA)
}

export type Collision='skip'|'both'|'replace'|'cancel'
@Component({
 standalone:true,imports:[MatDialogModule,MatButtonModule,DialogIcon],
 template:`
 <h2 mat-dialog-title><ag-dialog-icon kind="file"/>同名文件已存在</h2>
 <mat-dialog-content><strong style="overflow-wrap:anywhere">{{data.name}}</strong>
 <p>原文件 {{data.original}}<br>新文件 {{data.incoming}}</p>
 替换会在上传完成后覆盖原文件，保留两者会给新文件改名。</mat-dialog-content>
 <mat-dialog-actions align="end">
 <button matButton="text" mat-dialog-close="cancel">取消上传</button>
 <button matButton="text" mat-dialog-close="skip">跳过</button>
 <button matButton="outlined" mat-dialog-close="both">保留两者</button>
 <button matButton="filled" mat-dialog-close="replace">替换文件</button>
 </mat-dialog-actions>`
})
class FileConflict{
 readonly data=inject<{name:string;original:string;incoming:string}>(MAT_DIALOG_DATA)
}

@Injectable({providedIn:'root'})
export class Dialogs {
  private dialogs=inject(MatDialog)
  async collision(name:string,original:string,incoming:string):Promise<Collision>{
    const ref=this.dialogs.open(FileConflict,{...motion(),width:'520px',maxWidth:'94vw',data:{name,original,incoming},panelClass:'ag-confirm'})
    return await firstValueFrom(ref.afterClosed())||'cancel'
  }
  async confirm(description:string,title='确认操作',danger=true){
    const ref=this.dialogs.open(Confirmation,{
      ...motion(),width:'440px',maxWidth:'92vw',maxHeight:'92dvh',data:{title,description,danger},
      panelClass:'ag-confirm',autoFocus:'first-tabbable',restoreFocus:true,role:danger?'alertdialog':'dialog'
    })
    return (await firstValueFrom(ref.afterClosed()))===true
  }
  closeAll(){this.dialogs.closeAll()}
  get opened(){return this.dialogs.openDialogs.length>0}
}

// The parent owns both draft data and visibility. Escape and backdrop dismissal
// notify it exactly once. Destroying the view programmatically must not clear a newer draft.
@Directive({selector:'ng-template[agDialog]',standalone:true})
export class PanelDialog implements OnInit,OnDestroy{
  private dialogs=inject(MatDialog)
  private template=inject(TemplateRef)
  private viewContainerRef=inject(ViewContainerRef)
  private ref?:MatDialogRef<unknown>
  private locked=false
  @Input() agDialog=''
  @Input() width='540px'
  @Input() set pending(value:boolean){
    this.locked=value
    if(this.ref)this.ref.disableClose=value
  }
  @Output() dismissed=new EventEmitter<void>()
  ngOnInit(){
    const ref=this.ref=this.dialogs.open(this.template,{
      ...motion(),restoreFocus:true,viewContainerRef:this.viewContainerRef,ariaLabel:this.agDialog,width:this.width,
      maxWidth:'94vw',maxHeight:'92dvh',panelClass:'ag-dialog',disableClose:this.locked
    })
    ref.beforeClosed().subscribe(()=>{if(this.ref===ref)this.dismissed.emit()})
  }
  ngOnDestroy(){
    const ref=this.ref
    this.ref=undefined
    ref?.close()
  }
}
