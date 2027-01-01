import {createHash} from 'node:crypto'
import {readFileSync,readdirSync,writeFileSync} from 'node:fs'
import {gzipSync} from 'node:zlib'

const dist=new URL('./dist-xray/',import.meta.url)
const files=readdirSync(dist).filter(name=>/\.(m?js|css)$/.test(name))
if(files.length!==1||files[0]!=='main.js')throw Error('The Xray page must be a single ES module')
const source=readFileSync(new URL('main.js',dist))
if(!source.length||source.length>2*1024*1024)throw Error('Invalid Xray page size')
const gzip=gzipSync(source,{level:9})
if(gzip.length>512*1024)throw Error('Xray page exceeds the compressed size limit')
const digest=createHash('sha256').update(gzip).digest('hex')
writeFileSync(new URL('ui.gz',dist),gzip)
writeFileSync(new URL('ui.sha256',dist),digest)
console.log('Xray UI:',gzip.length,'bytes (gzip)',digest)
