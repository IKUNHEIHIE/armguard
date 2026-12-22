import {Component,ElementRef,EventEmitter,Input,Output,ViewChild,inject,signal} from '@angular/core'
import {NgTemplateOutlet} from '@angular/common'
import {FormsModule} from '@angular/forms'
import {MatButtonModule} from '@angular/material/button'
import {MatCheckboxModule} from '@angular/material/checkbox'
import {MatFormFieldModule} from '@angular/material/form-field'
import {MatInputModule} from '@angular/material/input'
import {DialogIcon,Dialogs,PanelDialog} from './dialogs'

interface DocumentTab{
  path:string;name:string;body:string;original:string;before:string;revision?:string
  crlf:boolean;bytes:number;position:number;scroll:number
}

@Component({
 selector:'ag-host-editor',standalone:true,
 imports:[NgTemplateOutlet,MatButtonModule,MatCheckboxModule,FormsModule,MatFormFieldModule,MatInputModule,DialogIcon,PanelDialog],
 templateUrl:'./host-editor.html',styleUrl:'./host-editor.scss'
})
export class HostEditor{
 @Input({required:true}) api!:<T>(url:string,method:string,body:object)=>Promise<T>
 @Input() blocked=false
 @Output() saved=new EventEmitter<string>()
 @ViewChild('editor') editor?:ElementRef<HTMLTextAreaElement>
 @ViewChild('draftActions') set draftActions(actions:ElementRef<HTMLElement>|undefined){
   if(actions)requestAnimationFrame(()=>actions.nativeElement.scrollIntoView({block:'center'}))
 }
 private dialogs=inject(Dialogs)
 tabs:DocumentTab[]=[]
 current=signal<DocumentTab|null>(null)
 busy=signal(false)
 error=signal('')
 readonly feedback=signal('')
 readonly conflict=signal(false)
 private paintFrame=0
 private cursorFrame=0
 private resize?:ResizeObserver
 private encoder=new TextEncoder()
 ngOnDestroy(){this.resize?.disconnect();cancelAnimationFrame(this.paintFrame);cancelAnimationFrame(this.cursorFrame)}
 needle=''
 wrap=true
 readonly tokens=signal<{text:string;color:string}[]>([])
 live=true
 composing=false
 sync(area:HTMLTextAreaElement){
   const layer=area.previousElementSibling
   if(layer instanceof HTMLPreElement){
     layer.style.width=area.clientWidth+2+'px'
     layer.scrollTop=area.scrollTop;layer.scrollLeft=area.scrollLeft
   }
 }
 highlight(text:string){
   if(!this.live||text.length>131072){this.tokens.set([]);return}
   const pattern=/(\/\/[^\n]*|#[^\n]*)|("(?:\\.|[^"\\\n])*"|'(?:\\.|[^'\\\n])*')|(\b(?:function|var|let|const|export|import|from|class|if|else|while|for|in|return|async|await|def|fn|pub|server|location|listen|include|proxy_pass|true|false|null)\b|<\/?[\w-]+)|(\b\d+(?:\.\d+)?\b)/g
   const parts:{text:string;color:string}[]=[]
   let start=0
   for(const m of text.matchAll(pattern)){
     if(parts.length>=3500)break
     if(m.index>start)parts.push({text:text.slice(start,m.index),color:'inherit'})
     parts.push({text:m[0],color:m[1]?'var(--muted)':m[2]?'light-dark(#13774a,#91dfbe)':m[3]?'var(--accent)':'light-dark(#b54909,#ffc085)'})
     start=m.index+m[0].length
   }
   parts.push({text:text.slice(start),color:'inherit'})
   this.tokens.set(parts)
   cancelAnimationFrame(this.paintFrame)
   this.paintFrame=requestAnimationFrame(()=>{if(this.editor)this.sync(this.editor.nativeElement)})
 }
 match=''
 line=1
 column=1
 dirty(d:DocumentTab){return d.name!==d.original||d.body!==d.before}
 get unfinished(){return this.busy()||this.tabs.some(d=>this.dirty(d))}
 resume(path:string,name:string){
   const tab=this.tabs.find(d=>d.path===path&&d.original===name&&d.revision)
   if(tab)this.show(tab)
   return !!tab
 }
 open(path:string,name='',body='',revision?:string){
   if(this.tabs.length>=8)throw Error('最多同时打开 8 个文本，请先关闭一个标签')
   const crlf=body.includes('\r\n')&&!/(^|[^\r])\n/.test(body)
   const bytes=this.encoder.encode(body).length
   if(crlf)body=body.replace(/\r\n/g,'\n')
   const doc={path,name,body,revision,crlf,original:revision?name:'',before:revision?body:'',bytes,position:0,scroll:0}
   this.tabs.push(doc);this.show(doc)
 }
 content(doc:DocumentTab){return doc.crlf?doc.body.replace(/\n/g,'\r\n'):doc.body}
 update(doc:DocumentTab,value:string){
   doc.body=value;doc.bytes=this.encoder.encode(this.content(doc)).length;this.match=''
   this.feedback.set('')
   this.highlight(value)
 }
 show(doc:DocumentTab|null){
   if(this.busy())return
   const old=this.current(),area=this.editor?.nativeElement
   if(old&&area){old.position=area.selectionStart;old.scroll=area.scrollTop}
   this.resize?.disconnect()
   this.feedback.set('');this.conflict.set(false);this.composing=false
   this.tokens.set([]);this.current.set(doc);this.error.set('');this.match='';this.needle=''
   if(!doc)return
   this.highlight(doc.body)
   requestAnimationFrame(()=>{
     const el=this.editor?.nativeElement
     if(!el||this.current()!==doc)return
     this.resize=new ResizeObserver(()=>this.sync(el))
     this.resize.observe(el)
     el.setSelectionRange(doc.position,doc.position);el.scrollTop=doc.scroll;this.cursor(el)
     if(doc.revision)el.focus()
   })
 }
 async close(doc:DocumentTab){
   if(this.busy()||this.dirty(doc)&&!await this.dialogs.confirm('当前标签尚未保存，其他标签不受影响。','放弃修改？'))return
   this.remove(doc)
 }
 private remove(doc:DocumentTab){
   const i=this.tabs.indexOf(doc)
   if(i<0)return
   this.tabs.splice(i,1)
   if(this.current()===doc)this.show(this.tabs[Math.min(i,this.tabs.length-1)]??null)
 }
 downloadDraft(doc:DocumentTab){
   const a=document.createElement('a')
   a.href=URL.createObjectURL(new Blob([this.content(doc)],{type:'text/plain;charset=utf-8'}))
   a.download=doc.name||'draft.txt';a.click()
   setTimeout(()=>URL.revokeObjectURL(a.href),30000)
 }
 async reload(doc:DocumentTab){
   if(this.busy()||!doc.revision||!await this.dialogs.confirm('将放弃本地修改。需要保留内容时请先下载草稿。','重新读取服务器文件？'))return
   this.busy.set(true)
   try{
     const r=await this.api<{content:string;revision:string}>('/admin','POST',{op:'read',scope:'system',path:doc.path,name:doc.name})
     const i=this.tabs.indexOf(doc)
     this.tabs.splice(i,1)
     this.busy.set(false)
     this.open(doc.path,doc.name,r.content,r.revision)
     this.feedback.set('已读取最新内容')
   }catch(e){this.error.set(e instanceof Error?e.message:'读取失败，草稿已保留')}
   finally{this.busy.set(false)}
 }
 async save(doc:DocumentTab,workspace=false,keepOpen=false){
   if(this.busy()||!doc.name||doc.bytes>(workspace?49152:1048576)||!workspace&&!this.dirty(doc))return
   this.error.set('');this.busy.set(true)
   try{
     if(doc.name.includes('/'))throw Error('请填写文件名')
     let revision:string|undefined
     if(workspace)await this.api('/files/content','PUT',{path:doc.name,content:this.content(doc)})
     else{
       const r=await this.api<{revision?:string}>('/admin','POST',{op:'save',scope:'system',path:doc.path,name:doc.name,content:this.content(doc),revision:doc.revision})
       revision=r.revision
     }
     this.busy.set(false)
     if(keepOpen&&revision){
       doc.before=doc.body;doc.original=doc.name;doc.revision=revision
       this.conflict.set(false);this.feedback.set('已保存')
       this.editor?.nativeElement.focus()
     }else this.remove(doc)
     this.saved.emit(workspace?'已另存至工作区根目录 · '+doc.name:'已保存 /'+[doc.path,doc.name].filter(Boolean).join('/'))
   }catch(e){
     this.conflict.set(!workspace&&!!doc.revision&&e instanceof Error&&'status' in e&&e.status===409)
     this.error.set((e instanceof Error?e.message:'保存失败')+' · 草稿已保留')
   }finally{this.busy.set(false)}
 }
 cursor(editor:HTMLTextAreaElement){
   cancelAnimationFrame(this.cursorFrame)
   this.cursorFrame=requestAnimationFrame(()=>{
     if(this.editor?.nativeElement===editor)this.position(editor)
   })
 }
 private position(editor:HTMLTextAreaElement){
   const text=editor.value,end=editor.selectionStart
   let start=0,line=1
   for(let i=text.indexOf('\n');i!==-1&&i<end;i=text.indexOf('\n',start)){
     line++;start=i+1
   }
   this.line=line;this.column=end-start+1
 }
 locate(editor:HTMLTextAreaElement,back=false){
   if(!this.needle)return
   const text=editor.value,q=this.needle
   let i=back?(editor.selectionStart?text.lastIndexOf(q,editor.selectionStart-1):-1):text.indexOf(q,editor.selectionEnd)
   if(i<0)i=back?text.lastIndexOf(q):text.indexOf(q)
   if(i<0){this.match='没有找到匹配内容';return}
   this.match=''
   editor.focus()
   editor.setSelectionRange(i,i+q.length)
   this.position(editor)
   if(!this.wrap)editor.scrollTop=Math.max(0,(this.line-1)*parseFloat(getComputedStyle(editor).lineHeight)-editor.clientHeight/2)
 }
}
