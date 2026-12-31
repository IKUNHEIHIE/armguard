// Offline UI regression against the production build. All HTTP and terminal traffic is simulated.
const {chromium}=require('playwright-core'),assert=require('node:assert/strict'),path=require('node:path')
;(async()=>{
 const b=await chromium.launch({headless:true,executablePath:process.env.CHROME_PATH||undefined})
 const p=await b.newPage({viewport:{width:1240,height:820}})
 p.setDefaultTimeout(5500)
 const errors=[],pages=[]
 p.on('pageerror',e=>errors.push(e.message))
 const click=name=>p.getByRole('button',{name,exact:true}).click()
 let trash=0,fragment=0
 await p.route('**/*',async route=>{
  const req=route.request(),url=new URL(req.url()),key=url.pathname
  if(url.hostname!=='127.0.0.1')return route.abort()
  if(!key.startsWith('/api/'))return route.fulfill({path:path.resolve(__dirname,'../../frontend/dist-v1',key.includes('.')?path.basename(key):'index.html')})
  let data={}
  if(key.endsWith('/login'))data={user:{username:'admin',role:'admin'},token:'fixture'}
  if(key.endsWith('/overview'))data={host:{},metrics:{timestamp:0}}
  if(key.endsWith('/tasks'))data={list:[]}
  if(key.includes('/monitor'))data={events:[],samples:[],channels:[],pending:0}
  if(key.endsWith('/admin')){
    const q=req.postDataJSON()
    if(q.op==='modules')data={running:false,mariadb:false,pgsql:false,web:false,docker:false,states:{mariadb:'repair',pgsql:'external'},last:'mariadb native_start',hint:'MariaDB 启动失败，请检查 3306 端口'}
    if(q.op==='list'){
      pages.push(q.target)
      const n=Number(q.target.split(':')[0])
      data={entries:Array.from({length:n?2:100},(_,i)=>({name:'row'+(n+i),kind:'file',uid:0,gid:0,size:15,mode:'0640',modified:123456})),truncated:!n}
    }
    if(q.op==='trash'&&++trash===2)return route.fulfill({status:409,json:{code:409,message:'模拟文件冲突'}})
  }
  if(key.endsWith('/transfer')){
   const q=JSON.parse(req.postDataBuffer().toString('utf8',0,350).split('\n')[0])
   if(q.action==='start')data={id:'fixture'}
   if(q.action==='part'){
    if(++fragment===2)return route.abort()
    data={offset:4194304}
   }
  }
  await route.fulfill({json:{code:0,data}})
 })
 await p.addInitScript(()=>{
  window.connections=0
  window.WebSocket=class{
   static OPEN=1
   readyState=1
   constructor(){window.connections++;window.link=this;setTimeout(()=>this.onopen?.(),30)}
   send(t){if(t==='fixture')this.onmessage({data:'ready'})}
   close(){this.readyState=3}
  }
 })
 try{
 await p.goto('http://127.0.0.1:18089/files')
 await p.locator('[name=password]').fill('fixture')
 await click('登录')
 await p.locator('ag-host .entry').first().waitFor()
 assert.equal(await p.locator('ag-host .entry').count(),100)
 await click('下一页')
 await p.locator('[aria-label="选择 row100"]').waitFor()
 assert.equal(await p.locator('ag-host .entry').count(),2)
 assert.deepEqual(pages.slice(0,2),['0:100','100:100'])
 await p.locator('[aria-label="全选当前页"]').check()
 await click('批量移除')
 await click('确认')
 await p.locator('ag-host .alert').filter({hasText:'失败 1 项'}).waitFor()
 assert.equal(await p.locator('[aria-label="选择 row101"]').isChecked(),true)
 console.log('PASS 100 rows, paging, partial failure and selection')
 await p.locator('ag-host input[type=file]').first().setInputFiles({name:'demo.dat',mimeType:'application/octet-stream',buffer:Buffer.alloc(4194404)})
 await p.getByText(/已确认 4\.0 MiB/).waitFor()
 await click('取消上传')
 await p.getByText('已取消上传',{exact:true}).waitFor()
 console.log('PASS interrupted upload and cancellation')
 await click('应用商店')
 await p.getByText(/MariaDB 启动失败/).waitFor()
 await click('修复 MariaDB')
 await p.getByText(/将继续初始化本机数据库/).waitFor()
 await click('取消')
 console.log('PASS store failure and repair confirmation')
 await click('终端')
 const ready=()=>p.locator('ag-terminal-session [role=status]').filter({hasText:'已连接'}).waitFor()
 await ready()
 await click('全屏')
 await p.setViewportSize({width:390,height:480})
 await p.waitForTimeout(200)
 assert.ok(await p.locator('.console.expanded').evaluate(e=>e.getBoundingClientRect().height<=480))
 await p.evaluate(()=>window.link.onclose({code:1006}))
 await p.getByText('取消重连').last().waitFor()
 await ready()
 assert.equal(await p.evaluate(()=>window.connections),2)
 await p.evaluate(()=>{Object.defineProperty(navigator,'onLine',{configurable:true,value:false});window.link.onclose({code:1006})})
 await p.getByText(/联网后将新建会话/).last().waitFor()
 await click('退出全屏')
 await click('取消重连')
 await p.evaluate(()=>{delete navigator.onLine;window.dispatchEvent(new Event('online'))})
 await p.waitForTimeout(4200)
 assert.equal(await p.evaluate(()=>window.connections),2)
 assert.deepEqual(errors,[])
 console.log('PASS initial connection, mobile fullscreen, retry and offline cancellation')
 }catch(e){console.log((await p.locator('body').innerText()).slice(0,420),errors.slice(-3));throw e}
 finally{await b.close()}
})().catch(e=>{console.error(e.message);process.exitCode=1})
