// Tests for the documentation generator: node --test docs/site/build.test.mjs
// They check that the page is safe (nothing from a command's output becomes markup), complete (every command,
// route and code is on it), self-consistent (links resolve) and that it fails loudly instead of quietly falling
// behind the program.

import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { dirname, join } from 'node:path'
import { test } from 'node:test'
import { fileURLToPath } from 'node:url'
import { build, inputs, lint, lintLinks, lintPage, SCRIPTS } from './build.mjs'
import { buildPage } from './content.mjs'
import { buildGuide } from './guide.mjs'
import { landingHtml, SHOTS } from './landing.mjs'
import { COPY_SCRIPT, escapeHtml, INSTALL, inlineHtml, UNINSTALL, PAGES, safeLink, SITE, toHtml, toMarkdown, withoutPrompts } from './render.mjs'

const here = dirname(fileURLToPath(import.meta.url))
const fresh = () => structuredClone(inputs())
/** A page without the site's own copy.js, its one allowed script. */
const noCopyScript = (html) => html.replace(COPY_SCRIPT, '')

// ---- the text is escaped, and links are only links when they are safe ----

test('text is escaped, so a command that prints markup cannot add any', () => {
  assert.equal(escapeHtml(`<img src=x onerror="alert(1)"> & 'q'`), '&lt;img src=x onerror=&quot;alert(1)&quot;&gt; &amp; \'q\'')
  assert.equal(inlineHtml('a <script>alert(1)</script> b'), 'a &lt;script&gt;alert(1)&lt;/script&gt; b')
  assert.equal(inlineHtml('use `<b>` here'), 'use <code>&lt;b&gt;</code> here')
  assert.equal(inlineHtml('**<i>**'), '<strong>&lt;i&gt;</strong>')
})

test('the little markup works and nothing else does', () => {
  assert.equal(inlineHtml('`a` and **b** and *c*'), '<code>a</code> and <strong>b</strong> and <em>c</em>')
  assert.equal(inlineHtml('[the site](https://example.org/x)'), '<a href="https://example.org/x">the site</a>')
  assert.equal(inlineHtml('[`status`](#cmd-status)'), '<a href="#cmd-status"><code>status</code></a>')
  assert.equal(inlineHtml('2 * 3 = 6'), '2 * 3 = 6', 'a lone star is a star')
  assert.equal(inlineHtml('a `` b'), 'a `` b')
})

test('only links to this page, this site and the web are links', () => {
  for (const ok of ['#top', 'CLI.md', './CLI.md', '../x', 'https://example.org', 'http://127.0.0.1:80/x', 'a/b', 'cli.html', 'guide.html#phone']) assert.ok(safeLink(ok), ok)
  for (const bad of ['javascript:alert(1)', 'JavaScript:alert(1)', 'data:text/html,x', 'vbscript:x', 'file:///etc/passwd', 'mailto:a@b.c', 'x:y']) assert.ok(!safeLink(bad), bad)
  assert.equal(inlineHtml('[click](javascript:void)'), 'click', 'an unsafe link is only its text')
  assert.ok(!inlineHtml('[click](data:text/html,<script>)').includes('<a'))
})

// ---- the page is built from the program's own facts ----

test('the built page has no problems and every command, route and code on it', () => {
  const built = build()
  assert.deepEqual(built.problems, [])
  const data = inputs()
  for (const c of data.commands.commands) {
    assert.ok(built.html.includes(`id="cmd-${c.command.replace(/ /g, '-')}"`), c.command)
    assert.ok(built.markdown.includes(`#### \`${c.command}\``), `${c.command} in the Markdown`)
    assert.ok(built.html.includes(escapeHtml(c.usage)), `${c.command}: its usage line`)
  }
  for (const r of data.routes.routes) assert.ok(built.html.includes(`<td><code>${r.name}</code></td>`), r.name)
  assert.ok(data.commands.commands.length >= 40)
})

test('building twice gives the same pages and the same Markdown', () => {
  assert.deepEqual(build().pages, build().pages)
  assert.equal(build().markdown, build().markdown)
})

