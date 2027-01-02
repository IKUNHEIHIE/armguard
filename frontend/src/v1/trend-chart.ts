import {Component,EventEmitter,Input,Output} from '@angular/core'
import {DatePipe} from '@angular/common'
import {plotSeries,rate,sampleCursor} from './trend'

type Metric='cpu'|'memory'|'disk'|'rx'|'tx'
type Sample={at:number}&Partial<Record<Metric,number|null>>
let nextId=0

@Component({
  selector:'ag-trend-chart',standalone:true,imports:[DatePipe],
  template:`
    <div class="frame">
      <div class="scale" aria-hidden="true">
        @for(tick of [1,.5,0];track tick){<span>{{network?rate(tick*scale):tick*100+'%'}}</span>}
      </div>
      <div class="plot" (pointermove)="preview.emit(time($event))" (pointerleave)="preview.emit(null)"
        (pointercancel)="preview.emit(null)" (click)="pick.emit(time($event))">
        <svg viewBox="0 0 600 150" preserveAspectRatio="none" role="img" [attr.aria-label]="label">
          <path d="M0 0H600 M0 37.5H600 M0 75H600 M0 112.5H600 M0 150H600" stroke="var(--line)" stroke-dasharray="4 4" fill="none"/>
          @for(line of lines;track line.key){
            <g [style.color]="inks[line.key]">
              <defs>
                <linearGradient [attr.id]="id+line.key" x1="0" y1="0" x2="0" y2="1">
                  <stop stop-color="currentColor" stop-opacity=".17"/>
                  <stop offset="1" stop-color="currentColor" stop-opacity=".01"/>
                </linearGradient>
              </defs>
              <path [attr.d]="line.area" [attr.fill]="'url(#'+id+line.key+')'"/>
              <path class="line" [attr.d]="line.line"/>
            </g>
          }
          @if(threshold!=null){
            <path [attr.d]="'M0 '+(150-threshold*1.5)+'H600'" stroke="var(--threshold)" stroke-dasharray="5 5"/>
          }
        </svg>
        @if(cursor.active){<i [style.left.%]="cursor.x"></i>}
        @for(line of lines;track line.key){
          @let value=cursor.point[line.key];
          @if(value!=null){<em [style.background]="inks[line.key]" [style.left.%]="cursor.x" [style.bottom.%]="value*100/scale"></em>}
        }
      </div>
      <div class="times">
        @if(cursor.start!==cursor.end){
          <span>{{cursor.start*1000|date:format}}</span>
          <span>{{(cursor.start+cursor.end)*500|date:format}}</span>
        }@else{<span>等待更多采样</span>}
        <span>{{cursor.end*1000|date:format}}</span>
      </div>
    </div>
  `,
  styleUrl:'./trend-chart.scss'
})
export class TrendChart{
  @Input({required:true}) lines!:ReturnType<typeof plotSeries<Metric>>[]
  @Input({required:true}) cursor!:ReturnType<typeof sampleCursor<Sample>>
  @Input({required:true}) label!:string
  @Input() format='HH:mm'
  @Input() scale=100
  @Input() network=false
  @Input() threshold:number|null=null
  @Output() preview=new EventEmitter<number|null>()
  @Output() pick=new EventEmitter<number>()
  readonly id='trend-'+(++nextId)+'-'
  readonly inks={cpu:'var(--cpu)',memory:'var(--ram)',disk:'var(--disk)',rx:'var(--cpu)',tx:'var(--ram)'}
  readonly rate=rate
  time(e:MouseEvent){
    const rect=(e.currentTarget as HTMLElement).getBoundingClientRect()
    const fraction=Math.min(1,Math.max(0,(e.clientX-rect.left)/(rect.width||1)))
    const {start,end}=this.cursor
    return start+fraction*(end-start)
  }
}
