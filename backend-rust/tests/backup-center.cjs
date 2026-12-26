// Requires dedicated temporary DBs with the same name in all three engines.
const {chromium}=require('playwright-core')
const assert=require('node:assert/strict')
const fs=require('node:fs')
async function run(){
 const url=process.env.ARMGUARD_TEST_URL
 assert.equal(url,'http://127.0.0.1:18289/')
 const pw=fs.readFileSync(0,'utf8').trim()
 const browser=await chromium.launch({headless:true})
 try{
  const page=await browser.newPage({viewport:{width:1360,height:920}})
  page.setDefaultTimeout(35000)
  const click=(name,scope=page)=>scope.getByRole('button',{name,exact:true}).click()
  await page.goto(url)
  await page.locator('[name=password]').fill(pw)
  await click('登录')
  await click('任务')
  for(const engine of ['sqlite','mariadb','pgsql']){
    await click('新建备份',page.locator('ag-backups'))
    await page.locator('ag-backups [name=engine]').selectOption(engine)
    const source=page.locator('ag-backups article').first().locator('.entry').filter({hasText:/aq[0-9a-f]{12}/})
    const name=await source.locator('b').innerText()
    assert.match(name,/^aq[0-9a-f]{12}$/)
    await click('立即备份',source)
    const copy=page.locator('ag-backups article').last().locator('.entry').filter({hasText:name}).first()
    await click('恢复到新目标',copy)
    await page.locator('mat-dialog-container [name=target]').fill(name+'new')
    await click('确认恢复')
    await page.locator('ag-backups [role=status]').filter({hasText:'已恢复至 '+name+'new'}).waitFor()
    console.log('PASS '+engine+' browser backup and restore to new DB')
  }
  await click('退出')
 }finally{await browser.close()}
}
run().catch(e=>{console.error(e);process.exitCode=1})
