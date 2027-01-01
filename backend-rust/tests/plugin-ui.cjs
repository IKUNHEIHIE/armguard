// Use the real production module in browser fixtures. A visible change in the
// second module proves that a plugin update can replace code in a running panel.
const {readFileSync}=require('node:fs'),path=require('node:path')
const {createHash}=require('node:crypto'),{gzipSync,gunzipSync}=require('node:zlib')
const bytes=readFileSync(path.resolve(__dirname,'../../frontend/dist-xray/ui.gz'))
function bundle(bytes){
 const manifest={api:1,sha256:createHash('sha256').update(bytes).digest('hex')}
 return {manifest,data:{...manifest,gzip:bytes.toString('base64')}}
}
exports.csp=readFileSync(path.resolve(__dirname,'../src/web.rs'),'utf8').match(/"default-src [^"\n]+"/)[0].slice(1,-1)
exports.current=bundle(bytes)
exports.updated=bundle(gzipSync(Buffer.concat([gunzipSync(bytes),
 Buffer.from('\ndocument.documentElement.dataset.pluginTest="updated"')])))
