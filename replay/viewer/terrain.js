// Original role crests. Draw once at portrait resolution for both map and roster.
/** @param {HTMLCanvasElement} canvas */
function context(canvas) {
  const drawing = canvas.getContext('2d')
  if (!drawing) throw Error('Expected a browser with 2D canvas support')
  return drawing
}

/** @param {Seat["role"]} role */
function portrait(role) {
  const tile = document.createElement('canvas')
  tile.width = tile.height = 128
  const drawing = context(tile)
  drawing.scale(1.28, 1.28)
  const [shade, base, light, eye] = {
    top: ['#273146', '#8198af', '#d0e9fb', '#7dfaff'],
    jungle: ['#153330', '#319981', '#95eb90', '#ffdb71'],
    mid: ['#392561', '#925cd7', '#ebacff', '#ffdbff'],
    bot: ['#632c31', '#da6d39', '#ffce7b', '#fff5a2'],
    support: ['#27386d', '#4e9bcd', '#9ce9fd', '#ffda7c'],
  }[role]
  const backgroundGradient = drawing.createLinearGradient(0, 0, 85, 100)
  backgroundGradient.addColorStop(0, base)
  backgroundGradient.addColorStop(1, shade)
  drawing.fillStyle = backgroundGradient
  drawing.fillRect(0, 0, 100, 100)
  const ink = '#11162b'
  /** @param {string} color @param {...number} coordinates */
  function shape(color, ...coordinates) {
    drawing.beginPath()
    for (let index = 0; index < coordinates.length; index += 2)
      drawing.lineTo(coordinates[index], coordinates[index + 1])
    drawing.closePath()
    drawing.fillStyle = color
    drawing.fill()
  }
  for (let index = 0; index < 2; index++) {
    shape(ink, 0, 95, 34, 72, 17, 34, 50, 12, 51, 100, 0, 100)
    shape(base, 0, 95, 30, 75, 46, 99, 15, 100)
    shape(light, 0, 95, 27, 73, 36, 77)
    if (role === 'top') {
      shape(base, 12, 37, 29, 15, 51, 9, 51, 42, 37, 52, 16, 42)
      shape(light, 12, 37, 29, 15, 51, 9, 38, 27)
      shape(shade, 13, 44, 29, 62, 47, 63, 50, 90, 25, 76)
      shape(base, 13, 44, 31, 66, 42, 83, 23, 74)
      shape(light, 38, 28, 50, 12, 50, 46)
    } else if (role === 'jungle') {
      shape(base, 48, 89, 21, 72, 12, 44, 34, 53, 25, 26, 51, 12, 51, 34, 35, 46, 45, 73)
      shape(light, 8, 7, 23, 27, 30, 12, 29, 32, 49, 39, 42, 51, 17, 38)
      shape(light, 9, 40, 25, 57, 38, 62, 23, 64)
      shape(light, 33, 61, 44, 66, 44, 81)
    } else if (role === 'mid') {
      shape(base, 7, 78, 16, 40, 32, 17, 51, 3, 51, 25, 28, 46, 20, 73, 45, 96)
      shape(light, 7, 78, 25, 32, 51, 3, 47, 25, 29, 43)
      shape(light, 22, 57, 31, 70, 50, 86, 40, 85)
      shape(shade, 32, 69, 50, 60, 51, 82)
    } else if (role === 'bot') {
      shape(base, 14, 16, 44, 21, 51, 11, 51, 34, 34, 47, 23, 74, 14, 89, 16, 44)
      shape(light, 6, 13, 34, 35, 46, 26, 40, 42, 16, 55, 26, 41)
      shape(light, 7, 36, 28, 55, 12, 74, 15, 54)
      shape(base, 29, 63, 49, 60, 51, 85)
      shape(light, 29, 63, 49, 60, 49, 70)
    } else {
      shape(base, 16, 39, 34, 14, 51, 9, 51, 37, 33, 46, 25, 65)
      shape(light, 3, 15, 28, 30, 46, 43, 22, 43)
      shape(eye, 0, 34, 26, 46, 33, 63, 17, 56)
      shape(light, 10, 57, 36, 70, 50, 65, 50, 88, 31, 79)
    }
    shape(eye, 28, 48, 45, 52, 41, 57, 34, 55)
    drawing.translate(100, 0)
    drawing.scale(-1, 1)
  }
  shape(eye, 50, 16, 56, 30, 50, 39, 44, 30)
  return tile
}

