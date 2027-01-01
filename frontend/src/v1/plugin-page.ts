import type {PluginManifest,PluginPage} from './plugin-api'

interface Bundle extends PluginManifest {gzip:string}
type Source='installed'|'offline'
type FetchBundle=(source:Source)=>Promise<Bundle>
const limit=2*1024*1024
// Cache the module only. Each visit gets a new host, session and component.
let cached:{key:string;page:PluginPage}|undefined

async function decode(bundle:Bundle,expected?:string):Promise<PluginPage>{
  if(bundle.api!==1||!/^[a-f0-9]{64}$/.test(bundle.sha256)||
    (expected&&bundle.sha256!==expected)||typeof bundle.gzip!=='string'||bundle.gzip.length>699052){
    throw Error('管理页面版本不匹配')
  }
  const bytes=Uint8Array.from(atob(bundle.gzip),c=>c.charCodeAt(0))
  if(!bytes.length||bytes.length>512*1024)throw Error('管理页面大小异常')
  const digest=await crypto.subtle.digest('SHA-256',bytes)
  const hex=Array.from(new Uint8Array(digest),x=>x.toString(16).padStart(2,'0')).join('')
  if(hex!==bundle.sha256)throw Error('管理页面校验失败')
  const reader=new Blob([bytes]).stream().pipeThrough(new DecompressionStream('gzip')).getReader()
  const chunks:BlobPart[]=[]
  let size=0
  for(;;){
    const {done,value}=await reader.read()
    if(done)break
    size+=value.byteLength
    if(size>limit){await reader.cancel();throw Error('管理页面解压超限')}
    chunks.push(value)
  }
  const url=URL.createObjectURL(new Blob(chunks,{type:'text/javascript'}))
  try{
    const page=await import(/* @vite-ignore */ url)
    if(typeof page.mount!=='function')throw Error('管理页面入口不可用')
    return page
  }finally{URL.revokeObjectURL(url)}
}

export async function loadPage(manifest:PluginManifest|undefined,fetchBundle:FetchBundle){
  if(!crypto.subtle)throw Error('请通过 HTTPS 或本机地址访问面板以校验插件页面')
  if(typeof DecompressionStream==='undefined')throw Error('请更新浏览器以加载插件页面')
  const source=manifest?'installed':'offline'
  if(manifest&&(manifest.api!==1||!/^[a-f0-9]{64}$/.test(manifest.sha256)))throw Error('管理页面版本不兼容')
  const key=manifest?.sha256??'offline'
  if(cached?.key===key)return cached.page
  const bundle=await fetchBundle(source)
  try{
    const page=await decode(bundle,manifest?.sha256)
    cached={key,page}
    return page
  }catch{
    throw Error('无法校验或打开管理页面，请重新检测或检查插件安装包')
  }
}
