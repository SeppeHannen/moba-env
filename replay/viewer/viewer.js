'use strict'
/** @param {string} id */
function element(id) {
  const found = document.getElementById(id)
  if (!found) throw Error('Expected viewer element #' + id)
  return found
}
/** @param {ParentNode} parent @param {string} selector */
function child(parent, selector) {
  const found = parent.querySelector(selector)
  if (!(found instanceof HTMLElement)) throw Error('Expected viewer element ' + selector)
  return found
}
/** Bind the player controls once and reject an incompatible page template. */
function controls() {
  const tickInput = element('tick'),
    seekInput = element('seek'),
    speedSelect = element('speed'),
    overlay = element('dialog'),
    canvas = element('map')
  if (!(
    tickInput instanceof HTMLInputElement &&
    seekInput instanceof HTMLInputElement &&
    speedSelect instanceof HTMLSelectElement &&
    overlay instanceof HTMLDialogElement &&
    canvas instanceof HTMLCanvasElement
  ))
    throw Error('Expected playback inputs, speed menu, dialog and map canvas')
  return { tickInput, seekInput, speedSelect, overlay, canvas }
}
const { tickInput, seekInput, speedSelect, overlay, canvas } = controls()
/** @type {Replay} */
const data = JSON.parse(element('data').innerText)
element('data').remove()
if (data.schema !== 2) throw Error('Expected spectator schema 2')
const { match, frames_per_block: framesPerBlock, blocks } = data
const { last_tick: lastTick, ticks_per_second: ticksPerSecond, seats, events } = match
/** @param {string|number} value */
const escapeText = (value) =>
  String(value)
    .replaceAll('&', '&amp;')
    .replaceAll('<', '&lt;')
    .replaceAll('>', '&gt;')
    .replaceAll('"', '&quot;')
/** @param {number} seconds */
const clock = (seconds) =>
  Math.floor(seconds / 60) + ':' + String(Math.floor(seconds % 60)).padStart(2, '0')
/** @param {number} gameTick */
const time = (gameTick) => clock(gameTick / ticksPerSecond)
/** @param {number} value */
const formatNumber = (value) => Math.round(value).toLocaleString('en-US')
/** @param {string} text */
const capitalize = (text) => text[0].toUpperCase() + text.slice(1)
/** @param {number} gameTick */
const timelinePercent = (gameTick) => (100 * gameTick) / Math.max(1, lastTick) + '%'
const faces = Object.fromEntries(
  Object.values(seats).map((seat) => [seat.number, portrait(seat.role)]),
)
const images = Object.fromEntries(
  Object.values(seats).map((seat) => [seat.number, faces[seat.number].toDataURL()]),
)
/** @param {number} seatNumber */
const avatar = (seatNumber) =>
  '<span class="face"><img alt="" src="' + images[seatNumber] + '"><em></em></span>'
/** @param {number} value @param {number} maximum */
const meter = (value, maximum, label = '') =>
  '<span class="bar ' +
  label.toLowerCase() +
  '"><i style="width:' +
  (100 * value) / maximum +
  '%"></i>' +
  (label
    ? '<label>' +
      label +
      ' &nbsp; ' +
      formatNumber(value) +
      ' / ' +
      formatNumber(maximum) +
      '</label>'
    : '') +
  '</span>'
let generation = 0,
  animation = 0,
  selected = 0,
  following = false,
  tab = 'kit',
  tick = 0,
  playing = false,
  position = 0,
  stamp = 0,
  request = 0
/** @type {Frame} */
let frame
const map = makeMap(canvas, match, faces, select, unfollow)
/** @type {Map<number,Promise<Frame[]>>} */
const cache = new Map()

