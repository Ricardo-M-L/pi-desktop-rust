(pointX, pointY, depth, deep) => {
  const vw = window.innerWidth, vh = window.innerHeight
  let el = document.elementFromPoint(pointX * vw, pointY * vh)
  if (!el || !vw || !vh) return null
  for (let i = 0; i < depth && el.parentElement && ![document.body, document.documentElement].includes(el.parentElement); i++)
    el = el.parentElement
  const clean = (s, n = 80) => String(s || '').replace(/\s+/g, ' ').trim().slice(0, n)
  const classes = n => [...n.classList].filter(c => /^[a-zA-Z][\w-]{0,38}$/.test(c))
  function selector(n) {
    if (n.id && document.querySelectorAll('#' + CSS.escape(n.id)).length === 1) return '#' + CSS.escape(n.id)
    const chain = []
    for (let cur = n; cur && cur !== document.documentElement; cur = cur.parentElement) {
      let part = cur.tagName.toLowerCase()
      if (cur.id) part += '#' + CSS.escape(cur.id)
      for (const c of classes(cur).slice(0, 2)) part += '.' + CSS.escape(c)
      const siblings = cur.parentElement ? [...cur.parentElement.children].filter(x => x.tagName === cur.tagName) : []
      if (siblings.length > 1) part += ':nth-of-type(' + (siblings.indexOf(cur) + 1) + ')'
      chain.unshift(part)
      if (document.querySelectorAll(chain.join(' > ')).length === 1) break
    }
    return chain.join(' > ')
  }
  const hints = [], components = []
  const add = (arr, v) => { if (typeof v === 'string' && v && arr.length < 4 && !arr.includes(v)) arr.push(clean(v, 256)) }
  let parent = el
  for (let i = 0; i < 8 && parent; i++, parent = parent.parentElement)
    for (const a of ['data-insp-path', 'data-v-inspector', 'data-source', 'data-locator', 'data-component-file', 'data-sentry-source-file'])
      add(hints, parent.getAttribute(a))
  const host = location.hostname.toLowerCase()
  if (deep && /^https?:$/.test(location.protocol) && /^(localhost|\[::1\]|0\.0\.0\.0|127\..+|10\..+|192\.168\..+|172\.(1[6-9]|2\d|3[01])\..+|.+\.(localhost|local))$/.test(host)) {
    try {
      const key = Object.keys(el).find(k => k.startsWith('__reactFiber$') || k.startsWith('__reactInternalInstance$'))
      let fiber = key && el[key]
      for (let i=0; fiber && i<16; i++, fiber=fiber.return) {
        add(components, fiber.type?.displayName || (typeof fiber.type === 'function' && fiber.type.name))
        const src=fiber._debugSource
        if (src?.fileName) add(hints, src.fileName + (src.lineNumber ? ':' + src.lineNumber : ''))
      }
      let vue=el.__vueParentComponent
      for (let i=0; vue && i<12; i++, vue=vue.parent) {
        add(components, vue.type?.name || vue.type?.__name); add(hints, vue.type?.__file)
      }
    } catch (_) { /* Framework metadata is optional. */ }
  }
  const labelled = (el.getAttribute('aria-labelledby') || '').split(/\s+/).map(id => document.getElementById(id)?.textContent || '').join(' ').trim()
  const text = clean(el.innerText || el.textContent)
  const name = clean(labelled || el.getAttribute('aria-label') || [...(el.labels || [])].map(n => n.innerText).join(' ') || el.getAttribute('alt') || (el.matches('button,a,[role="button"]') && text) || el.getAttribute('title'))
  const r = el.getBoundingClientRect(), styles = {}, cs = getComputedStyle(el)
  for (const k of ['display','position','color','background-color','font-size','font-weight','line-height','padding','margin','border-radius','gap']) {
    const v=cs.getPropertyValue(k); if (v && !['normal','none','0px','rgba(0, 0, 0, 0)'].includes(v)) styles[k]=v
  }
  return { tag: el.tagName.toLowerCase(), id: el.id || '', classes: classes(el).slice(0,6), role: el.getAttribute('role') || '', name, text, selector: selector(el), bounds: [r.x/vw, r.y/vh, r.width/vw, r.height/vh], sourceHints: hints, components, styles }
}
