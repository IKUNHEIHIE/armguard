const {chromium}=require('playwright-core')
const assert=require('node:assert/strict')
const fs=require('node:fs')
const path=require('node:path')
async function run(){
  const password=fs.readFileSync(0,'utf8').trim()
  const browser=await chromium.launch({headless:true})
  try{
    const page=await browser.newPage({viewport:{width:1360,height:860}})
    const errors=[]
    page.on('pageerror',e=>errors.push(e.message))
    const click=name=>page.getByRole('button',{name,exact:true}).click()
    const shot=async name=>{if(process.env.AG_PREVIEWS)await page.screenshot({path:path.join(process.env.AG_PREVIEWS,name+'.png')})}
    page.setDefaultTimeout(11000)
    await page.goto(process.env.ARMGUARD_TEST_URL)
    await page.locator('[name=password]').waitFor()
    await shot('login')
    await click('深色模式')
    await page.reload()
    await page.locator('html.night').waitFor()
    await click('浅色模式')
    await page.locator('[name=password]').fill(password)
    await click('登录')
    await page.getByText('系统信息',{exact:true}).waitFor()
    await click('网站')
    await page.getByText('网站管理',{exact:true}).waitFor()
    for(const tab of ['文件','网站','应用商店','设置','监控','安全设置','Docker','数据库','终端','任务','日志','概览']){
      await click(tab)
      await page.locator('main h1').first().waitFor()
      if(['文件','网站','应用商店','设置','监控','安全设置','Docker','数据库','任务','日志'].includes(tab)){
        await page.waitForTimeout(950)
        await shot('desktop-'+tab)
        if(tab==='监控'){
          await click('告警规则')
          await page.locator('ag-monitor .rule-panel input[name=cpu]').waitFor()
          await click('收起规则')
          const timeline=page.getByLabel('选择采样时间')
          if(await timeline.isVisible()){
            await timeline.press('ArrowLeft')
            assert.equal(await page.locator('ag-monitor .plot i').count(),4)
            await click('回到最新')
          }
        }
        if(tab==='设置'){
          assert.equal(await page.locator('nav [data-tab="账户"]').count(),0)
          await click('基础设置')
          await page.getByRole('button',{name:'修改密码',exact:true}).waitFor()
          await shot('desktop-账户')
        }
      }
    }
    await click('切换导航')
    await page.locator('nav').waitFor({state:'hidden'})
    await click('切换导航')
    await page.locator('nav').waitFor()
    await page.waitForTimeout(2400)
    await shot('dashboard')
    await click('深色模式')
    await shot('night')
    await page.setViewportSize({width:390,height:844})
    await page.locator('nav').waitFor({state:'hidden'})
    await shot('mobile')
    for(const tab of ['概览','网站','应用商店','设置','监控','安全设置','Docker','数据库','文件','终端','任务','日志']){
      await click('切换导航')
      await page.locator('nav').waitFor()
      if(tab==='概览'){await page.waitForTimeout(450);await shot('drawer')}
      await click(tab)
      await page.locator('nav').waitFor({state:'hidden'})
      await page.waitForTimeout(700)
      if(['任务','日志','文件','网站','应用商店','设置','监控','安全设置','Docker'].includes(tab))await shot('mobile-'+tab)
      if(tab==='设置'){
        await click('基础设置')
        await page.getByRole('button',{name:'修改密码',exact:true}).waitFor()
        await shot('mobile-账户')
      }
      assert.ok(await page.locator('mat-sidenav-content').evaluate(e=>e.scrollWidth<=e.clientWidth+1),tab)
      assert.ok(await page.evaluate(()=>document.documentElement.scrollWidth<=innerWidth),tab)
    }
    await click('退出')
    await page.locator('[name=password]').waitFor()
    assert.deepEqual(errors,[])
    console.log('PASS theme persistence, desktop navigation and 390 px views')
  }finally{await browser.close()}
}
run().catch(e=>{console.error(e);process.exitCode=1})