// All polygons are from the adapter. Shading and foliage use a fixed visual seed.
/** @param {Match} match @param {Objective[]} objectives */
function landscape(match, objectives) {
  const tile = document.createElement('canvas')
  tile.width = tile.height = 2400
  const drawing = context(tile)
  drawing.scale(2, 2)
  let seed = 381
  const random = () => (seed = (seed * 16807) % 2147483647) / 2147483647
  /** @param {number} x @param {number} y @param {number} radius @param {string} color */
  const dot = (x, y, radius, color) => {
    drawing.fillStyle = color
    drawing.beginPath()
    drawing.arc(x, y, radius, 0, Math.PI * 2)
    drawing.fill()
  }
  /** @param {Array<[number,number]>} points */
  function path(points) {
    const shape = new Path2D()
    for (const [x, y] of points) shape.lineTo(x, y)
    return shape
  }
  /** @param {Path2D} shape @param {string} color @param {number} width */
  function stroke(shape, color, width) {
    drawing.strokeStyle = color
    drawing.lineWidth = width
    drawing.stroke(shape)
  }
  const gradient = drawing.createLinearGradient(0, 0, 1200, 1200)
  ;['#1b413e', '#365746', '#204c43', '#294638', '#123337'].forEach((color, i) =>
    gradient.addColorStop(i / 4, color),
  )
  drawing.fillStyle = gradient
  drawing.fillRect(0, 0, 1200, 1200)
  drawing.lineJoin = drawing.lineCap = 'round'
  for (let i = 0; i < 4200; i++)
    dot(
      random() * 1200,
      random() * 1200,
      random() * 35,
      random() > 0.48 ? '#9abc660b' : '#061c280e',
    )
  const river = path([
    [60, 60],
    [1140, 1140],
  ])
  stroke(river, '#132f34', 172)
  stroke(river, '#427869', 165)
  stroke(river, '#165565', 155)
  stroke(river, '#14475a', 115)
  for (const pit of objectives) {
    const x = (pit.position[0] * 1200) / match.size,
      y = 1200 - (pit.position[1] * 1200) / match.size
    dot(x, y, 128, '#165565')
    dot(x, y, 112, '#14475a')
    dot(x, y, 59, '#132736')
    dot(x, y, 55, '#19404c')
  }
  for (let i = 0; i < 1800; i++) {
    let x = random() * 1180,
      y = x + (random() - 0.5) * 208
    stroke(
      path([
        [x, y],
        [x + 10, y + 9],
      ]),
      '#67cdda20',
      random() * 3,
    )
  }
  for (const lane of match.terrain.lanes) {
    const shape = path(lane)
    stroke(shape, '#192e3066', 102)
    stroke(shape, '#6b744e', 82)
    stroke(shape, '#8a805d', 69)
    stroke(shape, '#b4a07455', 46)
    drawing.setLineDash([6, 14])
    stroke(shape, '#e5c99288', 2)
    drawing.setLineDash([])
  }
  /** @type {Array<[number,number,string]>} */
  const bases = [
    [85, 1115, '#58bcff'],
    [1115, 85, '#ff7485'],
  ]
  for (const [x, y, tint] of bases) {
    dot(x, y, 157, '#132f35')
    dot(x, y, 153, '#516156')
    dot(x, y, 134, tint + '30')
    dot(x, y, 130, '#394e48')
    dot(x, y, 79, tint + '45')
    dot(x, y, 72, '#20343b')
    for (let angle = 0; angle < Math.PI * 2; angle += Math.PI / 8) {
      dot(x + 143 * Math.cos(angle), y + 143 * Math.sin(angle), 5, tint + '88')
    }
  }
  for (let i = 0; i < 27000; i++)
    dot(
      random() * 1200,
      random() * 1200,
      random() * 2.5,
      random() > 0.5 ? '#07182125' : '#ffeba514',
    )
  for (const wall of match.terrain.walls) {
    const shape = path(wall)
    shape.closePath()
    drawing.save()
    drawing.translate(0, 7)
    stroke(shape, '#08162288', 18)
    stroke(shape, '#10252b', 10)
    drawing.restore()
    stroke(shape, '#75826b', 5)
    drawing.fillStyle = '#132e2e'
    drawing.fill(shape)
    drawing.save()
    drawing.clip(shape)
    const horizontal = wall.map((a) => a[0]),
      vertical = wall.map((a) => a[1])
    for (let y = Math.min(...vertical); y < Math.max(...vertical) + 18; y += 15) {
      for (let x = Math.min(...horizontal); x < Math.max(...horizontal) + 18; x += 17) {
        /** @param {number} x */
        const treeX = x + random() * 14,
          treeY = y + random() * 10,
          radius = 8 + random() * 13
        dot(treeX, treeY, radius, '#0c2527')
        dot(treeX, treeY - 4, radius * 0.86, random() > 0.5 ? '#20453e' : '#193938')
        dot(treeX - 2, treeY - 8, radius * 0.57, random() > 0.5 ? '#325646' : '#27504a')
        dot(treeX - 4, treeY - 10, radius * 0.29, '#4e70544d')
      }
    }
    drawing.restore()
  }
  for (const bush of match.terrain.brush) {
    const shape = path(bush)
    shape.closePath()
    drawing.fillStyle = '#497242'
    drawing.fill(shape)
    stroke(shape, '#789452', 2)
    drawing.save()
    drawing.clip(shape)
    const horizontal = bush.map((a) => a[0]),
      vertical = bush.map((a) => a[1])
    for (let i = 0; i < 250; i++) {
      const x =
        Math.min(...horizontal) + random() * (Math.max(...horizontal) - Math.min(...horizontal))
      const y = Math.min(...vertical) + random() * (Math.max(...vertical) - Math.min(...vertical))
      stroke(
        path([
          [x, y],
          [x + 3, y - 9],
        ]),
        random() > 0.5 ? '#b4d06866' : '#193b3466',
        2,
      )
    }
    drawing.restore()
  }
  const vignette = drawing.createRadialGradient(600, 600, 300, 600, 600, 850)
  vignette.addColorStop(0, '#00000000')
  vignette.addColorStop(1, '#000d1c80')
  drawing.fillStyle = vignette
  drawing.fillRect(0, 0, 1200, 1200)
  return tile
}

