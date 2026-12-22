// Full writes only on a disposable instance and dedicated engines.
// Pass a unique QA resource prefix. Public panel runs read-only checks.
const { chromium }=require('playwright-core')
const assert=require('node:assert/strict')
const fs=require('node:fs')
const prefix=process.env.ARMGUARD_TEST_PREFIX
const url=process.env.ARMGUARD_TEST_URL
const staging=url==='http://127.0.0.1:18289/'
async function test(){
  const password=fs.readFileSync(0,'utf8').trim()
  const browser=await chromium.launch({headless:true})
  try {
    const page=await browser.newPage({viewport:{width:1350,height:880}})
    const faults=[]
    page.on('pageerror',e=>faults.push(e.message))
    page.setDefaultTimeout(22000)
    const action=(name,base=page)=>base.getByRole('button',{name,exact:true}).click()
    const container=name=>page.locator('.entry').filter({hasText:name})
    const row=name=>page.locator('.entry').filter({has:page.getByText(name,{exact:true})})
    const remove=async el=>{
      await action('移除',el)
      await action('确认')
      await el.waitFor({state:'detached'})
    }
    const status=t=>page.getByRole('status').filter({hasText:t}).waitFor({timeout:90000})
    const mobile=async()=>{
      await page.setViewportSize({width:390,height:844})
      assert.ok(await page.evaluate(()=>document.body.scrollWidth<=innerWidth))
      await page.setViewportSize({width:1350,height:880})
    }
    await page.goto(url)
    await page.locator('[name=password]').fill(password)
    await action('登录')
    await action('Docker')
    for (const db of ['mysql','postgres']){
      const el=row('ag-engine-'+db)
      await el.getByText('只读').waitFor()
      assert.equal(await el.getByRole('button').count(),0)
    }
    await mobile()
    if(staging){
      assert.match(prefix,/^agui[a-z0-9]{8}$/)
      await action('新建容器')
      await page.locator('[name=resource]').fill(prefix)
      await page.locator('[name=image]').selectOption('nginx:alpine')
      await action('创建并启动')
      const el=container('agc-'+prefix)
      await action('日志',el)
      await page.locator('.logview pre').waitFor()
      await action('关闭')
      await action('重启',el)
      await action('停止',el)
      await action('启动',el)
      await action('停止',el)
      await remove(el)
      console.log('PASS browser Docker create, logs, restart, stop, start, remove')
      await action('镜像')
      await action('拉取',row('redis:7-alpine'))
      await status('镜像已拉取')
      await action('Compose')
      await action('新建项目')
      await page.locator('[name=resource]').fill(prefix)
      await page.locator('[name=secondary]').selectOption('redis:7-alpine')
      await action('创建并启动')
      const project=row(prefix)
      await project.getByText('2 个服务').waitFor()
      await action('停止',project)
      await action('启动',project)
      await remove(project)
      console.log('PASS browser pull image, Compose project lifecycle')
    }
    await action('数据库')
    for(const db of ['SQLite','MySQL','PostgreSQL']){
      await action(db)
      if(db!=='SQLite')await page.getByText(/独立数据卷/).waitFor()
      if(staging){
        const src=prefix+'src',dst=prefix+'dst'
        await page.getByLabel('数据库名',{exact:true}).fill(src)
        await action('创建')
        await action('备份',row(src))
        await action('恢复',row(src))
        await page.getByLabel('新数据库名').fill(dst)
        await action('恢复到新库')
        await row(dst).waitFor()
        await row(src).getByText(/1 份备份/).waitFor()
        console.log('PASS browser',db,'create, backup and restore')
      }
      await mobile()
    }
    if(staging){
      await action('任务')
      await page.getByText(/PostgreSQL 恢复/).waitFor()
      await action('日志')
      await page.getByText(/postgres_restore/).first().waitFor()
    }
    await action('退出')
    await page.getByText('登录服务器').waitFor()
    assert.deepEqual(faults,[])
    console.log('PASS engine status, responsive views and logout')
  }finally{await browser.close()}
}
test().catch(e=>{console.error(e);process.exitCode=1})
