// Node has no page workers: every event is checked here, one after another.
import { openEvent, plainEnough, type LogEvent } from '../../src/store/log'

export async function openEvents(raw: unknown[], room: string): Promise<(LogEvent | null)[]> {
  const out: (LogEvent | null)[] = []
  for (const e of raw) out.push(plainEnough(e) ? await openEvent(e, room) : null)
  return out
}
