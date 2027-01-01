import {Component,Input} from '@angular/core'

const paths = {
  back:'M19 12H5m6-6-6 6 6 6',
  refresh:'M20 10a8 8 0 1 0-.7 6M20 4v6h-6',
  down:'m6 9 6 6 6-6',
  add:'M5 12h14M12 5v14',
  search:'M17 10.5a6.5 6.5 0 1 1-13 0 6.5 6.5 0 1 1 13 0ZM15.5 15.5 21 21',
  nodes:'M9 3h6v5H9zM3 16h6v5H3zM15 16h6v5h-6zM12 8v4M6 16v-4h12v4',
  core:'M5 5h14v14H5zM9 9h6v6H9zM9 2v3m6-3v3M9 19v3m6-3v3M2 9h3m-3 6h3M19 9h3m-3 6h3',
  tune:'M3 7h4m4 0h10M3 17h10m4 0h4M11 7a2 2 0 1 1-4 0 2 2 0 1 1 4 0ZM17 17a2 2 0 1 1-4 0 2 2 0 1 1 4 0Z',
  reality:'M4 5.5 21 3l-5 17-5-7-7-7.5ZM11 13 21 3',
  tls:'M12 2 4 5v6c0 5 3 8 8 11 5-3 8-6 8-11V5ZM8.5 11.5l2.5 2.5 5-5',
  link:'M9 15l6-6m-5.5-2.5L12 4a5.66 5.66 0 0 1 8 8l-2.5 2.5M14.5 17.5 12 20a5.66 5.66 0 0 1-8-8l2.5-2.5',
  qr:'M3 3h6v6H3zM15 3h6v6h-6zM3 15h6v6H3zM14 14h3v3h4M14 21h3M21 21h.1M21 13h.1',
  more:'M5 12h.1M12 12h.1M19 12h.1',
  edit:'M4 16 17 3l4 4L8 20l-5 1ZM14 6l4 4',
  info:'M21 12a9 9 0 1 1-18 0 9 9 0 0 1 18 0ZM12 11v5m0-9v.1',
  check:'m4 12 5 5L20 6',
  close:'M6 6l12 12M6 18 18 6',
  pause:'M8 5v14M16 5v14',
  play:'M6 4l14 8L6 20z',
  spark:'m12 3 2.5 6.5L21 12l-6.5 2.5L12 21l-2.5-6.5L3 12l6.5-2.5zM19 2v5m-2.5-2.5h5',
  device:'M3 15V5h13v3M2 18h8M13 11h8v10h-8z'
} as const

@Component({
  selector:'xr-icon',standalone:true,
  template:'<svg viewBox="0 0 24 24" aria-hidden="true"><path [attr.d]="paths[name]" [attr.stroke-width]="name===\'more\'?3.5:1.8"/></svg>',
  styles:[':host{display:inline-flex;vertical-align:middle;flex:none}svg{width:1em;height:1em;fill:none;stroke:currentColor;stroke-linecap:round;stroke-linejoin:round}']
})
export class XrayIcon {
  @Input({required:true}) name!:keyof typeof paths
  readonly paths=paths
}
