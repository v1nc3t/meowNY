// The landing page, kept simple: a headline, the one line that installs or uninstalls meowNY (tabs for install and
// uninstall, and for Linux and Windows: two pairs of radio buttons pick which line shows, with no script), a card per
// system, the dashboard, and what it does.
//
// Screenshots: shots.mjs; one whose files are not in docs/site/images/ yet shows as an empty frame.

import { readFileSync } from 'node:fs'
import { copyButton, escapeHtml, INSTALL, REPO, shell, SPONSOR, UNINSTALL } from './render.mjs'
import { SHOTS, shot } from './shots.mjs'

export { SHOTS }

/** The app's version, from the one place it is set (scripts/release.mjs changes it). */
const VERSION = JSON.parse(readFileSync(new URL('../../src-tauri/tauri.conf.json', import.meta.url), 'utf8')).version

const RELEASES = `${REPO}/releases/latest`

/** What it does: a name, a line, and where the guide says more. */
const FEATURES = [
  ['budgets', 'Monthly budgets per category, with statistics and trends.', 'guide.html#budgeting'],
  ['dashboard', 'A dashboard you arrange, with 18 widgets.', 'guide.html#dashboard-customize'],
  ['accounts', 'Bank, savings, cash and credit card, in any currency, with transfers and net worth.', 'guide.html#accounts'],
  ['stashes', 'Money set aside for a goal, or a term deposit at a rate.', 'guide.html#stashes'],
  ['recurring', 'Rent, salary, subscriptions.', 'guide.html#recurring'],
  ['documents', 'Receipts, kept encrypted.', 'guide.html#documents'],
  ['debts', 'Who owes whom. Split bills, with a QR code for each friend. Loans and mortgages.', 'guide.html#debts'],
  ['phone', 'Android, synced from your computer over wifi. No cloud.', 'guide.html#phone'],
  ['backup', 'Encrypted backups. Exports to JSON, CSV, Excel and PDF.', 'guide.html#backup'],
  ['private', 'Encrypted at rest, locks itself, and nothing leaves the device.', 'guide.html#privacy'],
  ['AI agents, if you want', 'An assistant can add and sort your expenses through the command line. Off until you turn it on.', 'cli.html#quick-start'],
]

/** One card per system: what it runs on, its name, and how to get it. */
const PLATFORMS = [
  ['any distro, x86_64', 'linux', [['one-line install', '#install'], ['.deb or AppImage', RELEASES]]],
  ['windows 10 and 11', 'windows', [['one-line install', '#install'], ['download the setup', RELEASES]]],
  ['android 7 and newer', 'android', [['download the apk', RELEASES], ['pair with your computer', 'guide.html#phone']]],
  ['docker, in a browser', 'your server', [['docker compose up -d', `${REPO}/blob/main/docs/self-host.md`]]],
]

/** The install box: tabs for install and uninstall, and for Linux and Windows; each pair shows its one line. A click on the
 * line selects all of it, and its copy button copies it. */
function installHtml() {
  const actions = [
    ['install', INSTALL],
    ['uninstall', UNINSTALL],
  ]
  const systems = [
    ['linux', '$'],
    ['windows', 'PS>'],
  ]
  const group = (name, label, ids) =>
    `<div class="tab-group" role="radiogroup" aria-label="${label}">` +
    ids.map((id, i) => `<input type="radio" name="${name}" id="${name}-${id}"${i === 0 ? ' checked' : ''}><label for="${name}-${id}">${id}</label>`).join('') +
    `</div>`
  const lines = actions
    .flatMap(([action, line]) =>
      systems.map(
        ([id, prompt]) =>
          `<pre class="line line-${action}-${id}"><span class="prompt" aria-hidden="true">${escapeHtml(prompt)}</span><code>${escapeHtml(line[id])}</code>${copyButton(line[id])}</pre>`,
      ),
    )
    .join('')
  return `<section class="install" id="install" aria-labelledby="install-title">
<p class="eyebrow" id="install-title">one line in a terminal</p>
<div class="term"><div class="tabs">${group('do', 'what to do', actions.map(([a]) => a))}${group('os', 'system', systems.map(([id]) => id))}</div>${lines}</div>
<p class="small for-install">Paste it in a terminal (on Windows, in PowerShell). It installs meowNY, or updates it to the latest release when it is already there. Every download is checked against the release's checksums. <a href="${REPO}/tree/main/scripts">Read the scripts</a>.</p>
<p class="small for-uninstall"><strong>This removes meowNY and all of its data, and cannot be undone.</strong> It asks you to type DELETE first. Make a backup if you may want the data again. <a href="guide.html#uninstall">What it removes</a>.</p>
</section>`
}

/** The landing page. `images` holds the names of the screenshots that exist. */
export function landingHtml({ images = new Set() } = {}) {
  const features = FEATURES.map(
    ([title, text, href], i) => `<li><span class="num">#${String(i + 1).padStart(2, '0')}</span><a href="${href}">${escapeHtml(title)}</a><span>${escapeHtml(text)}</span></li>`,
  ).join('\n')
  const platforms = PLATFORMS.map(
    ([caption, name, links]) =>
      `<li><span class="eyebrow">${escapeHtml(caption)}</span><h3>${escapeHtml(name)}</h3>${links.map(([text, href], i) => `<a${i === 0 ? ' class="btn"' : ''} href="${href}">${escapeHtml(text)}</a>`).join('')}</li>`,
  ).join('\n')

  const body = `<header class="hero" id="top">
<p class="eyebrow">pre-release ${VERSION} · linux · windows · android</p>
<h1>Your budget, on your own devices.</h1>
<p class="lead">meowNY keeps your money data on your own computer and phone, encrypted. No server, no account, no telemetry.</p>
${installHtml()}
<p class="actions"><a class="btn" href="${RELEASES}">download</a><a href="guide.html">read the guide</a><a href="cli.html">command line</a></p>
</header>
${shot('dashboard', images, { eager: true })}
<section class="doc" id="downloads"><h2>get meowNY</h2>
<ul class="cards">
${platforms}
</ul>
<p class="small">iPhone and Mac are not available yet: <a href="#support">help make it happen</a>. Step by step, and how to update: <a href="guide.html#install">install</a>. To remove it with all its data: <a href="guide.html#uninstall">uninstall</a>. To build it yourself: <a href="develop.html">develop</a>.</p>
</section>
<section class="doc" id="features"><h2>features</h2>
<ul class="features">
${features}
</ul>
</section>
<section class="doc" id="support"><h2>support meowNY</h2>
<p>meowNY is free and stays free. The App Store and Google Play need paid developer accounts. <a href="${SPONSOR}">Support on Ko-fi</a> goes toward publishing it there.</p>
</section>
<footer><p>meowNY is free software under the AGPL-3.0. <a href="${REPO}">Source on GitHub</a> · <a href="${SPONSOR}">Support on Ko-fi</a>.</p></footer>`

  return shell({
    file: 'index.html',
    title: 'meowNY: a private, local-first budget app',
    description: 'meowNY is a budget app that keeps your data on your own computer and phone, encrypted. No server, no account, no telemetry.',
    body,
    wide: true,
  })
}