// Each independent block is directly seekable. Decode just the neighborhood in use.
/** @param {number} index */
function load(index) {
  const cached = cache.get(index)
  if (cached) return cached
  const bytes = Uint8Array.from(atob(blocks[index]), (character) => character.charCodeAt(0))
  const stream = new Blob([bytes]).stream().pipeThrough(new DecompressionStream('gzip'))
  /** @type {Promise<Frame[]>} */
  const pending = new Response(stream).json()
  cache.set(index, pending)
  for (const key of cache.keys()) if (Math.abs(index - key) > 2) cache.delete(key)
  return pending
}
/** @param {number} target */
async function seek(target) {
  const targetTick = Math.max(0, Math.min(lastTick, Math.round(target)))
  const requestNumber = ++request,
    index = Math.floor(targetTick / framesPerBlock)
  try {
    const group = await load(index)
    if (request !== requestNumber) return
    frame = group[targetTick % framesPerBlock]
    tick = frame.tick
    draw()
    if (targetTick % framesPerBlock >= framesPerBlock / 2 && index + 1 < blocks.length)
      load(index + 1)
  } catch (err) {
    pause()
    element('notice').textContent = 'Could not display tick ' + targetTick + ' · ' + String(err)
    console.error(err)
  }
}
/** @param {number} seatNumber */
function select(seatNumber) {
  selected = seatNumber
  element('identity').innerHTML =
    '<div class="hero">' +
    avatar(seatNumber) +
    '<div><b>' +
    escapeText(seats[seatNumber].name) +
    '</b><small>' +
    escapeText(seats[seatNumber].side + ' · ' + capitalize(seats[seatNumber].role)) +
    '</small></div><button id="follow" title="Follow selected champion (F)">Follow</button></div>'
  element('follow').onclick = toggleFollow
  element('inspector').className = seats[seatNumber].side
  if (frame) draw()
}
function unfollow() {
  if (!following) return
  following = false
  draw()
}
function toggleFollow() {
  following = !following
  if (following) map.focus()
  else map.scale(0)
  draw()
}
element('plus').onclick = () => map.scale(1.35)
element('minus').onclick = () => map.scale(1 / 1.35)
element('fit').onclick = () => {
  unfollow()
  map.scale(0)
}
for (const side of ['blue', 'red']) {
  const team = document.createElement('section')
  team.className = 'team ' + side
  team.innerHTML =
    '<div class="teamTitle"><span>' + capitalize(side) + ' team</span><span>K / D / A</span></div>'
  Object.values(seats).forEach((seat) => {
    const seatNumber = seat.number
    if (seat.side !== side) return
    const button = document.createElement('button')
    button.className = 'person'
    button.id = 'seat' + seatNumber
    button.innerHTML =
      avatar(seatNumber) +
      '<div class="desc"><b>' +
      escapeText(seat.name) +
      '</b><small>' +
      escapeText(capitalize(seat.role)) +
      '</small><div></div></div><div class="kda"></div>'
    button.onclick = () => select(seatNumber)
    button.ondblclick = () => {
      if (!following) toggleFollow()
    }
    team.append(button)
  })
  element('teams').append(team)
}
/** @param {Player} player */
function inspect(player) {
  const seat = seats[selected]
  child(element('identity'), 'em').textContent = String(player.level)
  element('follow').classList.toggle('active', following)
  element('follow').textContent = following ? 'Following' : 'Follow'
  element('vitals').innerHTML =
    meter(player.health, player.maximum_health, 'HP') +
    meter(player.mana, player.maximum_mana, 'Mana')
  if (tab === 'kit') {
    // Keep focus and the hover target intact as cooldowns count down.
    if (element('detail').dataset.seat !== String(selected)) {
      element('detail').dataset.seat = String(selected)
      element('detail').innerHTML = seat.skills
        .map(
          (skill, index) =>
            '<button class="skill" data-skill="' +
            index +
            '"><b>' +
            escapeText(skill.key) +
            '</b><span>' +
            escapeText(skill.name) +
            '<div class="rank"></div></span><small></small></button>',
        )
        .join('')
    }
    seat.skills.forEach((skill, index) => {
      const row = element('detail').children[index],
        { cooldown_seconds: cooldownSeconds, rank } = player.skills[skill.key]
      const text = !rank
        ? 'Locked'
        : cooldownSeconds > 0
          ? (Math.ceil(cooldownSeconds * 10) / 10).toFixed(1) + 's'
          : 'Ready'
      child(row, 'small').textContent = text
      child(row, 'small').className = !rank ? 'locked' : cooldownSeconds > 0 ? 'cool' : ''
      row.setAttribute('aria-label', skill.name + ', rank ' + rank + ', ' + text)
      child(row, '.rank').innerHTML =
        skill.levels === 1
          ? ''
          : '<i class="on"></i>'.repeat(rank) + '<i></i>'.repeat(skill.levels - rank)
    })
  } else {
    delete element('detail').dataset.seat
    const statistics = {
      'K / D / A': [player.kills, player.deaths, player.assists].join(' / '),
      'Creep score': player.farm,
      'Gold earned': formatNumber(player.earned),
      'Champion damage': formatNumber(player.damage),
      ...player.statistics,
    }
    element('detail').innerHTML = Object.entries(statistics)
      .map(
        ([label, value]) =>
          '<div class="metric">' +
          escapeText(label) +
          '<b>' +
          escapeText(typeof value === 'number' ? Math.round(value * 100) / 100 : value) +
          '</b></div>',
      )
      .join('')
  }
  element('gold').textContent = formatNumber(player.gold) + ' gold'
  element('items').innerHTML =
    player.items
      .map(
        ({ name, count: count }) =>
          '<span class="item">' + escapeText(name) + (count > 1 ? ' ×' + count : '') + '</span>',
      )
      .join('') || '<small>Empty</small>'
  const state =
    player.respawn_seconds !== null
      ? 'Respawn in ' + player.respawn_seconds.toFixed(1) + 's'
      : player.recall_seconds
        ? 'Recalling · ' + player.recall_seconds.toFixed(1) + 's'
        : player.order
  element('effects').innerHTML =
    '<div class="state">' +
    (player.respawn_seconds !== null || player.recall_seconds ? 'Status' : 'Order') +
    '<b>' +
    escapeText(state) +
    '</b></div>' +
    player.effects
      .map(
        ({ name, seconds_left: secondsLeft }) =>
          escapeText(name) + ' · ' + secondsLeft.toFixed(1) + 's',
      )
      .join(' / ')
}
for (const id of ['kit', 'numbers'])
  element(id).onclick = () => {
    element(tab).classList.remove('active')
    tab = id
    element(tab).classList.add('active')
    inspect(frame.players[selected])
  }