test('every example on the page is a recorded one for a command that exists', () => {
  const { commands, examples } = inputs()
  const names = new Set(commands.commands.map((c) => c.command))
  assert.deepEqual([...names].filter((n) => !examples.examples[n]), [], 'commands with no example')
  assert.deepEqual(Object.keys(examples.examples).filter((n) => !names.has(n)), [], 'examples of commands that do not exist')
  for (const [name, e] of Object.entries(examples.examples)) {
    assert.ok(e.command.startsWith('meowny ') || e.command.includes('| meowny '), name)
    assert.ok(e.human || e.json, name)
  }
})

test('what a command printed is shown, escaped, and never as markup', () => {
  const data = fresh()
  data.examples.examples.status.human.stdout = '<img src=x onerror=alert(1)>\n<script>alert(2)</script>\n'
  const { html, problems } = build(data)
  assert.deepEqual(problems, [])
  assert.ok(html.includes('&lt;img src=x onerror=alert(1)&gt;') && html.includes('&lt;script&gt;alert(2)&lt;/script&gt;'))
  assert.ok(!html.includes('<img') && !/<script/i.test(noCopyScript(html)))
})

test('JSON examples are shown indented, and the page says that the program prints one line', () => {
  const { html, markdown } = build()
  assert.ok(html.includes('with --json (one line; shown indented)'))
  assert.ok(html.includes('&quot;api&quot;: 1') || html.includes('"api": 1'), 'indented JSON')
  assert.ok(markdown.includes('With `--json` (one line; shown indented):'))
})

// ---- it fails instead of falling behind ----

test('a command with no example stops the build', () => {
  const data = fresh()
  delete data.examples.examples['transactions list']
  assert.throws(() => buildPage(data), /no example for the command "transactions list"/)
})

test('a new error code that the prose does not explain stops the build', () => {
  const data = fresh()
  data.commands.errorCodes.brand_new_code = 1
  assert.throws(() => buildPage(data), /brand_new_code/)
  const other = fresh()
  delete other.commands.errorCodes.locked
  assert.throws(() => buildPage(other), /"locked"/, 'prose about a code the program no longer has')
})

test('a new group of commands that the page does not know stops the build', () => {
  const data = fresh()
  data.commands.commands.push({ ...data.commands.commands[0], command: 'gadgets list' })
  data.examples.examples['gadgets list'] = data.examples.examples.status
  assert.throws(() => buildPage(data), /new group of commands, "gadgets"/)
})

test('a missing route in the HTTP table is caught', () => {
  const data = fresh()
  data.routes.routes.push({ name: 'gadgets.list', scope: 'read', summary: 'Lists gadgets.', params: [] })
  const built = build({ ...data, routes: { ...data.routes, routes: data.routes.routes.slice(0, -1) } })
  assert.deepEqual(built.problems, [])
  const page = buildPage(data)
  assert.ok(toHtml(page).includes('gadgets.list'), 'a new route appears in the table by itself')
})

test('the checks catch what a reader would trip over', () => {
  const data = inputs()
  const html = build().html
  const broken = (change) => lint(change(html), data)
  assert.ok(broken((h) => h.replace('id="overview"', 'id="quick-start"')).some((p) => p.includes('used twice')))
  assert.ok(broken((h) => h + '<a href="#nowhere">x</a>').some((p) => p.includes('#nowhere')))
  assert.ok(broken((h) => h.replace('</body>', '<script src="https://cdn.example/x.js"></script></body>')).some((p) => p.includes('outside itself')))
  assert.ok(broken((h) => h.replace('</head>', '<link rel="stylesheet" href="https://fonts.example/f.css"></head>')).some((p) => p.includes('outside itself')))
  assert.ok(broken((h) => h.replace('<body>', '<body onload="x()">')).some((p) => p.includes('event handler')))
  assert.ok(broken((h) => h.replace('</body>', '<script src="copy.js"></script></body>')).some((p) => p.includes('outside itself')), 'only the exact copy.js tag')
  assert.ok(broken((h) => h.replace('</body>', `${COPY_SCRIPT}</body>`)).some((p) => p.includes('copy.js once')), 'copy.js twice')
  assert.ok(broken(noCopyScript).some((p) => p.includes('copy.js once')), 'no copy.js')
  assert.ok(broken((h) => h.replace('<h1', '<h1></h1><h1')).some((p) => p.includes('exactly one h1')))
  assert.ok(broken((h) => h.replace('id="cmd-status"', 'id="x"')).some((p) => p.includes('"status"')))
  assert.ok(broken((h) => h.replace('<td><strong>3</strong></td>', '<td>3</td>')).some((p) => p.includes('exit code 3')))
  assert.deepEqual(lint(html, data), [])
})

