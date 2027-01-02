export interface Reading { at:number; cpu:number|null; memory:number|null }

// Server history is sampled every 15 seconds. Leave breaks for missed readings.
export function plotTrend(points:Reading[],maxGap:number) {
  const first=points[0]?.at??0
  const last=points.at(-1)?.at??0
  const series=(['cpu','memory'] as const).map(key=>plotSeries(points,key,maxGap))
  return {points,series}
}

export function plotSeries<K extends string>(points:({at:number}&Record<K,number|null>)[],key:K,maxGap:number,scale=100){
    const first=points[0]?.at??0,last=points.at(-1)?.at??0
    let peak:number|null=null
    let line='',area='',segment='',start='',end='',previous=0
    const finish=()=>{
      if(segment){
        line+=segment
        area+=segment+' L'+end+' 150H'+start+'Z'
        segment=''
      }
    }
    for(const point of points){
      const value=point[key]
      if(value==null||point.at-previous>maxGap)finish()
      if(value==null)continue
      peak=Math.max(peak??value,value)
      end=last===first?'600':(600*(point.at-first)/(last-first)).toFixed(2)
      if(!segment)start=end
      segment+=(segment?'L':'M')+end+' '+(150-150*value/scale).toFixed(2)
      previous=point.at
    }
    finish()
    return {key,line,area,peak}
}

// Pointer positions are proportional to elapsed time, including gaps in collection.
export function sampleCursor<T extends {at:number}>(points:T[],at:number|null){
  const start=points[0]?.at??0,end=points.at(-1)?.at??0
  const active=points.length>0&&at!==null&&at>=start&&at<=end
  let index=points.length-1
  if(active){
    let lo=0,hi=index
    while(lo<hi){
      const mid=(lo+hi)>>1
      if(points[mid].at<at)lo=mid+1
      else hi=mid
    }
    index=lo&&at-points[lo-1].at<points[lo].at-at?lo-1:lo
  }
  const point=points[index]
  return {point,index,active,start,end,x:point&&end>start?(point.at-start)*100/(end-start):100}
}

export function rate(value:number|null|undefined){
  if(value==null)return '—'
  const k=value>=1073741824?3:value>=1048576?2:value>=1024?1:0
  return (value/(1024**k)).toFixed(1)+' '+['B','KiB','MiB','GiB'][k]+'/s'
}
