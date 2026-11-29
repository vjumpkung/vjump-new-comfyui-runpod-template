import { expect, test } from '@playwright/test'

const CANARY = 'vjm-fixture-canary-token'
const MODEL = 'http://127.0.0.1:18766/fixture.safetensors'
const REPO = 'https://127.0.0.1:18767/git/sample-node.git'

async function logIn(page) {
  await page.goto('/')
  await expect(page).toHaveURL(/\/login$/)
  await page.getByLabel('Access token').fill(CANARY)
  await page.getByRole('button', { name: 'Sign in' }).click()
  await expect(page.getByRole('heading', { level: 1, name: 'Overview' })).toBeVisible()
}

async function visit(page, name) {
  await page
    .getByRole('navigation', { name: 'Main navigation' })
    .getByRole('link', { name })
    .click()
  await expect(page.getByRole('heading', { level: 1, name })).toBeVisible()
}

test('protects the app and completes the manager workflow on local fixtures', async ({
  page,
  request,
  baseURL,
  browser,
}) => {
  const external = new Set()
  await page.route('**/*', async (route) => {
    const url = new URL(route.request().url())
    if (url.origin === baseURL) await route.continue()
    else {
      external.add(url.origin)
      await route.abort()
    }
  })

  expect((await request.get('/api/v1/health')).status()).toBe(200)
  expect((await request.get('/api/v1/system')).status()).toBe(401)
  expect((await request.get('/api/v1/ws')).status()).toBe(401)
  expect((await request.get('/boot.js', { maxRedirects: 0 })).status()).toBe(401)
  await logIn(page)

  const safeContext = await browser.newContext({
    baseURL,
    javaScriptEnabled: false,
    storageState: await page.context().storageState(),
  })
  try {
    const safePage = await safeContext.newPage()
    await safePage.goto('/safe')
    await expect(safePage.getByRole('button', { name: 'Start', exact: true })).toBeVisible()
    await expect(safePage.getByRole('link', { name: /outputs/i })).toBeVisible()
  } finally {
    await safeContext.close()
  }

  await visit(page, 'ComfyUI')
  await page.getByRole('button', { name: 'Start', exact: true }).click()
  await expect(page.getByRole('main').getByText('Running', { exact: true })).toBeVisible()
  await page.getByRole('button', { name: 'Stop', exact: true }).click()
  await page.getByRole('alertdialog').getByRole('button', { name: 'Stop', exact: true }).click()
  await expect(page.getByRole('main').getByText('Stopped', { exact: true })).toBeVisible()

  await visit(page, 'Models')
  const catalog = await (await page.request.get('/api/v1/catalog')).json()
  const pack = catalog.categories[0].packs[0]
  const preview = () => page.request.get(`/api/v1/catalog/packs/${pack.id}`)
  expect((await (await preview()).json()).items[0]).toMatchObject({
    size_bytes: 24,
    present: false,
  })
  await page.getByRole('textbox', { name: 'Model URL' }).fill(MODEL)
  await page.getByRole('combobox', { name: 'Category', exact: true }).fill('loras')
  await page.getByRole('listbox').getByRole('option', { name: 'loras', exact: true }).click()
  await page.getByRole('button', { name: 'Queue download' }).click()
  const queue = page.getByRole('region', { name: 'Queue' })
  await expect(queue.getByText('Completed', { exact: true })).toBeVisible({ timeout: 20_000 })
  expect((await (await preview()).json()).items[0].present).toBe(true)

  await visit(page, 'Custom nodes')
  await page.getByRole('textbox', { name: 'Git repository URLs' }).fill(REPO)
  await page.getByRole('button', { name: 'Add to list' }).click()
  await page.getByRole('button', { name: 'Install', exact: true }).click()
  await expect
    .poll(async () => {
      const res = await page.request.get('/api/v1/nodes/jobs')
      return res.ok() ? (await res.json())[0]?.status : undefined
    })
    .toBe('completed')
  await page.getByRole('tab', { name: 'Installed' }).click()
  await expect(page.getByRole('heading', { name: 'sample-node', exact: true })).toBeVisible()
  const node = '/api/v1/nodes/sample-node'
  const origin = { Origin: baseURL }
  const disable = await page.request.post(`${node}/disable`, { headers: origin })
  expect(disable.status()).toBe(200)
  expect(await disable.json()).toMatchObject({ enabled: false, branch: 'main', dirty: false })
  const update = await page.request.post(`${node}/update`, { headers: origin })
  expect(update.status()).toBe(200)
  expect((await page.request.post(`${node}/enable`, { headers: origin })).status()).toBe(200)

  await visit(page, 'Outputs')
  const download = page.waitForEvent('download')
  await page.getByRole('link', { name: /Download all outputs/ }).click()
  expect((await download).suggestedFilename()).toMatch(
    /^output_images_\d{4}-\d{2}-\d{2}_[a-f0-9]{8}\.zip$/,
  )

  await visit(page, 'Settings')
  const bandwidth = { bandwidth_limit_bps: 1_048_576 }
  const save = await page.request.put('/api/v1/settings/bandwidth', {
    data: bandwidth,
    headers: origin,
  })
  expect(save.status()).toBe(204)
  expect(await (await page.request.get('/api/v1/settings')).json()).toMatchObject(bandwidth)
  const diagnostics = await page.request.get('/api/v1/diagnostics')
  expect(diagnostics.status()).toBe(200)
  const zip = await diagnostics.body()
  expect(zip.subarray(0, 4).toString('hex')).toBe('504b0304')
  expect(zip.includes('snapshot.json')).toBe(true)
  expect(zip.includes(CANARY)).toBe(false)

  await page.getByRole('button', { name: 'Switch to dark theme' }).click()
  await expect(page.locator('html')).toHaveClass(/\bdark\b/)
  await page.reload()
  await expect(page.getByRole('heading', { name: 'Settings', level: 1 })).toBeVisible()
  await expect(page.locator('html')).toHaveClass(/\bdark\b/)
  expect([...external]).toEqual([])
})