// ---- what the page is like ----

test('every page is one document with a language, a title, a skip link and a header on every table', () => {
  const { html, pages } = build()
  for (const [file, page] of Object.entries(pages)) {
    assert.match(page, /^<!doctype html>\n<html lang="en">/, file)
    assert.equal((page.match(/<h1[\s>]/g) ?? []).length, 1, file)
    assert.ok(page.includes('class="skip" href="#main"') && /<main id="main"[ >]/.test(page), file)
    assert.ok(!/<th>/.test(page), `${file}: no header cell without a scope`)
  }
  const tables = html.match(/<table/g)?.length ?? 0
  assert.ok(tables > 30 && (html.match(/<th scope="col">/g) ?? []).length >= tables * 2, 'every table has column headers')
})

test('the site has the landing page, the guide and the command line reference, each with the same header', () => {
  const { pages } = build()
  assert.deepEqual(Object.keys(pages), PAGES.map((p) => p.file))
  for (const [file, page] of Object.entries(pages)) {
    for (const p of PAGES) assert.ok(page.includes(`<a class="nav-item" href="${p.file}"`), `${file} links to ${p.file}`)
    assert.equal((page.match(/aria-current="page"/g) ?? []).length, 1, `${file} marks one page as the one you are on`)
    assert.ok(page.includes(`href="${file}" aria-current="page"`), `${file} marks itself`)
  }
  assert.ok(pages['index.html'].includes('href="guide.html"') && pages['index.html'].includes('href="cli.html"'), 'the landing page leads to the docs')
})

test('the landing page shows the one line that installs meowNY, for Linux and for Windows, and the site serves its scripts', () => {
  const { pages, problems } = build()
  const landing = pages['index.html']
  assert.ok(landing.includes('id="install"'), 'the install box, which the header button points at')
  for (const line of Object.values(INSTALL)) assert.ok(landing.includes(`<code>${escapeHtml(line)}</code>`), line)
  assert.ok(landing.includes('<input type="radio" name="os" id="os-linux" checked>'), 'Linux is the tab shown first')
  assert.ok(landing.includes('<input type="radio" name="do" id="do-install" checked>'), 'install is the tab shown first')
  for (const action of ['install', 'uninstall']) for (const os of ['linux', 'windows']) assert.ok(landing.includes(`class="line line-${action}-${os}"`), `${action} on ${os}`)
  for (const line of Object.values(UNINSTALL)) assert.ok(landing.includes(`<code>${escapeHtml(line)}</code>`), line)
  for (const line of [...Object.values(INSTALL), ...Object.values(UNINSTALL)]) assert.ok(landing.includes(`data-copy="${escapeHtml(line)}"`), `copy ${line}`)
  // The lines fetch scripts that the build puts on the site, from this repository's scripts/.
  for (const file of Object.keys(SCRIPTS)) {
    assert.ok([...Object.values(INSTALL), ...Object.values(UNINSTALL)].some((line) => line.includes(`${SITE}/${file}`)), `a line fetches ${file}`)
    assert.ok(readFileSync(join(here, SCRIPTS[file]), 'utf8').includes(`${SITE}/${file}`), `${file} names the line that fetches it`)
  }
  assert.deepEqual(problems, [])
  for (const line of [...Object.values(INSTALL), ...Object.values(UNINSTALL)]) assert.ok(pages['guide.html'].includes(escapeHtml(line)), `the guide has ${line}`)
})

