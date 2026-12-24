import path from 'node:path'
import { fileURLToPath } from 'node:url'

import { createStorybookProject } from '@fohte/storybook-addon/vitest-plugin'
import { defineConfig, mergeConfig } from 'vitest/config'

import {
  DESKTOP_VIEWPORT,
  MOBILE_VIEWPORT,
} from './.storybook/screenshot-viewport'
import viteConfig from './vite.config'

const dirname = path.dirname(fileURLToPath(import.meta.url))

<<<<<<< before updating
// `storybook` project (通常の check 実行用、vitest.config.ts) と同じ configDir を
// 同一プロセス内で同時に触ると Storybook 側のキャッシュ/開発サーバーが競合するため、
// 撮影用の project は独立した config ファイルに分離している
||||||| last update
// A separate config file rather than a project entry in vitest.config.ts:
// the `storybook` project (check runs) and this one both point at
// .storybook/, and driving that configDir from two projects in the same
// process causes Storybook's dev-server cache to collide.
=======
>>>>>>> after updating
export default mergeConfig(
  viteConfig,
  defineConfig({
    test: {
      projects: [
        {
          extends: true,
          ...createStorybookProject({
            name: 'storybook-screenshot-frontend',
            rootDir: dirname,
            viewport: DESKTOP_VIEWPORT,
            screenshotsSubdir: 'desktop',
            setupFiles: ['./.storybook/vitest.setup.screenshot.ts'],
            excludeTags: ['mobile-only'],
          }),
        },
        {
          extends: true,
          ...createStorybookProject({
            name: 'storybook-screenshot-frontend-mobile',
            rootDir: dirname,
            viewport: MOBILE_VIEWPORT,
            screenshotsSubdir: 'mobile',
            setupFiles: ['./.storybook/vitest.setup.screenshot.ts'],
            excludeTags: ['desktop-only'],
          }),
        },
      ],
    },
  }),
)
