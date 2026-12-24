import type {Routes} from '@angular/router'
import manifest from './routes.json'

export const paths = manifest.paths
export type Tab = keyof typeof paths
const pages = Object.keys(paths) as Tab[]
const aliases = manifest.aliases as Record<string, Tab>

// The authenticated shell retains drafts and activates deferred page views.
export const routes: Routes = [
  ...pages.map(tab => ({path: paths[tab], pathMatch: 'full' as const, children: []})),
  ...Object.entries(aliases).map(([alias, target]) => ({
    path: alias,
    redirectTo: paths[target],
    pathMatch: 'full' as const
  })),
  {path: '**', redirectTo: ''}
]

export function pageAt(url: string): Tab {
  const path = url.split(/[?#]/, 1)[0]
  const slug = path.replace(/^\/+/, '')
  if (slug && aliases[slug]) return aliases[slug]
  return pages.find(t => '/' + paths[t] === path) ?? '概览'
}