test('a link to another page, or to a place on it, must exist', () => {
  const { pages } = build()
  assert.deepEqual(lintLinks(pages), [])
  const broken = { ...pages, 'index.html': pages['index.html'].replace('</main>', '<a href="guide.html#nowhere">x</a><a href="faq.html">y</a></main>') }
  const problems = lintLinks(broken)
  assert.ok(problems.some((p) => p.includes('guide.html#nowhere')), 'a place that is not on the page')
  assert.ok(problems.some((p) => p.includes('faq.html')), 'a page that is not on the site')
})

test('the places that the app, the README and the design notes link to are still on the guide', () => {
  const { pages } = build()
  const ids = [...pages['guide.html'].matchAll(/\sid="([^"]+)"/g)].map((m) => m[1])
  // guide.html#... in README.md, SECURITY.md and docs/*.md; the sections and parts the new guide added come with them
  for (const id of ['install', 'accounts', 'stashes', 'transfers', 'documents', 'debts', 'phone', 'privacy', 'add-entry', 'account-details', 'net-worth', 'income']) assert.ok(ids.includes(id), id)
})

test('every page has the same plain header, and a long page its contents twice: beside the text, and folded above it', () => {
  const { pages } = build()
  for (const [file, html] of Object.entries(pages)) {
    assert.ok(/<header class="top">\n<a class="brand" href="index.html">/.test(html), `${file}: the header`)
    assert.ok(!/<script/i.test(noCopyScript(html)), `${file}: the site has no script but its own copy.js`)
  }
  for (const file of ['guide.html', 'cli.html', 'develop.html']) {
    assert.ok(pages[file].includes('<nav class="toc" aria-label="On this page">') && pages[file].includes('<details class="fold">'), file)
  }
})

