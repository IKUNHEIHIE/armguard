import {signal} from '@angular/core'

const part=4*1024*1024
type Remote={name:string;size:number}
class CollisionError extends Error{}
type Action='inspect'|'read'|'start'|'status'|'part'|'finish'|'cancel'
type Checkpoint={id:string;size:number;modified:number;offset:number;hashes:string[]}
type Job={path:string;files:File[];confirmed?:number}
async function digest(bytes:ArrayBuffer){
  const hash=new Uint8Array(await crypto.subtle.digest('SHA-256',bytes))
  return Array.from(hash,x=>x.toString(16).padStart(2,'0')).join('')
}

// One request at a time. A pause completes the in-flight chunk, so the next
// request can start at an exact, server-confirmed byte position.
export class HostTransfer {
  constructor(private request:(body:Blob)=>Promise<Response>){}
  readonly paused=signal<Job|null>(null)
  readonly meter=signal<{label:string;offset:number;size:number;speed:number;upload:boolean}|null>(null)
  readonly stop=signal<''|'pause'|'cancel'>('')
  readonly committing=signal(false)
  private release?:()=>void
  readonly held=signal(false)
  toggleDownload(){
    if(this.held()){this.held.set(false);this.release?.()}
    else this.held.set(true)
  }
  cancel(){this.stop.set('cancel');this.held.set(false);this.release?.()}
  private async waitForResume(){
    if(!this.held())return
    const since=performance.now()
    await new Promise<void>(r=>this.release=r)
    this.release=undefined
    this.started+=performance.now()-since
  }
  private started=0
  private initial=0
  private ids=new Map<string,string>()
  private disposed=false
  destroy(){this.disposed=true;this.held.set(false);this.release?.();this.paused.set(null)}
  private show(label:string,file:Remote,offset:number,upload:boolean,reset=false){
    if(reset){this.started=performance.now();this.initial=offset}
    const speed=(offset-this.initial)*1000/Math.max(performance.now()-this.started,1)
    this.meter.set({label:label+' · '+file.name,offset,size:file.size,speed,upload})
  }
  private async send(path:string,file:Remote,action:Action,id?:string,offset=0,data?:Blob){
    if(this.disposed)throw Error('传输已中断')
    const line=JSON.stringify({action,path,name:file.name,size:file.size,id,offset})+'\n'
    const response=await this.request(new Blob(data?[line,data]:[line],{type:'application/octet-stream'})).catch(e=>{
      if(e instanceof TypeError||e?.name==='TimeoutError')throw Error(action==='read'?'下载中断，请检查网络后重新下载。':action==='finish'?'提交结果未知，请刷新目录核对文件。':'连接中断，请检查网络后继续上传。')
      throw e
    })
    if(!response.ok){
      if(response.status===404&&(action==='status'||action==='cancel'))return null
      const error=await response.json().catch(()=>null)
      if(response.status===413)throw Error('上传分片过大，请检查反向代理是否允许至少 5 MiB 的请求。')
      if(response.status===409&&action==='start')throw new CollisionError('目标目录已有同名项目，请改名后再上传，或在批量上传中跳过此文件。')
      throw Error(error?.message||'传输失败，HTTP '+response.status)
    }
    return response
  }
  private async command(...args:Parameters<HostTransfer['send']>):Promise<Checkpoint|null>{
    const res=await this.send(...args)
    if(!res)return null
    const result=await res.json().catch(()=>{
      if(args[2]==='finish')throw Error('未收到提交结果，请刷新目录核对文件。')
      throw Error('分片响应不完整，请检查网络后继续上传。')
    })
    if(result.code!==0)throw Error(result.message||'传输失败')
    return result.data
  }
  private async key(path:string,file:File){
    const scope=JSON.stringify([path,file.name,file.size])
    return 'ag.host.'+(crypto.subtle?await digest(new TextEncoder().encode(scope).buffer):scope)
  }
  private remember(key:string,id?:string){
    if(id)this.ids.set(key,id);else this.ids.delete(key)
    try{if(id)localStorage.setItem(key,id);else localStorage.removeItem(key)}catch{}
  }
  private lookup(key:string){
    try{return this.ids.get(key)||localStorage.getItem(key)||undefined}catch{return this.ids.get(key)}
  }
  async discard(job:Job){
    const file=job.files[0],key=await this.key(job.path,file),id=this.lookup(key)
    if(id){
      // Cancellation doesn't need to hash the partial upload.
      await this.command(job.path,file,'cancel',id)
      this.remember(key)
    }
    this.paused.set(null)
  }
  async upload(job:Job,resolve:(file:File,old:Checkpoint)=>Promise<import('./dialogs').Collision>){
    let uploaded=0
    this.stop.set('');this.paused.set(null)
    let i=0
    try{
      for(;i<job.files.length;i++){
        const path=job.path;let file=job.files[i],key=await this.key(path,file)
        if(file.size>8*1024**3)throw Error('单个文件不能超过 8 GiB')
        let id=this.lookup(key),offset=0
        this.show('准备上传',file,0,true,true)
        if(id){
          if(!crypto.subtle)throw Error('请使用 HTTPS 续传，或取消后重新上传')
          this.show('核对分片',file,0,true,true)
          while(!this.stop()){
            const status=await this.command(path,file,'status',id,offset)
            if(!status){this.remember(key);id=undefined;offset=0;break}
            if(status.offset>file.size||status.offset<offset||(!status.hashes.length&&offset!==status.offset))throw Error('续传位置无效')
            for(const expected of status.hashes){
              if(this.stop()||this.disposed)break
              const next=Math.min(offset+part,status.offset)
              if(await digest(await file.slice(offset,next).arrayBuffer())!==expected)throw Error('已上传部分与所选文件不同。请取消任务清理临时文件，再重新上传。')
              offset=next;this.show('核对分片',file,offset,true)
            }
            if(this.disposed)throw Error('上传已暂停')
            if(offset===status.offset)break
          }
        }
        if(!id&&!this.stop()){
          try{id=(await this.command(path,file,'start'))!.id}
          catch(e){
            if(!(e instanceof CollisionError))throw e
            const old=await this.command(path,file,'inspect')
            if(!old)throw e
            const choice=await resolve(file,old)
            if(this.disposed)throw Error('上传中止')
            if(choice==='cancel'){this.stop.set('cancel');return uploaded}
            if(choice==='skip')continue
            if(choice==='both'){
              const pos=file.name.lastIndexOf('.'),cut=pos>0?pos:file.name.length
              const name=file.name.slice(0,cut)+' ('+Date.now()+')'+file.name.slice(cut)
              job.files[i]=file=new File([file],name,{lastModified:file.lastModified,type:file.type})
              key=await this.key(path,file)
            }
            id=(await this.command(path,file,'start',choice==='replace'?old.id:undefined))!.id
          }
          this.remember(key,id)
        }
        this.show('上传中',file,offset,true,true)
        while(offset<file.size&&!this.stop()){
          const end=Math.min(file.size,offset+part)
          const result=await this.command(path,file,'part',id,offset,file.slice(offset,end))
          if(result?.offset!==end)throw Error('分片进度异常')
          offset=end;this.show('上传中',file,offset,true)
        }
        if(this.stop()){
          const remaining={path,files:job.files.slice(i),confirmed:offset}
          if(this.stop()==='cancel')await this.discard(remaining)
          else this.paused.set(remaining)
          return uploaded
        }
        this.committing.set(true)
        this.show('正在保存',file,offset,true)
        try{await this.command(path,file,'finish',id)}
        finally{this.committing.set(false)}
        this.remember(key);uploaded++
      }
      return uploaded
    }catch(e){
      if(!this.disposed)this.paused.set({path:job.path,files:job.files.slice(i),confirmed:this.meter()?.offset})
      const reason=e instanceof Error?e.message:'上传中断'
      throw Error((uploaded?'已上传 '+uploaded+' 个文件。':'')+reason)
    }finally{this.meter.set(null)}
  }

