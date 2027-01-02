import type {Routes} from '@angular/router'
import manifest from './routes.json'

export const paths = manifest.paths
export type Tab = keyof typeof paths
export type Destination = Tab | '基础设置'
export const accountPath = '/' + paths['设置'] + '?tab=account'
const pages = Object.keys(paths) as Tab[]
const aliases = manifest.aliases as Record<string, Tab>

// The authenticated shell retains drafts and activates deferred page views.
export const routes: Routes = [
  ...pages.map(tab => ({path: paths[tab], pathMatch: 'full' as const, children: []})),
  ...Object.entries(aliases).map(([alias, target]) => ({
    path: alias,
    redirectTo: alias === 'account' ? accountPath : paths[target],
    pathMatch: 'full' as const
  })),
  {path: '**', redirectTo: ''}
]

export function pageAt(url: string): Destination {
  const [path, query] = url.split('#', 1)[0].split('?', 2)
  if (path === '/account' || (path === '/' + paths['设置'] && new URLSearchParams(query).get('tab') === 'account')) return '基础设置'
  const slug = path.replace(/^\/+/, '')
  if (slug && aliases[slug]) return aliases[slug]
  return pages.find(t => '/' + paths[t] === path) ?? '概览'
}
