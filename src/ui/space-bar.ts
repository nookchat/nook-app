import { spaces } from '../space/registry'
import { MUTED_CHANGED } from '../store/mute'
import { ROOMS_CHANGED, type RoomNote } from '../store/notes'
import { h, keyed } from './dom'
import { ghost } from './ghost'
import { icon } from './icons'
import type { Navigation } from './shell'
import { orderedSpaces, spaceFace } from './space-switcher'

const countText = (n: number): string => (n > 99 ? '99+' : String(n))

/**
 * The bar of spaces down the left of a wide window: Home with the ghost, then a round face for
 * each space, and Add. The one open is a rounded square with a bar beside it. A space with news
 * has a dot beside it, and a mention or a direct message a red count. A phone has the tab bar.
 */
export function spaceBar(nav: Navigation, current: string | null, onSettings = false): HTMLElement {
  const list = h('div', { class: 'space-bar-list' })
  const homeCount = h('span', { class: 'space-bar-count hidden' })
  const home = h(
    'button',
    {
      class: `space-bar-item home${current === null && !onSettings ? ' current' : ''}`,
      title: 'Home',
      ariaLabel: 'Home',
      on: { click: () => nav.home() },
    },
    [h('span', { class: 'space-bar-face' }, [ghost({ size: 30 })]), homeCount],
  )
  const add = h(
    'button',
    { class: 'space-bar-item add', title: 'Add a space', ariaLabel: 'Add a space', on: { click: () => nav.add() } },
    [h('span', { class: 'space-bar-face' }, [icon('plus', 20)])],
  )
  const bar = h('nav', { class: 'space-bar', ariaLabel: 'Spaces' }, [
    home,
    h('span', { class: 'space-bar-line' }),
    list,
    add,
  ])

  let rooms: RoomNote[] = []
  const item = (room: RoomNote): HTMLElement => {
    const here = room.secret === current
    const title = room.title || 'Unnamed space'
    const news = spaces.get(room.room)?.unread() ?? { count: 0, mentions: 0, direct: 0 }
    const loud = news.mentions + news.direct
    const button = h(
      'button',
      {
        class: `space-bar-item${here ? ' current' : ''}${news.count && !here ? ' news' : ''}`,
        title,
        ariaLabel: loud ? `${title}, ${loud} waiting` : title,
        on: { click: () => (here ? undefined : nav.open(room)) },
      },
      [h('span', { class: 'space-bar-face' }, [spaceFace(room.room, title, 48, room.picture)])],
    )
    if (here) button.setAttribute('aria-current', 'page')
    if (loud) button.append(h('span', { class: 'space-bar-count', text: countText(loud) }))
    return button
  }

  const paint = (): void => {
    if (!bar.isConnected && bar.dataset.drawn) {
      window.removeEventListener(ROOMS_CHANGED, refresh)
      window.removeEventListener(MUTED_CHANGED, paint)
      return
    }
    bar.dataset.drawn = '1'
    keyed(
      list,
      rooms.map((room) => {
        const news = spaces.get(room.room)?.unread() ?? { count: 0, mentions: 0, direct: 0 }
        return {
          key: room.room,
          el: item(room),
          also: JSON.stringify([room.title, room.picture, room.secret === current, news.count > 0, news.mentions + news.direct]),
        }
      }),
    )
    const direct = spaces.all().reduce((sum, s) => sum + s.unread().direct, 0)
    homeCount.textContent = countText(direct)
    homeCount.classList.toggle('hidden', direct === 0)
  }
  const refresh = (): void => {
    void orderedSpaces().then((next) => {
      rooms = next
      paint()
    })
  }
  window.addEventListener(ROOMS_CHANGED, refresh)
  window.addEventListener(MUTED_CHANGED, paint)
  refresh()
  return bar
}
