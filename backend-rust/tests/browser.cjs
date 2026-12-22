// Run only on a disposable instance. Pass its temporary password on stdin.
const { chromium } = require("playwright-core")
const assert = require("node:assert/strict")
const readline = require("node:readline")
const { once } = require("node:events")

async function run() {
  const input = readline.createInterface({input:process.stdin})
  const [password] = await once(input, "line")
  input.close()
  const browser = await chromium.launch({headless:true})
  try {
    const page = await browser.newPage({viewport:{width:1350,height:820}})
    const errors=[]
    page.on('pageerror', error=>errors.push(error.message))
    page.setDefaultTimeout(9000)
    const click = name=>page.getByRole('button',{name,exact:true}).click()
    await page.goto(process.env.ARMGUARD_TEST_URL)
    await page.locator('[name=password]').fill(password)
    await click('登录')
    await page.getByText('系统信息',{exact:true}).waitFor()
    assert.ok((await page.locator('main').innerText()).includes('arm64'))
    console.log("PASS browser login, host and telemetry")
    await click('文件')
    await click('工作区')
    await page.getByLabel('文件名').fill('ui.txt')
    await page.getByLabel('文本内容').fill('来自浏览器的测试')
    await click('保存')
    await page.getByText('文件已保存').waitFor()
    await click('新建目录')
    await page.getByLabel('目标路径').fill('docs')
    await click('确认')
    await page.locator('.file').filter({hasText:'docs/'}).click()
    await page.locator('.crumbs').getByText('docs',{exact:true}).waitFor()
    const payload=Buffer.from([0,1,2,128,255,67,9])
    await page.locator('input[type=file]').setInputFiles({name:'test.bin',mimeType:'application/octet-stream',buffer:payload})
    await page.getByText('已上传 1 个文件').waitFor()
    const file=page.locator('.fileitem').filter({hasText:'test.bin'})
    const [dl]=await Promise.all([page.waitForEvent('download'),file.getByText('下载').click()])
    assert.deepEqual(require('node:fs').readFileSync(await dl.path()),payload)
    await file.getByText('移动 / 改名').click()
    await page.getByLabel('目标路径').fill('docs/moved.bin')
    await click('确认')
    await page.locator('.fileitem').filter({hasText:'moved.bin'}).getByText('移除').click()
    await click('确认')
    await page.getByText('移入回收站成功').waitFor()
    await click('回收站')
    await click('恢复')
    await click('确认')
    await page.getByText('回收站为空').waitFor()
    await click('返回文件')
    await page.getByText('moved.bin',{exact:true}).waitFor()
    await page.locator('.crumbs').getByText('工作区',{exact:true}).click()
    console.log("PASS nested directory, binary transfer, move, trash and restore in browser")
    await click('新建文件')
    await page.locator('.file').filter({hasText:'ui.txt'}).click()
    await page.waitForFunction(()=>document.querySelector('textarea')?.value==='来自浏览器的测试')
    if(process.env.ARMGUARD_TEST_TERMINAL){
      await page.evaluate(async password=>{
        async function api(path,token,body){
          const r=await fetch('/api/v1/'+path,{method:'POST',headers:{'Content-Type':'application/json',
            ...(token?{Authorization:'Bearer '+token}:{})},body:JSON.stringify(body)})
          if(!r.ok)throw Error('test setup failed '+path+' '+r.status)
          return (await r.json()).data
        }
        const url='ws://127.0.0.1:'+(Number(location.port)+2)+'/api/v1/terminal/ws'
        const admin=(await api('auth/login',null,{username:'admin',password})).token
        const user={username:'testviewer',password:crypto.randomUUID()}
        await api('users/readonly',admin,user)
        const viewer=(await api('auth/login',null,user)).token
        const probe=(token,allowed)=>new Promise((resolve,reject)=>{
          const ws=new WebSocket(url)
          const alarm=setTimeout(()=>{ws.close();reject(Error('terminal timeout'))},9000)
          let ready=false,authenticated=false
          ws.onopen=()=>{authenticated=true;ws.send(token)}
          ws.onmessage=async e=>{
            if(!allowed){ws.close();reject(Error('unexpected terminal access'));return}
            if(e.data==='ready'){
              ready=true
              ws.send(new TextEncoder().encode('cat ui.txt\r'))
            }else if(e.data instanceof Blob && (await e.data.text()).includes('来自浏览器的测试')){
              await api('auth/logout',admin)
              ready='revoked'
            }
          }
          ws.onclose=()=>{
            clearTimeout(alarm)
            if(!authenticated || (allowed && ready!=='revoked'))reject(Error('terminal authorization state'))
            else resolve()
          }
        })
        await probe('0'.repeat(64),false)
        await probe(viewer,false)
        await probe(admin,true)
        await probe(admin,false)
        await api('auth/logout',viewer)
      },password)
      console.log('PASS terminal session checks, workspace readback, logout revocation and readonly denial')
    }
    await click('数据库')
    await page.getByLabel('数据库名').fill('orders')
    await click('创建')
    await page.getByText('数据库已创建').waitFor()
    await page.locator('.entry').filter({hasText:'orders'}).getByRole('button',{name:'备份',exact:true}).click()
    await page.getByText(/已备份并通过/).waitFor()
    await click('服务')
    await click('uname')
    await page.locator('pre').filter({hasText:'aarch64'}).waitFor()
    if(process.env.ARMGUARD_TEST_NGINX){
      await page.getByLabel('页面名称').fill('demo')
      await click('发布')
      await page.getByText('/demo.html',{exact:true}).waitFor()
      await click('下线')
      await click('确认')
      await page.getByText('页面已下线').waitFor()
    }
    console.log('PASS browser SQLite database and diagnostics')
    await click('任务')
    await click('备份面板数据库')
    await page.locator('.record .status').filter({hasText:'完成'}).first().waitFor()
    await click('日志')
    await page.getByText(/panel_backup/).first().waitFor()
    console.log('PASS browser files, backup and audit log')
    await page.setViewportSize({width:390,height:844})
    await click('切换导航')
    await click('概览')
    await page.getByText('系统信息',{exact:true}).waitFor()
    assert.ok(await page.evaluate(()=>document.body.scrollWidth<=innerWidth))
    await click('退出')
    await page.getByText('登录服务器').waitFor()
    assert.deepEqual(errors,[])
    console.log("PASS mobile width and logout")
  } finally { await browser.close() }
}
run().catch(e=>{console.error(e);process.exitCode=1})