test('persists Thai and renders Thai phrasing in normal browser text and inputs', async ({
  page,
  browserName,
}) => {
  await logIn(page)
  await visit(page, 'Settings')
  await page.getByRole('radio', { name: 'ไทย' }).click()
  await expect(page.locator('html')).toHaveAttribute('lang', 'th')
  await page.goto('/#/comfyui')
  await page.reload()
  await expect(page.locator('html')).toHaveAttribute('lang', 'th')
  const input = page.getByRole('searchbox', { name: 'ค้นหาบันทึก' })
  const sample = 'ที่ นั้น ปั๊ม'
  await input.evaluate((element) => {
    for (const type of ['compositionupdate', 'compositionend']) {
      element.addEventListener(type, (event) => {
        if (event.isTrusted) element.dataset.composition = event.data
      })
    }
    element.addEventListener('paste', (event) => {
      if (event.isTrusted) element.dataset.paste = event.clipboardData?.getData('text/plain')
    })
  })
  await input.focus()
  if (browserName === 'chromium') {
    const session = await page.context().newCDPSession(page)
    await session.send('Input.imeSetComposition', {
      text: sample,
      selectionStart: sample.length,
      selectionEnd: sample.length,
    })
    await session.send('Input.insertText', { text: sample })
    await session.detach()
  } else {
    // Playwright Firefox commits through Gecko's native TextInputProcessor.
    await page.keyboard.insertText(sample)
  }
  await expect(input).toHaveValue(sample)
  await expect(input).toHaveAttribute('data-composition', sample)

  await page.evaluate((text) => {
    const copy = document.createElement('button')
    copy.textContent = 'Copy Thai test text'
    copy.addEventListener('click', () => {
      const field = document.createElement('textarea')
      field.value = text
      document.body.append(field)
      field.select()
      document.execCommand('copy')
      field.remove()
    })
    document.body.prepend(copy)
  }, sample)
  await page.getByRole('button', { name: 'Copy Thai test text' }).click()
  await input.fill('')
  await input.press('ControlOrMeta+V')
  await expect(input).toHaveValue(sample)
  await expect(input).toHaveAttribute('data-paste', sample)

  const layout = await page.evaluate(async () => {
    await document.fonts.load('24px Kanit', 'ที่ นั้น ปั๊ม')
    const text = document.createElement('div')
    text.textContent = 'ที่นั้นปั๊มกำลังทำงานและค้นหาบันทึก'
    Object.assign(text.style, {
      font: '24px Kanit',
      width: '150px',
      wordBreak: 'normal',
      overflowWrap: 'normal',
    })
    document.body.append(text)
    const range = document.createRange()
    range.selectNodeContents(text)
    const lines = [...range.getClientRects()]
    const canvas = document.createElement('canvas').getContext('2d')
    canvas.font = '24px Kanit'
    const markAdvance = Math.abs(
      canvas.measureText('ที่ นั้น ปั๊ม').width - canvas.measureText('ท นน ปม').width,
    )
    text.remove()
    return {
      markAdvance,
      lines: lines.length,
      maxWidth: Math.max(...lines.map((line) => line.width)),
    }
  })
  expect(layout.markAdvance).toBeLessThan(1)
  expect(layout.lines).toBeGreaterThan(1)
  expect(layout.maxWidth).toBeLessThanOrEqual(151)
})
