type Api=<T>(path:string,method?:string,body?:unknown)=>Promise<T>
export const engines=['sqlite','mariadb','pgsql','mysql','postgres'] as const
export async function managedModules(api:Api){
  const status=await api<{states:Record<string,string>}>('/admin','POST',{op:'modules'}).catch(()=>null)
  // If the status check fails, let the normal list request report the error.
  return (name:string)=>!['missing','external','setup'].includes(status?.states?.[name]??'')
}