/**
 * @typedef {{x:number,y:number,anchorX:number,anchorY:number,seatNumber:number,radius:number}} Badge
 * @param {HTMLCanvasElement} canvas
 * @param {Match} match
 * @param {Record<number, HTMLCanvasElement>} faces
 * @param {(seat:number)=>void} select
 * @param {()=>void} unfollow
 */
function makeMap(canvas, match, faces, select, unfollow) {
  /** @type {HTMLCanvasElement} */
  let background
  const drawing = context(canvas)
  const colors = { blue: '#59beff', red: '#ff6f80' }
  const tau = Math.PI * 2
  let zoom = 1,
    centerX = 0.5,
    centerY = 0.5,
    size = 1
  /** @type {Badge[]} */
  let icons = []
  /** @type {{x:number,y:number,centerX:number,centerY:number,hit:Badge|undefined}|null} */
  let drag = null
  /** @type {[Frame,number,boolean]} */
  let state
  /** @param {number} x @param {number} y @param {number} radius @param {string|null} fill @param {string} [edge] @param {number} [width] */
  function circle(x, y, radius, fill, edge, width = 1) {
    drawing.beginPath()
    drawing.arc(x, y, radius, 0, tau)
    if (fill) {
      drawing.fillStyle = fill
      drawing.fill()
    }
    if (edge) {
      drawing.lineWidth = width
      drawing.strokeStyle = edge
      drawing.stroke()
    }
  }
  /** @param {number} x @param {number} y @param {number} width @param {number} ratio @param {string} color */
  function healthBar(x, y, width, ratio, color) {
    drawing.fillStyle = '#061316'
    drawing.fillRect(x - width / 2 - 1, y - 1, width + 2, 5)
    drawing.fillStyle = color
    drawing.fillRect(x - width / 2, y, width * Math.max(0, ratio), 3)
  }
  /** @param {Unit} actor @param {number} x @param {number} y */
  function unit({ kind, side: team, health, maximum_health: maximumHealth, name }, x, y) {
    const color = team !== null ? colors[team] : '#e4b66b'
    const scaleFactor = Math.min(1.7, Math.sqrt(zoom))
    if (kind === 'minion') {
      circle(x, y, 3 * scaleFactor, color, '#111a27')
      return
    }
    if (kind === 'ward') {
      circle(x, y, 3 * scaleFactor, '#11282c', color)
      circle(x, y, 1, color)
      return
    }
    if (kind === 'core') {
      circle(x, y, 17 * scaleFactor, color + '44', color, 1.5)
      drawing.save()
      drawing.translate(x, y)
      drawing.rotate(Math.PI / 4)
      drawing.fillStyle = color
      drawing.fillRect(-8 * scaleFactor, -8 * scaleFactor, 16 * scaleFactor, 16 * scaleFactor)
      drawing.fillStyle = '#fff'
      drawing.fillRect(-4 * scaleFactor, -4 * scaleFactor, 8 * scaleFactor, 8 * scaleFactor)
      drawing.restore()
    } else if (team) {
      drawing.save()
      drawing.translate(x, y)
      drawing.scale(scaleFactor, scaleFactor)
      circle(0, 0, 9, '#0e2433', color, 1.5)
      drawing.fillStyle = color
      if (kind === 'barracks') {
        drawing.rotate(Math.PI / 4)
        drawing.fillRect(-4, -4, 8, 8)
      } else {
        drawing.fillRect(-3, -3, 6, 9)
        drawing.fillRect(-5, -4, 10, 3)
        for (let dx = -5; dx <= 3; dx += 4) drawing.fillRect(dx, -6, 2, 3)
      }
      drawing.restore()
    } else {
      if (kind === 'objective') {
        circle(x, y, 13 * scaleFactor, '#262534', color, 2)
        drawing.font = 'bold 14px system-ui'
        drawing.fillStyle = color
        drawing.textAlign = 'center'
        drawing.fillText(name[0], x, y + 5)
      } else circle(x, y, 4 * scaleFactor, '#d7ad69', '#493326', 2)
    }
    if (health < maximumHealth)
      healthBar(x, y - 12 * scaleFactor, 18 * scaleFactor, health / maximumHealth, color)
  }
  /** @param {Frame} frame @param {number} selected @param {boolean} following */
  function paint(frame, selected, following) {
    state = [frame, selected, following]
    const width = canvas.clientWidth,
      height = canvas.clientHeight,
      pixelRatio = Math.min(devicePixelRatio, 2)
    if (!width || !height) return
    if (
      canvas.width !== Math.round(width * pixelRatio) ||
      canvas.height !== Math.round(height * pixelRatio)
    ) {
      canvas.width = Math.round(width * pixelRatio)
      canvas.height = Math.round(height * pixelRatio)
    }
    drawing.setTransform(pixelRatio, 0, 0, pixelRatio, 0, 0)
    drawing.clearRect(0, 0, width, height)
    size = Math.min(width, height) * zoom
    if (following) {
      const position = frame.players[selected].position
      centerX = position[0] / match.size
      centerY = 1 - position[1] / match.size
    }
    /** @param {number} value @param {number} span */
    const clamp = (value, span) => Math.max(span, Math.min(1 - span, value))
    centerX = clamp(centerX, Math.min(0.5, width / (2 * size)))
    centerY = clamp(centerY, Math.min(0.5, height / (2 * size)))
    const x0 = width / 2 - centerX * size,
      y0 = height / 2 - centerY * size
    /** @param {number} x */
    const screenX = (x) => x0 + (x * size) / match.size
    /** @param {number} y */
    const screenY = (y) => y0 + size - (y * size) / match.size
    background ??= landscape(match, frame.objectives)
    drawing.drawImage(background, x0, y0, size, size)
    frame.objectives.forEach(({ name, position: position, respawn_seconds }) => {
      const x = screenX(position[0]),
        y = screenY(position[1])
      drawing.textAlign = 'center'
      drawing.fillStyle = '#cbe9eb'
      drawing.font = '600 10px system-ui'
      drawing.fillText(name.toUpperCase(), x, y - (respawn_seconds ? 4 : 23))
      drawing.fillStyle = '#a5d6e0'
      drawing.fillText(respawn_seconds ? clock(Math.ceil(respawn_seconds)) : '', x, y + 10)
    })
    for (const actor of frame.units)
      unit(actor, screenX(actor.position[0]), screenY(actor.position[1]))
    const radius = Math.min(20, Math.max(11, size / 46))
    icons = []
    Object.values(frame.players).forEach((player) => {
      const seatNumber = player.seat
      if (player.respawn_seconds !== null) return
      const x = screenX(player.position[0]),
        y = screenY(player.position[1])
      icons.push({ x, y, anchorX: x, anchorY: y, seatNumber, radius })
    })
    // Separate crowded badges in screen space only, keeping a leader to each unit.
    for (let iteration = 0; iteration < 10; iteration++) {
      for (const [index, first] of icons.entries()) {
        for (const second of icons.slice(index + 1)) {
          const dx = first.x - second.x || 0.01,
            dy = first.y - second.y || 0.02
          const distance = Math.hypot(dx, dy),
            separation = (radius * 2 + 5 - distance) / 2
          if (separation > 0) {
            first.x += (dx * separation) / distance
            first.y += (dy * separation) / distance
            second.x -= (dx * separation) / distance
            second.y -= (dy * separation) / distance
          }
        }
        if (
          first.anchorX >= 0 &&
          first.anchorX <= width &&
          first.anchorY >= 0 &&
          first.anchorY <= height
        ) {
          first.x = Math.max(radius + 2, Math.min(width - radius - 2, first.x))
          first.y = Math.max(radius + 10, Math.min(height - radius - 3, first.y))
        }
      }
    }
    icons.sort(
      (first, second) =>
        Number(first.seatNumber === selected) - Number(second.seatNumber === selected),
    )
    for (const { x, y, anchorX, anchorY, seatNumber, radius } of icons) {
      const color = colors[match.seats[seatNumber].side]
      if (Math.hypot(x - anchorX, y - anchorY) > radius) {
        drawing.strokeStyle = color
        drawing.lineWidth = 1.5
        drawing.beginPath()
        drawing.moveTo(x, y)
        drawing.lineTo(anchorX, anchorY)
        drawing.stroke()
        circle(anchorX, anchorY, 2, color)
      }
      if (seatNumber === selected) {
        circle(x, y, radius + 8, '#fff6b833', '#fff8b6', 1.8)
      }
      circle(x, y, radius + 2, '#0c1421', '#0a1720', 2)
      drawing.save()
      drawing.beginPath()
      drawing.arc(x, y, radius, 0, tau)
      drawing.clip()
      drawing.drawImage(faces[seatNumber], x - radius, y - radius, 2 * radius, 2 * radius)
      drawing.restore()
      circle(x, y, radius, null, color, 2.5)
      const player = frame.players[seatNumber]
      healthBar(x, y - radius - 7, 2 * radius + 2, player.health / player.maximum_health, color)
    }
  }
  /** @param {PointerEvent} pointer */
  const hit = (pointer) =>
    icons.findLast(
      (badge) =>
        Math.hypot(badge.x - pointer.offsetX, badge.y - pointer.offsetY) <= badge.radius + 4,
    )
  /** @param {number} factor @param {number} [x] @param {number} [y] */
  function scale(factor, x = canvas.clientWidth / 2, y = canvas.clientHeight / 2) {
    const next = Math.max(1, Math.min(6, zoom * factor))
    const offset = (1 - zoom / next) / size
    centerX += (x - canvas.clientWidth / 2) * offset
    centerY += (y - canvas.clientHeight / 2) * offset
    zoom = next
    if (state) paint(...state)
  }
  canvas.onwheel = (pointer) => {
    pointer.preventDefault()
    scale(Math.exp(-pointer.deltaY * 0.0015), pointer.offsetX, pointer.offsetY)
  }
  canvas.onpointerdown = (pointer) => {
    canvas.setPointerCapture(pointer.pointerId)
    drag = { x: pointer.clientX, y: pointer.clientY, centerX, centerY, hit: hit(pointer) }
  }
  canvas.onpointermove = (pointer) => {
    const hovered = hit(pointer)
    canvas.title = hovered
      ? match.seats[hovered.seatNumber].name + ' · ' + match.seats[hovered.seatNumber].side
      : ''
    canvas.style.cursor = hovered ? 'pointer' : drag ? 'grabbing' : 'grab'
    if (!drag) return
    const dx = pointer.clientX - drag.x,
      dy = pointer.clientY - drag.y
    if (Math.hypot(dx, dy) > 4) {
      drag.hit = undefined
      unfollow()
      centerX = drag.centerX - dx / size
      centerY = drag.centerY - dy / size
      if (state) paint(...state)
    }
  }
  canvas.onpointerup = () => {
    if (drag?.hit) select(drag.hit.seatNumber)
    drag = null
  }
  canvas.onpointercancel = () => {
    drag = null
  }
  new ResizeObserver(() => {
    if (state) paint(...state)
  }).observe(canvas)
  return { paint, scale, focus: () => scale(Math.max(1, 2.5 / zoom)) }
}
