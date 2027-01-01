// Offline UI regression against the production build. All HTTP and terminal traffic is simulated.
const {chromium}=require('playwright-core'),assert=require('node:assert/strict'),path=require('node:path')
const {current,updated}=require('./plugin-ui.cjs')
;(async()=>{
 const b=await chromium.launch({headless:true,executablePath:process.env.CHROME_PATH||undefined})
 const p=await b.newPage({reducedMotion:'reduce',viewport:{width:1240,height:820}})
 p.setDefaultTimeout(5500)
 const errors=[],pages=[]
 p.on('pageerror',e=>errors.push(e.message))
 const click=name=>p.getByRole('button',{name,exact:true}).click()
 let trash=0,fragment=0,pluginReads=0,job,individualReads=0,disconnected=false
 await p.route('**/*',async route=>{
  const req=route.request(),url=new URL(req.url()),key=url.pathname
  if(url.hostname!=='127.0.0.1')return route.abort()
  if(!key.startsWith('/api/'))return route.fulfill({
   headers:{'content-security-policy':require('./plugin-ui.cjs').csp},path:path.resolve(__dirname,'../../frontend/dist-v1',key.includes('.')?path.basename(key):'index.html')})
  let data={}
  if(key.endsWith('/login'))data={user:{username:'admin',role:'admin'},token:'fixture'}
  if(key.endsWith('/overview'))data={host:{},metrics:{timestamp:0}}
  if(key.endsWith('/tasks')){
    if(disconnected)return route.fulfill({status:503,json:{code:503,message:'任务服务重启'}})
    data={list:job?[job]:[]}
  }
  if(key.endsWith('/tasks/18/retry')){
    assert.equal(req.method(),'POST')
    job={task_id:20,kind:'site_backup',stage:'running',detail:'example.org',created_at:2}
    data={task_id:20}
  }else if(key.includes('/tasks/'))individualReads++
  if(key.endsWith('/websites'))data=req.method()==='GET'
    ?{nginx:true,list:[{domain:'example.org',enabled:true,revision:'one'}]}
    :{html:'test',revision:'one'}
  if(key.endsWith('/copies')&&req.postDataJSON().action==='backup'){
    assert.equal(req.postDataJSON().background,true)
    job={task_id:18,kind:'site_backup',stage:'running',detail:'example.org',created_at:1}
    data={task_id:18}
  }
  if(key.includes('/monitor'))data={events:[],samples:[],channels:[],pending:0}
  if(key.endsWith('/admin')){
    const q=req.postDataJSON()
    if(q.op==='panel_access')data={version:'1.3.0-alpha.1',entry:null}
    if(q.op==='panel_release')data={version:'1.3.0',newer:true,url:'https://example.org/update',hash:'a'.repeat(64)}
    if(q.op==='update_status')data={state:'idle',version:''}
    if(q.op==='panel_update'){
      assert.equal(q.scope,'background')
      job={task_id:19,kind:'panel_update',stage:'running',detail:q.name,created_at:2}
      data={task_id:19,state:'running',version:q.name}
    }
    if(q.op==='xray'){
      pluginReads++
      if(pluginReads===1){
        assert.equal(q.name,'status')
        return route.fulfill({status:503,json:{code:503,message:'插件暂不可用'}})
      }
      if(q.name==='status'){
        const done=job?.stage==='done'
        data={enabled:true,instances:[],external:true,plugin_version:done?'1.3.0':'1.3.0-alpha.2',
          plugin_ui:done?updated.manifest:undefined}
      }else if(q.name==='plugin_ui'){
        assert.equal(q.target,job?.stage==='done'?'installed':'offline')
        data=q.target==='offline'?current.data:updated.data
      }else if(q.name==='plugin_check'){
        data=pluginReads===4?{newer:false}:{newer:true,version:'1.3.0',hash:'b'.repeat(64)}
      }else{
        assert.equal(q.name,'plugin_update')
        assert.equal(q.target,'1.3.0')
        assert.equal(q.revision,'b'.repeat(64))
        job={task_id:17,kind:'xray_update',stage:'running',detail:'Xray 管理插件',created_at:1}
        data={task_id:17}
      }
    }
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
 assert.match(await p.title(),/^MintPanel/)
 assert.equal(await p.locator('.signin .brand').innerText(),'MintPanel')
 await p.locator('[name=password]').fill('fixture')
 await click('登录')
 await p.locator('ag-host .entry').first().waitFor()
 assert.equal(await p.locator('header .brand').innerText(),'MintPanel')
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
 assert.equal(pluginReads,0)
 await click('打开 Xray 管理')
 await p.getByText('插件暂不可用').waitFor()
 assert.equal(pluginReads,1)
 await p.getByRole('button',{name:'修复 MariaDB'}).waitFor()
 await click('重新检测')
 await p.getByRole('button',{name:/管理插件/}).click()
 await p.getByRole('menuitem',{name:'检查插件更新'}).click()
 await p.getByText(/管理插件 v1.3.0-alpha.2 暂无可用更新/).waitFor()
 await p.getByRole('button',{name:/管理插件/}).click()
 await p.getByRole('menuitem',{name:'检查插件更新'}).click()
 await click('确认')
 await p.getByText(/正在更新管理插件/).waitFor()
 disconnected=true
 await click('任务中心')
 await p.getByText(/正在自动重连/).waitFor()
 for(let i=0;i<2;i++){
   const failed=p.waitForResponse(r=>r.url().endsWith('/tasks')&&r.status()===503)
   await p.locator('mat-dialog-container').getByRole('button',{name:'刷新'}).click()
   await failed
 }
 disconnected=false
 job={...job,stage:'done',detail:'管理插件已更新至 1.3.0',finished_at:2}
 await p.evaluate(()=>window.dispatchEvent(new Event('online')))
 await p.locator('mat-dialog-container').getByText('管理插件已更新至 1.3.0').waitFor()
 await click('关闭')
 await p.locator('ag-xray').getByText(/管理插件已更新至 1.3.0/).waitFor()
 await p.getByRole('button',{name:/管理插件/}).click()
 await p.getByText('当前插件 v1.3.0',{exact:true}).waitFor()
 assert.equal(await p.locator('html').getAttribute('data-plugin-test'),'updated')
 await p.keyboard.press('Escape')
 console.log('PASS independent plugin update via task center')
 await click('网站')
 await click('example.org 更多操作')
 await p.getByRole('menuitem',{name:'网站备份'}).click()
 await click('立即备份')
 await p.getByText(/已提交备份任务 #18/).waitFor()
 await click('应用商店')
 await click('任务中心')
 await p.locator('mat-dialog-container').getByText('网站备份').waitFor()
 job={...job,stage:'failed',detail:'example.org · 空间不足',finished_at:2,retryable:true}
 await p.locator('mat-dialog-container').getByRole('button',{name:'刷新'}).click()
 await click('重新备份')
 await click('确认')
 await p.getByText('已提交新备份 #20').waitFor()
 job={...job,stage:'done',detail:'example.org 已完成备份',finished_at:3}
 await p.locator('mat-dialog-container').getByRole('button',{name:'刷新'}).click()
 await p.getByText('example.org 已完成备份').waitFor()
 await click('关闭')
 assert.equal(individualReads,0)
 assert.equal(pluginReads,8)
 console.log('PASS optional plugin isolation and site backup across navigation')
 await click('设置')
 await click('版本更新')
 await click('检查更新')
 await click('在线升级')
 await click('确认')
 await p.getByText(/正在升级 1.3.0/).waitFor()
 job={...job,stage:'done',detail:'面板升级完成',finished_at:4}
 await click('任务中心')
 await p.locator('mat-dialog-container').getByText('面板升级完成').waitFor()
 await click('关闭')
 await p.getByText(/上次升级已完成/).waitFor()
 assert.equal(individualReads,0)
 console.log('PASS upgrade progress shared with task center')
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
 }catch(e){console.log((await p.locator('body').innerText()).slice(0,420),pages,errors.slice(-3));throw e}
 finally{await b.close()}
})().catch(e=>{console.error(e.message);process.exitCode=1})