function draw() {
  updateNavigation()
  map.paint(frame, selected, following)
  frame.teams.forEach((team) => {
    const side = team.side
    child(document, '#score .' + side).innerHTML =
      '<span>' +
      capitalize(side) +
      '</span><small title="Gold earned">' +
      (team.gold / 1000).toFixed(1) +
      'k G</small><b title="Champion kills">' +
      team.kills +
      '</b>'
  })
  element('clock').textContent = time(tick)
  Object.values(frame.players).forEach((player) => {
    const seatNumber = player.seat
    const button = element('seat' + seatNumber)
    button.classList.toggle('active', selected === seatNumber)
    button.classList.toggle('dead', player.respawn_seconds !== null)
    button.setAttribute('aria-pressed', String(selected === seatNumber))
    child(button, 'em').textContent = String(player.level)
    child(button, '.desc div').innerHTML = meter(player.health, player.maximum_health)
    child(button, '.kda').innerHTML =
      [player.kills, player.deaths, player.assists].join(' / ') +
      '<small>' +
      (player.respawn_seconds !== null
        ? Math.ceil(player.respawn_seconds) + 's'
        : player.farm + ' CS') +
      '</small>'
  })
  inspect(frame.players[selected])
  element('pits').innerHTML = frame.objectives
    .map(
      (objective) =>
        '<span><b style="color:var(' +
        (objective.name === 'Titan' ? '--violet' : '--gold') +
        ')">' +
        escapeText(objective.name) +
        '</b> ' +
        (objective.respawn_seconds ? clock(Math.ceil(objective.respawn_seconds)) : 'Alive') +
        '</span>',
    )
    .join('')
  const event = events.findLast(
    (candidate) => candidate.tick <= tick && tick - candidate.tick < 3 * ticksPerSecond,
  )
  element('notice').className = event?.side || ''
  element('notice').textContent =
    tick === lastTick
      ? match.winner
        ? capitalize(match.winner) + ' victory'
        : 'Draw'
      : event?.label || ''
  seekInput.value = String(tick)
  if (document.activeElement !== tickInput) tickInput.value = String(tick)
  element('readout').innerHTML =
    '<b>' +
    time(tick) +
    '</b><span>/ ' +
    time(lastTick) +
    '</span><small>' +
    ticksPerSecond +
    ' Hz</small>'
  element('track').style.setProperty('--progress', timelinePercent(tick))
}
/** @param {boolean} playing */
function icon(playing) {
  element('play').setAttribute('aria-label', playing ? 'Pause' : 'Play')
  element('play').innerHTML =
    '<svg viewBox="0 0 24 24" fill="currentColor">' +
    (playing
      ? '<path d="M7 5v14M17 5v14" style="stroke-width:5"/>'
      : '<path fill="currentColor" d="M6 4v16l13-8z"/>') +
    '</svg>'
}
function pause() {
  generation++
  cancelAnimationFrame(animation)
  playing = false
  icon(false)
}
/** @param {number} targetTick */
function jump(targetTick) {
  pause()
  seek(targetTick)
}
function toggle() {
  if (playing) return pause()
  playing = true
  icon(true)
  position = tick === lastTick ? 0 : tick
  stamp = performance.now()
  animation = requestAnimationFrame(advance)
}
/** @param {number} now */
async function advance(now) {
  const run = generation
  if (!playing) return
  position += (Math.max(0, now - stamp) * ticksPerSecond * Number(speedSelect.value)) / 1000
  stamp = now
  if (Math.floor(position) !== tick) await seek(Math.floor(position))
  if (!playing || generation !== run) return
  if (position >= lastTick) pause()
  else animation = requestAnimationFrame(advance)
}
element('play').onclick = toggle
element('start').onclick = () => jump(0)
element('back').onclick = () => jump(tick - 10 * ticksPerSecond)
element('forward').onclick = () => jump(tick + 10 * ticksPerSecond)
element('left').onclick = () => jump(tick - 1)
element('right').onclick = () => jump(tick + 1)
tickInput.max = seekInput.max = String(lastTick)
seekInput.oninput = () => jump(seekInput.valueAsNumber)
tickInput.onfocus = pause
tickInput.onchange = () => {
  if (!tickInput.reportValidity()) return
  const targetTick = tickInput.valueAsNumber
  tickInput.blur()
  jump(targetTick)
}
tickInput.addEventListener('keydown', (event) => {
  if (event.key === 'Enter') tickInput.blur()
})
for (const speed of [0.25, 0.5, 1, 2, 4, 8, 16, 32])
  speedSelect.add(new Option(speed + '×', String(speed), false, speed === 1))
