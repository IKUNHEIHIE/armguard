// No network or credentials. Exercise the bundled editor against both plugin reply formats.
const {chromium}=require('playwright-core')
const assert=require('node:assert/strict'),path=require('node:path')
;(async()=>{
 const browser=await chromium.launch({headless:true,executablePath:process.env.CHROME_PATH||undefined})
 try{
  const page=await browser.newPage({reducedMotion:'reduce',viewport:{width:1160,height:900}})
  page.setDefaultTimeout(6500)
  const errors=[],requests=[]
  page.on('pageerror',e=>errors.push(e.message))
  const instance={managed:true,supported:true,unit:'xray.service',version:'fixture',nodes:[],sharedReady:true,port:8443,revision:'fixture'}
  await page.route('**/*',async r=>{
   const req=r.request(),url=new URL(req.url()),key=url.pathname
   if(url.hostname!=='127.0.0.1')return r.abort()
   if(!key.startsWith('/api/'))return r.fulfill({path:path.resolve(__dirname,'../../frontend/dist-v1',key.includes('.')?path.basename(key):'index.html')})
   let data={}
   if(key.endsWith('/login'))data={user:{username:'admin',role:'admin'},token:'fixture'}
   if(key.endsWith('/overview'))data={host:{},metrics:{timestamp:0}}
   if(key.endsWith('/tasks'))data={list:[]}
   if(key.includes('/monitor'))data={events:[],samples:[],channels:[],pending:0}
   if(key.endsWith('/admin')){
    const q=req.postDataJSON()
    if(q.op==='modules')data={states:{},running:false}
    if(q.op==='xray'){
     if(q.name==='status')data={enabled:true,instances:[instance],plugin_version:'1.4.1'}
     else if(q.name==='inspect')data=instance
     else if(q.name==='probe'){
      requests.push(JSON.parse(q.content))
      data=requests.length===1
       ?{names:[],results:[{name:'owned.example',ms:8,source:'托管网站'}],network:{region:'US',ipv4:'192.0.2.1'},cached:true,alternatePort:8443}
       :{names:[],results:[{name:'second.example',ms:13}]}
     }else throw Error('Unexpected Xray operation '+q.name)
    }
   }
   return r.fulfill({json:{code:0,data}})
  })
  const click=name=>page.getByRole('button',{name,exact:true}).click()
  await page.goto('http://127.0.0.1:18089/store')
  await page.locator('[name=password]').fill('fixture')
  await click('登录')
  await click('打开 Xray 管理')
  await click('新建节点')
  await page.getByText(/已为新节点建议端口 8443/).waitFor()
  const field=page.getByPlaceholder('授权的 HTTPS 站点')
  assert.equal(await field.inputValue(),'owned.example')
  assert.equal(requests[0].suggestPort,true)
  assert.equal(requests[0].refresh,false)
  await field.fill('manual.example')
  await click('重新检测')
  await page.getByRole('button',{name:/second.example/}).waitFor()
  assert.equal(requests[1].refresh,true)
  assert.equal(requests[1].port,8443)
  assert.equal(await field.inputValue(),'manual.example')
  await page.getByRole('button',{name:/second.example/}).click()
  assert.equal(await field.inputValue(),'second.example')
  await click('取消')
  await page.setViewportSize({width:390,height:840})
  await click('新建节点')
  await page.getByRole('button',{name:/second.example/}).waitFor()
  assert.equal(await field.inputValue(),'second.example')
  assert.equal(await page.locator('.editor').evaluate(el=>el.scrollWidth<=el.clientWidth+1),true)
  assert.deepEqual(errors,[])
  console.log('PASS suggested port, manual override, force refresh, legacy reply and mobile layout')
 }finally{await browser.close()}
})().catch(e=>{console.error(e);process.exitCode=1})