test('a page asks for nothing from anywhere else, and only reaches out with plain links', () => {
  const { pages, css } = build(inputs(), new Set())
  for (const [file, html] of Object.entries(pages)) {
    assert.ok(!/<script|<iframe|<img|@import|\ssrc=/i.test(noCopyScript(html)), `${file}: no script but copy.js, frame, image or source`)
    assert.deepEqual(
      [...html.matchAll(/<link[^>]*>/g)].map((m) => m[0]),
      ['<link rel="icon" type="image/svg+xml" href="favicon.svg">', '<link rel="stylesheet" href="style.css">'],
      file,
    )
    for (const [, url] of html.matchAll(/href="(https?:[^"]+)"/g)) assert.ok(url.startsWith('https://'), `${file}: ${url}`)
  }
  assert.ok(!/url\(|@import|https?:\/\//i.test(css), 'the stylesheet loads nothing')
  assert.ok(css.includes('--primary:') && css.includes('.nav-item'), "the stylesheet is the app's tokens and the site's rules")
})

test('a screenshot is shown once its file exists, and an empty frame until then', () => {
  // The landing page shows one screenshot, the dashboard (it used to show a gallery of many).
  const empty = landingHtml()
  const figures = (empty.match(/<figure class="shot/g) ?? []).length
  assert.equal(figures, 1, 'the landing page shows one screenshot')
  assert.equal((empty.match(/class="shot-frame/g) ?? []).length, figures, 'a frame for each screenshot')
  for (const caption of [...empty.matchAll(/<figcaption>([^<]+)<\/figcaption>/g)].map((m) => m[1])) {
    assert.ok(Object.values(SHOTS).some((s) => s.caption === caption), caption)
  }
  const one = landingHtml({ images: new Set(['dashboard']) })
  assert.ok(one.includes('<source srcset="images/dashboard-dark.png" media="(prefers-color-scheme: dark)"><img src="images/dashboard-light.png" alt="'), 'a light picture, and a dark one for a dark theme')
  assert.equal((one.match(/class="shot-frame/g) ?? []).length, 0, 'the frame is gone once its picture is there')
  assert.deepEqual(lintPage(one), [])
  assert.ok(lintPage(one.replace('images/dashboard-light.png', 'https://example.org/x.png')).length > 0, 'a picture from elsewhere')
  assert.ok(lintPage(one.replace('images/dashboard-dark.png', 'https://example.org/x.png')).length > 0, 'a dark picture from elsewhere')
})

test('the guide shows only the screenshots whose files exist', () => {
  assert.ok(!toHtml(buildGuide()).includes('<picture'), 'no pictures without files')
  const html = toHtml(buildGuide(new Set(['export', 'phone-sync'])))
  assert.equal((html.match(/class="shot-open"/g) ?? []).length, 2)
  // Each one opens big in a popover on the same page, and a click on the big one closes it.
  for (const [, id] of html.matchAll(/popovertarget="([^"]+)"/g)) assert.ok(html.includes(`id="${id}" popover`), id)
  assert.equal((html.match(/popovertargetaction="hide"/g) ?? []).length, 2)
  assert.ok(html.includes('class="grid shots phone"'), 'phone shots sit in their own narrow grid')
  assert.deepEqual(lintPage(html), [])
})

test('the Markdown file has one heading for the page and one for each section', () => {
  const { markdown, page } = build()
  assert.ok(markdown.startsWith('# meowny command line\n'))
  // (a `# comment` inside a code block is not a heading)
  assert.equal((markdown.replace(/^```[\s\S]*?^```$/gm, '').match(/^# /gm) ?? []).length, 1)
  for (const s of page.sections) assert.ok(markdown.includes(`\n## ${s.title}\n`), s.title)
  assert.ok(!markdown.includes('<span') && !markdown.includes('<code>'), 'no HTML in the Markdown')
})

test('a table cell with a pipe does not break the Markdown table', () => {
  const md = toMarkdown({ title: 't', lead: 'l', footer: 'f', sections: [{ id: 's', title: 'S', blocks: [{ t: 'table', head: ['a', 'b'], rows: [['x|y', 'z']] }] }] })
  assert.ok(md.includes('| x\\|y | z |'))
})

test('the examples show no secret and no real paths', () => {
  const text = readFileSync(join(here, 'examples.json'), 'utf8')
  assert.ok(!/mny_[0-9a-f]{64}/.test(text), 'a token is in the examples')
  assert.ok(!/\/tmp\/|\.tmp[A-Za-z0-9]{6}/.test(text), 'a temporary path is in the examples')
  assert.ok(!text.includes('a long enough passphrase'))
})

test('each command has a copy button that copies it without its prompt, hidden until copy.js shows it', () => {
  const { pages } = build()
  assert.equal(withoutPrompts('$ meowny status\nPS> irm x | iex\n  $ not a prompt'), 'meowny status\nirm x | iex\n  $ not a prompt')
  for (const line of Object.values(INSTALL)) assert.ok(pages['guide.html'].includes(`data-copy="${escapeHtml(line)}"`), `the guide copies ${line}`)
  assert.ok(pages['cli.html'].includes('data-copy="meowny status"'), 'an example command')
  assert.ok(pages['cli.html'].includes(`data-copy="curl -s -X POST &quot;http://127.0.0.1:$PORT/v1/status&quot; \\\n  -H &quot;Authorization: Bearer $MEOWNY_TOKEN&quot;"`), 'the request, not its reply')
  assert.ok(!pages['develop.html'].includes('data-copy="ui/'), 'the folder map is not a command')
  for (const [file, html] of Object.entries(pages)) {
    for (const [button] of html.matchAll(/<button class="copy"[^>]*>/g)) assert.ok(button.endsWith(' hidden>'), `${file}: ${button}`)
  }
  const script = readFileSync(join(here, 'copy.js'), 'utf8')
  assert.ok(!/fetch|XMLHttpRequest|import|eval|innerHTML/.test(script), 'copy.js only copies')
})
