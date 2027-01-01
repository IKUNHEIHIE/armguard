// UI protocol 1. Only plain data and callbacks cross the bundle boundary.
export interface PluginManifest {api:number;sha256:string}
export interface PluginStatus {enabled:boolean;plugin_version?:string;plugin_ui?:PluginManifest}
export interface PluginHost {
  status:PluginStatus
  notice:string
  request<T>(body:{name:string;target?:string;revision?:string;content?:string}):Promise<T>
  wait(id:number,signal:AbortSignal):Promise<{stage:string;detail:string}>
  close():void
  updated(message:string):void
}
export interface PluginPage {
  mount(element:HTMLElement,host:PluginHost):Promise<()=>void>
}
