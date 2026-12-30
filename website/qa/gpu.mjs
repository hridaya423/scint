import {chromium} from 'playwright-core'

export const open = () => chromium.launch({
  channel: 'chrome', headless: true, args: ['--enable-gpu']
})
