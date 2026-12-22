// Use the HTTPS panel or a local SSH tunnel. Credentials come from stdin via a pipe.
const {chromium}=require('playwright-core')
const assert=require('node:assert/strict')
const fs=require('node:fs')

async function run(){
  const password=fs.readFileSync(0,'utf8').trim()
  const browser=await chromium.launch({headless:true})
  try{
    const page=await browser.newPage({viewport:{width:1320,height:900}})
    page.setDefaultTimeout(12000)
    const click=name=>page.getByRole('button',{name,exact:true}).click()
    const faults=[]
    page.on('pageerror',e=>faults.push(e.message))
    let output=''
    let closed=false
    page.on('websocket',ws=>{
      ws.on('framereceived',({payload})=>{if(Buffer.isBuffer(payload))output+=payload.toString()})
      ws.on('close',()=>{closed=true})
    })
    const url=process.env.ARMGUARD_TEST_URL
    await page.goto(url)
    await page.locator('[name=password]').fill(password)
    await click('登录')
    await page.getByText('系统信息',{exact:true}).waitFor()
    await click('终端')
    if(url.startsWith('https:')){
      await page.getByRole('button',{name:'连接终端',exact:true}).waitFor()
      if(process.env.ARMGUARD_TEST_DOMAIN){
        await click('网站')
        const site=page.locator('.entry').filter({hasText:process.env.ARMGUARD_TEST_DOMAIN})
        await site.getByText(/静态首页.*HTTPS/).waitFor()
        await click('SSL 证书')
        await site.getByText(/剩余.*天/).waitFor()
        const panel=page.locator('.entry').filter({hasText:new URL(url).hostname})
        await panel.getByRole('button',{name:'续期演练'}).click()
        await page.getByText(/续期演练成功/).waitFor({timeout:120000})
        console.log('PASS public site listing and panel certificate dry run')
      }
      await click('文件')
      await click('工作区')
      await click('新建文件')
      assert.deepEqual(await page.locator('.alert').allTextContents(),[])
      await click('终端')
    }
    await click('连接终端')
    async function until(check,label){
      for(let i=0;i<120;i++){
        if(check())return
        await page.waitForTimeout(100)
      }
      throw Error(label+' failed: '+JSON.stringify(output.slice(-450))+' '+await page.locator('[role=status]').innerText()+' '+faults.join(','))
    }
    await until(()=>output.includes('armguard:'),'prompt')
    await click('全屏')
    await page.getByRole('button',{name:'退出全屏',exact:true}).waitFor()
    await page.keyboard.press('Escape')
    await page.getByRole('button',{name:'全屏',exact:true}).waitFor()
    async function command(text){
      output=''
      await page.keyboard.type(text)
      await page.keyboard.press('Enter')
    }
    await command('test -t 0 && test "$PWD" = /workspace && echo PTY-$((7*9))')
    await until(()=>output.includes('PTY-63'),'interactive tty')
    await command('if ! touch /workspace/.ag-check 2>/dev/null && touch /tmp/probe && ! test -e /var/lib/armguard-v1 && ! test -e /etc/passwd; then echo ISO-$((7+9)); fi')
    await until(()=>output.includes('ISO-16'),'read-only workspace, writable temp, host isolation')
    const size=async()=>{
      await command('stty size')
      const dimensions=/[\r\n](\d+) (\d+)\r\n/
      await until(()=>dimensions.test(output),'stty')
      return Number(dimensions.exec(output)[2])
    }
    const cols=await size()
    await page.setViewportSize({width:850,height:710})
    await page.waitForTimeout(550)
    assert.ok(await size()<cols)
    await command('sleep 25')
    await page.waitForTimeout(400)
    await click('Ctrl+C')
    await command('echo BREAK-$((13*4))')
    await until(()=>output.includes('BREAK-52'),'interrupt')
    console.log('PASS Bash PTY input/output, private mounts, window resize, Ctrl+C')
    await click('断开')
    await until(()=>closed,'disconnect')
    output='';closed=false
    await click('连接终端')
    await until(()=>output.includes('armguard:'),'reconnect')
    await command('test ! -e /tmp/probe && echo RESET-$((77+7))')
    await until(()=>output.includes('RESET-84'),'fresh session')
    await command('exit')
    await until(()=>closed,'shell exit')
    await click('退出')
    await page.getByText('登录服务器').waitFor()
    assert.deepEqual(faults,[])
    console.log('PASS disconnect, reconnect, temp cleanup, shell exit and logout')
  }finally{await browser.close()}
}
run().catch(err=>{console.error(err);process.exitCode=1})
