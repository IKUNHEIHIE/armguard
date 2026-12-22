export type Cell=[string,string]
export interface Rows {
  tables:string[];output:string;csv?:boolean
  fields?:{key:string;types:Record<string,string>}|null
  records?:Cell[][];columns?:string[];key?:string;table?:string
}
export interface Grid {columns:string[];rows:Cell[][];keyIndex:number;table:string}
export function grid(data:Rows):Grid{
  if(data.columns&&data.records)return {columns:data.columns,rows:data.records,keyIndex:data.columns.indexOf(data.key||''),table:data.table||''}
  const lines=data.csv?parseCsv(data.output):data.output.split('\n').map(line=>line.split('\t'))
  const columns=lines.shift()||[]
  const fields=data.fields
  const keyIndex=fields?columns.indexOf(fields.key):-1
  const decode=(v:string)=>v.replace(/\\([\\tn0])/g,(_,c)=>c==='t'?'\t':c==='n'?'\n':c==='0'?'\0':'\\')
  const rows=lines.map(row=>row.map((raw,i):Cell=>{
    const v=data.csv?raw:decode(raw)
    // Empty unquoted CSV fields and MySQL NULL markers are ambiguous.
    const missing=data.csv?raw==='':raw==='NULL'
    const type=fields?.types[columns[i]]
    return [!missing&&row.length===columns.length&&(type==='text'||type==='integer')?type:'readonly',v]
  }))
  return {columns,rows,table:data.table||'',keyIndex}
}
// psql CSV quotes embedded newlines, double quotes and commas.
function parseCsv(input:string){
  const rows:string[][]=[]
  let field='',quoted=false,row:string[]=[]
  for(let i=0;i<input.length;i++){
    const c=input[i]
    if(c==='"'){
      if(quoted&&input[i+1]==='"'){field+='"';i++}
      else quoted=!quoted
    }else if(!quoted&&(c===','||c==='\n')){
      row.push(field);field=''
      if(c==='\n'){rows.push(row);row=[]}
    }else field+=c
  }
  row.push(field);rows.push(row)
  return rows
}