const enabled = new Set(['kill', 'objective', 'structure'])
/** @param {ReplayEvent} event */
const visible = (event) => enabled.has(event.kind)
/** @param {ReplayEvent} event */
function go(event) {
  if (event.seat !== null) select(event.seat)
  overlay.close()
  element('tip').hidden = true
  jump(event.tick)
}
/** Disable navigation in directions that have no matching event. */
function updateNavigation() {
  const previous = events.findLast((event) => visible(event) && event.tick < tick)
  const next = events.find((event) => visible(event) && event.tick > tick)
  const previousButton = element('prev'),
    nextButton = element('next')
  previousButton.toggleAttribute('disabled', previous === undefined)
  nextButton.toggleAttribute('disabled', next === undefined)
  previousButton.onclick = previous ? () => go(previous) : null
  nextButton.onclick = next ? () => go(next) : null
}
function markers() {
  updateNavigation()
  element('markers').replaceChildren()
  events.forEach((event, index) => {
    if (!visible(event)) return
    const button = document.createElement('button')
    button.className = 'marker'
    button.dataset.kind = event.kind
    button.dataset.event = String(index)
    button.style.left = timelinePercent(event.tick)
    button.innerHTML = '<i></i>'
    button.setAttribute('aria-label', time(event.tick) + ' ' + event.label)
    button.onclick = () => go(event)
    element('markers').append(button)
  })
}
for (const button of document.querySelectorAll('#filters [data-kind]')) {
  button.setAttribute('aria-pressed', 'true')
  button.addEventListener('click', () => {
    const kind = button.getAttribute('data-kind')
    if (kind === null) throw Error('Expected an event filter category')
    if (enabled.has(kind)) enabled.delete(kind)
    else enabled.add(kind)
    button.classList.toggle('off', !enabled.has(kind))
    button.setAttribute('aria-pressed', String(enabled.has(kind)))
    markers()
  })
}
function ruler() {
  const labelCount = Math.max(2, Math.floor(element('track').clientWidth / 100))
  const step =
    Math.max(1, Math.ceil(lastTick / ticksPerSecond / 60 / labelCount)) * 60 * ticksPerSecond
  const ticks = [0]
  for (let markTick = step; markTick < lastTick - (lastTick / labelCount) * 0.6; markTick += step)
    ticks.push(markTick)
  ticks.push(lastTick)
  element('ticks').innerHTML = ticks
    .map(
      (markTick) =>
        '<span style="left:' + timelinePercent(markTick) + '">' + time(markTick) + '</span>',
    )
    .join('')
}
new ResizeObserver(ruler).observe(element('track'))
/** @param {string} title @param {string} html */
function dialog(title, html) {
  pause()
  element('tip').hidden = true
  child(overlay, 'h2').textContent = title
  child(overlay, 'section').innerHTML = html
  overlay.showModal()
}
element('events').onclick = () => {
  dialog(
    'Event log',
    events
      .filter(visible)
      .map(
        (event) =>
          '<button class="event ' +
          (event.side || '') +
          '" data-kind="' +
          event.kind +
          '"><time>' +
          time(event.tick) +
          '</time><i></i><b>' +
          escapeText(event.label) +
          '</b></button>',
      )
      .join('') || 'No events match these filters.',
  )
  const list = events.filter(visible)
  document
    .querySelectorAll('.event')
    .forEach((button, index) => button.addEventListener('click', () => go(list[index])))
}
element('help').onclick = () =>
  dialog(
    'Replay controls',
    [
      ['Space', 'Play / pause'],
      ['← / →', 'Jump 10 seconds'],
      [', / .', 'Step one tick'],
      ['Home / End', 'Start / end'],
      ['F', 'Follow selected champion'],
      ['Scroll / drag', 'Zoom / pan'],
      ['Esc', 'Fit map'],
      ['Timeline', 'Click a marker or scrub'],
      ['Champion', 'Select on map or roster'],
      ['Ability', 'Select for details'],
    ]
      .map(([key, v]) => '<div class="metric"><b>' + key + '</b>' + v + '</div>')
      .join(''),
  )
