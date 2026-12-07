import { screenshot } from '@storycap-testrun/browser'
import { afterEach, vi } from 'vitest'
import { page } from 'vitest/browser'

<<<<<<< before updating
// story の props に固定タイムスタンプを渡していても formatRelative 等の相対時刻表示は
// 実行時刻基準で変わるため、システム時刻を固定してスクリーンショットを決定的にする
vi.setSystemTime(new Date('2026-01-15T10:00:00+09:00'))

const style = document.createElement('style')
style.textContent = `
  /* スクロールバー (ネイティブ/Monaco Editor 独自の両方) はホバー状態やフェードタイマーで
     サム/トラックの見え方が撮影ごとに 1px 未満揺れるため、撮影時は非表示にする */
  ::-webkit-scrollbar { display: none !important; }
  .monaco-scrollable-element > .scrollbar { visibility: hidden !important; }
  /* decorationsOverviewRuler (overview ruler の枠線) は Monaco 自身のスケジューリングで
     canvas に描画されるため、撮影タイミングによって描画有無が撮影ごとに揺れる */
  .decorationsOverviewRuler { visibility: hidden !important; }
`
document.head.appendChild(style)

beforeEach(async () => {
  await page.viewport(SCREENSHOT_VIEWPORT.width, SCREENSHOT_VIEWPORT.height)
})
||||||| last update
// Relative-time UI (e.g. "3 minutes ago") renders differently on every run
// unless the system clock is pinned.
vi.setSystemTime(new Date('2024-01-01T00:00:00+09:00'))

beforeEach(async () => {
  await page.viewport(SCREENSHOT_VIEWPORT.width, SCREENSHOT_VIEWPORT.height)
})
=======
// Relative-time UI (e.g. "3 minutes ago") renders differently on every run
// unless the system clock is pinned.
vi.setSystemTime(new Date('2024-01-01T00:00:00+09:00'))
>>>>>>> after updating

// Playwright のキャレット非表示等の撮影前処理は保留中の再描画を待たないため、
// rAF を 2 段ネストして 1 フレーム分の描画が実際に反映されるのを待ってから撮影する
async function waitForPaint(): Promise<void> {
  await new Promise<void>((resolve) => {
    requestAnimationFrame(() => {
      requestAnimationFrame(() => {
        resolve()
      })
    })
  })
}

afterEach(async (context) => {
  await waitForPaint()
  await screenshot(page, context)
})
