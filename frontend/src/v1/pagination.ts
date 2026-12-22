import {MatPaginatorIntl} from '@angular/material/paginator'

export const panelPagination = {
  provide:MatPaginatorIntl,
  useFactory:()=>{
    const p=new MatPaginatorIntl()
    p.itemsPerPageLabel='每页'
    p.nextPageLabel='下一页'
    p.previousPageLabel='上一页'
    p.getRangeLabel=(i,n,total)=>total?(i*n+1)+' – '+Math.min(total,(i+1)*n)+' / '+total:'0 / 0'
    return p
  }
}