/** @param {Event} event */
function eventTarget(event) {
  if (!(event.target instanceof Element)) throw Error('Expected an event from a viewer element')
  return event.target
}
element('detail').onclick = (event) => {
  const button = eventTarget(event).closest('.skill')
  if (button instanceof HTMLElement) {
    const skill = seats[selected].skills[Number(button.dataset.skill)]
    dialog(skill.key + ' · ' + skill.name, escapeText(skill.description))
  }
}
document.onpointermove = (pointer) => {
  const target = eventTarget(pointer).closest('.marker,.skill,#seek')
  const tip = element('tip')
  if (!(target instanceof HTMLElement)) {
    tip.hidden = true
    return
  }
  if (target.id === 'seek') {
    const bounds = element('track').getBoundingClientRect()
    tip.textContent = time(
      Math.min(
        lastTick,
        Math.max(0, Math.round(((pointer.clientX - bounds.left) / bounds.width) * lastTick)),
      ),
    )
  } else if (target.dataset.event !== undefined) {
    const event = events[Number(target.dataset.event)]
    tip.textContent = time(event.tick) + '  ·  ' + event.label
  } else tip.textContent = seats[selected].skills[Number(target.dataset.skill)].description
  tip.hidden = false
  tip.style.left =
    Math.max(6, Math.min(innerWidth - tip.offsetWidth - 8, pointer.clientX + 12)) + 'px'
  tip.style.top = Math.max(5, pointer.clientY - tip.offsetHeight - 14) + 'px'
}
document.documentElement.onpointerleave = () => {
  element('tip').hidden = true
}
document.onkeydown = (event) => {
  if (
    overlay.open ||
    eventTarget(event).matches('select,input[type=number]') ||
    event.ctrlKey ||
    event.altKey ||
    event.metaKey
  )
    return
  /** @type {Record<string, string>} */
  const controls = {
    ' ': 'play',
    ArrowLeft: 'back',
    ArrowRight: 'forward',
    ',': 'left',
    '.': 'right',
    Home: 'start',
    Escape: 'fit',
    f: 'follow',
  }
  if (event.key === 'End') {
    event.preventDefault()
    jump(lastTick)
  } else if (Object.hasOwn(controls, event.key)) {
    event.preventDefault()
    element(controls[event.key]).click()
  }
}
element('seed').textContent = 'Spectator  ·  Seed ' + match.seed
markers()
pause()
const first = events.find((event) => event.kind === 'kill')
select(first && first.seat !== null ? first.seat : 0)
seek(first ? Math.max(0, first.tick - 15 * ticksPerSecond) : 0)