  async preview(path:string,file:Remote,type:string){
    const blob=await this.download(path,file,type)
    if(!blob)throw Error('图片读取已取消')
    return URL.createObjectURL(blob)
  }
  async download(path:string,file:Remote,previewType=''){
    const picker=(window as Window & {showSaveFilePicker?:(o:{suggestedName:string})=>Promise<FileSystemFileHandle>}).showSaveFilePicker
    if(file.size>64*1024**2&&!picker)throw Error('大文件需使用支持直接保存到磁盘的浏览器')
    let writer:FileSystemWritableFileStream|undefined
    const chunks:BlobPart[]=[]
    let offset=0,id:string|undefined
    this.stop.set('')
    try{
      if(file.size>16*1024**2&&picker)writer=await (await picker.call(window,{suggestedName:file.name})).createWritable()
      this.show('下载中',file,0,false,true)
      do{
        if(this.held())await this.waitForResume()
        if(this.stop()||this.disposed){await writer?.abort();return}
        const res=(await this.send(path,file,'read',id,offset))!
        const revision=res.headers.get('x-file-revision')
        if(!revision||(id&&revision!==id))throw Error('文件已变化，请刷新目录')
        id=revision
        const block=await res.arrayBuffer().catch(()=>{throw Error('分片未接收完整，请检查网络后重新下载。')})
        if(block.byteLength!==Math.min(part,file.size-offset))throw Error('下载中断，请重试')
        if(this.stop()||this.disposed){await writer?.abort();return}
        if(writer)await writer.write(block);else chunks.push(block)
        offset+=block.byteLength;this.show('下载中',file,offset,false)
      }while(offset<file.size)
      if(this.held())await this.waitForResume()
      if(this.stop()||this.disposed){await writer?.abort();return}
      if(previewType)return new Blob(chunks,{type:previewType})
      if(writer)await writer.close()
      else{
        const a=document.createElement('a')
        a.href=URL.createObjectURL(new Blob(chunks,{type:'application/octet-stream'}));a.download=file.name;a.click()
        setTimeout(()=>URL.revokeObjectURL(a.href),30000)
      }
    }catch(e){
      await writer?.abort().catch(()=>{})
      if(!(e instanceof DOMException&&e.name==='AbortError')){
        throw Error('下载 '+file.name+' 中断，已接收 '+offset+' / '+file.size+' 字节。'+(e instanceof Error?e.message:'请重试'))
      }
    }finally{this.held.set(false);this.meter.set(null)}
  }
}
