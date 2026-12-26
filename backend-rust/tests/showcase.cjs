// Disposable install only. Pass {url, password, entry} via stdin, never on the CLI.
const fs = require('node:fs')
const assert = require('node:assert/strict')
const { chromium } = require('playwright-core')

async function run() {
  const {url, password, entry} = JSON.parse(fs.readFileSync(0,'utf8'))
  assert.match(url, /^https:\/\/127\.0\.0\.1:\d+$/)
  assert.match(entry, /^[\w-]{4,32}$/)
  const browser = await chromium.launch({executablePath:process.env.CHROME_PATH || undefined})
  try {
    const page = await browser.newPage({ignoreHTTPSErrors:true, viewport:{width:1440,height:940}})
    page.setDefaultTimeout(25000)
    const errors = []
    page.on('pageerror', e => errors.push(e.name))
    const nav = name => page.locator('nav [data-tab="'+name+'"]').click()
    const shot = async name => {
      await page.evaluate(() => document.fonts.ready)
      await page.waitForTimeout(650)
      if (process.env.AG_SCREENSHOTS) {
        fs.mkdirSync(process.env.AG_SCREENSHOTS,{recursive:true})
        await page.screenshot({path:process.env.AG_SCREENSHOTS+'/'+name+'.png',animations:'disabled'})
      }
      console.log('PASS',name)
    }
    assert.equal((await page.request.get(url+'/')).status(),404)
    assert.equal((await page.request.get(url+'/healthz')).status(),200)
    await page.goto(url+'/'+entry)
    await page.locator('[name=password]').fill(password)
    await page.locator('button.submit').click()
    await page.getByText('系统信息',{exact:true}).waitFor()
    await shot('overview')
    await nav('应用商店')
    await page.locator('ag-store .catalog').waitFor()
    await shot('store')
    await nav('安全设置')
    await page.locator('ag-host-security .fw-bar').waitFor()
    await shot('firewall')
    await page.getByRole('button',{name:'SSH 管理',exact:true}).click()
    await page.locator('ag-ssh-settings article').first().waitFor()
    await page.setViewportSize({width:390,height:844})
    assert.ok(await page.evaluate(() => document.body.scrollWidth<=innerWidth))
    await page.setViewportSize({width:1440,height:940})
    let output = ''
    page.on('websocket', ws => ws.on('framereceived', ({payload}) => {
      if (Buffer.isBuffer(payload)) output += payload.toString()
    }))
    await nav('终端')
    await page.locator('ag-terminal [role=status]').filter({hasText:'已连接'}).first().waitFor()
    const input = page.locator('ag-terminal-session:not([hidden]) .xterm-helper-textarea')
    await input.focus()
    await page.keyboard.type('echo AG-$((1234+5678))')
    await page.keyboard.press('Enter')
    for (let i=0;i<80 && !output.includes('AG-6912');i++) await page.waitForTimeout(150)
    assert.ok(output.includes('AG-6912'),'PTY output')
    await nav('概览')
    await page.getByText('系统信息',{exact:true}).waitFor()
    assert.deepEqual(errors,[])
    console.log('PASS SSH settings, mobile width, terminal auto-connect and PTY command')
  } finally {
    await browser.close()
  }
}
run().catch(e => { console.error(e.stack.replace(/https?:\/\/\S+/g,'[URL]')); process.exitCode=1 })
