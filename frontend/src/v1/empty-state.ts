import {ChangeDetectionStrategy,Component,EventEmitter,Input,Output} from '@angular/core'
import {MatButtonModule} from '@angular/material/button'

type Scene = 'folder'|'search'|'database'|'trash'|'web'|'box'|'clock'|'backup'|'person'|'bell'|'records'

@Component({
  selector:'ag-empty',standalone:true,imports:[MatButtonModule],
  changeDetection:ChangeDetectionStrategy.OnPush,
  templateUrl:'./empty-state.html',styleUrl:'./empty-state.scss'
})
export class EmptyState {
  @Input({required:true}) scene!:Scene
  @Input({required:true}) heading=''
  @Input() hint=''
  @Input() action=''
  @Output() proceed=new EventEmitter<void>()
}
