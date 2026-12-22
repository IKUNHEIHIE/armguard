// Disposable instance through an SSH tunnel. Password comes from stdin.
const {chromium}=require('playwright-core')
const fs=require('node:fs')
const assert=require('node:assert/strict')
const {randomBytes,createHash}=require('node:crypto')
async function run(){
 const url='http://127.0.0.1:18489/'
 const password=fs.readFileSync(0,'utf8').trim()
 const browser=await chromium.launch({headless:true})
 const page=await browser.newPage({viewport:{width:1340,height:880}})
 page.setDefaultTimeout(16000)
 const button=(name,scope=page)=>scope.getByRole('button',{name,exact:true})
 const errors=[],requests=[]
 page.on('pageerror',e=>errors.push(e.message))
 page.on('request',r=>requests.push(new URL(r.url()).pathname))
 const shot=async name=>{if(process.env.AG_PREVIEWS)await page.screenshot({path:require('node:path').join(process.env.AG_PREVIEWS,name+'.png')})}
 const name='browser'+randomBytes(4).toString('hex')+'.bin'
 const all=Buffer.alloc(11*1024*1024,65)
 all[6711111]=66
 console.log('fixture',name,createHash('sha256').update(all).digest('hex'))
 try{
   await page.goto(url)
   await page.locator('[name=password]').fill(password)
   await button('登录').click()
   await page.getByText('v1.0.0-alpha.12',{exact:true}).waitFor()
   await page.keyboard.press('Control+k')
   const search=page.getByRole('textbox',{name:'搜索功能'})
   await search.fill('上传')
   await shot('search')
   await search.press('Enter')
   await button('工作区').click()
   await button('上传文件').waitFor()
   const picker=page.locator('input[type=file]')
   const first=page.waitForResponse(r=>r.url().includes('action=part')&&r.status()===200)
   await picker.setInputFiles({name,mimeType:'application/octet-stream',buffer:all})
   await first
   await button('暂停').click()
   await button('继续上传').waitFor()
   await shot('paused')
   const before=requests.filter(p=>p.endsWith('/overview')).length
   const status=page.waitForResponse(r=>r.url().includes('action=status'))
   await button('继续上传').click()
   const offset=(await (await status).json()).data.offset
   assert(offset>=4194304)
   await page.getByText(name,{exact:true}).waitFor()
   assert.equal(requests.filter(p=>p.endsWith('/overview')).length,before)
   console.log('PASS Ctrl+K, pause/resume at',offset,'and off-page polling')
   await button('任务').click()
   await button('查看异地版本').click()
   await button('迁入新库').first().click()
   await page.locator('[name=destination]').fill('preview')
   await shot('migration')
   await button('取消',page.getByRole('dialog')).click()
   await page.setViewportSize({width:360,height:790})
   await button('搜索功能').click()
   await search.fill('mysql')
   await search.press('Enter')
   await button('从工作区导入').waitFor()
   await button('深色模式').click()
   await shot('mobile')
   assert.equal(await page.evaluate(()=>document.documentElement.scrollWidth<=innerWidth),true)
   assert.deepEqual(errors,[])
   await button('退出').click()
   console.log('PASS migration dialog, mobile search, theme and logout')
 }catch(e){
   console.error('errors',errors,await page.getByRole('alert').allTextContents())
   await shot('check')
   throw e
 }finally{await browser.close()}
}
run().catch(e=>{console.error(e.message.slice(0,500));process.exitCode=1})
