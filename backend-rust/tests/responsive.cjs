// Inspect the rendered content, including the sidenav scroll container.
const {chromium}=require('playwright-core')
const assert=require('node:assert/strict')
const fs=require('node:fs')
async function run(){
  const password=fs.readFileSync(0,'utf8').trim()
  const browser=await chromium.launch({headless:true,executablePath:process.env.CHROME_PATH||undefined})
  try{
    const page=await browser.newPage({viewport:{width:1280,height:860}})
    const faults=[]
    const overflow=[]
    page.on('pageerror',e=>faults.push(e.message))
    page.setDefaultTimeout(15000)
    const click=name=>page.getByRole('button',{name,exact:true}).click()
    await page.goto(process.env.ARMGUARD_TEST_URL)
    await page.locator('[name=password]').fill(password)
    await click('登录')
    await page.getByText('系统信息',{exact:true}).waitFor()
    for(const tab of ['概览','文件','网站','应用商店','设置','账户','监控','安全设置','Docker','数据库','任务','日志','终端']){
      if(tab==='账户'){
        await click('账户')
        await page.locator('.password-form').waitFor()
      }else{
        await page.locator('nav').getByRole('button',{name:tab,exact:true}).click()
      }
      await page.locator('main h1').first().waitFor()
      for(const width of [1024,768,360,320,1280]){
        await page.setViewportSize({width,height:800})
        await page.waitForTimeout(width===320?150:450)
        const delta=await page.locator('mat-sidenav-content').evaluate(e=>e.scrollWidth-e.clientWidth)
        if(delta>1)overflow.push({tab,width,delta})
      }
    }
    await click('退出')
    assert.deepEqual(faults,[])
    assert.deepEqual(overflow,[])
    console.log('PASS 13 pages at 320, 360, 768, 1024 and 1280 px, including drawer transitions')
  }finally{await browser.close()}
}
run().catch(e=>{console.error(e);process.exitCode=1})
