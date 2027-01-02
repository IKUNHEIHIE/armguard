// Browser end-to-end test against an isolated panel with the website broker enabled.
// It manages one unique .invalid site and checks renewal of the supplied test domain.
const { chromium }=require('playwright-core')
const assert=require('node:assert/strict')
const fs=require('node:fs')
const domain=process.env.ARMGUARD_TEST_DOMAIN
const demo='ui-'+Date.now()+'.invalid'

async function run(){
  const password=fs.readFileSync(0,'utf8').trim()
  const browser=await chromium.launch({headless:true})
  try{
    const page=await browser.newPage({viewport:{width:1340,height:870}})
    const errors=[]
    page.on('pageerror',e=>errors.push(e.message))
    page.setDefaultTimeout(18000)
    const button=(name,base=page)=>base.getByRole('button',{name,exact:true})
    const click=(name,base)=>button(name,base).click()
    const item=host=>page.locator('ag-websites tbody tr').filter({hasText:host})
    await page.goto(process.env.ARMGUARD_TEST_URL)
    await page.locator('[name=password]').fill(password)
    await click('登录')
    await click('网站')
    await item(domain).waitFor()
    await click('新建网站')
    await page.locator('[name=domain]').fill(demo)
    await page.locator('[name=remark]').fill('ArmGuard browser')
    await click('创建网站')
    await click('设置',item(demo))
    assert.equal(await page.locator('[name=remark]').inputValue(),'ArmGuard browser')
    await page.locator('[name=remark]').fill('Changed')
    await click('保存设置')
    await click('确认应用')
    for(const name of ['停用','启用','移除']){
      await click(demo+' 更多操作',item(demo))
      await page.getByRole('menuitem',{name,exact:true}).click()
      if(name==='移除')await click('确认')
    }
    await item(demo).waitFor({state:'detached'})
    console.log('PASS browser create, edit, stop, start, remove')
    await click('SSL 证书')
    await click('详情',item(domain))
    await page.locator('.cert-info').getByText(/Encrypt/).last().waitFor()
    await click('关闭',page.locator('.cert-info'))
    assert.equal(await page.getByRole('button',{name:'续期演练'}).count(),0)
    await click('检查续期',item(domain))
    await page.getByText(/已完成续期检查/).waitFor({timeout:50000})
    await page.setViewportSize({width:390,height:844})
    assert.ok(await page.evaluate(()=>document.documentElement.scrollWidth<=innerWidth))
    await click('切换导航')
    await click('任务')
    await click('执行记录')
    await page.getByText(/SSL 证书/).first().waitFor()
    await click('切换导航')
    await click('日志')
    await page.getByText(/certificate_renew/).first().waitFor()
    await click('退出')
    await page.getByText('登录服务器').waitFor()
    assert.deepEqual(errors,[])
    console.log('PASS browser SSL, renewal task, audit and mobile width')
  }finally{await browser.close()}
}
run().catch(e=>{console.error(e);process.exitCode=1})
