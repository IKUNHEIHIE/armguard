// No network or credentials. Exercise the bundled editor against both plugin reply formats.
const {chromium}=require('playwright-core')
const assert=require('node:assert/strict'),path=require('node:path')
const {current}=require('./plugin-ui.cjs')
;(async()=>{
 const browser=await chromium.launch({headless:true,executablePath:process.env.CHROME_PATH||undefined})
 try{
  const page=await browser.newPage({reducedMotion:'reduce',viewport:{width:1160,height:900}})
  page.setDefaultTimeout(6500)
  const errors=[],requests=[],pages=[],saved=[]
  let broken=false,enabled=false
  page.on('pageerror',e=>errors.push(e.message))
  page.on('console',message=>{if(message.type()==='error')console.error(message.text())})
  const instance={managed:true,supported:true,unit:'xray.service',version:'fixture',nodes:[],address:'192.0.2.1',sharedReady:true,port:8443,socksPort:1081,revision:'fixture'}
  await page.route('**/*',async r=>{
   const req=r.request(),url=new URL(req.url()),key=url.pathname
   if(url.hostname!=='127.0.0.1')return r.abort()
   if(!key.startsWith('/api/'))return r.fulfill({
    headers:{'content-security-policy':require('./plugin-ui.cjs').csp},path:path.resolve(__dirname,'../../frontend/dist-v1',key.includes('.')?path.basename(key):'index.html')})
   let data={}
   if(key.endsWith('/login'))data={user:{username:'admin',role:'admin'},token:'fixture'}
   if(key.endsWith('/overview'))data={host:{},metrics:{timestamp:0}}
   if(key.endsWith('/tasks'))data={list:[]}
   if(key.includes('/monitor'))data={events:[],samples:[],channels:[],pending:0}
   if(key.endsWith('/admin')){
    const q=req.postDataJSON()
    if(q.op==='modules')data={states:{},running:false}
    if(q.op==='xray'){
     if(q.name==='status'&&!enabled)data={enabled:false,instances:[]}
     else if(q.name==='status'||q.name==='enable'){
       enabled=true
       data={enabled,instances:[instance],plugin_version:'1.4.2',
         plugin_ui:broken?{api:1,sha256:'0'.repeat(64)}:current.manifest}
     }
     else if(q.name==='plugin_ui'){
       pages.push(q.target)
       data=broken&&q.target==='installed'?{...current.data,sha256:'0'.repeat(64)}:current.data
     }
     else if(q.name==='inspect')data=instance
     else if(q.name==='certs'){
      const {domain}=JSON.parse(q.content)
      data={certs:[{id:'self/'+domain,expires:'2030-01-01',pem:'fixture'}],certbot:false,webroot:false}
     }
     else if(q.name==='save'){
      const params=JSON.parse(q.content)
      saved.push(params)
      if(params.protocol==='socks'){
       instance.active=true
       instance.checked=true
       instance.nodes=[
        {id:'tag:original',name:'新加坡节点',host:'sg.example.org',network:'xhttp',shared:true,port:24443,publicPort:443,protocol:'vless',security:'reality',bound:true,disabled:false,devices:['手机','电脑']},
        {id:'tag:tls',name:'个人电脑',host:'pc.example.org',network:'ws',port:8443,protocol:'vless',security:'tls',expiry:'2030-03-15',bound:true,disabled:false,devices:['电脑']},
        {id:'tag:local',name:'本机代理',host:'127.0.0.1',network:'tcp',port:1081,protocol:'socks',security:'none',bound:true,disabled:false,devices:['本机']},
        {id:'tag:off',name:'备用节点',host:'2001:db8::2',network:'tcp',port:9443,protocol:'vmess',security:'tls',bound:null,disabled:true,devices:['备用']}
       ]
      }
      data=instance
     }
     else if(q.name==='node'){
      data={inbound:{listen:'0.0.0.0',settings:{users:[{id:'test-id'}]},streamSettings:{method:'xhttp',security:'reality',realitySettings:{target:'owned.example:443',serverNames:['owned.example']},xhttpSettings:{path:'/original',host:'http.example',mode:'stream-up'}}},
       transport:{network:'xhttp',path:'/original',host:'http.example',mode:'stream-up'},meta:{}}
     }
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
  await page.getByRole('button',{name:'安装插件'}).waitFor()
  assert.deepEqual(pages,[])
  await click('安装插件')
  await click('新建节点')
  await page.getByText(/已为新节点建议端口 8443/).waitFor()
  const field=page.getByPlaceholder('授权的 HTTPS 站点')
  assert.equal(await field.inputValue(),'owned.example')
  assert.equal(await page.getByPlaceholder('服务器公网域名或 IP').count(),0)
  await page.getByRole('button',{name:/修改连接/}).click()
  assert.equal(await page.getByPlaceholder('服务器公网域名或 IP').inputValue(),'192.0.2.1')
  await page.getByRole('button',{name:/收起/}).click()
  assert.equal(requests[0].suggestPort,true)
  assert.equal(requests[0].refresh,false)
  await field.fill('manual.example')
  await click('重新检测')
  await page.getByRole('button',{name:/second.example/}).waitFor()
  assert.equal(requests[1].refresh,true)
  assert.equal(requests[1].port,8443)
  assert.equal(await field.inputValue(),'manual.example')
  await page.getByRole('button',{name:/second.example/}).click()
  await page.waitForFunction(()=>document.querySelector('input[placeholder="授权的 HTTPS 站点"]')?.value==='second.example')
  assert.equal(await field.inputValue(),'second.example')
  const create=async()=>{
    await click('创建并启动')
    await page.locator('.editor').waitFor({state:'detached'})
    return saved.at(-1)
  }
  const reality=await create()
  assert.equal(reality.vision,true)
  assert.equal(reality.network,'tcp')
  assert.equal(reality.path,undefined)
  assert.equal(reality.fingerprint,'chrome')
  assert.equal(reality.sni,'second.example')
  assert.equal(reality.dest,reality.sni)
  assert.equal(reality.cert,undefined)
  const customCreate=async()=>{await click('新建节点');await click('自定义创建')}
  const presets=page.getByRole('group',{name:'常用预设'})
  const preset=async name=>{
   await presets.getByRole('button',{name}).click()
   await presets.getByRole('button',{name,pressed:true}).waitFor()
  }
  await click('新建节点')
  await presets.waitFor()
  assert.equal(await presets.getByRole('button').count(),6)
  await preset(/VLESS.*REALITY.*XHTTP/)
  await field.fill('user.example')
  assert.equal(await page.getByLabel('传输路径').count(),0)
  const quickHttp=await create()
  assert.equal(quickHttp.network,'xhttp')
  assert.equal(quickHttp.mode,'auto')
  assert.equal(quickHttp.path,'/xhttp')
  assert.equal(quickHttp.dest,'user.example')
  assert.equal(quickHttp.vision,undefined)
  for(const [name,protocol,network] of [[/VLESS.*TLS.*XHTTP/,'vless','xhttp'],[/VLESS.*TLS.*WebSocket/,'vless','ws'],[/VMess.*TLS.*WebSocket/,'vmess','ws']]){
   await click('新建节点')
   await preset(name)
   await page.locator('select[aria-label="选择证书"]').waitFor()
   const q=await create()
   assert.equal(q.protocol,protocol)
   assert.equal(q.network,network)
   assert.equal(q.security,'tls')
   assert.equal(q.path,'/'+network)
   assert.equal(q.cert,'self/192.0.2.1')
   assert.deepEqual(q.alpn,network==='ws'?['http/1.1']:['h2','http/1.1'])
  }
  await click('新建节点')
  await preset(/VLESS.*REALITY.*XHTTP/)
  await field.fill('user.example')
  await click('自定义创建')
  assert.equal(await field.inputValue(),'user.example')
  await page.getByLabel('传输路径').fill('/custom')
  await click('快速创建')
  await presets.waitFor()
  assert.equal(await page.getByRole('button',{name:'创建并启动'}).isDisabled(),true)
  await click('自定义创建')
  assert.equal(await page.getByLabel('传输路径').inputValue(),'/custom')
  await click('快速创建')
  await preset(/VLESS.*REALITY.*TCP/)
  await preset(/VLESS.*TLS.*WebSocket/)
  await page.locator('select[aria-label="选择证书"]').waitFor()
  await preset(/VLESS.*REALITY.*TCP/)
  const clean=await create()
  assert.equal(clean.network,'tcp')
  assert.equal(clean.path,undefined)
  assert.equal(clean.dest,'user.example')
  await customCreate()
  await click('VMess')
  await page.getByText(/VMess 链接不包含/).waitFor()
  assert.equal(await field.count(),0)
  assert.equal(await page.getByText('启用 Vision').count(),0)
  const vmess=await create()
  assert.equal(vmess.protocol,'vmess')
  assert.equal(vmess.security,'tls')
  assert.equal(vmess.port,8443)
  assert.equal(vmess.cert,'self/192.0.2.1')
  assert.deepEqual(vmess.alpn,['h2','http/1.1'])
  assert.equal(vmess.fingerprint,'chrome')
  for(const field of ['vision','dest','sid','password'])assert.equal(vmess[field],undefined)
  await customCreate()
  await page.getByRole('button',{name:/TLS.*使用域名与证书/}).click()
  await page.locator('select[aria-label="选择证书"]').waitFor()
  const sni=page.getByLabel('证书域名或 IP')
  await sni.fill('node.example.org')
  await click('匹配证书')
  await page.locator('select[aria-label="选择证书"]').waitFor()
  await click('VMess')
  await click('VLESS')
  const tls=await create()
  assert.equal(tls.protocol,'vless')
  assert.equal(tls.vision,true)
  assert.equal(tls.security,'tls')
  assert.equal(tls.cert,'self/node.example.org')
  assert.equal(tls.port,443)
  assert.equal(tls.dest,undefined)
  const pathField=page.getByLabel('传输路径'),hostField=page.getByLabel('HTTP Host')
  await customCreate()
  await click('XHTTP')
  assert.equal(await pathField.inputValue(),'/xhttp')
  await field.fill('manual.example')
  await hostField.fill('http.example.org')
  await pathField.fill('bad')
  await click('创建并启动')
  await page.getByText(/传输路径应以/).waitFor()
  await pathField.fill('/example')
  await page.getByText('高级参数',{exact:true}).click()
  await page.getByLabel('XHTTP 模式').selectOption('stream-up')
  const xhttp=await create()
  assert.equal(xhttp.network,'xhttp')
  assert.equal(xhttp.mode,'stream-up')
  assert.equal(xhttp.httpHost,'http.example.org')
  assert.equal(xhttp.path,'/example')
  assert.equal(xhttp.security,'reality')
  assert.equal(xhttp.vision,undefined)
  await customCreate()
  await click('WebSocket')
  await page.locator('select[aria-label="选择证书"]').waitFor()
  assert.equal(await pathField.inputValue(),'/ws')
  assert.equal(await field.count(),0)
  await click('VMess')
  const ws=await create()
  assert.equal(ws.protocol,'vmess')
  assert.equal(ws.security,'tls')
  assert.equal(ws.network,'ws')
  assert.equal(ws.path,'/ws')
  assert.deepEqual(ws.alpn,['http/1.1'])
  for(const name of ['vision','mode','dest','sid'])assert.equal(ws[name],undefined)
  await customCreate()
  await click('WebSocket')
  await page.locator('select[aria-label="选择证书"]').waitFor()
  await page.getByRole('button',{name:/REALITY.*回落域名/}).click()
  await field.fill('manual.example')
  const back=await create()
  assert.equal(back.network,'tcp')
  assert.equal(back.vision,true)
  for(const name of ['path','httpHost','mode','cert','alpn'])assert.equal(back[name],undefined)
  await page.setViewportSize({width:390,height:840})
  await customCreate()
  await page.getByRole('button',{name:/second.example/}).waitFor()
  assert.equal(await field.inputValue(),'second.example')
  assert.equal(await page.locator('.editor').evaluate(el=>el.scrollWidth<=el.clientWidth+1),true)
  await click('XHTTP')
  await pathField.waitFor()
  assert.equal(await page.locator('.editor').evaluate(el=>el.scrollWidth<=el.clientWidth+1),true)
  await click('SOCKS5')
  await pathField.waitFor({state:'detached'})
  assert.equal(await page.getByRole('group',{name:'传输方式'}).count(),0)
  assert.equal(await field.count(),0)
  assert.equal(await page.locator('.editor').evaluate(el=>el.scrollWidth<=el.clientWidth+1),true)
  await click('快速创建')
  await preset(/SOCKS5/)
  await page.getByText(/仅监听本机，自动生成/).waitFor()
  assert.equal(await page.getByText('允许远程连接').count(),0)
  const socks=await create()
  assert.equal(socks.protocol,'socks')
  assert.equal(socks.security,'none')
  assert.equal(socks.listen,'127.0.0.1')
  assert.equal(socks.host,socks.listen)
  assert.equal(socks.allowRemote,false)
  assert.equal(socks.portMode,'direct')
  assert.equal(socks.port,1081)
  for(const field of ['vision','dest','sid','cert','sni','uuid','fingerprint'])assert.equal(socks[field],undefined)
  const cards=page.locator('.node-card')
  await cards.first().waitFor()
  assert.equal(await cards.count(),4)
  assert.equal(await cards.evaluateAll(els=>els.every(el=>el.scrollWidth<=el.clientWidth+1)),true)
  assert.equal(await cards.last().getByRole('button',{name:'复制链接'}).isDisabled(),true)
  await cards.last().getByRole('button',{name:'启用'}).waitFor()
  await page.getByLabel('筛选节点状态').selectOption('off')
  await cards.getByText('新加坡节点').waitFor({state:'detached'})
  assert.equal(await cards.count(),1)
  await page.getByLabel('筛选节点状态').selectOption('all')
  await page.getByLabel('搜索节点').fill('websocket')
  await cards.getByText('备用节点').waitFor({state:'detached'})
  await cards.getByText('个人电脑').waitFor()
  assert.equal(await cards.count(),1)
  await page.getByLabel('搜索节点').fill('')
  await page.setViewportSize({width:1380,height:960})
  await cards.first().getByText('sg.example.org:443').waitFor()
  await cards.first().getByRole('button',{name:'复制链接'}).click()
  await page.getByText('选择设备',{exact:true}).waitFor()
  await page.getByRole('button',{name:'关闭',exact:true}).click()
  await cards.first().getByRole('button',{name:'编辑'}).click()
  await pathField.waitFor()
  assert.equal(await page.getByRole('button',{name:'快速创建'}).count(),0)
  assert.equal(await pathField.inputValue(),'/original')
  assert.equal(await hostField.inputValue(),'http.example')
  assert.equal(await field.inputValue(),'owned.example')
  await page.getByText('高级参数',{exact:true}).click()
  assert.equal(await page.getByLabel('XHTTP 模式').inputValue(),'stream-up')
  await click('取消')
  await click('返回应用商店')
  await click('打开 Xray 管理')
  await page.getByRole('button',{name:'新建节点'}).waitFor()
  assert.deepEqual(pages,['installed'])
  await click('返回应用商店')
  broken=true
  await click('打开 Xray 管理')
  await page.getByText(/已使用随面板提供的兼容页面/).waitFor()
  await click('新建节点')
  await page.getByRole('button',{name:/second.example/}).waitFor()
  assert.deepEqual(pages,['installed','installed','offline'])
  assert.equal(await page.locator('mat-dialog-container').count(),1)
  await click('取消')
  await click('返回应用商店')
  await page.locator('ag-xray').waitFor({state:'detached'})
  assert.deepEqual(errors,[])
  console.log('PASS six quick presets, custom mode, responsive cards, filters and disabled actions')
  console.log('PASS independent UI, reuse, integrity fallback and cleanup')
  console.log('PASS XHTTP and WebSocket selection, paths, TLS, ALPN and switching back to TCP')
  console.log('PASS protocol presets, certificate reuse, clean payloads and local SOCKS5 defaults')
  console.log('PASS suggested port, manual override, force refresh, legacy reply and mobile layout')
 }finally{await browser.close()}
})().catch(e=>{console.error(e);process.exitCode=1})
