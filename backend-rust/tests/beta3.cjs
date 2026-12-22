// Disposable instance through an SSH tunnel. Password comes from stdin.
const {chromium}=require('playwright-core')
const fs=require('node:fs')
const assert=require('node:assert/strict')
const {randomBytes}=require('node:crypto')
async function run(){
 const url='http://127.0.0.1:18489/'
 const password=fs.readFileSync(0,'utf8').trim()
 const browser=await chromium.launch({headless:true})
 const page=await browser.newPage({viewport:{width:1340,height:880}})
 page.setDefaultTimeout(16000)
 const button=(name,scope=page)=>scope.getByRole('button',{name,exact:true})
 const errors=[]
 page.on('pageerror',e=>errors.push(e.message))
 const shot=async name=>{if(process.env.AG_PREVIEWS)await page.screenshot({path:require('node:path').join(process.env.AG_PREVIEWS,name+'.png')})}
 const name='preview'+randomBytes(4).toString('hex')+'.txt'
 try{
  await page.goto(url)
  await page.locator('[name=password]').fill(password)
  await button('登录').click()
  await button('修改初始密码').waitFor()
  await shot('guide')
  await button('文件').click()
  await button('输入路径').click()
  await page.getByLabel('目录路径').fill('/tmp')
  await button('前往').click()
  await page.locator('.trail').getByText('tmp',{exact:true}).waitFor()
  await button('新建文本').click()
  await page.locator('[name=filename]').fill(name)
  await page.locator('textarea[name=content]').fill('Beta 3')
  await button('确认保存').click()
  const row=page.locator('ag-host .entry').filter({hasText:name})
  await row.locator('[aria-haspopup=menu]').click()
  await page.getByRole('menuitem',{name:'复制'}).click()
  await page.locator('[name=filename]').fill('/tmp/copy-'+name)
  await button('确认复制').click()
  const copy=page.locator('ag-host .entry').filter({hasText:'copy-'+name})
  const remove=copy.locator('[aria-haspopup=menu]')
  await remove.click()
  await page.getByRole('menuitem',{name:'移除'}).click()
  await button('确认',page.locator('[role=alertdialog],[role=dialog]')).click()
  await copy.waitFor({state:'detached'})
  await button('目录回收站').click()
  await button('恢复',copy).click()
  await button('确认恢复').click()
  await remove.waitFor()
  await shot('files')
  await button('网站').click()
  await button('检查服务').click()
  await button('初始化 Docker').waitFor()
  await button('概览').click()
  await button('修改初始密码').waitFor()
  await page.setViewportSize({width:375,height:812})
  await page.waitForFunction(()=>document.querySelector('mat-sidenav-content').getBoundingClientRect().left===0 && document.querySelector('mat-sidenav').getBoundingClientRect().right<1)
  for(const entry of await page.locator('.setup-grid button').all()){
   assert.ok(await entry.evaluate(el=>el.scrollHeight<=el.offsetHeight && el.scrollWidth<=el.offsetWidth))
  }
  await shot('mobile')
  assert.deepEqual(errors,[])
  await button('退出').click()
  console.log('PASS first login, host copy, trash, restore, service shortcut')
 }catch(e){
   console.error('errors',errors,await page.getByRole('alert').allTextContents())
   await shot('check')
   throw e
 }finally{await browser.close()}
}
run().catch(e=>{console.error(e.message.slice(0,500));process.exitCode=1})
