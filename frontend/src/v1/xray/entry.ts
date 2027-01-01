import {APP_ID,createComponent} from '@angular/core'
import {createApplication} from '@angular/platform-browser'
import type {PluginHost} from '../plugin-api'
import {XrayManager} from './manager'

// The panel never imports this Angular runtime. It only calls mount and dispose.
export async function mount(element:HTMLElement,host:PluginHost){
  const app=await createApplication({providers:[{provide:APP_ID,useValue:'xray'}]})
  try{
    const ref=createComponent(XrayManager,{hostElement:element,environmentInjector:app.injector})
    ref.setInput('host',host)
    app.attachView(ref.hostView)
    ref.changeDetectorRef.detectChanges()
    return ()=>app.destroy()
  }catch(error){
    app.destroy()
    throw error
  }
}
